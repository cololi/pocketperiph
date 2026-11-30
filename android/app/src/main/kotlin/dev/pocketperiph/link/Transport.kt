package dev.pocketperiph.link

import dev.pocketperiph.proto.*
import dev.pocketperiph.wifi.*
import java.io.*
import java.net.Socket
import java.net.InetSocketAddress

internal interface WifiLinks {
    val networkToken: Any?
    fun candidate(): Desktop?
    fun open(desktop: Desktop): Transport
    fun available(desktop: Desktop): Boolean
}

internal class Transport(val socket: Socket, private val records: Records? = null, val desktop: Desktop? = null) : Closeable {
    private val input = socket.getInputStream()
    private val output = DataOutputStream(socket.getOutputStream())
    private val prefix = ByteArray(2)
    private var prefixSize = 0
    private var body = ByteArray(0)
    private var bodySize = 0
    var first: ByteArray? = null
    fun send(frame: Frame) {
        val bytes = frame.encode()
        if (records == null) output.write(bytes) else {
            val ciphertext = records.encrypt(bytes)
            output.writeShort(ciphertext.size); output.write(ciphertext)
        }
    }
    fun read(scratch: ByteArray): ByteArray {
        first?.let { first = null; return it }
        if (records == null) {
            val count = input.read(scratch)
            if (count < 0) throw EOFException("peer closed")
            return scratch.copyOf(count)
        }
        fun fill(target: ByteArray, offset: Int): Int {
            val count = input.read(target, offset, target.size - offset)
            if (count < 0) throw EOFException("peer closed")
            return offset + count
        }
        if (prefixSize < 2) {
            prefixSize = fill(prefix, prefixSize)
            if (prefixSize < 2) return byteArrayOf()
            val size = ((prefix[0].toInt() and 255) shl 8) or (prefix[1].toInt() and 255)
            if (size < 17) throw IOException("invalid encrypted record")
            body = ByteArray(size)
        }
        bodySize = fill(body, bodySize)
        if (bodySize < body.size) return byteArrayOf()
        prefixSize = 0; bodySize = 0
        return records.decrypt(body)
    }
    override fun close() { try { socket.close() } finally { records?.close() } }
}

internal fun helloFrame(name: String): Frame {
    val clipped = buildString {
        var bytes = 0
        for (point in name.codePoints().toArray()) {
            val chars = String(Character.toChars(point)); bytes += chars.toByteArray().size
            if (bytes > 64) break
            append(chars)
        }
    }
    return Frame(Channel.Control, 0u, (System.nanoTime() / 1000).toULong(), ControlMessage.Hello(1u, Role.Phone, clipped).encode())
}

internal fun dial(address: InetSocketAddress, create: () -> Socket = ::Socket): Socket {
    val socket = create()
    try { socket.connect(address, 800); socket.tcpNoDelay = true; socket.soTimeout = 1500; return socket }
    catch (failure: Throwable) { socket.close(); throw failure }
}

internal class TransportPolicy<T>(private val now: () -> Long, private val usb: () -> T, private val wifi: () -> T?) {
    private var retryAt = 0L
    private var backoff = 1000L
    private var probeAt = 0L
    fun choose(): T? {
        val usbFailure = try { return usb() } catch (error: IOException) { error }
        if (now() < retryAt) return null
        val fallback = try { wifi() } catch (error: IOException) { failed(); throw error }
        if (fallback == null) throw usbFailure
        return fallback
    }
    fun failed() { retryAt = now() + backoff; backoff = minOf(5000, backoff * 2) }
    fun connected() { retryAt = 0; backoff = 1000; probeAt = now() + 2000 }
    fun probeDue(): Boolean {
        if (now() < probeAt) return false
        probeAt = now() + 2000
        return true
    }
}
