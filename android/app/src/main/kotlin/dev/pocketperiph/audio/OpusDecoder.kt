package dev.pocketperiph.audio

import java.io.Closeable

interface SpeakerDecoder : Closeable {
    fun decode(packet: ByteArray): ShortArray
    fun decodeFec(nextPacket: ByteArray): ShortArray
    fun plc(): ShortArray
}

class OpusDecoder : SpeakerDecoder {
    companion object { init { System.loadLibrary("pocketperiph_opus") } }
    private external fun create(): Long
    private external fun unpack(handle: Long, packet: ByteArray?, fec: Boolean): ShortArray
    private external fun destroy(handle: Long)
    private var handle = create()
    private fun frame(packet: ByteArray?, fec: Boolean): ShortArray {
        check(handle != 0L)
        return unpack(handle, packet, fec)
    }
    override fun decode(packet: ByteArray) = frame(packet, false)
    override fun decodeFec(nextPacket: ByteArray) = frame(nextPacket, true)
    override fun plc() = frame(null, false)
    override fun close() {
        if (handle != 0L) destroy(handle)
        handle = 0
    }
}
