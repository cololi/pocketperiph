package dev.pocketperiph.audio

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.testng.Assert.*
import org.testng.annotations.Test

class SpeakerPlayerTest {
    @Test(timeOut = 5000) fun failedWriteReopensOutputWithoutResettingPlayout() {
        val resumed = CountDownLatch(1)
        val stop = CountDownLatch(1)
        val events = mutableListOf<String>()
        val logs = mutableListOf<String>()
        var tracks = 0
        var decoders = 0
        val echo = object : EchoCanceller by NoEchoCanceller() {
            override fun render(frame: ShortArray) { events.add("render ${frame.first()}") }
        }
        val codec = object : SpeakerDecoder {
            override fun decode(packet: ByteArray) = ShortArray(FRAME_SAMPLES) { packet.single().toShort() }
            override fun decodeFec(nextPacket: ByteArray): ShortArray = error("unexpected FEC")
            override fun plc(): ShortArray = error("unexpected PLC")
            override fun close() { events.add("decoder closed") }
        }
        val player = SpeakerPlayer(echo, { decoders++; codec }, {
            val track = ++tracks
            events.add("open $track")
            object : SpeakerOutput {
                override fun write(frame: ShortArray) {
                    events.add("write ${frame.first()}")
                    if (track == 1) error("dead track")
                    if (frame.first() == 3.toShort()) { resumed.countDown(); stop.await() }
                }
                override fun latencyMs() = 30
                override fun interruptWrite() = stop.countDown()
                override fun close() { events.add("close $track") }
            }
        }, { error("priority denied") }, logs::add)
        repeat(4) { player.jitter.push(it.toUInt(), byteArrayOf(it.toByte())) }
        player.start()
        try { assertTrue(resumed.await(3, TimeUnit.SECONDS), "replacement output did not resume") }
        finally { player.close() }
        assertEquals(decoders, 1)
        assertTrue(logs.containsAll(listOf("speaker error=dead track", "speaker error=priority denied")))
        assertEquals(events, listOf("open 1", "render 0", "write 0", "close 1", "open 2",
            "render 1", "write 1", "render 2", "write 2", "render 3", "write 3", "close 2", "decoder closed"))
    }
}
