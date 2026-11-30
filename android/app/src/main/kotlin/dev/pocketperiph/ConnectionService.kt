package dev.pocketperiph

import android.app.*
import android.Manifest
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.Process
import android.util.Log
import dev.pocketperiph.link.Connection
import dev.pocketperiph.audio.*
import dev.pocketperiph.link.LinkState
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.dropWhile

internal fun rejectDisabledAutoStart(disabledAuto: Boolean, running: Boolean, connectedDeviceForeground: () -> Unit, stop: () -> Unit): Boolean {
    if (!disabledAuto) return false
    if (!running) {
        connectedDeviceForeground()
        stop()
    }
    return true
}

class ConnectionService : Service() {
    companion object {
        private val current = MutableStateFlow<LinkState>(LinkState.Disconnected("stopped"))
        val state = current.asStateFlow()
        var running = false
            private set
        var startToken = 0L
            private set
        @Volatile var recoveryPending = false
            private set
        private const val CHANNEL = "desktop_link"
        private const val ID = 1
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val foreground = MicForegroundPolicy(Build.VERSION.SDK_INT >= 30,
        { checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED },
        ::updateForeground, { Log.i("PocketPeriph", it) })
    private var destroyed = false
    private val audioManager by lazy { getSystemService(android.media.AudioManager::class.java) }
    private val mic = MicStreamer({ mode -> AndroidPcmSource(mode, audioManager) { Log.i("PocketPeriph", it) } }, ::OpusEncoder,
        { Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO) }, { Log.i("PocketPeriph", it) }, ::ensureCaptureAllowed,
        recoveryNotice = { needed -> synchronized(this) {
            if (destroyed) return@synchronized
            recoveryPending = needed
            if (needed) {
                Log.w("PocketPeriph", "mic silenced: tap to re-enable the microphone")
                DockedMode.notice(this, true)
            } else getSystemService(NotificationManager::class.java).cancel(DockedMode.MIC_NOTICE)
        } })
    private val wifi by lazy { dev.pocketperiph.wifi.WifiRuntime.get(this) }
    private fun platformWifiLock(mode: Int, tag: String): WifiAudioLock.Lock {
        val lock by lazy {
            applicationContext.getSystemService(WifiManager::class.java).createWifiLock(mode, tag).apply {
                setReferenceCounted(false)
            }
        }
        return WifiAudioLock.Lock({ lock.isHeld }, { lock.acquire() }, { lock.release() })
    }
    @Suppress("DEPRECATION")
    private val audioLock = WifiAudioLock(
        platformWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "PocketPeriph:audio"),
        platformWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "PocketPeriph:audio-high-perf")
    ) { Log.i("PocketPeriph", it) }
    private val link by lazy { Connection("127.0.0.1", 47800, Build.MODEL, mic, wifi = wifi,
        speakerOutput = { AndroidSpeakerOutput(audioManager.getProperty(android.media.AudioManager.PROPERTY_OUTPUT_FRAMES_PER_BUFFER)?.toIntOrNull()) },
        wifiActive = { active -> audioLock.setActive(active) }) { Log.i("PocketPeriph", it) } }

    override fun onCreate() {
        super.onCreate()
        TestHookReceiver.volume(this).restore()
        wifi.discovery.acquire()
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.channel), NotificationManager.IMPORTANCE_LOW))
        scope.launch {
            link.state.dropWhile { it == LinkState.Disconnected("stopped") }.collect { state ->
                current.value = state
                if (manager.areNotificationsEnabled()) manager.notify(ID, notification(state))
            }
        }
    }

    private fun notification(state: LinkState) = Notification.Builder(this, CHANNEL)
        .setSmallIcon(android.R.drawable.stat_notify_sync)
        .setContentTitle(getString(R.string.app_name)).setContentText(state.text)
        .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
        .setOnlyAlertOnce(true).setOngoing(true).build()

    private fun updateForeground(microphone: Boolean) {
        val state = link.state.value
        val notice = notification(if (state == LinkState.Disconnected("stopped")) LinkState.Connecting else state)
        val types = ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
            (if (microphone && Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0)
        startForeground(ID, notice, types)
    }

    @Synchronized private fun ensureCaptureAllowed(): Long {
        check(!destroyed) { "service stopped" }
        return try { foreground.requireMic() } catch (failure: IllegalStateException) {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                recoveryPending = true
                DockedMode.notice(this, true)
            }
            throw failure
        }
    }

    @Synchronized override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (rejectDisabledAutoStart(intent?.action == DockedMode.AUTO && !DockedMode.enabled(this), running,
                { updateForeground(false) }, { stopSelf(startId) })) return START_NOT_STICKY
        if (intent?.action == DockedMode.AUTO && running) return START_NOT_STICKY
        foreground.start()
        running = true
        startToken = android.os.SystemClock.elapsedRealtimeNanos()
        getSystemService(NotificationManager::class.java).cancel(DockedMode.START_NOTICE)
        getSystemService(NotificationManager::class.java).cancel(DockedMode.MIC_NOTICE)
        link.start()
        return START_NOT_STICKY
    }
    override fun onBind(intent: Intent?): IBinder? = null
    override fun onDestroy() {
        TestHookReceiver.volume(this).restore()
        running = false
        startToken = 0
        synchronized(this) { destroyed = true; recoveryPending = false }
        getSystemService(NotificationManager::class.java).cancel(DockedMode.MIC_NOTICE)
        scope.cancel()
        link.stop()
        wifi.discovery.release()
        current.value = LinkState.Disconnected("stopped")
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
