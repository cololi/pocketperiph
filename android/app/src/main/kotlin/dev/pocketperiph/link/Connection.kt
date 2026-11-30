package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import dev.pocketperiph.audio.*
import android.os.Process
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.CompletableFuture
import dev.pocketperiph.wifi.Desktop
import dev.pocketperiph.wifi.validatedAck
import java.io.EOFException
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

sealed class LinkState(val text: String) {
    data object Connecting : LinkState("state=CONNECTING")
    data class Connected(val peer: String) : LinkState("state=CONNECTED peer=$peer")
    data class Disconnected(val reason: String) : LinkState("state=DISCONNECTED reason=$reason")
}

internal class Connection(private val host: String, private val port: Int, private val deviceName: String,
                 private val mic: MicStreamer? = null,
                 private val echoFactory: () -> EchoCanceller = ::WebRtcEchoCanceller,
                 private val speakerDecoder: () -> SpeakerDecoder = ::OpusDecoder,
                 private val speakerOutput: () -> SpeakerOutput = ::AndroidSpeakerOutput,
                 private val speakerPriority: () -> Unit = { Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO) },
                 private val wifi: WifiLinks? = null,
                 private val wifiActive: (Boolean) -> Unit = {},
                 private val log: (String) -> Unit = {}) {
    private val policy = TransportPolicy({ System.nanoTime() / 1_000_000 }, ::usb) {
        wifi?.candidate()?.let(wifi::open)
    }

    private fun usb(): Transport {
        val transport = Transport(dial(InetSocketAddress(host, port)))
        try {
            transport.send(helloFrame(deviceName))
            val decoder = FrameDecoder()
            val received = java.io.ByteArrayOutputStream()
            val deadline = System.nanoTime() + 500_000_000
            var accepted = false
            val scratch = ByteArray(8192)
            while (!accepted) {
                val remaining = (deadline - System.nanoTime()) / 1_000_000
                if (remaining <= 0) throw SocketTimeoutException("handshake timeout")
                transport.socket.soTimeout = remaining.toInt()
                val bytes = try { transport.read(scratch) } catch (_: SocketTimeoutException) { throw SocketTimeoutException("handshake timeout") }
                received.write(bytes)
                decoder.feed(bytes) { if (!accepted) { validatedAck(it); accepted = true } }
            }
            transport.first = received.toByteArray(); return transport
        } catch (failure: Throwable) { transport.close(); throw failure }
    }
    private val mutableState = MutableStateFlow<LinkState>(LinkState.Disconnected("stopped"))
    val state = mutableState.asStateFlow()
    @Volatile private var stopped = false
    private var activeSocket: Socket? = null
    private val worker = Thread(::run, "PocketPeriph-link").apply { isDaemon = true }

    @Synchronized fun start() {
        if (!stopped && worker.state == Thread.State.NEW) worker.start()
    }

    @Synchronized fun stop() {
        if (stopped) return
        stopped = true
        wifiActive(false)
        activeSocket?.let { socket ->
            if (!socket.isConnected) socket.close()
            else runCatching { socket.shutdownInput() }
        } ?: worker.interrupt()
    }

    private fun publish(next: LinkState) {
        mutableState.value = next
        log(next.text)
    }

    private fun run() {
        var switchingFrom: Desktop? = null
        var retryWifi = false
        var previousNetwork: Any? = null
        try {
            while (!stopped) {
                publish(LinkState.Connecting)
                try {
                    val network = wifi?.networkToken
                    if (previousNetwork != network) { policy.connected(); previousNetwork = network }
                    val previous = switchingFrom
                    val wifiOnly = retryWifi
                    switchingFrom = null
                    retryWifi = false
                    val started = System.nanoTime()
                    fun fallback() = if (wifi != null && previous != null && wifi.available(previous)) wifi.open(previous)
                        else wifi?.candidate()?.let(wifi::open)
                    val next = when {
                        previous == null -> policy.choose()
                        wifiOnly -> fallback()
                        else -> try { usb() } catch (_: IOException) { fallback() }
                    } ?: throw IOException("no desktop available")
                    next.use { transport ->
                        synchronized(this) {
                            if (stopped) return
                            activeSocket = transport.socket
                            wifiActive(transport.desktop != null)
                        }
                        try { session(transport) { switchingFrom = transport.desktop } } finally {
                            if (transport.desktop != null && switchingFrom == null) policy.failed()
                            if (previous != null && transport.desktop == null && System.nanoTime() - started < 2_000_000_000L) {
                                switchingFrom = previous; retryWifi = true
                            }
                        }
                    }
                } catch (error: IOException) {
                    if (!stopped) publish(LinkState.Disconnected(error.message ?: "I/O error"))
                } finally { synchronized(this) { activeSocket = null; wifiActive(false) } }
                if (!stopped && switchingFrom == null) Thread.sleep(1000)
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        } finally { publish(LinkState.Disconnected("stopped")) }
    }

    private fun session(transport: Transport, switch: () -> Unit) = SessionWriter(transport, log).use { output ->
        val socket = transport.socket
        socket.tcpNoDelay = true
        socket.soTimeout = 150
        val decoder = FrameDecoder()
        val bytes = ByteArray(8192)
        var seq = 1u
        fun now() = System.nanoTime() / 1000
        fun send(message: ControlMessage) = synchronized(output) {
            output.send(Frame(Channel.Control, seq++, now().toULong(), message.encode()))
        }
        if (transport.first == null) output.send(helloFrame(deviceName))
        var connected = false
        val started = now()
        var lastFrame = started
        var lastPing = started
        var closeReason: ByeReason? = null
        var probing: CompletableFuture<Boolean>? = null
        val speaker = AtomicReference<SpeakerPlayer?>()
        var echo: EchoCanceller? = null
        var aec: AecSession? = null
        try {
            while (!stopped) {
                if (transport.desktop != null) {
                    if (wifi?.available(transport.desktop) != true) { closeReason = ByeReason.UserStopped; throw IOException("Wi-Fi unavailable") }
                    if (probing?.isDone == true) {
                        val reachable = probing.join(); probing = null
                        if (reachable) { switch(); closeReason = ByeReason.Unspecified; return@use }
                    }
                    if (connected && probing == null && policy.probeDue()) probing = CompletableFuture.supplyAsync {
                        try { dial(InetSocketAddress(host, port)).use { true } } catch (_: IOException) { false }
                    }
                }
                val current = now()
                if (current - (if (connected) lastFrame else started) >= 5_000_000)
                    throw SocketTimeoutException(if (connected) "idle timeout" else "handshake timeout")
                if (connected && current - lastPing >= 1_000_000) {
                    send(ControlMessage.Ping(current.toULong()))
                    lastPing = current
                }
                val chunk = try { transport.read(bytes) } catch (_: SocketTimeoutException) { continue }
                decoder.feed(chunk) { frame ->
                    lastFrame = now()
                    if (frame.channel == Channel.SpeakerDown) speaker.get()?.jitter?.push(frame.seq, frame.payload)
                    if (frame.channel != Channel.Control) return@feed
                    when (val msg = ControlMessage.decode(frame.payload)) {
                        is ControlMessage.HelloAck -> if (!connected) {
                            if (msg.status != HelloStatus.Ok || msg.protoVersion != 1.toUShort() || msg.role != Role.Desktop)
                                throw IOException("handshake rejected: ${msg.status}, version=${msg.protoVersion}, role=${msg.role}")
                            connected = true
                            policy.connected()
                            if (transport.desktop != null) log("wifi connected")
                            log("link transport=${if (transport.desktop == null) "usb" else "wifi"} peer=${msg.name}")
                            val canceller = createEcho(echoFactory, log)
                            echo = canceller
                            aec = AecSession(canceller, { speaker.get()?.latencyMs ?: 0 }, ::send, log)
                            send(ControlMessage.StreamControl(Channel.SpeakerDown, true))
                            publish(LinkState.Connected(msg.name))
                        }
                        is ControlMessage.Ping -> {
                            send(ControlMessage.Pong(msg.nonce, frame.timestampUs))
                            log("ping nonce=${msg.nonce}")
                        }
                        is ControlMessage.Bye -> throw EOFException("peer BYE: ${msg.reason}")
                        is ControlMessage.StreamControl -> if (connected && msg.channel == Channel.MicUp) {
                            if (msg.enable) mic?.enable(::send, output::send, aec)
                            else { mic?.stop("disabled"); output.discardAudio() }
                        }
                        is ControlMessage.AecMode -> aec?.select(msg.mode)
                        is ControlMessage.StreamConfig -> if (connected && msg.channel == Channel.SpeakerDown) {
                            speaker.getAndSet(null)?.close()
                            if (msg.codec == Codec.Opus && msg.sampleRate == 48000u && msg.channels.toInt() == 1 && msg.frameUs.toInt() == FRAME_US) {
                                SpeakerPlayer(checkNotNull(echo), speakerDecoder, speakerOutput, speakerPriority, log, transport.desktop == null).also {
                                    speaker.set(it); it.start()
                                }
                            } else log("speaker error=unsupported config")
                        }
                        else -> Unit
                    }
                }
            }
        } catch (error: ProtocolException) {
            closeReason = ByeReason.ProtocolError
            throw error
        } finally {
            speaker.getAndSet(null)?.close()
            mic?.stop("disconnect")
            aec?.close()
            output.discardAudio()
            if (stopped && closeReason == null) closeReason = ByeReason.UserStopped
            closeReason?.let { runCatching { send(ControlMessage.Bye(it)) } }
        }
    }
}
