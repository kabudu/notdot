package dev.notdot.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.notdot_mobile_core.CaptureState
import uniffi.notdot_mobile_core.LinkRoute
import uniffi.notdot_mobile_core.MobileException
import uniffi.notdot_mobile_core.PhoneLink
import uniffi.notdot_mobile_core.RequestCapture
import uniffi.notdot_mobile_core.SpokenInterruption
import uniffi.notdot_mobile_core.VoiceReplyListener
import uniffi.notdot_mobile_core.VoiceTurnResult
import uniffi.notdot_mobile_core.newRequestId

/** The paired computer, as a voice turn needs it (faked in JVM tests). */
interface VoiceTurnClient {
    /** Connect if not connected; throws if the phone isn't linked. */
    suspend fun ensureConnected()
    suspend fun turn(requestId: String, pcm16: ByteArray, listener: VoiceReplyListener): VoiceTurnResult
    suspend fun cancel(requestId: String)
    suspend fun probeInterrupt(id: String, pcm: ByteArray, reply: String): SpokenInterruption = SpokenInterruption.IGNORE
    suspend fun replace(previous: String, id: String, pcm: ByteArray, listener: VoiceReplyListener): VoiceTurnResult {
        cancel(previous)
        return turn(id, pcm, listener)
    }
    suspend fun beginInterruption(requestId: String): InterruptionUpload? = null
    suspend fun beginUpload(requestId: String): LiveVoiceUpload? = null
}

interface LiveVoiceUpload {
    suspend fun send(pcm: ByteArray)
    suspend fun finish(pcm: ByteArray, listener: VoiceReplyListener): VoiceTurnResult
    fun close()
}

interface InterruptionUpload {
    suspend fun send(pcm: ByteArray)
    suspend fun finish(pcm: ByteArray, reply: String): SpokenInterruption
    fun close()
}

/** Plays reply clips in order; `stopAll` drops anything queued or playing. */
interface ReplySink {
    fun play(clip: UInt, mime: String, audio: ByteArray)
    fun stopAll()
}

class PhoneLinkClient(private val link: () -> PhoneLink?) : VoiceTurnClient {
    private fun current() = link() ?: throw MobileException.Offline("Link this phone to your computer first.")
    override suspend fun ensureConnected() {
        val link = current()
        if (link.pairedRecord() == null) throw MobileException.Offline("Link this phone to your computer first.")
        if (link.route() == LinkRoute.DISCONNECTED) {
            val result = try {
                withTimeoutOrNull(8_000) { link.connect(false) }
            } catch (error: MobileException) {
                android.util.Log.i("notdot.turn", "connection failed: ${error.javaClass.simpleName}")
                if (error is MobileException.Unpaired) throw error
                null
            }
            if (result == null || result == LinkRoute.DISCONNECTED) {
                throw MobileException.Offline("Couldn't connect to your computer. Check that notdot is open there and both devices are online, then try again.")
            }
        }
    }
    override suspend fun beginUpload(requestId: String): LiveVoiceUpload {
        ensureConnected()
        val link = current()
        val upload = link.beginVoiceUpload(requestId)
        return object : LiveVoiceUpload {
            override suspend fun send(pcm: ByteArray) = upload.sendPcm(pcm)
            override suspend fun finish(pcm: ByteArray, listener: VoiceReplyListener) =
                link.finishVoiceUpload(upload, pcm, listener)
            override fun close() = upload.destroy()
        }
    }
    /**
     * Runs the turn and logs its route and timings to `notdot.turn` (never
     * audio or text), so device checks can record which path a turn took.
     */
    override suspend fun turn(requestId: String, pcm16: ByteArray, listener: VoiceReplyListener): VoiceTurnResult {
        val link = current()
        val start = android.os.SystemClock.elapsedRealtime()
        val before = link.route()
        var heardMs = -1L
        var clipMs = -1L
        var clips = 0
        var retries = 0u
        val timed = object : VoiceReplyListener {
            override fun heard(text: String) {
                if (heardMs < 0) heardMs = android.os.SystemClock.elapsedRealtime() - start
                listener.heard(text)
            }
            override fun replyText(text: String) = listener.replyText(text)
            override fun replyClip(clip: UInt, mime: String, audio: ByteArray) {
                if (clipMs < 0) clipMs = android.os.SystemClock.elapsedRealtime() - start
                clips++
                listener.replyClip(clip, mime, audio)
            }
            override fun reconnecting(attempt: UInt) {
                retries = attempt
                android.util.Log.i("notdot.turn", "reconnecting attempt=$attempt after_ms=${android.os.SystemClock.elapsedRealtime() - start}")
                listener.reconnecting(attempt)
            }
        }
        val outcome = runCatching { link.voiceTurn(requestId, pcm16, timed) }
        android.util.Log.i(
            "notdot.turn",
            "turn route_start=$before route_end=${link.route()} request_ms=${pcm16.size / 32} " +
                "heard_ms=$heardMs first_clip_ms=$clipMs clips=$clips reconnects=$retries " +
                "total_ms=${android.os.SystemClock.elapsedRealtime() - start} " +
                "outcome=${outcome.fold({ if (it.cancelled) "cancelled" else "ok" }, { it.javaClass.simpleName })}",
        )
        return outcome.getOrThrow()
    }
    override suspend fun beginInterruption(requestId: String): InterruptionUpload {
        val link = current()
        val upload = link.beginInterruptionUpload(requestId)
        return object : InterruptionUpload {
            override suspend fun send(pcm: ByteArray) = upload.sendPcm(pcm)
            override suspend fun finish(pcm: ByteArray, reply: String): SpokenInterruption {
                val started = android.os.SystemClock.elapsedRealtime()
                val decision = link.finishInterruptionUpload(upload, pcm, reply)
                if (BuildConfig.DEBUG) {
                    val elapsed = android.os.SystemClock.elapsedRealtime() - started
                    android.util.Log.i("notdot.turn", "interruption_stream_seal_ms=$elapsed decision=$decision")
                }
                return decision
            }
            override fun close() = upload.destroy()
        }
    }

