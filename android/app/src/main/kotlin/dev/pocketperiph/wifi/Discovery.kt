package dev.pocketperiph.wifi

import android.content.Context
import android.net.*
import android.net.nsd.*
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Picks the address to dial from everything a desktop advertised: an IPv4 address on one of the
 * phone's own Wi-Fi subnets first, then any other IPv4 address, then whatever is left. Desktops
 * with VM or container bridges can advertise addresses the phone cannot reach.
 */
internal fun chooseAddress(candidates: List<InetAddress>, local: List<Pair<InetAddress, Int>>): InetAddress? {
    fun sameSubnet(address: InetAddress) = local.any { (mine, prefix) ->
        val a = address.address; val b = mine.address
        a.size == b.size && (0 until prefix).all { bit ->
            val mask = 0x80 ushr (bit % 8)
            (a[bit / 8].toInt() and mask) == (b[bit / 8].toInt() and mask)
        }
    }
    val usable = candidates.filterNot { it.isLoopbackAddress || it.isLinkLocalAddress || it.isAnyLocalAddress }
    return usable.firstOrNull { it is Inet4Address && sameSubnet(it) }
        ?: usable.firstOrNull { it is Inet4Address }
        ?: usable.firstOrNull()
        ?: candidates.firstOrNull()
}

internal class DiscoveryPolicy(private val start: () -> Unit, private val stop: () -> Unit) {
    private var online = false
    fun networkChanged(available: Boolean) {
        if (online) stop()
        online = available
        if (online) start()
    }
    fun tick(connected: Boolean) { if (online && !connected) networkChanged(true) }
}

@Suppress("DEPRECATION")
internal class Discovery(context: Context, private val paired: (String) -> Boolean, private val connected: () -> Boolean) {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val multicast = context.applicationContext.getSystemService(WifiManager::class.java).createMulticastLock("PocketPeriph:nsd")
    private val handler = Handler(Looper.getMainLooper())
    private var clients = 0
    private var callback: ConnectivityManager.NetworkCallback? = null
    @Volatile var network: Network? = null
        private set
    private val known = mutableMapOf<String, Desktop>()
    private val snapshot = MutableStateFlow<List<Desktop>>(emptyList())
    val desktops = snapshot.asStateFlow()
    private var browser: Browser? = null
    private val policy = DiscoveryPolicy(::browse, ::stopBrowse)
    private val refresh = object : Runnable {
        override fun run() { policy.tick(connected()); handler.postDelayed(this, 30_000) }
    }
    fun acquire() {
        if (++clients != 1) return
        val listener = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(value: Network) {
                if (callback !== this || value == network) return
                network = value; policy.networkChanged(true)
            }
            override fun onLost(value: Network) {
                if (callback !== this || value != network) return
                network = null; policy.networkChanged(false)
            }
        }
        callback = listener
        connectivity.registerNetworkCallback(NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build(), listener, handler)
        handler.postDelayed(refresh, 30_000)
    }
    fun release() {
        if (--clients != 0) return
        callback?.let(connectivity::unregisterNetworkCallback); callback = null
        handler.removeCallbacks(refresh); network = null; policy.networkChanged(false)
    }
    private fun browse() {
        val next = Browser(); browser = next
        try {
            multicast.acquire(); nsd.discoverServices("_pocketperiph._tcp", NsdManager.PROTOCOL_DNS_SD, next)
        } catch (failure: RuntimeException) { stopBrowse(); Log.w("PocketPeriph", "nsd start failed", failure) }
    }
    private fun stopBrowse() {
        val old = browser; browser = null
        if (old != null) runCatching { nsd.stopServiceDiscovery(old) }
        if (multicast.isHeld) multicast.release()
        known.clear(); snapshot.value = emptyList()
    }
    private inner class Browser : NsdManager.DiscoveryListener {
        private val pending = LinkedHashMap<String, NsdServiceInfo>()
        private val current = mutableMapOf<String, NsdServiceInfo>()
        private var resolving = false
        private fun active(block: () -> Unit) { handler.post { if (browser === this) block() } }
        override fun onServiceFound(info: NsdServiceInfo) = active {
            current[info.serviceName] = info; pending[info.serviceName] = info; resolveNext()
        }
        override fun onServiceLost(info: NsdServiceInfo) = active {
            current.remove(info.serviceName); pending.remove(info.serviceName); known.remove(info.serviceName); publish()
        }
        private fun publish() { snapshot.value = known.values.distinctBy { it.id } }
        private fun resolveNext() {
            if (resolving) return
            val info = pending.values.firstOrNull() ?: return
            pending.remove(info.serviceName); resolving = true
            val listener = object : NsdManager.ResolveListener {
                override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) = active {
                    resolving = false; resolveNext()
                }
                override fun onServiceResolved(result: NsdServiceInfo) = active {
                    val txt = result.attributes
                    val id = txt["id"]?.decodeToString().orEmpty(); val name = txt["name"]?.decodeToString().orEmpty()
                    val advertised = if (android.os.Build.VERSION.SDK_INT >= 34) result.hostAddresses else listOfNotNull(result.host)
                    val local = network?.let { connectivity.getLinkProperties(it) }?.linkAddresses.orEmpty()
                        .map { it.address to it.prefixLength }
                    val host = chooseAddress(advertised, local)
                    if (current[info.serviceName] === info && txt["v"]?.decodeToString() == "1" &&
                        id.matches(Regex("[0-9a-f]{16}")) && name.isNotBlank() && host != null && result.port in 1..65535) {
                        known[info.serviceName] = Desktop(id, name, InetSocketAddress(host, result.port)); publish()
                        Log.i("PocketPeriph", "nsd found id=$id name=$name paired=${paired(id)}")
                    }
                    resolving = false; resolveNext()
                }
            }
            try { nsd.resolveService(info, listener) } catch (_: RuntimeException) { listener.onResolveFailed(info, -1) }
        }
        override fun onStartDiscoveryFailed(type: String, error: Int) = active { stopBrowse() }
        override fun onStopDiscoveryFailed(type: String, error: Int) = active { stopBrowse() }
        override fun onDiscoveryStarted(type: String) = Unit
        override fun onDiscoveryStopped(type: String) = active { stopBrowse() }
    }
}
