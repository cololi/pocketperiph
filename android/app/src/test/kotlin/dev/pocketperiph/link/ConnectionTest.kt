package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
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
    }
    private fun Connection.await(predicate: (LinkState) -> Boolean) = runBlocking {
        withTimeout(7500) { state.first(predicate) }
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