    override suspend fun probeInterrupt(id: String, pcm: ByteArray, reply: String): SpokenInterruption {
        val started = android.os.SystemClock.elapsedRealtime()
        val decision = current().probeVoiceInterruption(id, pcm, reply)
        if (BuildConfig.DEBUG) {
            val elapsed = android.os.SystemClock.elapsedRealtime() - started
            android.util.Log.i("notdot.turn", "interruption_probe_ms=$elapsed decision=$decision")
        }
        return decision
    }

    override suspend fun replace(previous: String, id: String, pcm: ByteArray, listener: VoiceReplyListener) =
        current().replaceVoice(previous, id, pcm, listener)

    override suspend fun cancel(requestId: String) {
        current().cancelVoice(requestId)
    }
}

/** What the screen shows during a voice turn. */
sealed interface VoiceUi {
    data object Listening : VoiceUi
    data class Connecting(val trailingSilenceMs: UInt) : VoiceUi
    data object Sending : VoiceUi
    data class Heard(val text: String) : VoiceUi
    data class Replying(val text: String) : VoiceUi
    data class Reconnecting(val attempt: UInt) : VoiceUi
    data class Finished(val result: VoiceTurnResult) : VoiceUi
    data class NothingHeard(val reason: String) : VoiceUi
    data class Failed(val reason: String) : VoiceUi
}

/**
 * One voice turn at a time: after the wake phrase, capture the request
 * (endpointed in the Rust core), send it, and play the reply clip by clip.
 * A new wake phrase or Stop cancels the turn in progress. Request audio is
 * kept in memory only and dropped once sent.
 */
