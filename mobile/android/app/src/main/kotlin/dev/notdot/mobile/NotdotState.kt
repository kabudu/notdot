package dev.notdot.mobile

import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.notdot_mobile_core.Effects
import uniffi.notdot_mobile_core.OrbMode
import uniffi.notdot_mobile_core.OrbQuota
import uniffi.notdot_mobile_core.OrbState
import uniffi.notdot_mobile_core.OrbTask
import uniffi.notdot_mobile_core.PauseReason
import uniffi.notdot_mobile_core.Platform
import uniffi.notdot_mobile_core.SessionEvent
import uniffi.notdot_mobile_core.SessionState
import uniffi.notdot_mobile_core.VoiceSession
import uniffi.notdot_mobile_core.defaultSessionPolicy
import uniffi.notdot_mobile_core.orbDefaultHue

enum class ComputerStatus(val label: String) {
    NOT_LINKED("Computer not linked"),
    RECONNECTING("Reconnecting"),
    ONLINE("Computer online"),
    OFFLINE("Computer offline"),
    REMOVED("This phone was removed"),
}

/**
 * Process-wide app state. The session rules live in the Rust core
 * (VoiceSession); Android code feeds it events and applies its effects.
 */
object NotdotState {
    /**
     * Silent test mode: never request or open the microphone, never start
     * the foreground service. Set by instrumented tests and unattended runs.
     */
    @Volatile
    var silent = false

    /** The phrase hands-free listens for (an enrolled custom phrase, or the default). */
    @Volatile
    var wakePhrase = "Hey Ava"

    /** The paired computer: restored at launch, replaced by the link screen. */
    @Volatile
    var link: uniffi.notdot_mobile_core.PhoneLink? = null

    /** [link] has a paired computer (it can take voice turns). */
    private val _paired = MutableStateFlow(false)
    val paired: StateFlow<Boolean> = _paired
    var linked: Boolean
        get() = _paired.value
        set(value) {
            if (!value) orbHue.value = null
            _paired.value = value
        }

    val orbHue = MutableStateFlow<UShort?>(null)

    val computerStatus = MutableStateFlow(ComputerStatus.NOT_LINKED)

    private var session: VoiceSession? = null
    private val _effects = MutableStateFlow(
        Effects(SessionState.Off, microphone = false, surface = false, endSurface = false, remainingMs = null),
    )
    val effects: StateFlow<Effects> = _effects
    private val _status = MutableStateFlow("Ready")
    val status: StateFlow<String> = _status
    val orb = MutableStateFlow(
        OrbState(
            mode = OrbMode.IDLE, task = OrbTask.NONE, hue = orbDefaultHue(), level = null, reducedMotion = false,
            quota = OrbQuota.NORMAL, taskAvailable = false, microphoneMuted = false, wakeReady = false, offline = true,
        ),
    )

    @Synchronized
    fun session(microphonePermitted: Boolean): VoiceSession =
        session ?: VoiceSession(
            defaultSessionPolicy(Platform.ANDROID).copy(microphonePermitted = microphonePermitted && !silent),
        ).also { session = it }

    @Synchronized
    fun handle(event: SessionEvent, microphonePermitted: Boolean? = null): Effects {
        val now = SystemClock.elapsedRealtime().toULong()
        val current = session(microphonePermitted == true)
        val permission = if (microphonePermitted != null) {
            current.handle(if (microphonePermitted && !silent) SessionEvent.PermissionGranted else SessionEvent.PermissionLost, now)
        } else null
        val next = if (permission?.endSurface == true) permission else current.handle(event, now)
        _effects.value = next
        if (event != SessionEvent.Tick || orb.value.mode != OrbMode.LISTENING) _status.value = describe(next.state)
        orb.value = orb.value.copy(wakeReady = next.microphone, mode = if (next.microphone) orb.value.mode else OrbMode.IDLE)
        return next
    }

    private val wakeFeedback = java.util.concurrent.atomic.AtomicLong(0)
    fun wakeInput(level: Float, checking: Boolean) {
        if (!effects.value.microphone || orb.value.mode == OrbMode.LISTENING) return
        val hearing = level > 0.006f || checking
        val mode = if (hearing) OrbMode.THINKING else OrbMode.IDLE
        orb.value = orb.value.copy(mode = mode, level = (level * 12f).coerceIn(0f, 1f).toDouble())
        if (hearing) setStatus("Checking wake phrase locally…")
        else setStatus(idleText())
    }
    fun wakeHeard(linked: Boolean = this.linked) {
        handle(SessionEvent.Activity)
        val generation = wakeFeedback.incrementAndGet()
        orb.value = orb.value.copy(mode = OrbMode.LISTENING)
        if (linked) {
            setStatus("Listening…")
            return
        }
        setStatus("Heard you. Link this phone to your computer to talk.")
        android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
            if (wakeFeedback.get() == generation && effects.value.microphone) {
                orb.value = orb.value.copy(mode = OrbMode.IDLE)
                setStatus(idleText())
            }
        }, 2500)
    }

    /** Show a voice turn's progress (text only; audio is never logged). */
    fun voice(ui: VoiceUi) {
        handle(SessionEvent.Activity)
        when (ui) {
            is VoiceUi.Reconnecting -> if (linked) computerStatus.value = ComputerStatus.RECONNECTING
            is VoiceUi.Heard, is VoiceUi.Replying -> if (linked) computerStatus.value = ComputerStatus.ONLINE
            else -> Unit
        }
        val (mode, text) = when (ui) {
            VoiceUi.Listening -> OrbMode.LISTENING to "Listening…"
            is VoiceUi.Connecting -> OrbMode.THINKING to "Connecting to your computer…"
            VoiceUi.Sending -> OrbMode.THINKING to "Sending to your computer…"
            is VoiceUi.Heard -> OrbMode.THINKING to "“${ui.text}”"
            is VoiceUi.Replying -> OrbMode.SPEAKING to ui.text
            is VoiceUi.Reconnecting -> OrbMode.THINKING to "Reconnecting to your computer…"
            is VoiceUi.Finished -> OrbMode.IDLE to (if (ui.result.cancelled) "Stopped." else idleText())
            is VoiceUi.NothingHeard -> OrbMode.IDLE to ui.reason
            is VoiceUi.Failed -> OrbMode.IDLE to ui.reason
        }
        // Tap to talk runs without a hands-free session, so the orb follows every turn.
        orb.value = orb.value.copy(mode = mode)
        setStatus(text)
    }

    /** What the status line says between turns. */
    fun idleText(): String = when {
        effects.value.surface && effects.value.microphone -> "Listening hands-free · Say $wakePhrase"
        !linked -> "Link this phone to your computer to talk."
        else -> "Tap to talk"
    }

    fun setStatus(text: String) {
        _status.value = text
    }

    fun describe(state: SessionState): String = when (state) {
        SessionState.Off -> "Not listening"
        SessionState.Foreground -> if (!linked) "Link this phone to your computer to talk." else "Tap to talk"
        SessionState.HandsFree -> "Listening hands-free"
        is SessionState.Paused -> when (state.reason) {
            PauseReason.INTERRUPTED -> "Paused by a call"
            PauseReason.SILENCED -> "Paused: another app is using the microphone"
            PauseReason.USER_PAUSED -> "Paused"
        }
        is SessionState.Ended -> "Stopped"
    }
}
