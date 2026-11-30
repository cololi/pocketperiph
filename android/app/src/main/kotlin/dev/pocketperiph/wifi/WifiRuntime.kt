package dev.pocketperiph.wifi

import android.content.Context
import android.os.Build
import android.util.Log
import dev.pocketperiph.ConnectionService
import dev.pocketperiph.link.*
import dev.pocketperiph.proto.*
import java.io.*
import java.net.Socket
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal fun pairDesktop(socket: Socket, desktop: Desktop, code: String, name: String, security: PhoneSecurity, store: PeerStore): Peer {
    val result = security.pair(socket, code, helloFrame(name).encode())
    return result.records.use { records ->
        val peer = confirmPair(desktop.id, result.key, result.first, store)
        runCatching { Transport(socket, records).send(Frame(Channel.Control, 1u, (System.nanoTime() / 1000).toULong(),
            ControlMessage.Bye(ByeReason.UserStopped).encode())) }
        peer
    }
}

internal class WifiRuntime private constructor(context: Context) : WifiLinks {
    companion object {
        @Volatile private var instance: WifiRuntime? = null
        fun get(context: Context): WifiRuntime = instance ?: synchronized(this) {
            instance ?: WifiRuntime(context.applicationContext).also { instance = it }
        }
    }
    val store = PeerStore(File(context.noBackupFilesDir, "paired-desktops"))
    private val security = NativePhoneSecurity(File(context.noBackupFilesDir, "phone-identity"))
    private val identity = MutableStateFlow<String?>(null)
    val phoneId = identity.asStateFlow()
    val discovery = Discovery(context, { store.lookup(it) != null }, { ConnectionService.state.value is LinkState.Connected })
    private val deadlines = ScheduledThreadPoolExecutor(1) { work -> Thread(work, "PocketPeriph-keystore").apply { isDaemon = true } }
        .apply {
            removeOnCancelPolicy = true
            execute { runCatching { security.phoneId() }.onSuccess { identity.value = it }
                .onFailure { Log.w("PocketPeriph", "identity unavailable", it) } }
        }
    private var lastId: String? = null
    override val networkToken get() = discovery.network
    @Volatile private var activeNetwork: android.net.Network? = null
    override fun candidate(): Desktop? {
        val list = discovery.desktops.value.filter { store.lookup(it.id) != null }
        if (list.isEmpty()) return null
        return list[(list.indexOfFirst { it.id == lastId } + 1) % list.size].also { lastId = it.id }
    }
    private fun <T> connect(desktop: Desktop, action: (Socket, android.net.Network) -> T): T {
        val network = discovery.network ?: throw IOException("Wi-Fi unavailable")
        if (desktop !in discovery.desktops.value) throw IOException("desktop unavailable")
        val socket = dial(desktop.address) { network.socketFactory.createSocket() }
        val timeout = deadlines.schedule({ socket.close() }, 3, TimeUnit.SECONDS)
        try { return action(socket, network) } catch (error: Throwable) { socket.close(); throw error }
        finally { timeout.cancel(false) }
    }
    override fun open(desktop: Desktop): Transport {
        val peer = store.lookup(desktop.id) ?: throw IOException("desktop forgotten")
        Log.i("PocketPeriph", "wifi connecting id=${desktop.id}")
        return connect(desktop) { socket, network ->
            val records = security.reconnect(socket, peer.key)
            try { Transport(socket, records, desktop).also { activeNetwork = network } }
            catch (error: Throwable) { records.close(); throw error }
        }
    }
    override fun available(desktop: Desktop) = discovery.network == activeNetwork && store.lookup(desktop.id) != null
    fun pair(desktop: Desktop, code: String): Boolean = try {
        require(code.matches(Regex("[0-9]{6}")))
        val peer = connect(desktop) { socket, _ -> socket.use { pairDesktop(it, desktop, code, Build.MODEL, security, store) } }
        Log.i("PocketPeriph", "pair ok desktop=${peer.name}"); true
    } catch (error: Exception) { Log.i("PocketPeriph", "pair failed reason=${error.javaClass.simpleName}"); false }
}
