package dev.notdot.mobile

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.notdot_mobile_core.CaptureState
import uniffi.notdot_mobile_core.RequestCapture
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.notdot_mobile_core.VoiceTurnResult

/** 16 kHz mono PCM16 microphone audio for one request (faked in JVM tests). */
interface PcmSource {
    /** Fills [buffer]; returns the bytes read, or <= 0 if capture failed. */
    fun read(buffer: ByteArray): Int
    fun close()
}

enum class TalkState { IDLE, LISTENING, REPLYING }

/**
 * Tap to talk, the default way to speak to the paired computer: no wake
 * word. A tap opens the microphone (only while the app is in use), captures
 * one request until the core's endpointer says it ended, sends it and plays
 * the reply. A tap while listening or replying stops everything, here and
 * on the computer. The microphone closes as soon as the request ends.
 */
class TapToTalk(
    private val turns: VoiceTurns,
    private val open: () -> PcmSource?,
    private val playing: () -> Boolean,
    private val onState: (TalkState) -> Unit,
    private val run: (Runnable) -> Unit = { Thread(it, "notdot-talk").start() },
) {
    private val lock = Any()
    private var source: PcmSource? = null

    val state: TalkState
        get() = synchronized(lock) {
            when {
                source != null -> TalkState.LISTENING
                turns.busy || playing() -> TalkState.REPLYING
                else -> TalkState.IDLE
            }
        }

    /** The talk button. False only if the microphone could not open. */
    fun tap(): Boolean {
        synchronized(lock) {
            if (state != TalkState.IDLE) {
                stopLocked()
            } else {
                val src = open() ?: return false
                source = src
                turns.wake()
                run(Runnable { pump(src) })
            }
        }
        changed()
        return true
    }

    /** The app was hidden: an unfinished request is dropped (a reply keeps playing). */
    fun hidden() {
        synchronized(lock) { if (source != null) stopLocked() }
        changed()
    }

    /** Re-publish the state (turn and playback events call this). */
    fun changed() = onState(state)

    private fun stopLocked() {
        source = null // the capture thread closes it
        turns.stop()
    }

    private fun pump(src: PcmSource) {
        val packet = ByteArray(PACKET_BYTES)
        var failed = false
        try {
            while (synchronized(lock) { source === src } && turns.listening) {
                val n = src.read(packet)
                if (n <= 0) {
                    failed = true
                    break
                }
                turns.feed(packet.copyOf(n))
            }
        } finally {
            val mine = synchronized(lock) { (source === src).also { if (it) source = null } }
            src.close()
            if (mine && failed) turns.microphoneFailed()
            changed()
        }
    }

    companion object {
        const val PACKET_BYTES = 640 // 20 ms
    }
}

