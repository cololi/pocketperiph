package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import dev.pocketperiph.audio.*
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.testng.Assert.*
import org.testng.annotations.Test

class ConnectionTest {
    private fun listen(port: Int = 0) = ServerSocket().apply {
        reuseAddress = true
        bind(InetSocketAddress("127.0.0.1", port)); soTimeout = 5000
    }

    private fun Socket.readFrame(deadline: Long = System.nanoTime() + 3_500_000_000L): Frame {
        val decoder = FrameDecoder()
        var frame: Frame? = null
        while (frame == null) {
            val remaining = deadline - System.nanoTime()
            check(remaining > 0) { "timed out waiting for a frame" }
            soTimeout = (remaining / 1_000_000).toInt().coerceAtLeast(1)
            val byte = getInputStream().read()
            check(byte != -1) { "unexpected EOF" }
            decoder.feed(byteArrayOf(byte.toByte())) { frame = it }
        }
        return checkNotNull(frame)
    }

    private inline fun <reified Expected : ControlMessage> Socket.awaitHeartbeat(): Expected {
        val deadline = System.nanoTime() + 3_000_000_000L
        while (true) {
            val frame = readFrame(deadline)
            assertEquals(frame.channel, Channel.Control)
            val message = ControlMessage.decode(frame.payload)
            if (message is Expected) return message
            check(message is ControlMessage.Ping || message is ControlMessage.Pong) { "unexpected message: $message" }
        }
    }
    private fun Socket.send(seq: UInt, timestamp: ULong, message: ControlMessage) {
        getOutputStream().write(Frame(Channel.Control, seq, timestamp, message.encode()).encode())
    }
    private fun Socket.handshake(peer: String) {
        val hello = readFrame()
        assertEquals(hello.seq, 0u); assertEquals(hello.channel, Channel.Control)
        assertEquals(ControlMessage.decode(hello.payload), ControlMessage.Hello(1u, Role.Phone, "phone"))
        send(0u, 100u, ControlMessage.HelloAck(HelloStatus.Ok, 1u, Role.Desktop, peer))
        assertEquals(ControlMessage.decode(readFrame().payload), ControlMessage.StreamControl(Channel.SpeakerDown, true))
    }
    private fun Connection.await(predicate: (LinkState) -> Boolean) = runBlocking {
        withTimeout(7500) { state.first(predicate) }
    }

    @Test(timeOut = 8000) fun speakerPlaybackAndReferenceFollowNegotiatedStream() {
        val events = java.util.concurrent.LinkedBlockingQueue<Pair<String, List<Short>>>()
        val released = CountDownLatch(1)
        val invalid = CountDownLatch(1)
        val echo = object : EchoCanceller by NoEchoCanceller() {
            override fun render(frame: ShortArray) { events.add("render" to frame.toList()) }
        }
        val codec = object : SpeakerDecoder {
            override fun decode(packet: ByteArray) = ShortArray(FRAME_SAMPLES) { (packet.single() + it).toShort() }
            override fun decodeFec(nextPacket: ByteArray) = ShortArray(FRAME_SAMPLES)
            override fun plc() = ShortArray(FRAME_SAMPLES)
            override fun close() = Unit
        }
        val sink = object : SpeakerOutput {
            override fun write(frame: ShortArray) { events.add("write" to frame.toList()); Thread.sleep(10) }
            override fun latencyMs() = 30
            override fun interruptWrite() = Unit
            override fun close() = released.countDown()
        }
        listen().use { server ->
            val connection = Connection("127.0.0.1", server.localPort, "phone", echoFactory = { echo },
                speakerDecoder = { codec }, speakerOutput = { sink }, speakerPriority = {}) {
                if (it == "speaker error=unsupported config") invalid.countDown()
            }
            connection.start()
            try {
                server.accept().use { socket ->
                    socket.handshake("desktop")
                    val config = ControlMessage.StreamConfig(Channel.SpeakerDown, Codec.Opus, 48000u, 1u, 10000u)
                    socket.send(1u, 0u, config.copy(channels = 2u))
                    assertTrue(invalid.await(2, TimeUnit.SECONDS))
                    socket.send(2u, 0u, config)
                    repeat(4) { seq -> socket.getOutputStream().write(Frame(Channel.SpeakerDown, seq.toUInt(), 0u,
                        byteArrayOf((seq + 1).toByte())).encode()) }
                    var played = 0
                    while (played < 4) {
                        val reference = checkNotNull(events.poll(2, TimeUnit.SECONDS))
                        val output = checkNotNull(events.poll(2, TimeUnit.SECONDS))
                        assertEquals(reference.first, "render"); assertEquals(output.first, "write")
                        assertEquals(reference.second, output.second)
                        if (output.second.first() != 0.toShort()) {
                            played++
                            assertEquals(output.second, List(FRAME_SAMPLES) { (played + it).toShort() })
                        }
                    }
                }
                assertTrue(released.await(2, TimeUnit.SECONDS))
            } finally { connection.stop() }
        }
    }

