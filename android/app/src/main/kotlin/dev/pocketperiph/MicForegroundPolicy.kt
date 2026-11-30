package dev.pocketperiph

internal class MicForegroundPolicy(
    private val supportsMicType: Boolean,
    private val hasPermission: () -> Boolean,
    private val request: (Boolean) -> Unit,
    private val log: (String) -> Unit,
    private val nowMs: () -> Long = { System.nanoTime() / 1_000_000 }
) {
    private var holdsMic = false
    private var micReadyMs = 0L
    private var lateFailure: String? = null

    private fun applyTypes(mic: Boolean) {
        request(mic)
        holdsMic = mic
        if (mic) micReadyMs = nowMs() + 500
        log(if (mic) "fgs types=connectedDevice|microphone" else "fgs types=connectedDevice")
    }

    @Synchronized fun start() {
        if (holdsMic) return
        if (supportsMicType && hasPermission()) {
            try { applyTypes(true); return }
            catch (error: RuntimeException) { log("fgs error=${error.message}") }
        }
        applyTypes(false)
    }

    @Synchronized fun requireMic(): Long {
        check(hasPermission()) { "permission" }
        if (!supportsMicType) return 0
        if (holdsMic) return (micReadyMs - nowMs()).coerceAtLeast(0)
        lateFailure?.let { error(it) }
        try { applyTypes(true) }
        catch (cause: RuntimeException) {
            val message = "fgs-type: ${cause.message}"
            lateFailure = message
            throw IllegalStateException(message, cause)
        }
        return (micReadyMs - nowMs()).coerceAtLeast(0)
    }
}
