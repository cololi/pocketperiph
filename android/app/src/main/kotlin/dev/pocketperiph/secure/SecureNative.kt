package dev.pocketperiph.secure

import java.io.Closeable
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

object SecureNative {
    init { System.loadLibrary("pocketperiph_secure") }
    external fun generate(): ByteArray
    external fun publicKey(secret: ByteArray): ByteArray
    external fun open(secret: ByteArray, credential: ByteArray, pairing: Boolean, input: InputStream, output: OutputStream): Long
    external fun record(handle: Long, operation: Int, input: ByteArray): ByteArray
    external fun release(handle: Long)
}

internal object Wire {
    fun read(input: InputStream): ByteArray {
        val stream = DataInputStream(input)
        val length = stream.readUnsignedShort()
        if (length < 17) throw IOException("invalid transport record")
        return ByteArray(length).also(stream::readFully)
    }
    fun write(output: OutputStream, record: ByteArray) {
        require(record.size in 17..65535)
        DataOutputStream(output).apply { writeShort(record.size); write(record); flush() }
    }
}

class SecureSession private constructor(private val handle: Long) : Closeable {
    fun encrypt(plaintext: ByteArray): ByteArray = SecureNative.record(handle, 0, plaintext)
    fun decrypt(message: ByteArray): ByteArray = SecureNative.record(handle, 1, message)
    override fun close() = SecureNative.release(handle)

    data class Paired(val session: SecureSession, val desktopKey: ByteArray, val firstPlaintext: ByteArray)

    companion object {
        fun pair(secret: ByteArray, code: String, helloFrame: ByteArray, input: InputStream, output: OutputStream): Paired {
            val session = SecureSession(SecureNative.open(secret, code.encodeToByteArray(), true, input, output))
            try {
                Wire.write(output, session.encrypt(helloFrame))
                val confirmed = SecureNative.record(session.handle, 2, Wire.read(input))
                return Paired(session, confirmed.copyOfRange(0, 32), confirmed.copyOfRange(32, confirmed.size))
            } catch (failure: Throwable) {
                session.close()
                if (failure is IOException) throw IOException("wrong or expired code", failure)
                throw failure
            }
        }
        fun reconnect(secret: ByteArray, desktopKey: ByteArray, input: InputStream, output: OutputStream) =
            SecureSession(SecureNative.open(secret, desktopKey, false, input, output))
    }
}
