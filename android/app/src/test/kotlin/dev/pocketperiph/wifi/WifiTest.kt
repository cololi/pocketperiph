package dev.pocketperiph.wifi

import dev.pocketperiph.link.*
import dev.pocketperiph.proto.*
import java.io.*
import java.net.*
import java.nio.file.Files
import java.util.concurrent.atomic.AtomicBoolean
import org.testng.Assert.*
import org.testng.annotations.Test

class WifiTest {
    private class SocketDouble(private val input: InputStream = ByteArrayInputStream(byteArrayOf())) : Socket() {
        val sent = ByteArrayOutputStream()
        override fun getInputStream() = input
        override fun getOutputStream() = sent
    }
    private class FakeRecords : Records {
        var closed = false
        override fun encrypt(bytes: ByteArray) = ByteArray(16) + bytes
        override fun decrypt(bytes: ByteArray) = bytes.copyOfRange(16, bytes.size)
        override fun close() { closed = true }
    }

    @Test fun transportSelectionAndBoundedRetries() {
        var clock = 0L; var usbAck = true; var reachable = true
        val attempts = mutableListOf<Long>()
        val policy = TransportPolicy({ clock }, { if (usbAck) "usb" else throw IOException("no ACK") }) {
            attempts.add(clock); if (reachable) "wifi" else throw IOException("offline")
        }
        assertEquals(policy.choose(), "usb"); assertTrue(attempts.isEmpty())
        usbAck = false; assertEquals(policy.choose(), "wifi"); policy.connected()
        clock = 2000; assertTrue(policy.probeDue())
        clock = 3999; assertFalse(policy.probeDue()); clock++; assertTrue(policy.probeDue())
        usbAck = false; reachable = false; policy.failed()
        repeat(17) { clock += 1000; runCatching { policy.choose() } }
        assertEquals(attempts, listOf(0L, 5000L, 7000L, 11000L, 16000L, 21000L))
        reachable = true; clock += 4999; assertNull(policy.choose()); clock++; assertEquals(policy.choose(), "wifi")
    }

    @Test fun restartDiscoveryOnWifiArrivalAndRefreshOnlyWhenDisconnected() {
        val calls = mutableListOf<String>()
        val policy = DiscoveryPolicy({ calls.add("browse") }, { calls.add("stop") })
        policy.tick(false); policy.networkChanged(true); policy.tick(true); policy.tick(false)
        policy.networkChanged(false); policy.tick(false); policy.networkChanged(true)
        assertEquals(calls, listOf("browse", "stop", "browse", "stop", "browse"))
    }

    @Test fun onlyAuthenticatedFirstAckCanCreateAPersistentPair() {
        val directory = Files.createTempDirectory("pp-peers").toFile()
        try {
            val file = File(directory, "peers"); val store = PeerStore(file)
            val key = ByteArray(32); val id = keyId(key)
            assertEquals(id, "66687aadf862bd77")
            val desktop = Desktop(id, "untrusted TXT", InetSocketAddress("127.0.0.1", 1))
            fun frame(msg: ControlMessage) = Frame(Channel.Control, 0u, 0u, msg.encode()).encode()
            val ack = ControlMessage.HelloAck(HelloStatus.Ok, 1u, Role.Desktop, "authenticated name")
            val ping = frame(ControlMessage.Ping(1u)); val ok = frame(ack)
            var first = byteArrayOf(); var confirmedKey = key; var failHandshake = false
            var records = FakeRecords()
            val security = object : PhoneSecurity {
                override fun reconnect(socket: Socket, key: ByteArray): Records = error("unexpected reconnect")
                override fun pair(socket: Socket, code: String, hello: ByteArray): PairResult {
                    if (failHandshake) throw EOFException()
                    assertEquals(code, "000123")
                    FrameDecoder().feed(hello) { assertEquals(ControlMessage.decode(it.payload), ControlMessage.Hello(1u, Role.Phone, "phone")) }
                    records = FakeRecords(); return PairResult(records, confirmedKey, first)
                }
            }
            fun pair() = pairDesktop(SocketDouble(), desktop, "000123", "phone", security, store)
            for (invalid in listOf(byteArrayOf(), ping + ok, ok.copyOf(12), frame(ack.copy(status = HelloStatus.Busy)),
                    frame(ack.copy(role = Role.Phone)), frame(ack.copy(protoVersion = 2u)))) {
                first = invalid; assertThrows(IOException::class.java) { pair() }; assertTrue(records.closed); assertNull(store.lookup(id))
            }
            failHandshake = true; assertThrows(EOFException::class.java) { pair() }; assertFalse(file.exists()); failHandshake = false
            first = ok; confirmedKey = ByteArray(32) { 1 }; assertThrows(IOException::class.java) { pair() }
            val bye = frame(ControlMessage.Bye(ByeReason.Unspecified))
            first = bye + ok; confirmedKey = key; assertThrows(IOException::class.java) { pair() }; assertNull(store.lookup(id))
            first = ok + bye; assertEquals(pair().id, id); assertTrue(records.closed)
            val reopened = PeerStore(file); assertEquals(reopened.lookup(id)?.name, "authenticated name")
            assertEquals(reopened.lookup(id)?.key, key); reopened.forget(id); assertNull(PeerStore(file).lookup(id))
        } finally { directory.deleteRecursively() }
    }

