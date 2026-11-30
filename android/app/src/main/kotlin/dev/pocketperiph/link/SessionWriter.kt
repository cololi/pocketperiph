package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import java.io.Closeable
import java.io.IOException
import java.util.concurrent.ArrayBlockingQueue

internal class SessionWriter(private val transport: Transport, private val log: (String) -> Unit) : Closeable {
    private val socket = transport.socket
    private data class Pending(val frame: Frame, val enqueue: Long)
    private val end = Pending(Frame(Channel.Control, 0u, 0u, byteArrayOf()), 0)
    private val pending = ArrayBlockingQueue<Pending>(32)
    private val writer = Thread({
        try {
            var reported = System.nanoTime()
            while (true) {
                val frame = pending.take()
                if (frame === end) break
                transport.send(frame.frame)
                val now = System.nanoTime()
                if (frame.frame.channel == Channel.MicUp && now - reported >= 5_000_000_000L) {
                    log("latency mic send_us=${(now-frame.enqueue)/1000}")
                    reported = now
                }
            }
        } catch (_: IOException) { socket.close() }
    }, "PocketPeriph-write").apply { isDaemon = true; start() }

    fun send(frame: Frame) {
        if (!pending.offer(Pending(frame, System.nanoTime()))) {
            socket.close()
            throw IOException("desktop not reading")
        }
    }
    fun discardAudio() { pending.removeIf { it.frame.channel == Channel.MicUp } }
    override fun close() {
        if (!pending.offer(end)) { socket.close(); pending.clear(); pending.offer(end) }
        writer.join(250)
        if (writer.isAlive) socket.close()
    }
}
