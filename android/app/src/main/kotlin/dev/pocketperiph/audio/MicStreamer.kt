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
    fun readStats(): String = ""
    fun clientSilenced(): Boolean? = null
    fun platformAec(enabled: Boolean): Boolean = false
    fun read(samples: ShortArray): Long
    fun stop()
}

interface FrameEncoder : Closeable { fun encode(samples: ShortArray): ByteArray }

internal class SilenceEpisode(private val notify: (Boolean) -> Unit) {
    private var since: Long? = null
    private var notified = false
    fun silenced(nowMs: Long) {
        val start = since ?: nowMs.also { since = it }
        if (!notified && nowMs - start > 3000) { notified = true; notify(true) }
    }
    fun clear() {
        since = null
        if (notified) { notified = false; notify(false) }
    }
}

class MicStreamer(
    private val source: (Int) -> PcmSource,
    private val encoder: () -> FrameEncoder,
    private val setPriority: () -> Unit = {},
    private val log: (String) -> Unit = {},
    private val startDelayMs: () -> Long = { 0 },
    private val waitMs: (CountDownLatch, Long) -> Unit = { stopped, delay -> stopped.await(delay, TimeUnit.MILLISECONDS) },
    private val recoveryNotice: (Boolean) -> Unit = {}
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

    private inline fun Capture.withInput(mode: Int, block: (PcmSource) -> Unit) {
        val opened = try { source(mode) } catch (error: Exception) {
            log("mic error=${error.message ?: error.javaClass.simpleName}")
            return
        }
        opened.use { current ->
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
        val episode = SilenceEpisode(recoveryNotice)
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
                var lastReport = System.nanoTime()
                var lastTimestamp = Long.MIN_VALUE
                while (capture.stopReason == null) {
                    val guard = startDelayMs()
                    if (guard > 0) waitMs(capture.stopped, guard)
                    if (capture.stopReason != null) return
                    val mode = aec?.mode ?: 1
                    fun switched() = aec != null && (aec.mode == 2) != (mode == 2)
                    capture.withInput(mode) { input ->
                        var silenced = input.clientSilenced()
                        if (!configured) {
                            config(ControlMessage.StreamConfig(Channel.MicUp, Codec.Opus, SAMPLE_RATE.toUInt(), 1u, FRAME_US.toUShort()))
                            log("mic state=ON")
                            configured = true
                        }
                        val process = aec?.capture(input, mode)
                        var first = true
                        var zeroFrames = 0
                        var sinceCheck = 0
                        while (capture.stopReason == null && silenced != true && !switched()) {
                            val timestamp = maxOf(lastTimestamp + 1, input.read(samples))
                            val readEnd = System.nanoTime()
                            if (capture.stopReason != null) return
                            if (switched()) break
                            zeroFrames = if (samples.all { it == 0.toShort() }) minOf(100, zeroFrames + 1) else 0
                            if (++sinceCheck == 100 || (zeroFrames == 100 && silenced == null)) {
                                silenced = input.clientSilenced()
                                sinceCheck = 0
                                if (silenced == true || (silenced == null && zeroFrames == 100)) break
                            }
                            if (retries > 0 && (silenced == false || zeroFrames == 0)) {
                                log("mic recovered after $retries retries")
                                episode.clear()
                                retries = 0
                                backoff = 250
                            }
                            process?.invoke(samples, timestamp)
                            val encodeStart = System.nanoTime()
                            val packet = codec.encode(samples)
                            val encoded = System.nanoTime()
                            if (capture.stopReason != null) break
                            if (first && lastTimestamp != Long.MIN_VALUE) {
                                seq += (((timestamp - lastTimestamp + FRAME_US / 2) / FRAME_US - 1).coerceAtLeast(0)).toUInt()
                            }
                            first = false
                            audio(Frame(Channel.MicUp, seq++, timestamp.toULong(), packet))
                            lastTimestamp = timestamp
                            if (encoded - lastReport >= 5_000_000_000L) {
                                log("latency mic read_frames=${samples.size} ${input.readStats()} process_us=${(encodeStart - readEnd) / 1000} encode_us=${(encoded - encodeStart) / 1000}")
                                lastReport = encoded
                            }
                            for (sample in samples) squares += (sample.toInt() * sample.toInt()).toDouble()
                            if (++frames == 500) {
                                val power = squares / (frames * FRAME_SAMPLES) / (32768.0 * 32768.0)
                                log("mic level dbfs=${String.format(Locale.ROOT, "%.1f", 10 * log10(power))} frames=$frames")
                                squares = 0.0
                                frames = 0
                            }
                        }
                        if (capture.stopReason != null) return
                        if (!switched()) {
                            log("mic warning=silenced")
                            episode.silenced(System.nanoTime() / 1_000_000)
                        }
                        synchronized(capture) {
                            if (capture.stopReason == null) input.stop()
                            capture.input = null
                        }
                    }
                    if (switched()) continue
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
            episode.clear()
            finish(capture)
        }
    }
}
