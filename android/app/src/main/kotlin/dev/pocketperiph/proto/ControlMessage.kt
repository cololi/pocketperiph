package dev.pocketperiph.proto

import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException

sealed class Role(val code: UByte) {
    data object Phone : Role(1u)
    data object Desktop : Role(2u)
    data class Unknown(val raw: UByte) : Role(raw)
    companion object { fun from(code: UByte) = when (code.toInt()) { 1 -> Phone; 2 -> Desktop; else -> Unknown(code) } }
}

sealed class HelloStatus(val code: UByte) {
    data object Ok : HelloStatus(0u)
    data object VersionMismatch : HelloStatus(1u)
    data object Busy : HelloStatus(2u)
    data class Unknown(val raw: UByte) : HelloStatus(raw)
    companion object { fun from(code: UByte) = when (code.toInt()) { 0 -> Ok; 1 -> VersionMismatch; 2 -> Busy; else -> Unknown(code) } }
}

sealed class ByeReason(val code: UByte) {
    data object Unspecified : ByeReason(0u)
    data object Shutdown : ByeReason(1u)
    data object UserStopped : ByeReason(2u)
    data object ProtocolError : ByeReason(3u)
    data class Unknown(val raw: UByte) : ByeReason(raw)
    companion object { fun from(code: UByte) = when (code.toInt()) { 0 -> Unspecified; 1 -> Shutdown; 2 -> UserStopped; 3 -> ProtocolError; else -> Unknown(code) } }
}

sealed class Codec(val code: UByte) {
    data object Opus : Codec(1u)
    data object PcmS16Le : Codec(2u)
    data class Unknown(val raw: UByte) : Codec(raw)
    companion object { fun from(code: UByte) = when (code.toInt()) { 1 -> Opus; 2 -> PcmS16Le; else -> Unknown(code) } }
}

sealed class ControlMessage(private val type: UByte) {
    data class Hello(val protoVersion: UShort, val role: Role, val name: String) : ControlMessage(1u)
    data class HelloAck(val status: HelloStatus, val protoVersion: UShort, val role: Role, val name: String) : ControlMessage(2u)
    data class Ping(val nonce: ULong) : ControlMessage(3u)
    data class Pong(val nonce: ULong, val echoTimestampUs: ULong) : ControlMessage(4u)
    data class Bye(val reason: ByeReason) : ControlMessage(5u)
    data class StreamConfig(val channel: Channel, val codec: Codec, val sampleRate: UInt, val channels: UByte, val frameUs: UShort) : ControlMessage(6u)
    data class StreamControl(val channel: Channel, val enable: Boolean) : ControlMessage(7u)
    data class AecMode(val mode: UByte) : ControlMessage(8u)
    data class AecStats(val mode: UByte, val erleCentiDb: Short, val delayMs: UShort) : ControlMessage(9u)
    data class Unknown(val msgType: UByte) : ControlMessage(msgType)

    fun encode(): ByteArray {
        val output = ByteBuffer.allocate(70).put(type.toByte())
        fun identity(version: UShort, role: Role, name: String) {
            val bytes = name.encodeToByteArray(throwOnInvalidSequence = true)
            require(bytes.size <= 64) { "NameTooLong" }
            output.putShort(version.toShort()).put(role.code.toByte()).put(bytes.size.toByte()).put(bytes)
        }
        when (this) {
            is Hello -> identity(protoVersion, role, name)
            is HelloAck -> { output.put(status.code.toByte()); identity(protoVersion, role, name) }
            is Ping -> output.putLong(nonce.toLong())
            is Pong -> output.putLong(nonce.toLong()).putLong(echoTimestampUs.toLong())
            is Bye -> output.put(reason.code.toByte())
            is StreamConfig -> output.put(channel.code.toByte()).put(codec.code.toByte()).putInt(sampleRate.toInt())
                .put(channels.toByte()).putShort(frameUs.toShort())
            is Unknown -> Unit
            is AecMode -> output.put(mode.toByte())
            is AecStats -> output.put(mode.toByte()).putShort(erleCentiDb).putShort(delayMs.toShort())
            is StreamControl -> output.put(channel.code.toByte()).put(if (enable) 1 else 0)
        }
        return output.array().copyOf(output.position())
    }

    companion object {
        fun decode(payload: ByteArray): ControlMessage {
            val input = ByteBuffer.wrap(payload)
            fun byte() = input.get().toUByte()
            fun name(): String {
                val size = byte().toInt()
                if (size > 64) throw ProtocolException(ProtocolException.Kind.Malformed)
                return ByteArray(size).also { input.get(it) }.decodeToString(throwOnInvalidSequence = true)
            }
            try {
                return when (val type = byte().toInt()) {
                    1 -> Hello(input.short.toUShort(), Role.from(byte()), name())
                    2 -> HelloAck(HelloStatus.from(byte()), input.short.toUShort(), Role.from(byte()), name())
                    3 -> Ping(input.long.toULong())
                    4 -> Pong(input.long.toULong(), input.long.toULong())
                    5 -> Bye(ByeReason.from(byte()))
                    6 -> StreamConfig(Channel.from(byte()), Codec.from(byte()), input.int.toUInt(), byte(), input.short.toUShort())
                    7 -> StreamControl(Channel.from(byte()), byte() != 0.toUByte())
                    8 -> AecMode(byte())
                    9 -> AecStats(byte(), input.short, input.short.toUShort())
                    else -> Unknown(type.toUByte())
                }
            } catch (_: BufferUnderflowException) { throw ProtocolException(ProtocolException.Kind.Malformed) }
            catch (_: CharacterCodingException) { throw ProtocolException(ProtocolException.Kind.Malformed) }
        }
    }
}
