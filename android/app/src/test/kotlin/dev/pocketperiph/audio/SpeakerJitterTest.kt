package dev.pocketperiph.audio

import org.testng.Assert.*
import org.testng.annotations.Test

class SpeakerJitterTest {
    @Test fun usbPrerollsTwoPacketsAndBoundsSteadyDepth() {
        val jitter = SpeakerJitter(usb = true)
        jitter.offer(0u)
        assertEquals(jitter.tick(), Playout.Silence)
        jitter.offer(1u)
        expectPacket(jitter, 0u)
        for (seq in 2u..5u) jitter.offer(seq)
        expectPacket(jitter, 4u)
        repeat(200) { index ->
            jitter.offer((index + 6).toUInt())
            expectPacket(jitter, (index + 5).toUInt())
            assertTrue(jitter.stats().substringAfter("buffer_ms=").substringBefore(' ').toInt() <= 30)
        }
    }

    @Test fun bufferGrowsOnNewUnderrunsAndKeepsStableSize() {
        for (fast in listOf(false, true)) {
            var actual = 500
            val logs = mutableListOf<String>()
            val buffer = SpeakerBuffer(144, 1440, { actual }, { actual = maxOf(432, it) }, logs::add, 7, fast)
            assertEquals(actual, if (fast) 432 else 500)
            assertEquals(logs.single(), "speaker buffer_frames=$actual underruns=7")
            val initial = actual
            buffer.update(12)
            assertEquals(actual, initial + 144)
            repeat(1200) { buffer.update(12) }
            assertEquals(actual, initial + 144)
            for (count in 13..30) buffer.update(count)
            assertEquals(actual, 864)
        }
    }
    private fun SpeakerJitter.offer(seq: UInt) = push(seq, byteArrayOf(seq.toByte()))
    private fun expectPacket(jitter: SpeakerJitter, seq: UInt, fec: Boolean = false) {
        val packet = jitter.tick() as Playout.Packet
        assertEquals(packet.bytes, byteArrayOf(seq.toByte()))
        assertEquals(packet.fec, fec)
    }

    @Test fun inOrderAndLateAfterPlayback() {
        val jitter = SpeakerJitter()
        for (seq in 0u..2u) jitter.offer(seq)
        assertEquals(jitter.tick(), Playout.Silence)
        jitter.offer(3u)
        for (seq in 0u..3u) expectPacket(jitter, seq)
        jitter.offer(1u)
        assertEquals(jitter.stats(), "speaker stats recv=5 lost=0 late=1 fec=0 plc=0 buffer_ms=0 trimmed=0 resync=0")
    }

    @Test fun trimsOnlySustainedBacklog() {
        val jitter = SpeakerJitter()
        for (seq in 0u..9u) jitter.offer(seq)
        for (seq in 0u..98u) {
            jitter.offer(seq + 10u)
            expectPacket(jitter, seq)
        }
        assertTrue(jitter.stats().contains("buffer_ms=100 trimmed=0"))
        jitter.offer(109u)
        expectPacket(jitter, 99u)
        assertTrue(jitter.stats().contains("buffer_ms=40 trimmed=6"))
        expectPacket(jitter, 106u)
    }

    @Test fun shortSpikeDrainsWithoutTrim() {
        val jitter = SpeakerJitter()
        for (seq in 0u..9u) jitter.offer(seq)
        for (seq in 0u..89u) {
            jitter.offer(seq + 10u)
            expectPacket(jitter, seq)
        }
        for (seq in 90u..99u) expectPacket(jitter, seq)
        assertTrue(jitter.stats().contains("buffer_ms=0 trimmed=0"))
    }

    @Test fun preRollReorderAndWrap() {
        val start = UInt.MAX_VALUE - 1u
        val jitter = SpeakerJitter(start)
        for (offset in listOf(2u, 0u, 1u)) {
            jitter.offer(start + offset)
            assertEquals(jitter.tick(), Playout.Silence)
        }
        jitter.offer(start + 3u)
        repeat(4) { expectPacket(jitter, start + it.toUInt()) }
    }

    @Test fun fecPlcAndSilence() {
        val jitter = SpeakerJitter()
        for (seq in listOf(0u, 2u, 3u)) jitter.offer(seq)
        expectPacket(jitter, 0u)
        expectPacket(jitter, 2u, true)
        expectPacket(jitter, 2u)
        expectPacket(jitter, 3u)
        repeat(20) { assertEquals(jitter.tick(), Playout.Plc) }
        assertEquals(jitter.tick(), Playout.Silence)
        jitter.offer(24u)
        assertTrue(jitter.stats().endsWith("resync=1"))
        for (seq in 25u..27u) {
            assertEquals(jitter.tick(), Playout.Silence)
            jitter.offer(seq)
        }
        expectPacket(jitter, 24u)
    }

    @Test fun capsBurstAndIgnoresRecentDuplicate() {
        val jitter = SpeakerJitter()
        repeat(13) { jitter.offer(it.toUInt()) }
        expectPacket(jitter, 9u)
        jitter.offer(9u)
        for (seq in 10u..12u) expectPacket(jitter, seq)
    }

    @Test fun slowerProducerResyncs() {
        val jitter = SpeakerJitter()
        var seq = 0
        repeat(60) { second ->
            var played = 0
            repeat(100) { tick ->
                if (seq * 101 <= (second * 100 + tick) * 100) jitter.offer((seq++).toUInt())
                if (jitter.tick() is Playout.Packet) played++
            }
            assertTrue(played >= 94, "second $second: $played")
        }
        assertTrue(jitter.stats().substringAfter("resync=").toInt() in 1..20)
    }
}
