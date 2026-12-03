package dev.notdot.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.notdot_mobile_core.MobileException
import uniffi.notdot_mobile_core.SpokenInterruption
import uniffi.notdot_mobile_core.VoiceReplyListener
import uniffi.notdot_mobile_core.VoiceTurnResult
import java.util.Collections

/**
 * The Android voice-turn controller against the host Rust core (request
 * endpointing) and a fake computer. Synthetic tones only; nothing plays.
 */
class VoiceTurnsTest {
    private fun tone(ms: Int, amplitude: Double): ByteArray {
        val n = 16_000 * ms / 1000
        val out = ByteArray(n * 2)
        for (k in 0 until n) {
            val v = (Math.sin(k / 16_000.0 * 250.0 * 2 * Math.PI) * amplitude).toInt().toShort()
            out[2 * k] = (v.toInt() and 0xff).toByte()
            out[2 * k + 1] = (v.toInt() shr 8).toByte()
        }
        return out
    }

    private class FakeClient(val hold: CompletableDeferred<Unit>? = null, val confirmed: Boolean = true) : VoiceTurnClient {
        val sent = Collections.synchronizedList(mutableListOf<ByteArray>())
        val cancelled = Collections.synchronizedList(mutableListOf<String>())
        var decision = SpokenInterruption.IGNORE
        val done = CompletableDeferred<Unit>()
        override suspend fun probeInterrupt(id: String, pcm: ByteArray, reply: String): SpokenInterruption {
            assertTrue(reply.contains("Two tasks are running."))
            return decision
        }
        override suspend fun ensureConnected() {}
        override suspend fun turn(requestId: String, pcm16: ByteArray, listener: VoiceReplyListener): VoiceTurnResult {
            sent.add(pcm16)
            if (!confirmed) return VoiceTurnResult("", "", false)
            listener.heard("what's still running?")
            listener.replyText("Two tasks are running.")
            listener.replyClip(0u, "audio/mpeg", byteArrayOf(1, 2))
            hold?.await()
            listener.replyText("The build is nearly done.")
            listener.replyClip(1u, "audio/mpeg", byteArrayOf(3))
            done.complete(Unit)
            return VoiceTurnResult("what's still running?", "Two tasks are running. The build is nearly done.", false)
        }
        override suspend fun cancel(requestId: String) {
            cancelled.add(requestId)
        }
    }

    private class Sink : ReplySink {
        val played = Collections.synchronizedList(mutableListOf<UInt>())
        var stops = 0
        override fun play(clip: UInt, mime: String, audio: ByteArray) { played.add(clip) }
        override fun stopAll() { stops++ }
    }

    private fun feed(turns: VoiceTurns, audio: ByteArray) {
        audio.toList().chunked(640).forEach { turns.feed(it.toByteArray()) }
    }

    @Test
    fun aRequestAfterTheWakePhraseIsSentAndItsReplyPlaysInOrder() = runBlocking {
        val client = FakeClient()
        val sink = Sink()
        val seen = Collections.synchronizedList(mutableListOf<VoiceUi>())
        val turns = VoiceTurns(client, sink, CoroutineScope(SupervisorJob() + Dispatchers.Default)) { seen.add(it) }
        feed(turns, tone(500, 6000.0)) // Ignored: no wake yet.
        turns.wake()
        feed(turns, tone(300, 20.0) + tone(1500, 6000.0) + tone(1000, 20.0))
        withTimeout(5_000) { client.done.await() }
        withTimeout(5_000) { while (seen.toList().none { it is VoiceUi.Finished }) kotlinx.coroutines.delay(10) }
        assertEquals(1, client.sent.size)
        val ms = client.sent[0].size / 2 * 1000 / 16_000
        assertTrue("$ms ms", ms in 1500..2100)
        assertEquals(listOf(0u, 1u), sink.played.toList())
        assertTrue("a finished turn can still have queued audio", turns.interruptionReplyId(playing = true) != null)
        assertEquals(null, turns.interruptionReplyId(playing = false))
        assertEquals(VoiceUi.Listening, seen.first())
        assertTrue(seen.contains(VoiceUi.Heard("what's still running?")))
        assertTrue(!turns.listening)
    }

    @Test
    fun stopCancelsTheTurnOnTheComputerAndPlaysNothingMore() = runBlocking {
        val hold = CompletableDeferred<Unit>()
        val client = FakeClient(hold)
        val sink = Sink()
        val turns = VoiceTurns(client, sink, CoroutineScope(SupervisorJob() + Dispatchers.Default)) {}
        turns.wake()
        feed(turns, tone(1500, 6000.0) + tone(1000, 20.0))
        withTimeout(5_000) { while (sink.played.isEmpty()) kotlinx.coroutines.delay(10) }
        turns.stop()
        hold.complete(Unit)
        withTimeout(5_000) { while (client.cancelled.isEmpty()) kotlinx.coroutines.delay(10) }
        withTimeout(5_000) { client.done.await() }
        assertEquals(1, client.cancelled.size)
        assertEquals("a cancelled turn's later clips never play", listOf(0u), sink.played.toList())
        assertTrue(sink.stops >= 1)
    }