class VoiceTurns(
    private val client: VoiceTurnClient,
    private val sink: ReplySink,
    private val scope: CoroutineScope,
    private val ui: (VoiceUi) -> Unit,
) {
    @Volatile private var capture: RequestCapture? = null
    @Volatile private var job: Job? = null
    @Volatile private var requestId: String? = null

    private var replyId: String? = null
    private var replyText = ""
    private var hasReplyAudio = false

    private class LiveCapture(val id: String, val chunks: Channel<ByteArray>, val worker: Deferred<LiveVoiceUpload?>) {
        var offset = 0u
        fun abandon() {
            chunks.cancel()
            worker.cancel()
        }
    }
    private var live: LiveCapture? = null
    private var liveDisabled = false

    val listening: Boolean get() = capture != null

    /** A request is being sent or its reply is still arriving. */
    val busy: Boolean get() = requestId != null

    /** The wake phrase was heard: start capturing the request. */
    @Synchronized
    fun wake() {
        cancelCurrent()
        capture = RequestCapture()
        liveDisabled = false
        ui(VoiceUi.Listening)
    }

    /** Microphone audio (16 kHz mono PCM16 LE) after the wake phrase. */
    fun feed(pcm16: ByteArray) {
        val current = capture ?: return
        val state = try { current.pushPcm16(pcm16) } catch (e: MobileException) { return }
        synchronized(this) {
            if (capture !== current) return
            val ending = state == CaptureState.DONE || state == CaptureState.TOO_LONG
            if (!liveDisabled && (state == CaptureState.SPEAKING || ending)) {
                val chunk = current.streamablePcm(live?.offset ?: 0u)
                if (chunk.size >= 2560 || ending && chunk.isNotEmpty()) {
                    val captureUpload = live ?: startUpload().also { live = it }
                    for (start in chunk.indices step 2560) {
                        val packet = chunk.copyOfRange(start, minOf(start + 2560, chunk.size))
                        if (captureUpload.chunks.trySend(packet).isFailure) {
                            captureUpload.abandon()
                            live = null
                            liveDisabled = true
                            break
                        }
                        captureUpload.offset += packet.size.toUInt()
                    }
                }
            }
            when (state) {
                CaptureState.DONE, CaptureState.TOO_LONG -> {
                    capture = null
                    val trailingSilenceMs = current.trailingSilenceMs()
                    val liveCapture = live
                    live = null
                    liveCapture?.chunks?.close()
                    send(current.takePcm16(), trailingSilenceMs, liveCapture)
                }
                CaptureState.NO_SPEECH -> {
                    capture = null
                    live?.abandon()
                    live = null
                    ui(VoiceUi.NothingHeard("I didn't hear a request. Tap and try speaking again."))
                }
                else -> {}
            }
        }
    }

    private fun startUpload(): LiveCapture {
        val id = newRequestId()
        val chunks = Channel<ByteArray>(capacity = 32)
        val worker = scope.async {
            var upload: LiveVoiceUpload? = null
            var complete = false
            try {
                upload = client.beginUpload(id) ?: return@async null
                for (chunk in chunks) upload.send(chunk)
                complete = true
                upload
            } catch (_: MobileException) {
                null
            } finally {
                if (!complete) upload?.close()
            }
        }
        return LiveCapture(id, chunks, worker)
    }

    private fun send(
        pcm16: ByteArray,
        trailingSilenceMs: UInt,
        liveCapture: LiveCapture?,
        id: String = liveCapture?.id ?: newRequestId(),
        previous: String? = null,
    ) {
        requestId = id
        replyId = id
        replyText = ""
        hasReplyAudio = false
        ui(VoiceUi.Connecting(trailingSilenceMs))
        val listener = object : VoiceReplyListener {
            override fun heard(text: String) { if (requestId == id) ui(VoiceUi.Heard(text)) }
            override fun replyText(text: String) {
                synchronized(this@VoiceTurns) {
                    if (requestId != id) return
                    replyText = "$replyText $text".takeLast(3000)
                    ui(VoiceUi.Replying(text))
                }
            }
            override fun replyClip(clip: UInt, mime: String, audio: ByteArray) {
                synchronized(this@VoiceTurns) {
                    if (requestId == id) {
                        hasReplyAudio = true
                        sink.play(clip, mime, audio)
                    }
                }
            }
            override fun reconnecting(attempt: UInt) { if (requestId == id) ui(VoiceUi.Reconnecting(attempt)) }
        }
        job = scope.launch {
            val outcome = try {
                val upload = liveCapture?.worker?.await()
                if (upload != null) {
                    try {
                        if (requestId != id) return@launch
                        ui(VoiceUi.Sending)
                        upload.finish(pcm16, listener).toVoiceUi()
                    } finally {
                        upload.close()
                    }
                } else {
                    client.ensureConnected()
                    if (requestId != id) return@launch
                    ui(VoiceUi.Sending)
                    (if (previous != null) client.replace(previous, id, pcm16, listener)
                    else client.turn(id, pcm16, listener)).toVoiceUi()
                }
            } catch (e: MobileException) {
                VoiceUi.Failed(e.plain())
            }
            synchronized(this@VoiceTurns) {
                if (requestId == id) {
                    requestId = null
                    ui(outcome)
                }
            }
        }
    }

    class LiveInterruption internal constructor(
        val id: String,
        scope: CoroutineScope,
        client: VoiceTurnClient,
    ) {
        private val chunks = Channel<ByteArray>(capacity = 32)
        private val final = CompletableDeferred<Pair<ByteArray, String>>()
        private val result = scope.async {
            val upload = try { client.beginInterruption(id) } catch (_: MobileException) { null }
                ?: return@async null
            try {
                try {
                    for (chunk in chunks) upload.send(chunk)
                } catch (_: MobileException) {
                    return@async null
                }
                val (pcm, reply) = final.await()
                upload.finish(pcm, reply)
            } finally {
                upload.close()
            }
        }
        private var offset = 0u

        fun sendFrom(capture: RequestCapture, ending: Boolean): Boolean {
            val chunk = capture.streamablePcm(offset)
            if (chunk.size < 2560 && !ending) return true
            for (start in chunk.indices step 2560) {
                val packet = chunk.copyOfRange(start, minOf(start + 2560, chunk.size))
                if (chunks.trySend(packet).isFailure) return false
                offset += packet.size.toUInt()
            }
            return true
        }

        suspend fun finish(pcm: ByteArray, reply: String): SpokenInterruption? {
            final.complete(pcm to reply)
            chunks.close()
            return result.await()
        }

        fun abandon() {
            result.cancel()
            chunks.cancel()
            final.cancel()
        }
    }

    fun startInterruptionUpload() = LiveInterruption(newRequestId(), scope, client)

    /** Once a reply has started, a gap between streamed clips is still part of that reply. */
    @Synchronized
    fun interruptionReplyId(playing: Boolean): String? =
        replyId?.takeIf { hasReplyAudio && (playing || requestId == it) }

    suspend fun interrupt(
        pcm: ByteArray,
        previous: String,
        upload: LiveInterruption? = null,
        allowed: () -> Boolean,
    ): Boolean {
        val spoken = synchronized(this) { replyText.takeIf { replyId == previous } } ?: return false
        if (!allowed() || spoken.isBlank()) return false
        val id = upload?.id ?: newRequestId()
        val decision = try {
            upload?.finish(pcm, spoken) ?: client.probeInterrupt(id, pcm, spoken)
        } catch (_: MobileException) {
            return false
        }
        synchronized(this) {
            if (replyId != previous || !allowed() || decision == SpokenInterruption.IGNORE) return false
            requestId = null
            replyId = null
            replyText = ""
            hasReplyAudio = false
            sink.stopAll()
            if (decision == SpokenInterruption.STOP) {
                scope.launch { runCatching { client.cancel(previous) } }
                ui(VoiceUi.Finished(VoiceTurnResult("", "", true)))
            } else {
                send(pcm, 0u, null, id, previous)
            }
            return true
        }
    }

    @Synchronized
    fun microphoneFailed() {
        if (capture == null) return
        cancelCurrent()
        ui(VoiceUi.Failed("The microphone stopped before I could send your request. Tap to try again."))
    }

    /** Stop: drop the capture, stop playback, and cancel the turn there too. */
    @Synchronized
    fun stop() = cancelCurrent()

    private fun cancelCurrent() {
        capture = null
        live?.abandon()
        live = null
        sink.stopAll()
        val id = replyId
        replyId = null
        replyText = ""
        hasReplyAudio = false
        requestId = null
        if (id == null) return
        scope.launch { runCatching { client.cancel(id) } }
    }
}

private fun VoiceTurnResult.toVoiceUi(): VoiceUi =
    if (!cancelled && heard.isBlank()) VoiceUi.NothingHeard("I didn't hear a request. Tap and try speaking again.")
    else VoiceUi.Finished(this)

/** The core's plain-language detail (every variant carries one). */
fun MobileException.plain(): String = when (this) {
    is MobileException.Invalid -> detail
    is MobileException.Link -> detail
    is MobileException.Unpaired -> detail
    is MobileException.Wake -> detail
    is MobileException.Cancelled -> detail
    is MobileException.Denied -> detail
    is MobileException.Expired -> detail
    is MobileException.Offline -> detail
    is MobileException.Unavailable -> detail
}
