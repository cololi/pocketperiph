package dev.pocketperiph.proto

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.io.File
import org.testng.Assert.*
import org.testng.annotations.Test

class ProtocolTest {
    private fun String.bytes() = replace(" ", "").chunked(2).map { it.toInt(16).toByte() }.toByteArray()
    private fun JsonObject.text(key: String) = get(key).asString
    private fun JsonObject.byte(key: String) = text(key).toUByte()
    private fun JsonObject.short(key: String) = text(key).toUShort()
    private fun JsonObject.frameBytes() = (text("hex") + (get("hex_rest")?.asString ?: "")).bytes()
    private fun JsonObject.message(): ControlMessage = when (text("type")) {
        "hello" -> ControlMessage.Hello(short("proto_version"), Role.from(byte("role")), text("name"))
        "hello_ack" -> ControlMessage.HelloAck(HelloStatus.from(byte("status")), short("proto_version"), Role.from(byte("role")), text("name"))
        "ping" -> ControlMessage.Ping(text("nonce").toULong(16))
        "pong" -> ControlMessage.Pong(text("nonce").toULong(16), text("echo_timestamp_us").toULong())
        "bye" -> ControlMessage.Bye(ByeReason.from(byte("reason")))
        "stream_config" -> ControlMessage.StreamConfig(Channel.from(byte("channel")), Codec.from(byte("codec")), text("sample_rate").toUInt(), byte("channels"), short("frame_us"))
        "unknown" -> ControlMessage.Unknown(byte("msg_type"))
        "aec_mode" -> ControlMessage.AecMode(byte("mode"))
        "aec_stats" -> ControlMessage.AecStats(byte("mode"), text("erle_centi_db").toShort(), short("delay_ms"))
        "stream_control" -> ControlMessage.StreamControl(Channel.from(byte("channel")), get("enable").asBoolean)
        else -> error("unhandled vector: $this")
    }

    @Test fun sharedVectors() {
        val vectors = File(checkNotNull(System.getProperty("protocol.vectors"))).reader().use { JsonParser.parseReader(it).asJsonObject }
        for (entry in vectors["valid"].asJsonArray) {
            val vector = entry.asJsonObject
            val label = vector.text("name")
            val bytes = vector.frameBytes()
            val frames = mutableListOf<Frame>()
            FrameDecoder().feed(bytes, receive = frames::add)
            val frame = frames.single()
            val fields = vector.getAsJsonObject("frame")
            assertEquals(frame.channel.code, fields.byte("channel"), label)
            assertEquals(frame.seq, fields.text("seq").toUInt(), label)
            assertEquals(frame.timestampUs, fields.text("timestamp_us").toULong(), label)
            val payload = if (vector.has("control")) {
                val message = ControlMessage.decode(frame.payload)
                assertEquals(message, vector.getAsJsonObject("control").message(), label)
                if (message is ControlMessage.Unknown) continue
                message.encode()
            } else {
                assertEquals(frame.payload, vector.text("payload_hex").bytes(), label)
                frame.payload
            }
            assertEquals(frame.copy(payload = payload).encode(), bytes, label)
        }
        for (entry in vectors["invalid"].asJsonArray) {
            val vector = entry.asJsonObject
            val error = expectThrows(ProtocolException::class.java) {
                FrameDecoder().feed(vector.frameBytes()) { ControlMessage.decode(it.payload) }
            }
            assertEquals(error.kind.name, vector.text("error"), vector.text("name"))
        }
    }

    @Test fun splitAndPackedFrames() {
        val payloads = listOf(ByteArray(0), byteArrayOf(1), ByteArray(4096) { it.toByte() })
        val bytes = payloads.map { Frame(Channel.Unknown(250u), UInt.MAX_VALUE, ULong.MAX_VALUE, it).encode() }.reduce(ByteArray::plus)
        for (split in listOf(false, true)) {
            val decoder = FrameDecoder()
            val frames = mutableListOf<Frame>()
            if (split) for (byte in bytes) decoder.feed(byteArrayOf(byte), receive = frames::add)
            else decoder.feed(bytes, receive = frames::add)
            assertEquals(frames.size, payloads.size)
            frames.forEachIndexed { index, frame ->
                assertEquals(frame.payload, payloads[index]); assertEquals(frame.channel, Channel.Unknown(250u))
                assertEquals(frame.seq, UInt.MAX_VALUE); assertEquals(frame.timestampUs, ULong.MAX_VALUE)
            }
        }
    }

    @Test fun controlBoundaries() {
        val enabled = ControlMessage.decode(byteArrayOf(7, 1, -1))
        assertEquals(enabled, ControlMessage.StreamControl(Channel.MicUp, true))
        assertEquals(enabled.encode(), byteArrayOf(7, 1, 1))
        assertEquals(ControlMessage.decode(byteArrayOf(7, 1, 0)), ControlMessage.StreamControl(Channel.MicUp, false))
        val name = "é".repeat(32)
        val hello = ControlMessage.HelloAck(HelloStatus.Unknown(250u), 65535u, Role.Unknown(245u), name)
        assertEquals(ControlMessage.decode(hello.encode() + byteArrayOf(-1)), hello)
        expectThrows(IllegalArgumentException::class.java) { hello.copy(name = name + "a").encode() }
        val tooLong = hello.encode() + byteArrayOf(0)
        tooLong[5] = 65
        assertEquals(expectThrows(ProtocolException::class.java) { ControlMessage.decode(tooLong) }.kind, ProtocolException.Kind.Malformed)
        for (message in listOf(hello, ControlMessage.Pong(ULong.MAX_VALUE, ULong.MAX_VALUE), ControlMessage.Bye(ByeReason.Unknown(251u)),
            ControlMessage.StreamConfig(Channel.Unknown(252u), Codec.Unknown(200u), UInt.MAX_VALUE, 255u, 65535u))) {
            val bytes = message.encode()
            assertEquals(ControlMessage.decode(bytes), message)
            for (size in bytes.indices) assertEquals(expectThrows(ProtocolException::class.java) {
                ControlMessage.decode(bytes.copyOf(size))
            }.kind, ProtocolException.Kind.Malformed)
        }
    }
}