    @Test
    fun interruptionKeepsTheSameReplyAcrossMultiplePlaybackGaps() = runBlocking {
        val nextClip = Channel<Unit>()
        val played = Channel<UInt>(Channel.UNLIMITED)
        val finished = CompletableDeferred<Unit>()
        val client = object : VoiceTurnClient {
            override suspend fun ensureConnected() {}
            override suspend fun turn(requestId: String, pcm16: ByteArray, listener: VoiceReplyListener): VoiceTurnResult {
                nextClip.receive()
                repeat(3) { index ->
                    listener.replyText("Part ${index + 1}.")
                    listener.replyClip(index.toUInt(), "audio/mpeg", byteArrayOf(1))
                    nextClip.receive()
                }
                return VoiceTurnResult("tell me about bees", "Part 1. Part 2. Part 3.", false)
            }
            override suspend fun cancel(requestId: String) {}
        }
        val sink = object : ReplySink {
            override fun play(clip: UInt, mime: String, audio: ByteArray) { check(played.trySend(clip).isSuccess) }
            override fun stopAll() {}
        }
        val turns = VoiceTurns(client, sink, this) {
            if (it is VoiceUi.Finished) finished.complete(Unit)
        }

        turns.wake()
        feed(turns, tone(1500, 6000.0) + tone(1000, 20.0))
        assertEquals("no reply has started", null, turns.interruptionReplyId(playing = false))
        withTimeout(5_000) {
            nextClip.send(Unit)
            assertEquals(0u, played.receive())
            val reply = checkNotNull(turns.interruptionReplyId(playing = true))
            for (index in 1u..2u) {
                assertEquals("keep listening through a gap", reply, turns.interruptionReplyId(playing = false))
                nextClip.send(Unit)
                assertEquals(index, played.receive())
                assertEquals(reply, turns.interruptionReplyId(playing = true))
            }
            nextClip.send(Unit)
            finished.await()
            assertEquals("the final clip is still playing", reply, turns.interruptionReplyId(playing = true))
            assertEquals("the reply is now over", null, turns.interruptionReplyId(playing = false))
        }
    }

    @Test
    fun spokenStopDropsQueuedAudioButAnIgnoredOrStaleProbeDoesNot() = runBlocking {
        val hold = CompletableDeferred<Unit>()
        val client = FakeClient(hold)
        val sink = Sink()
        val ended = CompletableDeferred<VoiceUi.Finished>()
        val turns = VoiceTurns(client, sink, CoroutineScope(SupervisorJob() + Dispatchers.Default)) {
            if (it is VoiceUi.Finished) ended.complete(it)
        }
        turns.wake()
        val speech = tone(1500, 6000.0) + tone(1000, 20.0)
        feed(turns, speech)
        withTimeout(5_000) { while (sink.played.isEmpty()) kotlinx.coroutines.delay(10) }
        val playbackStops = sink.stops
        val original = checkNotNull(turns.interruptionReplyId(playing = true))
        assertEquals("keep collecting through a gap in this reply", original, turns.interruptionReplyId(playing = false))
        repeat(2) { assertTrue(!turns.interrupt(speech, original) { true }) }
        assertTrue(turns.busy)
        assertEquals(playbackStops, sink.stops)
        client.decision = SpokenInterruption.STOP
        var visible = true
        turns.interrupt(speech, original) { visible.also { visible = false } }
        assertTrue(turns.busy)
        assertEquals(playbackStops, sink.stops)
        assertTrue(!turns.interrupt(speech, "previous reply") { true })
        assertTrue(turns.interrupt(speech, original) { true })
        assertTrue(withTimeout(5_000) { ended.await() }.result.cancelled)
        hold.complete(Unit)
        withTimeout(5_000) { client.done.await() }
        assertEquals(listOf(0u), sink.played.toList())
    }

    @Test
    fun unconfirmedDesktopTranscriptEndsAsNothingHeard() = runBlocking {
        val sink = Sink()
        val ended = CompletableDeferred<VoiceUi>()
        val turns = VoiceTurns(FakeClient(confirmed = false), sink, CoroutineScope(SupervisorJob() + Dispatchers.Default)) {
            if (it is VoiceUi.NothingHeard || it is VoiceUi.Finished || it is VoiceUi.Failed) ended.complete(it)
        }
        turns.wake()
        feed(turns, tone(1500, 6000.0) + tone(1000, 20.0))
        assertTrue(withTimeout(5_000) { ended.await() } is VoiceUi.NothingHeard)
        assertTrue(sink.played.isEmpty())
    }

    @Test
    fun silenceAfterTheWakePhraseSendsNothingAndFailuresArePlain() = runBlocking {
        val client = FakeClient()
        val seen = Collections.synchronizedList(mutableListOf<VoiceUi>())
        val turns = VoiceTurns(client, Sink(), CoroutineScope(SupervisorJob() + Dispatchers.Default)) { seen.add(it) }
        turns.wake()
        feed(turns, tone(6_500, 20.0))
        assertTrue(client.sent.isEmpty())
        assertTrue(seen.last() is VoiceUi.NothingHeard)

        val offline = object : VoiceTurnClient {
            override suspend fun ensureConnected() = throw MobileException.Offline("Not connected to the computer.")
            override suspend fun turn(requestId: String, pcm16: ByteArray, listener: VoiceReplyListener) = error("unreachable")
            override suspend fun cancel(requestId: String) {}
        }
        val failures = Collections.synchronizedList(mutableListOf<VoiceUi>())
        val again = VoiceTurns(offline, Sink(), CoroutineScope(SupervisorJob() + Dispatchers.Default)) { failures.add(it) }
        again.wake()
        feed(again, tone(1500, 6000.0) + tone(1000, 20.0))
        withTimeout(5_000) { while (failures.toList().none { it is VoiceUi.Failed }) kotlinx.coroutines.delay(10) }
        assertEquals(VoiceUi.Failed("Not connected to the computer."), failures.last())
    }
}
