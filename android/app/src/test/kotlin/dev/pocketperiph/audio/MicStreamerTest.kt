package dev.pocketperiph.audio

import dev.pocketperiph.MicForegroundPolicy
import dev.pocketperiph.proto.*
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.testng.Assert.*
import org.testng.annotations.Test

class GatedSource : PcmSource {
    val timestamps = LinkedBlockingQueue<Long>()
    @Volatile var closed = false
    override fun read(samples: ShortArray): Long {
        val timestamp = timestamps.take()
        check(timestamp >= 0) { "source failed" }
        samples.fill(16384)
        return timestamp
    }
    override fun stop() { timestamps.clear(); timestamps.put(-1) }
    override fun close() { closed = true }
}

class FakeEncoder : FrameEncoder {
    @Volatile var closed = false
    override fun encode(samples: ShortArray): ByteArray {
        check(!closed && samples.size == FRAME_SAMPLES)
        return byteArrayOf((samples.first() / 256).toByte())
    }
    override fun close() { closed = true }
}

class StuckSource : PcmSource {
    val reading = CountDownLatch(1)
    val unblock = CountDownLatch(1)
    val closed = CountDownLatch(1)
    override fun read(samples: ShortArray): Long {
        reading.countDown()
        unblock.await()
        return 1234
    }
    override fun stop() = Unit
    override fun close() = closed.countDown()
}

class MicStreamerTest {
    @Test fun sourcesFollowModes() {
        for (mode in 0..3) for (raw in listOf(false, true)) {
            val expected = when {
                mode == 2 -> android.media.MediaRecorder.AudioSource.VOICE_COMMUNICATION
                raw -> android.media.MediaRecorder.AudioSource.UNPROCESSED
                else -> android.media.MediaRecorder.AudioSource.VOICE_RECOGNITION
            }
            assertEquals(captureSource(mode, raw), expected)
        }
    }

    @Test fun modeSwitchReopensWithoutReconfiguringStream() {
        val opened = LinkedBlockingQueue<Pair<Int, GatedSource>>()
        val frames = LinkedBlockingQueue<Frame>()
        val aec = AecSession(NoEchoCanceller(), { 0 }, {}, {})
        var configs = 0
        val mic = MicStreamer({ mode -> GatedSource().also { opened.add(mode to it) } }, ::FakeEncoder)
        try {
            mic.enable({ configs++ }, frames::add, aec)
            var source = opened.next().also { assertEquals(it.first, 1) }.second
            source.timestamps.add(10000)
            assertEquals(frames.next().seq, 0u)
            for ((index, mode) in listOf(2, 3).withIndex()) {
                aec.select(mode.toUByte())
                source.timestamps.add(1)
                val replacement = opened.next()
                assertEquals(replacement.first, mode)
                assertTrue(source.closed)
                source = replacement.second
                val timestamp = 210000L + index * 200000L
                source.timestamps.add(timestamp)
                val frame = frames.next()
                assertEquals(frame.seq, ((index + 1) * 20).toUInt())
                assertEquals(frame.timestampUs, timestamp.toULong())
            }
            for ((index, mode) in listOf(0, 1, 3).withIndex()) {
                aec.select(mode.toUByte())
                source.timestamps.add(420000L + index * 10000L)
                assertEquals(frames.next().seq, (41 + index).toUInt())
                assertTrue(opened.isEmpty())
            }
            assertEquals(configs, 1)
        } finally { mic.stop("disabled"); aec.close() }
    }
    private fun <Item> LinkedBlockingQueue<Item>.next(): Item = checkNotNull(poll(2, TimeUnit.SECONDS))

    @Test fun failedOpensUseSilencedBackoff() {
        val delays = LinkedBlockingQueue<Long>()
        val input = GatedSource()
        var attempts = 0
        val frames = LinkedBlockingQueue<Frame>()
        val mic = MicStreamer({ if (++attempts < 3) error("open failed") else input }, ::FakeEncoder,
            waitMs = { _, delay -> delays.add(delay) })
        try {
            mic.enable({}, frames::add)
            input.timestamps.add(10000)
            assertEquals(frames.next().seq, 0u)
            assertEquals(delays.toList(), listOf(250L, 500L))
        } finally { mic.stop("disabled") }
    }

