package dev.pocketperiph.audio

import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

class WebRtcEchoCanceller : EchoCanceller {
    private companion object {
        init { System.loadLibrary("pocketperiph_aec") }
    }

    private val lifetime = ReentrantReadWriteLock()
    private var handle = create().also { check(it != 0L) { "APM initialization failed" } }

    override fun render(frame: ShortArray) = processFrame(frame, -1)
    override fun capture(frame: ShortArray, delayHintMs: Int) = processFrame(frame, delayHintMs.coerceIn(0, 500))

    private fun processFrame(frame: ShortArray, delay: Int) {
        require(frame.size == 480)
        val guard = lifetime.readLock()
        if (!guard.tryLock()) return
        try {
            if (handle != 0L) {
                val result = process(handle, frame, delay)
                check(result == 0) { "APM processing failed: $result" }
            }
        } finally {
            guard.unlock()
        }
    }

    override fun configure(noiseSuppression: Boolean, gainControl: Boolean) = lifetime.read {
        if (handle != 0L) apply(handle, noiseSuppression, gainControl)
    }

    private fun statistic(erle: Boolean): Int? = lifetime.read {
        if (handle == 0L) null else stat(handle, erle).takeUnless { it == Int.MIN_VALUE }
    }

    override fun erleCentiDb() = statistic(true)
    override fun estimatedDelayMs() = statistic(false)

    override fun close() = lifetime.write {
        if (handle != 0L) destroy(handle)
        handle = 0
    }

    private external fun create(): Long
    private external fun destroy(address: Long)
    private external fun process(address: Long, samples: ShortArray, delay: Int): Int
    private external fun apply(address: Long, ns: Boolean, agc: Boolean)
    private external fun stat(address: Long, erle: Boolean): Int
}
