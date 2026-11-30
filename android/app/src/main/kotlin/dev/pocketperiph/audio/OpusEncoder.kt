package dev.pocketperiph.audio

class OpusEncoder : FrameEncoder {
    companion object { init { System.loadLibrary("pocketperiph_opus") } }
    private external fun create(): Long
    private external fun packet(handle: Long, samples: ShortArray): ByteArray
    private external fun destroy(handle: Long)
    private var handle = create()
    override fun encode(samples: ShortArray): ByteArray {
        require(samples.size == FRAME_SAMPLES)
        check(handle != 0L)
        return packet(handle, samples)
    }
    override fun close() {
        if (handle != 0L) destroy(handle)
        handle = 0
    }
}