/** The app's one tap-to-talk path (its own turn controller and reply player). */
object TalkPath {
    private val _state = MutableStateFlow(TalkState.IDLE)
    val state: StateFlow<TalkState> = _state
    private val _conversation = MutableStateFlow(false)
    val conversation: StateFlow<Boolean> = _conversation
    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    private var replyFinished = false
    private val followUp = Runnable {
        val path = get()
        if (_conversation.value && path.state == TalkState.IDLE && !path.tap()) {
            endConversation()
            NotdotState.setStatus("The microphone could not start. Tap to try again.")
        }
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var tap: TapToTalk? = null
    private var playing = false
    private var turns: VoiceTurns? = null
    @Volatile private var interruptionEnabled = false
    @Volatile private var interruption: ReplyCapture? = null
    private val probing = AtomicBoolean(false)
    private val probeLock = Mutex()
    @Volatile private var interruptionEpoch = 0

    private class ReplyCapture(val reply: String) {
        val recording = AtomicBoolean(true)
    }

    private data class Candidate(
        val audio: ByteArray,
        val upload: VoiceTurns.LiveInterruption?,
        val speechEndedAt: Long,
    )

    fun allowInterruption(enabled: Boolean) {
        if (interruptionEnabled && !enabled) interruptionEpoch++
        interruptionEnabled = enabled
        updateInterruption()
    }

    private fun updateInterruption() {
        val controller = turns ?: return
        val reply = controller.interruptionReplyId(playing)
        val current = interruption
        if (!interruptionEnabled || reply == null || (current != null && current.reply != reply)) {
            current?.recording?.set(false)
            return
        }
        if (current != null) return
        val session = ReplyCapture(reply)
        val recording = session.recording
        val epoch = interruptionEpoch
        interruption = session
        scope.launch {
            try {
                if (!recording.get()) return@launch
                val mic = microphone(echo = true) ?: return@launch
                // Keep just the newest captured command while recognition is
                // busy. Never block the microphone or build up a backlog.
                val candidates = Channel<Candidate>(
                    capacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST,
                    onUndeliveredElement = { it.upload?.abandon() },
                )
                scope.launch {
                    for ((audio, upload, speechEndedAt) in candidates) {
                        try {
                            probeLock.withLock {
                                if (!recording.get() || interruptionEpoch != epoch) return@launch
                                probing.set(true)
                                try {
                                    if (controller.interrupt(audio, reply, upload) {
                                            interruptionEnabled && interruptionEpoch == epoch
                                        }) {
                                        if (BuildConfig.DEBUG) {
                                            val elapsed = android.os.SystemClock.elapsedRealtime() - speechEndedAt
                                            android.util.Log.i("notdot.turn", "interruption_last_voice_to_stop_ms=$elapsed")
                                        }
                                        candidates.cancel()
                                        return@launch
                                    }
                                } finally {
                                    probing.set(false)
                                    main.post { armFollowUp() }
                                }
                            }
                        } finally {
                            upload?.abandon()
                        }
                    }
                }
                var upload: VoiceTurns.LiveInterruption? = null
                var uploadAttempted = false
                try {
                    val packet = ByteArray(640)
                    RequestCapture.interruption().use { capture ->
                        while (recording.get()) {
                            val count = mic.read(packet)
                            if (count <= 0 || !recording.get()) break
                            val state = capture.pushPcm16(packet.copyOf(count))
                            if (state == CaptureState.SPEAKING && !uploadAttempted && !probing.get()
                                && capture.streamablePcm(0u).isNotEmpty()
                            ) {
                                uploadAttempted = true
                                upload = controller.startInterruptionUpload()
                            }
                            if (state == CaptureState.SPEAKING || state == CaptureState.DONE) {
                                if (upload?.sendFrom(capture, ending = state == CaptureState.DONE) == false) {
                                    upload?.abandon()
                                    upload = null
                                }
                            }
                            when (state) {
                                CaptureState.DONE -> {
                                    val speechEndedAt = android.os.SystemClock.elapsedRealtime() -
                                        capture.trailingSilenceMs().toLong()
                                    val pcm = capture.takePcm16()
                                    if (candidates.trySend(Candidate(pcm, upload, speechEndedAt)).isFailure) {
                                        upload?.abandon()
                                    }
                                    upload = null
                                    uploadAttempted = false
                                }
                                CaptureState.TOO_LONG, CaptureState.NO_SPEECH -> {
                                    capture.takePcm16()
                                    upload?.abandon()
                                    upload = null
                                    uploadAttempted = false
                                }
                                CaptureState.WAITING -> {
                                    upload?.abandon()
                                    upload = null
                                    uploadAttempted = false
                                }
                                CaptureState.SPEAKING -> Unit
                            }
                        }
                    }
                } finally {
                    upload?.abandon()
                    candidates.cancel()
                    mic.close()
                }
            } finally {
                main.post {
                    if (interruption === session) interruption = null
                    if (!recording.get()) updateInterruption()
                    armFollowUp()
                }
            }
        }
    }

    // The activity calls these on the main thread. Playback and turn callbacks
    // also post to it, so no callback schedules a capture while holding a lock.
    fun tap(conversation: Boolean): Boolean {
        val path = get()
        val wasConversation = _conversation.value
        val wasBusy = path.state != TalkState.IDLE
        endConversation()
        if (!wasBusy && wasConversation) {
            NotdotState.setStatus("Conversation ended.")
            return true
        }
        _conversation.value = conversation && !wasBusy
        return path.tap().also {
            if (!it) endConversation()
            else if (wasBusy) NotdotState.voice(VoiceUi.Finished(VoiceTurnResult("", "", true)))
        }
    }

    fun hidden() {
        allowInterruption(false)
        val path = get()
        val wasListening = path.state == TalkState.LISTENING
        endConversation()
        path.hidden()
        if (wasListening && path.state == TalkState.IDLE) {
            NotdotState.voice(VoiceUi.Finished(VoiceTurnResult("", "", true)))
        }
    }

    private fun endConversation() {
        _conversation.value = false
        replyFinished = false
        main.removeCallbacks(followUp)
    }

    private fun armFollowUp() {
        if (_conversation.value && replyFinished && interruption == null && !probing.get() && get().state == TalkState.IDLE) {
            replyFinished = false
            main.postDelayed(followUp, 600)
        }
    }

    @Synchronized
    fun get(): TapToTalk = tap ?: run {
        var self: TapToTalk? = null
        val lastSpeechAt = java.util.concurrent.atomic.AtomicLong(0)
        val player = ReplyPlayer(audioUsage = {
            if (interruptionEnabled) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_ASSISTANT
        }, onPlaybackStarted = {
            val endedAt = lastSpeechAt.getAndSet(0)
            if (BuildConfig.DEBUG && endedAt != 0L) {
                val elapsed = android.os.SystemClock.elapsedRealtime() - endedAt
                android.util.Log.i("notdot.turn", "last_speech_to_playback_start_ms=$elapsed")
            }
        }) { active -> main.post {
            playing = active
            updateInterruption()
            self?.changed()
            armFollowUp()
        } }
        val turns = VoiceTurns(PhoneLinkClient { NotdotState.link }, player, scope) { ui ->
            when (ui) {
                VoiceUi.Listening -> lastSpeechAt.set(0)
                is VoiceUi.Connecting -> lastSpeechAt.set(android.os.SystemClock.elapsedRealtime() - ui.trailingSilenceMs.toLong())
                is VoiceUi.Heard -> {
                    val endedAt = lastSpeechAt.get()
                    if (BuildConfig.DEBUG && endedAt != 0L) {
                        val elapsed = android.os.SystemClock.elapsedRealtime() - endedAt
                        android.util.Log.i("notdot.turn", "last_speech_to_final_transcript_ms=$elapsed")
                    }
                }
                is VoiceUi.NothingHeard -> android.util.Log.i("notdot.turn", "capture ended without speech")
                else -> Unit
            }
            main.post {
                NotdotState.voice(ui)
                self?.changed()
                if (ui is VoiceUi.Finished || ui is VoiceUi.Failed || ui is VoiceUi.NothingHeard) {
                    updateInterruption()
                }
                when (ui) {
                    is VoiceUi.Finished -> {
                        if (ui.result.cancelled || ui.result.reply.isBlank()) {
                            if (_conversation.value && !ui.result.cancelled) NotdotState.setStatus("Conversation ended.")
                            endConversation()
                        }
                        else {
                            replyFinished = _conversation.value
                            armFollowUp()
                        }
                    }
                    is VoiceUi.NothingHeard -> if (_conversation.value) {
                        endConversation()
                        NotdotState.setStatus("Conversation ended.")
                    }
                    is VoiceUi.Failed -> endConversation()
                    else -> Unit
                }
            }
        }
        this.turns = turns
        TapToTalk(turns, { microphone() }, { player.playing }, { state ->
            _state.value = state
            if (state == TalkState.IDLE) main.post { armFollowUp() }
        }).also {
            self = it
            tap = it
        }
    }

    @SuppressLint("MissingPermission") // the caller checks RECORD_AUDIO first
    private fun microphone(echo: Boolean = false): PcmSource? {
        val rate = 16_000
        val min = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (min <= 0) return null
        val record = try {
            AudioRecord(
                if (echo) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.VOICE_RECOGNITION,
                rate, AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT, maxOf(min, rate * 2 / 2),
            )
        } catch (_: RuntimeException) {
            return null
        }
        var canceller: AcousticEchoCanceler? = null
        return try {
            check(record.state == AudioRecord.STATE_INITIALIZED)
            if (echo) {
                val effect = AcousticEchoCanceler.create(record.audioSessionId) ?: error("Echo cancellation is unavailable")
                canceller = effect
                check(effect.setEnabled(true) == 0 && effect.enabled)
            }
            record.startRecording()
            check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            object : PcmSource {
                override fun read(buffer: ByteArray) =
                    try { record.read(buffer, 0, buffer.size, AudioRecord.READ_BLOCKING) } catch (_: IllegalStateException) { -1 }
                override fun close() {
                    runCatching { record.stop() }
                    canceller?.release()
                    record.release()
                }
            }
        } catch (_: RuntimeException) {
            canceller?.release()
            record.release()
            null
        }
    }
}
