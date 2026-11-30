package dev.pocketperiph

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.media.AudioManager
import android.util.Log

internal data class VolumeLevels(val previous: Int, val applied: Int)

internal class TestVolume(private val remembered: () -> VolumeLevels?, private val save: (VolumeLevels?) -> Unit,
                         private val read: () -> Int, private val write: (Int) -> Unit) {
    fun set(level: Int): Int {
        val current = read()
        val previous = remembered()?.takeIf { it.applied == current }?.previous ?: current
        save(VolumeLevels(previous, level))
        write(level)
        val applied = read()
        if (applied != level) save(VolumeLevels(previous, applied))
        return previous
    }
    /**
     * Puts the remembered volume back and forgets it. An explicit RESTORE from the test tool
     * (`force`) always restores: the phone itself may have changed the level during the run
     * (HyperOS lowered 13 to 7 in one measurement), and leaving it loud is worse than undoing a
     * rare manual change. Automatic recovery when the service starts or stops only restores if
     * the level is still the one the hook applied, so a user's own choice survives.
     */
    fun restore(force: Boolean = false) {
        try {
            remembered()?.let { if (force || read() == it.applied) write(it.previous) }
        } finally {
            save(null)
        }
    }
    /** Drops the remembered level without touching the current volume. */
    fun forget() = save(null)
}

class TestHookReceiver : BroadcastReceiver() {
    companion object {
        internal fun volume(context: Context): TestVolume {
            val prefs = context.getSharedPreferences("test-volume", Context.MODE_PRIVATE)
            val audio = context.getSystemService(AudioManager::class.java)
            return TestVolume({ if (prefs.contains("applied")) VolumeLevels(prefs.getInt("previous", 0), prefs.getInt("applied", -1)) else null },
                { levels ->
                    val edit = prefs.edit()
                    if (levels == null) edit.remove("previous").remove("applied")
                    else edit.putInt("previous", levels.previous).putInt("applied", levels.applied)
                    check(edit.commit())
                },
                { audio.getStreamVolume(AudioManager.STREAM_MUSIC) },
                { audio.setStreamVolume(AudioManager.STREAM_MUSIC, it, 0) })
        }
    }
    override fun onReceive(context: Context, intent: Intent) {
        val control = volume(context)
        when (intent.action) {
            "dev.pocketperiph.action.SET_MEDIA_VOLUME" -> {
                val level = intent.getIntExtra("level", -1)
                if (level < 0) return
                val previous = control.set(level)
                Log.i("PocketPeriph", "test volume set=$level previous=$previous")
            }
            "dev.pocketperiph.action.RESTORE_MEDIA_VOLUME" -> {
                control.restore(force = true)
                Log.i("PocketPeriph", "test volume restored")
            }
            "dev.pocketperiph.action.FORGET_MEDIA_VOLUME" -> {
                control.forget()
                Log.i("PocketPeriph", "test volume forgotten")
            }
            else -> return
        }
        if (isOrderedBroadcast) resultCode = Activity.RESULT_OK
    }
}
