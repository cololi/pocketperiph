package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import dev.pocketperiph.audio.*
import android.os.Process
import java.util.concurrent.atomic.AtomicReference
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

class Connection(private val host: String, private val port: Int, deviceName: String,
                 private val mic: MicStreamer? = null,
                 private val echoFactory: () -> EchoCanceller = ::NoEchoCanceller,
                 private val speakerDecoder: () -> SpeakerDecoder = ::OpusDecoder,
                 private val speakerOutput: () -> SpeakerOutput = ::AndroidSpeakerOutput,
                 private val speakerPriority: () -> Unit = { Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO) },
                 private val log: (String) -> Unit = {}) {
    private val name = deviceName.codePoints().toArray().let { points ->
        buildString {
            var bytes = 0
            for (point in points) {
                val chars = String(Character.toChars(point))
                bytes += chars.toByteArray().size
                if (bytes > 64) break
                append(chars)
            }
        }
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
        try {
            while (!stopped) {
                publish(LinkState.Connecting)
                try {
                    Socket().use { socket ->
                        synchronized(this) {
                            if (stopped) return
                            activeSocket = socket
                        }
                        socket.connect(InetSocketAddress(host, port), 5000)
                        session(socket)
                    }
                } catch (error: IOException) {
                    if (!stopped) publish(LinkState.Disconnected(error.message ?: "I/O error"))
                } finally { synchronized(this) { activeSocket = null } }
                if (!stopped) Thread.sleep(1000)
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        } finally { publish(LinkState.Disconnected("stopped")) }
    }

    private fun session(socket: Socket) = SessionWriter(socket).use { output ->
        socket.tcpNoDelay = true
        socket.soTimeout = 150
        val input = socket.getInputStream()
        val decoder = FrameDecoder()
        val bytes = ByteArray(8192)
        var seq = 0u
        fun now() = System.nanoTime() / 1000
        fun send(message: ControlMessage) = synchronized(output) {
            output.send(Frame(Channel.Control, seq++, now().toULong(), message.encode()))
        }
        send(ControlMessage.Hello(1u, Role.Phone, name))
        var connected = false
        val started = now()
        var lastFrame = started
        var lastPing = started
        var closeReason: ByeReason? = null
        val speaker = AtomicReference<SpeakerPlayer?>()
        var echo: EchoCanceller? = null
        var aec: AecSession? = null
        try {
            while (!stopped) {
                val current = now()
                if (current - (if (connected) lastFrame else started) >= 5_000_000)
                    throw SocketTimeoutException(if (connected) "idle timeout" else "handshake timeout")
                if (connected && current - lastPing >= 1_000_000) {
                    send(ControlMessage.Ping(current.toULong()))
                    lastPing = current
                }
                val count = try { input.read(bytes) } catch (_: SocketTimeoutException) { continue }
                if (count == -1) throw EOFException("peer closed")
                decoder.feed(bytes, count) { frame ->
                    lastFrame = now()
                    if (frame.channel == Channel.SpeakerDown) speaker.get()?.jitter?.push(frame.seq, frame.payload)
                    if (frame.channel != Channel.Control) return@feed
                    when (val msg = ControlMessage.decode(frame.payload)) {
                        is ControlMessage.HelloAck -> if (!connected) {
                            if (msg.status != HelloStatus.Ok || msg.protoVersion != 1.toUShort() || msg.role != Role.Desktop)
                                throw IOException("handshake rejected: ${msg.status}, version=${msg.protoVersion}, role=${msg.role}")
                            connected = true
                            val canceller = echoFactory()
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
                                SpeakerPlayer(checkNotNull(echo), speakerDecoder, speakerOutput, speakerPriority, log).also {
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
