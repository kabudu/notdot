package dev.notdot.mobile

import android.media.AudioAttributes
import android.media.MediaDataSource
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import android.util.Log

/**
 * Plays reply clips one after another from memory (nothing is written to
 * storage). In silent test mode it never plays; it only counts clips.
 * [onPlaying] hears true when a reply starts sounding and false once the
 * queue has finished or been stopped (wake is suppressed in between).
 */
class ReplyPlayer(
    private val onPlaybackStarted: () -> Unit = {},
    private val onPlaying: (Boolean) -> Unit = {},
) : ReplySink {
    private var audible = false
    private var interruptionHold: Any? = null
    private var pausedForInterruption = false

    /** A reply is sounding (or queued to). */
    val playing: Boolean get() = synchronized(this) { audible }
    private data class Clip(val index: UInt, val audio: ByteArray)

    private val queue = ArrayDeque<Clip>()
    private val main = Handler(Looper.getMainLooper())
    private var player: MediaPlayer? = null
    private var finishPlayback: Runnable? = null
    @Volatile var clipsReceived = 0
        private set

    @Synchronized
    override fun play(clip: UInt, mime: String, audio: ByteArray) {
        clipsReceived++
        if (NotdotState.silent) return
        queue.addLast(Clip(clip, audio))
        if (player == null) next()
    }

    @Synchronized
    fun holdForInterruption(owner: Any) {
        if (interruptionHold != null || !audible) return
        interruptionHold = owner
        val current = player ?: return
        pausedForInterruption = runCatching {
            if (!current.isPlaying) false else {
                current.pause()
                true
            }
        }.getOrDefault(false)
    }

    @Synchronized
    fun resumeAfterInterruption(owner: Any) {
        if (interruptionHold !== owner) return
        interruptionHold = null
        val current = player
        if (current == null) next()
        else if (pausedForInterruption) {
            if (runCatching { current.start() }.isFailure) next()
        }
        pausedForInterruption = false
    }

    @Synchronized
    override fun stopAll() {
        interruptionHold = null
        pausedForInterruption = false
        finishPlayback?.let(main::removeCallbacks)
        finishPlayback = null
        queue.clear()
        player?.run { runCatching { stop() }; release() }
        player = null
        sounding(false)
    }

    private fun sounding(active: Boolean) {
        if (audible == active) return
        audible = active
        onPlaying(active)
    }

    @Synchronized
    private fun next() {
        player?.release()
        player = null
        pausedForInterruption = false
        if (interruptionHold != null) return
        val clip = queue.removeFirstOrNull() ?: return sounding(false)
        sounding(true)
        val p = MediaPlayer()
        player = p
        try {
            p.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ASSISTANT)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build(),
            )
            p.setDataSource(BytesSource(clip.audio))
            p.setOnCompletionListener { complete(p, clip.index) }
            p.setOnErrorListener { _, what, extra ->
                synchronized(this) {
                    if (player === p) {
                        Log.w("notdot.turn", "reply_clip_error index=${clip.index} code=$what detail=$extra")
                        finishPlayback?.let(main::removeCallbacks)
                        finishPlayback = null
                        next()
                    }
                }
                true
            }
            p.prepare()
            p.start()
            if (BuildConfig.DEBUG) {
                val duration = runCatching { p.duration }.getOrDefault(-1)
                Log.i("notdot.turn", "reply_clip_start index=${clip.index} duration_ms=$duration")
            }
            onPlaybackStarted()
        } catch (_: Exception) {
            Log.w("notdot.turn", "reply_clip_prepare_failed index=${clip.index}")
            p.release()
            player = null
            next()
        }
    }

    @Synchronized
    private fun complete(completed: MediaPlayer, index: UInt) {
        if (player !== completed || finishPlayback != null) return
        // The media callback can run before the device output buffer is
        // empty. Releasing here can flush the end of a spoken word.
        val drain = Runnable {
            synchronized(this) {
                if (player === completed) {
                    finishPlayback = null
                    if (BuildConfig.DEBUG) Log.i("notdot.turn", "reply_clip_drained index=$index")
                    next()
                }
            }
        }
        finishPlayback = drain
        main.postDelayed(drain, OUTPUT_DRAIN_MS)
    }

    companion object {
        private const val OUTPUT_DRAIN_MS = 400L
    }

    private class BytesSource(private val bytes: ByteArray) : MediaDataSource() {
        override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
            if (position >= bytes.size) return -1
            val n = minOf(size.toLong(), bytes.size - position).toInt()
            System.arraycopy(bytes, position.toInt(), buffer, offset, n)
            return n
        }
        override fun getSize(): Long = bytes.size.toLong()
        override fun close() {}
    }
}
