package dev.pocketperiph.audio

import dev.pocketperiph.proto.*
import java.io.Closeable
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.log10

const val SAMPLE_RATE = 48000
const val FRAME_SAMPLES = 480
const val FRAME_US = 10000

interface PcmSource : Closeable {
    fun clientSilenced(): Boolean? = null
    fun platformAec(enabled: Boolean): Boolean = false
    fun read(samples: ShortArray): Long
    fun stop()
}

interface FrameEncoder : Closeable { fun encode(samples: ShortArray): ByteArray }

class MicStreamer(
    private val source: () -> PcmSource,
    private val encoder: () -> FrameEncoder,
    private val setPriority: () -> Unit = {},
    private val log: (String) -> Unit = {},
    private val startDelayMs: () -> Long = { 0 },
    private val waitMs: (CountDownLatch, Long) -> Unit = { stopped, delay -> stopped.await(delay, TimeUnit.MILLISECONDS) }
) {
    private inner class Capture {
        @Volatile var stopReason: String? = null
        var input: PcmSource? = null
        val stopped = CountDownLatch(1)
        val lifecycle = Any()
        var finished = false
        lateinit var thread: Thread
    }
    private var active: Capture? = null

    private inline fun Capture.withInput(block: (PcmSource) -> Unit) {
        source().use { current ->
            synchronized(this) {
                if (stopReason != null) return
                input = current
            }
            try { block(current) } finally { synchronized(this) { input = null } }
        }
    }

    internal @Synchronized fun enable(config: (ControlMessage.StreamConfig) -> Unit, audio: (Frame) -> Unit, aec: AecSession? = null) {
        if (active?.thread?.isAlive == true) return
        val capture = Capture()
        active = capture
        capture.thread = Thread({ run(capture, config, audio, aec) }, "PocketPeriph-mic").apply { isDaemon = true }
        capture.thread.start()
    }

    @Synchronized fun stop(reason: String) {
        val capture = active ?: return
        capture.stopReason = reason
        capture.stopped.countDown()
        if (capture.thread.isAlive) {
            Thread({
                synchronized(capture) {
                    runCatching { capture.input?.stop() }.onFailure { log("mic error=${it.message}") }
                }
            }, "PocketPeriph-mic-stop").apply { isDaemon = true; start() }
            capture.thread.join(1000)
            if (capture.thread.isAlive) {
                log("mic error=stop timeout")
                finish(capture)
            }
        }
        active = null
    }

    private fun finish(capture: Capture) = synchronized(capture.lifecycle) {
        if (!capture.finished) {
            capture.finished = true
            log("mic state=OFF reason=${capture.stopReason ?: "error"}")
        }
    }

    private fun run(capture: Capture, config: (ControlMessage.StreamConfig) -> Unit, audio: (Frame) -> Unit, aec: AecSession?) {
        try {
            if (capture.stopReason != null) return
            setPriority()
            if (capture.stopReason != null) return
            encoder().use { codec ->
                val samples = ShortArray(FRAME_SAMPLES)
                var seq = 0u
                var squares = 0.0
                var frames = 0
                var configured = false
                var retries = 0
                var backoff = 250L
                while (capture.stopReason == null) {
                    val guard = startDelayMs()
                    if (guard > 0) waitMs(capture.stopped, guard)
                    if (capture.stopReason != null) return
                    capture.withInput { input ->
                        var silenced = input.clientSilenced()
                        if (!configured) {
                            config(ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, SAMPLE_RATE.toUInt(), 1u, FRAME_US.toUShort()))
                            log("mic state=ON")
                            configured = true
                        }
                        val process = aec?.capture(input)
                        var zeroFrames = 0
                        var sinceCheck = 0
                        while (capture.stopReason == null && silenced != true) {
                            val timestamp = input.read(samples)
                            if (capture.stopReason != null) return
                            zeroFrames = if (samples.all { it == 0.toShort() }) minOf(100, zeroFrames + 1) else 0
                            if (++sinceCheck == 100 || (zeroFrames == 100 && silenced == null)) {
                                silenced = input.clientSilenced()
                                sinceCheck = 0
                                if (silenced == true || (silenced == null && zeroFrames == 100)) break
                            }
                            if (retries > 0 && (silenced == false || zeroFrames == 0)) {
                                log("mic recovered after $retries retries")
                                retries = 0
                                backoff = 250
                            }
                            process?.invoke(samples, timestamp)
                            val packet = codec.encode(samples)
                            if (capture.stopReason != null) break
                            audio(Frame(Channel.MicUp, seq++, timestamp.toULong(), packet))
                            for (sample in samples) squares += (sample.toInt() * sample.toInt()).toDouble()
                            if (++frames == 500) {
                                val power = squares / (frames * FRAME_SAMPLES) / (32768.0 * 32768.0)
                                log("mic level dbfs=${String.format(Locale.ROOT, "%.1f", 10 * log10(power))} frames=$frames")
                                squares = 0.0
                                frames = 0
                            }
                        }
                        if (capture.stopReason != null) return
                        log("mic warning=silenced")
                        synchronized(capture) {
                            if (capture.stopReason == null) input.stop()
                            capture.input = null
                        }
                    }
                    retries++
                    waitMs(capture.stopped, backoff)
                    backoff = minOf(2000, backoff * 2)
                }
            }
        } catch (error: Exception) {
            if (capture.stopReason == null) log("mic error=${error.message ?: error.javaClass.simpleName}")
        } catch (error: LinkageError) {
            log("mic error=${error.message}")
        } finally {
            finish(capture)
        }
    }
}
