package dev.pocketperiph

import android.app.*
import android.content.Intent
import android.os.Build
import android.os.IBinder
import android.util.Log
import dev.pocketperiph.link.Connection
import dev.pocketperiph.link.LinkState
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.dropWhile

class ConnectionService : Service() {
    companion object {
        private val current = MutableStateFlow<LinkState>(LinkState.Disconnected("stopped"))
        val state = current.asStateFlow()
        private const val CHANNEL = "desktop_link"
        private const val ID = 1
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val link = Connection("127.0.0.1", 47800, Build.MODEL) { Log.i("PocketPeriph", it) }

    override fun onCreate() {
        super.onCreate()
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

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val state = link.state.value
        startForeground(ID, notification(if (state == LinkState.Disconnected("stopped")) LinkState.Connecting else state))
        link.start()
        return START_NOT_STICKY
    }
    override fun onBind(intent: Intent?): IBinder? = null
    override fun onDestroy() {
        scope.cancel()
        link.stop()
        current.value = LinkState.Disconnected("stopped")
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
