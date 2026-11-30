package dev.pocketperiph.audio

import android.annotation.SuppressLint
import android.media.*
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect

internal fun captureSource(mode: Int, raw: Boolean) = when {
    mode == 2 -> MediaRecorder.AudioSource.VOICE_COMMUNICATION
    raw -> MediaRecorder.AudioSource.UNPROCESSED
    else -> MediaRecorder.AudioSource.VOICE_RECOGNITION
}

class AndroidPcmSource @SuppressLint("MissingPermission") constructor(mode: Int, manager: AudioManager, log: (String) -> Unit) : PcmSource {
    private val record: AudioRecord
    private val timestamp = AudioTimestamp()
    private var effect: AcousticEchoCanceler? = null
    private var position = 0L
    private var previousUs: Long? = null
    private val backlog: ShortArray
    private var buffered = 0
    private var cursor = 0
    private var readReturnUs = 0L
    private var captureUs: Long? = null
    private var blockingUs = 0L
    override fun readStats() = "capture_read_us=${captureUs ?: "unknown"} read_us=$blockingUs"
    @Volatile private var stopping = false

    init {
        val mono = AudioFormat.CHANNEL_IN_MONO
        val pcm = AudioFormat.ENCODING_PCM_16BIT
        val minimum = AudioRecord.getMinBufferSize(SAMPLE_RATE, mono, pcm)
        check(minimum > 0) { "AudioRecord buffer: $minimum" }
        fun open(source: Int): AudioRecord {
            val candidate = AudioRecord(source, SAMPLE_RATE, mono, pcm, maxOf(minimum, 4 * FRAME_SAMPLES * Short.SIZE_BYTES))
            try {
                check(candidate.state == AudioRecord.STATE_INITIALIZED) { "AudioRecord init" }
                candidate.startRecording()
                check(candidate.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "AudioRecord start" }
            } catch (error: Exception) { candidate.release(); throw error }
            log("mic source=" + when (source) {
                MediaRecorder.AudioSource.VOICE_COMMUNICATION -> "VOICE_COMMUNICATION"
                MediaRecorder.AudioSource.UNPROCESSED -> "UNPROCESSED"
                else -> "VOICE_RECOGNITION"
            })
            return candidate
        }
        val source = captureSource(mode, manager.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED) == "true")
        record = try { open(source) } catch (error: RuntimeException) {
            if (source != MediaRecorder.AudioSource.UNPROCESSED) throw error
            log("mic warning=UNPROCESSED unavailable: ${error.message}")
            open(MediaRecorder.AudioSource.VOICE_RECOGNITION)
        }
        backlog = ShortArray(record.bufferSizeInFrames)
    }

    private fun readRecord(samples: ShortArray, offset: Int, size: Int, mode: Int): Int {
        check(!stopping) { "capture stopped" }
        val started = System.nanoTime() / 1000
        val count = record.read(samples, offset, size, mode)
        readReturnUs = System.nanoTime() / 1000
        if (mode == AudioRecord.READ_BLOCKING) blockingUs += readReturnUs - started
        check(!stopping) { "capture stopped" }
        check(count > 0 || (count == 0 && mode == AudioRecord.READ_NON_BLOCKING)) { "AudioRecord read: $count" }
        return count
    }

    override fun read(samples: ShortArray): Long {
        check(!stopping) { "capture stopped" }
        var offset = 0
        blockingUs = 0
        if (buffered > 0) {
            offset = minOf(buffered, samples.size)
            backlog.copyInto(samples, 0, cursor, cursor + offset)
            cursor += offset
            buffered -= offset
        }
        while (offset < samples.size) {
            offset += readRecord(samples, offset, samples.size - offset, AudioRecord.READ_BLOCKING)
        }
        val hardwareUs = if (record.getTimestamp(timestamp, AudioTimestamp.TIMEBASE_MONOTONIC) == AudioRecord.SUCCESS) {
            timestamp.nanoTime / 1000 + (position - timestamp.framePosition) * 1_000_000 / SAMPLE_RATE
        } else null
        captureUs = hardwareUs?.let { System.nanoTime() / 1000 - it }
        if (hardwareUs == null && buffered == 0) {
            while (buffered < backlog.size) {
                val count = readRecord(backlog, buffered, minOf(FRAME_SAMPLES, backlog.size - buffered), AudioRecord.READ_NON_BLOCKING)
                if (count == 0) break
                buffered += count
            }
            cursor = 0
        }
        position += samples.size
        return captureTimestampUs(previousUs, readReturnUs, buffered, hardwareUs).also { previousUs = it }
    }
    override fun clientSilenced() = record.activeRecordingConfiguration?.isClientSilenced

    override fun stop() {
        stopping = true
        record.stop()
    }
    override fun platformAec(enabled: Boolean): Boolean {
        if (!AcousticEchoCanceler.isAvailable()) return false
        return try {
            val control = effect ?: AcousticEchoCanceler.create(record.audioSessionId)?.also { effect = it } ?: return false
            control.setEnabled(enabled) == AudioEffect.SUCCESS
        } catch (_: RuntimeException) { false }
    }
    override fun close() { try { effect?.release() } finally { record.release() } }
}
