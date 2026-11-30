package dev.pocketperiph.audio

/**
 * Acoustic echo canceller interface (owned by the lead; do not change without approval).
 *
 * All frames are 480 mono 16-bit samples at 48 kHz (10 ms).
 * `render` and `capture` are called from different threads (playback and mic threads);
 * implementations must be safe for that, and neither call may block for more than ~1 ms.
 */
interface EchoCanceller : AutoCloseable {
    /** Far-end reference: exactly the samples just written to the AudioTrack, in order. */
    fun render(frame: ShortArray)

    /**
     * Near-end mic frame, processed in place.
     * [delayHintMs] is the estimated time from a sample being written to the AudioTrack
     * until it reaches the AudioRecord (output latency + acoustic path + input latency).
     */
    fun capture(frame: ShortArray, delayHintMs: Int)

    /** Apply AEC_MODE 1 (full) or 3 (AEC only). Modes 0 and 2 never reach this object. */
    fun configure(noiseSuppression: Boolean, gainControl: Boolean)

    /** Echo return loss enhancement in hundredths of a dB, or null when unknown / not converged. */
    fun erleCentiDb(): Int?

    /** Delay the canceller currently estimates, in ms, or null. */
    fun estimatedDelayMs(): Int?
}

/** Pass-through used when AEC is off and in unit tests. */
class NoEchoCanceller : EchoCanceller {
    override fun render(frame: ShortArray) {}
    override fun capture(frame: ShortArray, delayHintMs: Int) {}
    override fun configure(noiseSuppression: Boolean, gainControl: Boolean) {}
    override fun erleCentiDb(): Int? = null
    override fun estimatedDelayMs(): Int? = null
    override fun close() {}
}
