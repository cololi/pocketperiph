package dev.pocketperiph.audio

import dev.pocketperiph.proto.*
import java.io.Closeable
import java.util.Locale
import kotlin.math.log10

const val SAMPLE_RATE = 48000
const val FRAME_SAMPLES = 480
const val FRAME_US = 10000

interface PcmSource : Closeable {
    fun platformAec(enabled: Boolean): Boolean = false
    fun read(samples: ShortArray): Long
    fun stop()
}

interface FrameEncoder : Closeable { fun encode(samples: ShortArray): ByteArray }

class MicStreamer(
    private val source: () -> PcmSource,
    private val encoder: () -> FrameEncoder,
    private val foreground: (Boolean) -> Unit = {},
    private val setPriority: () -> Unit = {},
    private val log: (String) -> Unit = {}
) {
    private inner class Capture {
        @Volatile var stopReason: String? = null
        var input: PcmSource? = null
        var promoted = false
        val lifecycle = Any()
        var finished = false
        lateinit var thread: Thread
    }
    private var active: Capture? = null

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
            if (capture.promoted) runCatching { foreground(false) }.onFailure { log("mic error=${it.message}") }
            log("mic state=OFF reason=${capture.stopReason ?: "error"}")
        }
    }

    private fun run(capture: Capture, config: (ControlMessage.StreamConfig) -> Unit, audio: (Frame) -> Unit, aec: AecSession?) {
        try {
            if (capture.stopReason != null) return
            setPriority()
            synchronized(capture.lifecycle) {
                if (capture.stopReason != null) return
                foreground(true)
                capture.promoted = true
            }
            source().use { input ->
                synchronized(capture) {
                    if (capture.stopReason != null) return
                    capture.input = input
                }
                try {
                    encoder().use { codec ->
                        if (capture.stopReason != null) return
                        config(ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, SAMPLE_RATE.toUInt(), 1u, FRAME_US.toUShort()))
                        log("mic state=ON")
                        val samples = ShortArray(FRAME_SAMPLES)
                        var seq = 0u
                        var squares = 0.0
                        var frames = 0
                        val process = aec?.capture(input)
                        while (capture.stopReason == null) {
                            val timestamp = input.read(samples)
                            if (capture.stopReason != null) break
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
                    }
                } finally { synchronized(capture) { capture.input = null } }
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