    @Test fun partialEncryptedRecordsSurvivePollingTimeouts() {
        val frame = helloFrame("phone"); val output = SocketDouble()
        Transport(output, FakeRecords()).use { it.send(frame) }
        val input = object : ByteArrayInputStream(output.sent.toByteArray()) {
            var pause = false
            override fun read(bytes: ByteArray, offset: Int, count: Int): Int {
                pause = !pause; if (pause) throw SocketTimeoutException()
                return super.read(bytes, offset, minOf(1, count))
            }
        }
        Transport(SocketDouble(input), FakeRecords()).use { link ->
            var plaintext = byteArrayOf()
            repeat(output.sent.size() * 2) { try { plaintext = link.read(ByteArray(16)) } catch (_: SocketTimeoutException) { } }
            assertEquals(plaintext, frame.encode())
        }
    }

    @Test(timeOut = 10000) fun stopDuringWifiSessionReleasesWifiLock() {
        val loopback = InetAddress.getByName("127.0.0.1")
        val closedUsbPort = ServerSocket(0, 1, loopback).use { it.localPort }
        ServerSocket(0, 4, loopback).use { wifi ->
            wifi.soTimeout = 5000
            val desk = Desktop("test", "desk", InetSocketAddress(loopback, wifi.localPort))
            val links = object : WifiLinks {
                override val networkToken = "network"
                override fun candidate() = desk
                override fun available(desktop: Desktop) = desktop == desk
                override fun open(desktop: Desktop) = Transport(dial(desktop.address), FakeRecords(), desktop)
            }
            val wifiActive = AtomicBoolean()
            val connection = Connection("127.0.0.1", closedUsbPort, "phone", wifi = links, wifiActive = wifiActive::set)
            connection.start()
            try {
                Transport(wifi.accept().apply { soTimeout = 3500 }, FakeRecords()).use { wireless ->
                    val decoder = FrameDecoder(); var hello: ControlMessage? = null
                    while (hello == null) decoder.feed(wireless.read(ByteArray(1))) { hello = ControlMessage.decode(it.payload) }
                    assertTrue(hello is ControlMessage.Hello)
                    wireless.send(Frame(Channel.Control, 0u, 0u,
                        ControlMessage.HelloAck(HelloStatus.Ok, 1u, Role.Desktop, "desk").encode()))
                    val deadline = System.nanoTime() + 3_000_000_000L
                    while (!wifiActive.get()) { assertTrue(System.nanoTime() < deadline, "lock never taken"); Thread.sleep(10) }
                    connection.stop()
                    assertFalse(wifiActive.get(), "Wi-Fi lock still held after stop()")
                }
            } finally { connection.stop() }
        }
    }

    @Test(timeOut = 18000) fun usbProbeClosesBeforeHandoffAndFailedUsbRestoresWifi() {
        fun ack(status: HelloStatus) = Frame(Channel.Control, 0u, 0u,
            ControlMessage.HelloAck(status, 1u, Role.Desktop, "desk").encode())
        val speakerOn = ControlMessage.StreamControl(Channel.SpeakerDown, true)
        fun readMessage(link: Transport): ControlMessage {
            val decoder = FrameDecoder(); var result: ControlMessage? = null
            while (result == null) decoder.feed(link.read(ByteArray(1))) { result = ControlMessage.decode(it.payload) }
            return checkNotNull(result)
        }
        fun awaitMessage(link: Transport, expected: ControlMessage) {
            var message = readMessage(link)
            while (message is ControlMessage.Ping) message = readMessage(link)
            assertEquals(message, expected)
        }
        val loopback = InetAddress.getByName("127.0.0.1")
        ServerSocket(0, 4, loopback).use { usb -> ServerSocket(0, 4, loopback).use { wifi ->
            usb.soTimeout = 5500; wifi.soTimeout = 3500
            val desk = Desktop("test", "desk", InetSocketAddress(loopback, wifi.localPort))
            val links = object : WifiLinks {
                override val networkToken = "network"
                override fun candidate() = desk
                override fun available(desktop: Desktop) = desktop == desk
                override fun open(desktop: Desktop) = Transport(dial(desktop.address), FakeRecords(), desktop)
            }
            val wifiActive = AtomicBoolean()
            val connection = Connection("127.0.0.1", usb.localPort, "phone", wifi = links, wifiActive = wifiActive::set)
            val hello = ControlMessage.Hello(1u, Role.Phone, "phone")
            fun rejectUsb() = Transport(usb.accept().apply { soTimeout = 2000 }).use { probe ->
                awaitMessage(probe, hello); probe.send(ack(HelloStatus.Busy))
            }
            connection.start()
            try {
                rejectUsb()
                fun handoff() = Transport(wifi.accept().apply { soTimeout = 3500 }, FakeRecords()).use { wireless ->
                    awaitMessage(wireless, hello); wireless.send(ack(HelloStatus.Ok)); awaitMessage(wireless, speakerOn)
                    assertTrue(wifiActive.get())
                    usb.accept().use { probe -> probe.soTimeout = 2000; assertEquals(probe.getInputStream().read(), -1) }
                    awaitMessage(wireless, ControlMessage.Bye(ByeReason.Unspecified))
                }
                handoff(); rejectUsb()
                handoff(); Transport(usb.accept().apply { soTimeout = 2000 }).use { cable ->
                    awaitMessage(cable, hello); cable.send(ack(HelloStatus.Ok)); awaitMessage(cable, speakerOn)
                    assertFalse(wifiActive.get())
                }
                handoff(); Transport(usb.accept().apply { soTimeout = 3000 }).use { cable ->
                    awaitMessage(cable, hello); cable.send(ack(HelloStatus.Ok)); awaitMessage(cable, speakerOn)
                }
            } finally { connection.stop() }
        } }
    }
}
