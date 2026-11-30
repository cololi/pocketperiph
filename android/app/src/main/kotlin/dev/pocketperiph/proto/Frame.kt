package dev.pocketperiph.proto

import java.io.IOException
import java.nio.ByteBuffer

const val MAX_PAYLOAD = 4096
private const val HEADER = 16

class ProtocolException(val kind: Kind) : IOException(kind.name) {
    enum class Kind { UnsupportedVersion, FrameTooLarge, Malformed }
}

sealed class Channel(val code: UByte) {
    data object Control : Channel(0u)
    data object MicUp : Channel(1u)
    data object SpeakerDown : Channel(2u)
    data class Unknown(val raw: UByte) : Channel(raw)
    companion object {
        fun from(code: UByte) = when (code.toInt()) {
            0 -> Control; 1 -> MicUp; 2 -> SpeakerDown; else -> Unknown(code)
        }
    }
}

data class Frame(val channel: Channel, val seq: UInt, val timestampUs: ULong, val payload: ByteArray) {
    fun encode(): ByteArray {
        require(payload.size <= MAX_PAYLOAD)
        return ByteBuffer.allocate(HEADER + payload.size).put(1).put(channel.code.toByte())
            .putShort(payload.size.toShort()).putInt(seq.toInt()).putLong(timestampUs.toLong()).put(payload).array()
    }
}

class FrameDecoder {
    private val buffer = ByteBuffer.allocate(HEADER + MAX_PAYLOAD)
    private var target = HEADER
    private var readingHeader = true

    fun feed(bytes: ByteArray, count: Int = bytes.size, receive: (Frame) -> Unit) {
        require(count in 0..bytes.size)
        var offset = 0
        while (offset < count) {
            val size = minOf(target - buffer.position(), count - offset)
            buffer.put(bytes, offset, size)
            offset += size
            if (buffer.position() < target) continue
            if (readingHeader) {
                if (buffer.get(0).toInt() != 1) throw ProtocolException(ProtocolException.Kind.UnsupportedVersion)
                val length = buffer.getShort(2).toUShort().toInt()
                if (length > MAX_PAYLOAD) throw ProtocolException(ProtocolException.Kind.FrameTooLarge)
                target = HEADER + length
                readingHeader = false
                if (length != 0) continue
            }
            val frame = Frame(Channel.from(buffer.get(1).toUByte()), buffer.getInt(4).toUInt(),
                buffer.getLong(8).toULong(), buffer.array().copyOfRange(HEADER, target))
            buffer.clear()
            readingHeader = true
            target = HEADER
            receive(frame)
        }
    }
}
