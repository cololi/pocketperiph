package dev.pocketperiph

internal class WifiAudioLock(private val lowLatency: Lock, private val highPerf: Lock,
                            private val log: (String) -> Unit) {
    class Lock(val held: () -> Boolean, val acquire: () -> Unit, val release: () -> Unit)

    @Synchronized
    fun setActive(wifi: Boolean) {
        var changed = false
        var failed = false
        for (lock in listOf(lowLatency, highPerf)) {
            runCatching {
                if (lock.held() != wifi) {
                    if (wifi) lock.acquire() else lock.release()
                    changed = true
                }
            }.onFailure {
                failed = true
                log("wifi lock error=$it")
            }
        }
        if (changed && !failed) log(if (wifi) "wifi lock=on" else "wifi lock=off")
    }
}
