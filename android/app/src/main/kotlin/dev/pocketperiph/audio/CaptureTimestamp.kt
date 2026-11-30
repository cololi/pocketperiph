package dev.pocketperiph.audio

internal fun captureTimestampUs(previousUs: Long?, readReturnUs: Long, bufferedSamples: Int, hardwareUs: Long?): Long {
    val target = hardwareUs ?: (readReturnUs - FRAME_US - bufferedSamples * 1_000_000L / SAMPLE_RATE)
    if (previousUs == null) return target
    val expected = previousUs + FRAME_US
    return target.coerceIn(expected - 1000, expected + 1000)
}
