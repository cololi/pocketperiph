package dev.pocketperiph.audio

import dev.pocketperiph.proto.ControlMessage.AecStats
import org.testng.Assert.*
import org.testng.annotations.Test

class AecSessionTest {
    @Test fun routesEachFrameAndReportsOnlyActiveMetrics() {
        val configurations = mutableListOf<Pair<Boolean, Boolean>>()
        val captures = mutableListOf<Int>()
        val platform = mutableListOf<Boolean>()
        val reports = mutableListOf<AecStats>()
        val logs = mutableListOf<String>()
        var now = 0L
        var erle: Int? = null
        val echo = object : EchoCanceller by NoEchoCanceller() {
            override fun configure(noiseSuppression: Boolean, gainControl: Boolean) { configurations.add(noiseSuppression to gainControl) }
            override fun capture(frame: ShortArray, delayHintMs: Int) { captures.add(delayHintMs); frame[0] = 1 }
            override fun erleCentiDb() = erle
            override fun estimatedDelayMs() = erle?.let { 77 }
        }
        val source = object : PcmSource by GatedSource() {
            override fun platformAec(enabled: Boolean): Boolean { platform.add(enabled); return true }
        }
        val aec = AecSession(echo, { 30 }, reports::add, logs::add) { now }
        val process = aec.capture(source)
        fun frame(inputMs: Int = 15): Short {
            val samples = ShortArray(FRAME_SAMPLES)
            now += 10_000
            process(samples, now - inputMs * 1000)
            return samples[0]
        }
        repeat(99) { assertEquals(frame(), 1.toShort()) }
        assertTrue(reports.isEmpty())
        frame()
        assertEquals(reports.single(), AecStats(1u, Short.MIN_VALUE, 50u))
        erle = 2500
        for (mode in listOf(0, 2, 3)) {
            aec.select(mode.toUByte())
            aec.select(255u)
            repeat(100) { assertEquals(frame(1000), (if (mode == 3) 1 else 0).toShort()) }
            assertEquals(reports.last(), if (mode == 3) AecStats(3u, 2500, 77u) else AecStats(mode.toUByte(), Short.MIN_VALUE, 500u))
        }
        aec.select(1u)
        repeat(100) { frame() }
        assertEquals(captures.size, 300)
        assertEquals(configurations, listOf(true to true, false to false, true to true))
        assertEquals(platform, listOf(false, true, false))
        assertEquals(reports.size, 5)
        assertTrue(logs.contains("aec erle_db=25.0 delay_ms=77"))
    }
}
