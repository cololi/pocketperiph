package dev.pocketperiph

import org.testng.Assert.assertEquals
import org.testng.annotations.Test

class WifiAudioLockTest {
    private class Fake {
        var held = false
        var fail = false
        val lock = WifiAudioLock.Lock({ held }, { check(!fail && !held); held = true }, { check(!fail && held); held = false })
    }

    @Test fun usbWifiHandoffDisconnectAndStop() {
        val events = mutableListOf<String>()
        val low = Fake()
        val high = Fake()
        val lock = WifiAudioLock(low.lock, high.lock, events::add)
        for (wifi in listOf(false, true, true, false, true, false, false)) {
            lock.setActive(wifi)
            assertEquals(listOf(low.held, high.held), listOf(wifi, wifi))
        }
        assertEquals(events, List(2) { listOf("wifi lock=on", "wifi lock=off") }.flatten())
    }

    @Test fun retriesOnlyFailedLock() {
        val low = Fake()
        val high = Fake()
        val events = mutableListOf<String>()
        val lock = WifiAudioLock(low.lock, high.lock, events::add)
        for (wifi in listOf(true, false)) {
            low.fail = true
            lock.setActive(wifi)
            assertEquals(listOf(low.held, high.held), listOf(!wifi, wifi))
            assertEquals(events.last().startsWith("wifi lock error="), true)
            low.fail = false
            lock.setActive(wifi)
            assertEquals(listOf(low.held, high.held), listOf(wifi, wifi))
            assertEquals(events.last(), if (wifi) "wifi lock=on" else "wifi lock=off")
        }
    }
}
