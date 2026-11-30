package dev.pocketperiph

import android.app.Activity
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.UserManager
import android.provider.Settings
import android.util.Log

internal object DockedMode {
    const val RECOVER = "dev.pocketperiph.RECOVER_MIC"
    const val AUTO = "dev.pocketperiph.AUTO_START"
    const val START_NOTICE = 2
    const val MIC_NOTICE = 3
    fun prefs(context: Context) = context.createDeviceProtectedStorageContext().getSharedPreferences("dock", Context.MODE_PRIVATE)
    fun enabled(context: Context) = prefs(context).getBoolean("automatic", true)
    fun notice(context: Context, recover: Boolean = false) {
        val manager = context.getSystemService(NotificationManager::class.java)
        if (!manager.areNotificationsEnabled()) return
        val channel = "docked_attention"
        manager.createNotificationChannel(NotificationChannel(channel, context.getString(R.string.docked), NotificationManager.IMPORTANCE_HIGH))
        val id = if (recover) MIC_NOTICE else START_NOTICE
        val intent = Intent(context, StartActivity::class.java).setAction(if (recover) RECOVER else AUTO)
        manager.notify(id, Notification.Builder(context, channel).setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(context.getString(if (recover) R.string.tap_mic else R.string.tap_start)).setOnlyAlertOnce(true)
            .setContentIntent(PendingIntent.getActivity(context, id, intent, PendingIntent.FLAG_IMMUTABLE)).setAutoCancel(true).build())
    }
}

class DockStatusReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (!isOrderedBroadcast) return
        val keyguard = context.getSystemService(KeyguardManager::class.java)
        val state = if (keyguard.isKeyguardLocked && keyguard.isDeviceSecure) "locked" else "enabled"
        val link = when {
            ConnectionService.state.value is dev.pocketperiph.link.LinkState.Connected -> "connected"
            ConnectionService.running -> "running"
            else -> "stopped"
        }
        resultData = if (!DockedMode.enabled(context)) "disabled" else "$state:$link:${ConnectionService.recoveryPending}:${ConnectionService.startToken}"
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action !in setOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_LOCKED_BOOT_COMPLETED) ||
            !DockedMode.enabled(context) || ConnectionService.running) return
        if (!Settings.canDrawOverlays(context)) { DockedMode.notice(context); return }
        try {
            context.startActivity(Intent(context, StartActivity::class.java)
                .setAction(DockedMode.AUTO).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (failure: RuntimeException) {
            Log.w("PocketPeriph", "boot activity unavailable", failure)
            DockedMode.notice(context)
            return
        }
        val pending = goAsync()
        Handler(Looper.getMainLooper()).postDelayed({
            try { if (!ConnectionService.running && DockedMode.enabled(context)) DockedMode.notice(context) }
            finally { pending.finish() }
        }, 2000)
    }
}

class StartActivity : Activity() {
    private var launched = false
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        setShowWhenLocked(true)
        if (intent.action == DockedMode.AUTO) setTurnScreenOn(true)
    }
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || launched) return
        launched = true
        if (intent.action != DockedMode.RECOVER && !DockedMode.enabled(this)) { finish(); return }
        if (!getSystemService(UserManager::class.java).isUserUnlocked) { DockedMode.notice(this); finish(); return }
        val service = Intent(this, ConnectionService::class.java)
        try {
            if (intent.action != DockedMode.RECOVER && ConnectionService.running && !ConnectionService.recoveryPending) {
                finish(); return
            }
            if (intent.action != DockedMode.RECOVER && ConnectionService.state.value is dev.pocketperiph.link.LinkState.Connected) {
                finish(); return
            }
            if (ConnectionService.running) stopService(service)
            startForegroundService(service)
            window.decorView.postDelayed({ finish() }, 300)
        } catch (failure: RuntimeException) {
            Log.w("PocketPeriph", "visible service start failed", failure)
            DockedMode.notice(this, intent.action == DockedMode.RECOVER)
            finish()
        }
    }
}
