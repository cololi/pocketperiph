package dev.pocketperiph.audio

import android.annotation.SuppressLint
import android.media.*
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect

class AndroidPcmSource @SuppressLint("MissingPermission") constructor() : PcmSource {
    private val record: AudioRecord
    private val timestamp = AudioTimestamp()
    private var effect: AcousticEchoCanceler? = null
    private var position = 0L
    private var previousUs: Long? = null
    private val backlog: ShortArray
    private var buffered = 0
    private var cursor = 0
    private var readReturnUs = 0L
    @Volatile private var stopping = false

    init {
        val mono = AudioFormat.CHANNEL_IN_MONO
        val pcm = AudioFormat.ENCODING_PCM_16BIT
        val minimum = AudioRecord.getMinBufferSize(SAMPLE_RATE, mono, pcm)
        check(minimum > 0) { "AudioRecord buffer: $minimum" }
        record = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, SAMPLE_RATE, mono, pcm,
            maxOf(minimum, 4 * FRAME_SAMPLES * Short.SIZE_BYTES))
        try {
            check(record.state == AudioRecord.STATE_INITIALIZED) { "AudioRecord init" }
            backlog = ShortArray(record.bufferSizeInFrames)
            record.startRecording()
            check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "AudioRecord start" }
        } catch (error: Exception) { record.release(); throw error }
    }

    private fun readRecord(samples: ShortArray, offset: Int, size: Int, mode: Int): Int {
        check(!stopping) { "capture stopped" }
        val count = record.read(samples, offset, size, mode)
        readReturnUs = System.nanoTime() / 1000
        check(!stopping) { "capture stopped" }
        check(count > 0 || (count == 0 && mode == AudioRecord.READ_NON_BLOCKING)) { "AudioRecord read: $count" }
        return count
    }

    override fun read(samples: ShortArray): Long {
        check(!stopping) { "capture stopped" }
        var offset = 0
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
        if (hardwareUs == null && buffered == 0) {
            buffered = readRecord(backlog, 0, backlog.size, AudioRecord.READ_NON_BLOCKING)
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