    private class ProbeSource(val status: () -> Boolean?, val sample: (Int) -> Short) : PcmSource {
        var reads = 0
        var stopped = false
        var closed = false
        override fun clientSilenced() = status()
        override fun read(samples: ShortArray): Long {
            samples.fill(sample(++reads))
            return reads.toLong() * FRAME_US
        }
        override fun stop() { stopped = true }
        override fun close() { closed = true }
    }

    @Test fun silencedRecordersBackOffWithoutRestartingStream() {
        var now = 0L
        val foreground = MicForegroundPolicy(true, { true }, {}, {}, { now })
        foreground.start()
        now = 130
        var checks = 0
        val first = ProbeSource({ ++checks > 1 }) { 1 }
        val failures = listOf(first) + List(4) { ProbeSource({ true }) { error("silenced read") } }
        val healthy = GatedSource()
        val sources = ArrayDeque(failures + healthy)
        val delays = mutableListOf<Long>()
        val logs = LinkedBlockingQueue<String>()
        val frames = LinkedBlockingQueue<Frame>()
        var configs = 0
        var encoders = 0
        var firstStart = -1L
        val mic = MicStreamer({
            if (firstStart < 0) firstStart = now
            sources.removeFirst()
        }, { encoders++; FakeEncoder() }, log = logs::add, startDelayMs = foreground::requireMic,
            waitMs = { _, delay -> delays.add(delay); now += delay })
        try {
            healthy.timestamps.add(999L)
            mic.enable({ configs++ }, frames::add)
            repeat(100) { assertEquals(frames.next().seq, it.toUInt()) }
            assertEquals(firstStart, 500L)
            assertEquals(delays, listOf(370L, 250L, 500L, 1000L, 2000L, 2000L))
            assertEquals(logs.count { it == "mic warning=silenced" }, 5)
            assertTrue(logs.contains("mic recovered after 5 retries"))
            assertTrue(failures.all { it.stopped && it.closed })
            assertEquals(configs, 1)
            assertEquals(encoders, 1)
        } finally { mic.stop("disabled") }
    }

    @Test fun fallbackNeedsConsecutiveZerosAndUnknownStatus() {
        for (status in listOf(null, false)) {
            val first = ProbeSource({ status }) { if (it == 100) 1 else 0 }
            val healthy = GatedSource()
            val sources = ArrayDeque(listOf(first, healthy))
            val logs = LinkedBlockingQueue<String>()
            val finished = CountDownLatch(1)
            val mic = MicStreamer({ sources.removeFirst() }, ::FakeEncoder, log = logs::add, waitMs = { _, _ -> })
            try {
                healthy.timestamps.add(789L)
                mic.enable({}, { frame -> if (frame.seq == 199u) {
                    finished.countDown()
                    error("end test")
                } })
                assertTrue(finished.await(2, TimeUnit.SECONDS))
                assertEquals(first.reads, 200)
                assertEquals(logs.contains("mic warning=silenced"), status == null)
                assertEquals(logs.contains("mic recovered after 1 retries"), status == null)
            } finally { mic.stop("disabled") }
        }
    }

    @Test(timeOut = 6000) fun stuckReaderDoesNotOwnNextCapture() {
        val stuck = StuckSource()
        val next = GatedSource()
        val inputs = ArrayDeque<PcmSource>(listOf(stuck, next))
        val events = LinkedBlockingQueue<String>()
        val audio = LinkedBlockingQueue<Frame>()
        val mic = MicStreamer({ inputs.removeFirst() }, ::FakeEncoder, log = events::add)
        try {
            mic.enable({}, audio::add)
            assertTrue(stuck.reading.await(2, TimeUnit.SECONDS))
            val started = System.nanoTime()
            mic.stop("disabled")
            assertTrue(System.nanoTime() - started < TimeUnit.SECONDS.toNanos(2))
            assertTrue(events.contains("mic error=stop timeout"))
            mic.enable({}, audio::add)
            stuck.unblock.countDown()
            assertTrue(stuck.closed.await(2, TimeUnit.SECONDS))
            next.timestamps.add(54321)
            assertEquals(audio.next().timestampUs, 54321uL)
            mic.stop("disconnect")
        } finally { stuck.unblock.countDown(); mic.stop("disconnect") }
    }

