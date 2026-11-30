package dev.pocketperiph.audio

internal fun createEcho(factory: () -> EchoCanceller, log: (String) -> Unit): EchoCanceller {
    fun fallback(error: Throwable): EchoCanceller {
        log("aec error=native unavailable: $error")
        return NoEchoCanceller()
    }
    return try { factory() } catch (error: LinkageError) { fallback(error) }
    catch (error: RuntimeException) { fallback(error) }
}
