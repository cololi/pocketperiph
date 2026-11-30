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
import android.app.AlertDialog
import android.text.InputFilter
import android.text.InputType
import android.widget.EditText
import android.widget.ScrollView
import android.widget.CheckBox
import android.net.Uri
import android.provider.Settings
import android.os.PowerManager
import android.widget.Toast
import dev.pocketperiph.wifi.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.combine

class MainActivity : Activity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private fun service() = Intent(this, ConnectionService::class.java)
    private val wifi by lazy { WifiRuntime.get(this) }
    private val targetHeight get() = (48 * resources.displayMetrics.density + 0.5f).toInt()
    private var pairing = false
    private lateinit var dock: LinearLayout

    override fun onResume() {
        super.onResume()
        dock.removeAllViews()
        dock.addView(TextView(this).apply { setText(R.string.docked); isAccessibilityHeading = true })
        dock.addView(CheckBox(this).apply {
            setText(R.string.automatic); isChecked = DockedMode.enabled(context)
            setOnCheckedChangeListener { _, checked -> DockedMode.prefs(context).edit().putBoolean("automatic", checked).apply() }
        })
        val uri = Uri.parse("package:$packageName")
        val details = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, uri)
        fun button(label: Int, enabled: Boolean?, vararg screens: Intent) {
            dock.addView(Button(this).apply {
                text = if (enabled == null) getString(label) else getString(R.string.setting_state, getString(label), getString(if (enabled) R.string.on else R.string.off))
                setOnClickListener {
                    if (!(screens.toList() + details).any { runCatching { startActivity(it) }.isSuccess })
                        Toast.makeText(context, R.string.no_settings, Toast.LENGTH_LONG).show()
                }
            })
        }
        button(R.string.overlay, Settings.canDrawOverlays(this), Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, uri))
        button(R.string.battery, getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName),
            Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, uri), Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
        if (Build.MANUFACTURER.equals("xiaomi", true)) {
            button(R.string.xiaomi, null, Intent("miui.intent.action.OP_AUTO_START").setPackage("com.miui.securitycenter"),
                Intent().setClassName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity"))
            button(R.string.xiaomi_popup, null, Intent("miui.intent.action.APP_PERM_EDITOR")
                .setClassName("com.miui.securitycenter", "com.miui.permcenter.permissions.PermissionsEditorActivity")
                .putExtra("extra_pkgname", packageName))
        }
    }

    override fun onStart() { super.onStart(); wifi.discovery.acquire() }
    override fun onStop() { wifi.discovery.release(); super.onStop() }

    private fun pair(desktop: Desktop) {
        if (pairing) return
        val field = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
            filters = arrayOf(InputFilter.LengthFilter(6)); setHint(R.string.code_hint)
            contentDescription = hint; minHeight = targetHeight
        }
        val dialog = AlertDialog.Builder(this).setTitle(getString(R.string.pair_with, desktop.name)).setView(field)
            .setNegativeButton(android.R.string.cancel, null).setPositiveButton(R.string.pair, null).create()
        dialog.setOnShowListener {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                val code = field.text.toString()
                if (!code.matches(Regex("[0-9]{6}"))) field.error = field.hint else {
                    dialog.dismiss(); pairing = true
                    scope.launch {
                        try {
                            val ok = withContext(Dispatchers.IO) { wifi.pair(desktop, code) }
                            Toast.makeText(this@MainActivity, if (ok) getString(R.string.pair_ok, desktop.name)
                                else getString(R.string.pair_failed), Toast.LENGTH_LONG).show()
                        } finally { pairing = false }
                    }
                }
            }
        }
        dialog.show()
    }

    private fun handleLaunch(intent: Intent) {
        if (intent.getBooleanExtra("autostart", false)) {
            if (DockedMode.enabled(this)) startForegroundService(service())
        } else {
            val permissions = mutableListOf(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 33) permissions.add(Manifest.permission.POST_NOTIFICATIONS)
            val missing = permissions.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
            if (missing.isNotEmpty()) requestPermissions(missing.toTypedArray(), 1)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val status = TextView(this)
        val identity = TextView(this)
        val rows = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            addView(status)
            addView(identity)
            addView(Button(context).apply { setText(R.string.start); setOnClickListener { startForegroundService(service()) } })
            addView(Button(context).apply { setText(R.string.stop); setOnClickListener { stopService(service()) } })
            dock = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
            addView(dock)
            addView(TextView(context).apply { setText(R.string.desktops); isAccessibilityHeading = true })
            addView(rows)
        }
        setContentView(ScrollView(this).apply { addView(column) })
        scope.launch { wifi.phoneId.collect { identity.text = it?.let { id -> getString(R.string.phone_id, id) } } }
        scope.launch {
            wifi.discovery.desktops.combine(wifi.store.peers) { found, peers -> found to peers }.collect { (found, peers) ->
                rows.removeAllViews()
                val ids = (found.map { it.id } + peers.keys).distinct()
                if (ids.isEmpty()) rows.addView(TextView(this@MainActivity).apply { setText(R.string.none_found) })
                for (id in ids) {
                    val desktop = found.firstOrNull { it.id == id }; val peer = peers[id]
                    val name = peer?.name ?: desktop?.name.orEmpty()
                    rows.addView(TextView(this@MainActivity).apply { text = if (peer == null) name else getString(R.string.paired_name, name) })
                    if (desktop != null) rows.addView(Button(this@MainActivity).apply {
                        setText(R.string.pair); contentDescription = getString(R.string.pair_with, name); minHeight = targetHeight
                        setOnClickListener { pair(desktop) }
                    })
                    if (peer != null) rows.addView(Button(this@MainActivity).apply {
                        setText(R.string.forget); contentDescription = getString(R.string.forget_name, name); minHeight = targetHeight
                        setOnClickListener { scope.launch {
                            try { withContext(Dispatchers.IO) { wifi.store.forget(id) } } catch (_: java.io.IOException) {
                                Toast.makeText(this@MainActivity, R.string.forget_error, Toast.LENGTH_LONG).show()
                            }
                        } }
                    })
                }
            }
        }
        scope.launch { ConnectionService.state.collect { status.text = it.text } }
        if (savedInstanceState == null) handleLaunch(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleLaunch(intent)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == 1 && ConnectionService.running &&
            grantResults.getOrNull(permissions.indexOf(Manifest.permission.RECORD_AUDIO)) == PackageManager.PERMISSION_GRANTED) {
            startForegroundService(service())
        }
    }

    override fun onDestroy() { scope.cancel(); super.onDestroy() }
}
