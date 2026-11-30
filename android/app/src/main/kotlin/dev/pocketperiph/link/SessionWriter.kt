package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import java.io.Closeable
import java.io.IOException
import java.util.concurrent.ArrayBlockingQueue

internal class SessionWriter(private val transport: Transport) : Closeable {
    private val socket = transport.socket
    private val end = Frame(Channel.Control, 0u, 0u, byteArrayOf())
    private val pending = ArrayBlockingQueue<Frame>(32)
    private val writer = Thread({
        try {
            while (true) {
                val frame = pending.take()
                if (frame === end) break
                transport.send(frame)
            }
        } catch (_: IOException) { socket.close() }
    }, "PocketPeriph-write").apply { isDaemon = true; start() }

    fun send(frame: Frame) {
        if (!pending.offer(frame)) {
            socket.close()
            throw IOException("desktop not reading")
        }
    }
    fun discardAudio() { pending.removeIf { it.channel == Channel.MicUp } }
    override fun close() {
        if (!pending.offer(end)) { socket.close(); pending.clear(); pending.offer(end) }
        writer.join(250)
        if (writer.isAlive) socket.close()
    }
}
