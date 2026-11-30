package dev.pocketperiph

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import kotlinx.coroutines.*

class MainActivity : Activity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private fun service() = Intent(this, ConnectionService::class.java)

    private fun handleAutostart(intent: Intent) {
        if (intent.getBooleanExtra("autostart", false)) startForegroundService(service())
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val status = TextView(this)
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            addView(status)
            addView(Button(context).apply { setText(R.string.start); setOnClickListener { startForegroundService(service()) } })
            addView(Button(context).apply { setText(R.string.stop); setOnClickListener { stopService(service()) } })
        })
        scope.launch { ConnectionService.state.collect { status.text = it.text } }
        if (savedInstanceState == null) {
            handleAutostart(intent)
            if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleAutostart(intent)
    }

    override fun onDestroy() { scope.cancel(); super.onDestroy() }
}