    @Test fun fallbackUsesReadClockAndBacklogThenSlewsToHardware() {
        var clockUs = 100_000L
        var previous = captureTimestampUs(null, clockUs, 960, null)
        assertEquals(previous, 70_000L)
        previous = captureTimestampUs(previous, clockUs, 480, null)
        assertEquals(previous, 80_000L)
        clockUs += 700
        previous = captureTimestampUs(previous, clockUs, 0, null)
        assertEquals(previous, 90_700L)
        var hardwareUs = previous - 12_000
        repeat(24) {
            hardwareUs += FRAME_US
            clockUs += FRAME_US
            val actual = captureTimestampUs(previous, clockUs, 0, hardwareUs)
            assertEquals(actual, maxOf(previous + 9000, hardwareUs))
            previous = actual
        }
        assertEquals(previous, hardwareUs)
        assertEquals(captureTimestampUs(previous, clockUs, 0, hardwareUs + 30_000), previous + 11_000)
    }

    @Test(timeOut = 6000) fun disableAndRestart() {
        val sources = LinkedBlockingQueue<GatedSource>()
        val encoders = LinkedBlockingQueue<FakeEncoder>()
        val events = LinkedBlockingQueue<Any>()
        val promotions = LinkedBlockingQueue<Boolean>()
        val foreground = MicForegroundPolicy(true, { true }, promotions::add, {})
        foreground.start()
        assertTrue(promotions.next())
        val mic = MicStreamer({ foreground.requireMic(); GatedSource().also(sources::add) }, { FakeEncoder().also(encoders::add) })
        val config = ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, 48000u, 1u, 10000u)
        try {
            repeat(2) {
                mic.enable(events::add, events::add)
                assertEquals(events.next(), config)
                val input = sources.next()
                val encoder = encoders.next()
                mic.enable(events::add, events::add)
                repeat(3) { index ->
                    val timestamp = 1234L + index * FRAME_US
                    input.timestamps.add(timestamp)
                    val frame = events.next() as Frame
                    assertEquals(frame.channel, Channel.MicUp)
                    assertEquals(frame.seq, index.toUInt())
                    assertEquals(frame.timestampUs, timestamp.toULong())
                    assertEquals(frame.payload, byteArrayOf(64))
                }
                mic.stop("disabled")
                input.timestamps.add(99999)
                assertTrue(input.closed && encoder.closed && events.isEmpty() && sources.isEmpty())
                assertTrue(promotions.isEmpty())
            }
        } finally { mic.stop("disconnect") }
    }

    @Test(timeOut = 6000) fun levelAndCaptureFailure() {
        val input = GatedSource()
        val codec = FakeEncoder()
        val log = LinkedBlockingQueue<String>()
        val count = AtomicInteger()
        val mic = MicStreamer({ input }, { codec }, log = log::add)
        try {
            mic.enable({}, { count.incrementAndGet() })
            assertEquals(log.next(), "mic state=ON")
            repeat(500) { input.timestamps.add(it.toLong() * FRAME_US) }
            input.timestamps.add(-1)
            assertEquals(log.next(), "mic level dbfs=-6.0 frames=500")
            assertEquals(log.next(), "mic error=source failed")
            assertEquals(log.next(), "mic state=OFF reason=error")
            assertEquals(count.get(), 500)
            assertTrue(input.closed && codec.closed)
        } finally { mic.stop("disconnect") }
    }
}
