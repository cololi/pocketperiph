package dev.pocketperiph

internal class MicForegroundPolicy(
    private val supportsMicType: Boolean,
    private val hasPermission: () -> Boolean,
    private val request: (Boolean) -> Unit,
    private val log: (String) -> Unit
) {
    private var holdsMic = false
    private var lateFailure: String? = null

    private fun applyTypes(mic: Boolean) {
        request(mic)
        holdsMic = mic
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

    @Synchronized fun requireMic() {
        check(hasPermission()) { "permission" }
        if (!supportsMicType || holdsMic) return
        lateFailure?.let { error(it) }
        try { applyTypes(true) }
        catch (cause: RuntimeException) {
            val message = "fgs-type: ${cause.message}"
            lateFailure = message
            throw IllegalStateException(message, cause)
        }
    }
}
