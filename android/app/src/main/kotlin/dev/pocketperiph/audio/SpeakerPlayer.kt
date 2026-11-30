package dev.pocketperiph.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTimestamp
import android.media.AudioTrack
import java.io.Closeable
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

interface SpeakerOutput : Closeable {
    fun write(frame: ShortArray)
    fun latencyMs(): Int
    fun interruptWrite()
}

class AndroidSpeakerOutput : SpeakerOutput {
    private val format = AudioFormat.Builder().setSampleRate(SAMPLE_RATE)
        .setEncoding(AudioFormat.ENCODING_PCM_16BIT).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build()
    private val track = AudioTrack.Builder().setAudioFormat(format)
        .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setTransferMode(AudioTrack.MODE_STREAM).setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
        .setBufferSizeInBytes(maxOf(3 * FRAME_SAMPLES * Short.SIZE_BYTES,
            AudioTrack.getMinBufferSize(SAMPLE_RATE, format.channelMask, format.encoding))).build()
    private val timestamp = AudioTimestamp()
    private var written = 0L
    @Volatile private var stopping = false
    init { try { track.play() } catch (error: RuntimeException) { track.release(); throw error } }
    override fun write(frame: ShortArray) {
        var offset = 0
        while (offset < frame.size && !stopping) {
            val count = track.write(frame, offset, frame.size - offset, AudioTrack.WRITE_BLOCKING)
            check(count > 0) { "AudioTrack write: $count" }
            offset += count
            written += count
        }
    }
    override fun latencyMs(): Int {
        val queued = if (track.getTimestamp(timestamp)) {
            val pending = (written - timestamp.framePosition).toInt().toLong()
            pending - (System.nanoTime() - timestamp.nanoTime) * SAMPLE_RATE / 1_000_000_000
        } else track.bufferSizeInFrames.toLong()
        return (queued * 1000 / SAMPLE_RATE).coerceIn(0, 500).toInt()
    }
    override fun interruptWrite() { stopping = true; track.pause(); track.flush() }
    override fun close() = track.release()
}

internal class SpeakerPlayer(
    private val echo: EchoCanceller,
    private val decoder: () -> SpeakerDecoder,
    private val output: () -> SpeakerOutput,
    private val priority: () -> Unit,
    private val log: (String) -> Unit
) : Closeable {
    val jitter = SpeakerJitter()
    @Volatile private var stopped = false
    @Volatile var latencyMs = 0
        private set
    private var active: SpeakerOutput? = null
    private val shutdown = CountDownLatch(1)
    private val worker = Thread(::run, "PocketPeriph-speaker").apply { isDaemon = true }
    fun start() = worker.start()
    private fun run() {
        try {
            runCatching { priority() }.onFailure { log("speaker error=${it.message}") }
            decoder().use { codec ->
                val silence = ShortArray(FRAME_SAMPLES)
                var stats = System.nanoTime()
                var retryMs = 100L
                while (!stopped) {
                    try {
                        output().use { sink ->
                            synchronized(this) { if (stopped) return; active = sink }
                            try {
                                log("speaker state=ON")
                                var measurement = System.nanoTime()
                                latencyMs = sink.latencyMs()
                                while (!stopped) {
                                    val frame = when (val next = jitter.tick()) {
                                        is Playout.Packet -> if (next.fec) codec.decodeFec(next.bytes) else codec.decode(next.bytes)
                                        Playout.Plc -> codec.plc()
                                        Playout.Silence -> silence
                                    }
                                    echo.render(frame)
                                    sink.write(frame)
                                    retryMs = 100L
                                    val now = System.nanoTime()
                                    if (now - measurement >= 1_000_000_000) { latencyMs = sink.latencyMs(); measurement = now }
                                    if (now - stats >= 5_000_000_000) { log(jitter.stats()); stats = now }
                                }
                            } finally { synchronized(this) { active = null }; latencyMs = 0 }
                        }
                    } catch (error: Exception) {
                        if (stopped) return
                        log("speaker error=${error.message ?: error.javaClass.simpleName}")
                        if (shutdown.await(retryMs, TimeUnit.MILLISECONDS)) return
                        retryMs = minOf(2000L, retryMs * 2)
                    }
                }
            }
        } catch (error: Exception) { if (!stopped) log("speaker error=${error.message}") }
        catch (error: LinkageError) { log("speaker error=${error.message}") }
        finally { log("speaker state=OFF") }
    }
    override fun close() {
        synchronized(this) {
            stopped = true
            shutdown.countDown()
            runCatching { active?.interruptWrite() }.onFailure { log("speaker error=${it.message}") }
        }
        worker.join()
    }
}
