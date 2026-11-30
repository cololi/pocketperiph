package dev.pocketperiph.audio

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
    private fun <Item> LinkedBlockingQueue<Item>.next(): Item = checkNotNull(poll(2, TimeUnit.SECONDS))

    @Test(timeOut = 6000) fun stuckReaderDoesNotOwnNextCapture() {
        val stuck = StuckSource()
        val next = GatedSource()
        val inputs = ArrayDeque<PcmSource>(listOf(stuck, next))
        val foreground = LinkedBlockingQueue<Boolean>()
        val events = LinkedBlockingQueue<String>()
        val audio = LinkedBlockingQueue<Frame>()
        val mic = MicStreamer({ inputs.removeFirst() }, ::FakeEncoder, foreground::add, log = events::add)
        try {
            mic.enable({}, audio::add)
            assertTrue(stuck.reading.await(2, TimeUnit.SECONDS))
            val started = System.nanoTime()
            mic.stop("disabled")
            assertTrue(System.nanoTime() - started < TimeUnit.SECONDS.toNanos(2))
            assertTrue(events.contains("mic error=stop timeout"))
            assertTrue(foreground.next()); assertFalse(foreground.next())
            mic.enable({}, audio::add)
            assertTrue(foreground.next())
            stuck.unblock.countDown()
            assertTrue(stuck.closed.await(2, TimeUnit.SECONDS))
            next.timestamps.add(54321)
            assertEquals(audio.next().timestampUs, 54321uL)
            mic.stop("disconnect")
            assertFalse(foreground.next()); assertTrue(foreground.isEmpty())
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
        val mic = MicStreamer({ GatedSource().also(sources::add) }, { FakeEncoder().also(encoders::add) }, promotions::add)
        val config = ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, 48000u, 1u, 10000u)
        try {
            repeat(2) {
                mic.enable(events::add, events::add)
                assertEquals(events.next(), config)
                val input = sources.next()
                val encoder = encoders.next()
                assertTrue(promotions.next())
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
                assertFalse(promotions.next())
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