    @Test(timeOut = 18000) fun silentDesktopTimesOutBeforeAndAfterHandshake() {
        listen().use { server ->
            val connection = Connection("127.0.0.1", server.localPort, "phone")
            connection.start()
            try {
                server.accept().use { socket ->
                    assertTrue(ControlMessage.decode(socket.readFrame().payload) is ControlMessage.Hello)
                    connection.await { it == LinkState.Disconnected("handshake timeout") }
                }
                server.accept().use { socket ->
                    socket.handshake("quiet")
                    connection.await { it == LinkState.Connected("quiet") }
                    connection.await { it == LinkState.Disconnected("idle timeout") }
                }
            } finally { connection.stop() }
        }
    }

    @Test(timeOut = 8000) fun desktopEnablesMicThenDisconnects() {
        val input = GatedSource()
        val codec = FakeEncoder()
        val mic = MicStreamer({ input }, { codec })
        listen().use { server ->
            val connection = Connection("127.0.0.1", server.localPort, "phone", mic)
            connection.start()
            try {
                server.accept().use { socket ->
                    socket.handshake("desktop")
                    socket.send(1u, 100u, ControlMessage.StreamControl(Channel.MicUp, true))
                    assertEquals(socket.awaitHeartbeat<ControlMessage.StreamConfig>(),
                        ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, 48000u, 1u, 10000u))
                    repeat(3) { index ->
                        input.timestamps.add(10000L * (index + 1))
                        val frame = socket.readFrame()
                        assertEquals(frame.channel, Channel.MicUp)
                        assertEquals(frame.seq, index.toUInt())
                        assertEquals(frame.timestampUs, 10000uL * (index + 1).toULong())
                        assertEquals(frame.payload, byteArrayOf(64))
                    }
                }
                connection.await { it is LinkState.Disconnected && it.reason != "stopped" }
                assertTrue(input.closed && codec.closed)
            } finally { connection.stop() }
        }
    }

    @Test(timeOut = 8000) fun micFailureLeavesControlLinkUsable() {
        val failure = CountDownLatch(1)
        val mic = MicStreamer({ error("AudioRecord init") }, ::FakeEncoder,
            log = { if (it == "mic error=AudioRecord init") failure.countDown() })
        listen().use { server ->
            val connection = Connection("127.0.0.1", server.localPort, "phone", mic)
            connection.start()
            try {
                server.accept().use { socket ->
                    socket.handshake("desktop")
                    socket.send(1u, 100u, ControlMessage.StreamControl(Channel.MicUp, true))
                    assertTrue(failure.await(2, TimeUnit.SECONDS))
                    socket.send(2u, 200u, ControlMessage.Ping(33u))
                    assertEquals(socket.awaitHeartbeat<ControlMessage.Pong>(), ControlMessage.Pong(33u, 200u))
                }
            } finally { connection.stop() }
        }
    }

    @Test(timeOut = 7000) fun desktopGetsPongAfterDisablingStuckReader() {
        val input = StuckSource()
        listen().use { server ->
            val mic = MicStreamer({ input }, ::FakeEncoder)
            val connection = Connection("127.0.0.1", server.localPort, "phone", mic)
            connection.start()
            try {
                server.accept().use { socket ->
                    socket.handshake("desktop")
                    socket.send(1u, 100u, ControlMessage.StreamControl(Channel.MicUp, true))
                    socket.awaitHeartbeat<ControlMessage.StreamConfig>()
                    assertTrue(input.reading.await(2, TimeUnit.SECONDS))
                    socket.send(2u, 200u, ControlMessage.StreamControl(Channel.MicUp, false))
                    socket.send(3u, 300u, ControlMessage.Ping(44u))
                    assertEquals(socket.awaitHeartbeat<ControlMessage.Pong>(), ControlMessage.Pong(44u, 300u))
                }
            } finally { input.unblock.countDown(); connection.stop() }
        }
    }

    @Test(timeOut = 18000) fun pingReconnectAndShutdown() {
        listen().use { server ->
            val port = server.localPort
            val connection = Connection("127.0.0.1", port, "phone")
            connection.start()
            try {
                server.accept().use { socket ->
                    server.close()
                    socket.handshake("desktop one")
                    connection.await { it == LinkState.Connected("desktop one") }
                    connection.start()
                    socket.send(1u, ULong.MAX_VALUE - 9u, ControlMessage.Ping(ULong.MAX_VALUE))
                    val pong = socket.awaitHeartbeat<ControlMessage.Pong>()
                    assertEquals(pong.nonce, ULong.MAX_VALUE)
                    assertEquals(pong.echoTimestampUs, ULong.MAX_VALUE - 9u)
                    socket.awaitHeartbeat<ControlMessage.Ping>()
                }
                connection.await { it is LinkState.Disconnected && it.reason != "stopped" }
                listen(port).use { reopened -> reopened.accept().use { socket ->
                    socket.handshake("desktop two")
                    connection.await { it == LinkState.Connected("desktop two") }
                    connection.stop()
                    assertEquals(ControlMessage.decode(socket.readFrame().payload), ControlMessage.Bye(ByeReason.UserStopped))
                    assertEquals(socket.getInputStream().read(), -1)
                } }
                connection.await { it == LinkState.Disconnected("stopped") }
            } finally { connection.stop() }
        }
    }
}
