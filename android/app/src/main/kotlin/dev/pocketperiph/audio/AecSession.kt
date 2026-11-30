package dev.pocketperiph.audio

import dev.pocketperiph.proto.ControlMessage

internal class AecSession(
    private val echo: EchoCanceller,
    private val outputMs: () -> Int,
    private val send: (ControlMessage.AecStats) -> Unit,
    private val log: (String) -> Unit,
    private val clockUs: () -> Long = { System.nanoTime() / 1000 }
) {
    @Volatile var mode = 1
        private set
    private var closed = false
    @Synchronized fun close() { closed = true; echo.close() }
    init { log("aec mode=1") }
    fun select(value: UByte) {
        if (value.toInt() in 0..3) { mode = value.toInt(); log("aec mode=$mode") }
    }
    fun capture(input: PcmSource, recorderMode: Int? = null): (ShortArray, Long) -> Unit {
        var applied = -1
        var effective = 0
        fun applyMode(current: Int) {
            if (applied == current) return
            effective = if ((current == 1 || current == 3) && echo is NoEchoCanceller) 0 else current
            if (applied == -1 || applied == 2 || current == 2) {
                if (!input.platformAec(current == 2) && current == 2) {
                    effective = 0
                    log("aec error=platform unavailable")
                }
            }
            if (current == 1 || current == 3) echo.configure(current == 1, current == 1)
            applied = current
        }
        synchronized(this) { if (!closed) applyMode(recorderMode ?: mode) }
        var lastReport = clockUs()
        var lastLog = lastReport
        var hint = 0
        return { frame, timestamp -> synchronized(this) {
            if (closed) return@synchronized
            val current = mode
            if (recorderMode != null && (current == 2) != (recorderMode == 2)) return@synchronized
            applyMode(current)
            val now = clockUs()
            val due = now - lastReport >= 1_000_000
            if (hint == 0 || due) hint = (outputMs() + (now - timestamp).coerceAtLeast(0) / 1000 + 5).coerceIn(10, 500).toInt()
            val software = current == 1 || current == 3
            if (software) echo.capture(frame, hint)
            if (due) {
                val erle = if (software) echo.erleCentiDb() else null
                val delay = ((if (software) echo.estimatedDelayMs() else null) ?: hint).coerceIn(0, 65535)
                send(ControlMessage.AecStats(effective.toUByte(), erle?.coerceIn(-32767, 32767)?.toShort() ?: Short.MIN_VALUE, delay.toUShort()))
                lastReport = now
                if (now - lastLog >= 5_000_000) {
                    log("aec erle_db=${erle?.let { it / 100.0 } ?: "unknown"} delay_ms=$delay")
                    lastLog = now
                }
            }
        } }
    }
}
