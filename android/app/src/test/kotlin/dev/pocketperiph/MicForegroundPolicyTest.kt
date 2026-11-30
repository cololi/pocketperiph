package dev.pocketperiph

import org.testng.Assert.*
import org.testng.annotations.Test

class MicForegroundPolicyTest {
    @Test fun disabledAutoStartMeetsForegroundDeadlineBeforeStopping() {
        val calls = mutableListOf<String>()
        fun reject(disabled: Boolean, running: Boolean) = rejectDisabledAutoStart(disabled, running,
            { calls.add("connectedDevice") }, { calls.add("stop") })
        assertFalse(reject(false, false))
        assertTrue(reject(true, true))
        assertTrue(calls.isEmpty())
        assertTrue(reject(true, false))
        assertEquals(calls, listOf("connectedDevice", "stop"))
    }
    @Test fun missingPermissionThenLateUpgrade() {
        var permitted = false
        val requests = mutableListOf<Boolean>()
        val policy = MicForegroundPolicy(true, { permitted }, requests::add, {})
        policy.start()
        assertEquals(requests, listOf(false))
        assertEquals(runCatching { policy.requireMic() }.exceptionOrNull()?.message, "permission")
        permitted = true
        repeat(2) { policy.requireMic() }
        assertEquals(requests, listOf(false, true))
    }

    @Test fun fallbackAndSingleLateAttemptThenEligibleStart() {
        var refused = true
        val requests = mutableListOf<Boolean>()
        val logs = mutableListOf<String>()
        val policy = MicForegroundPolicy(true, { true }, { microphone ->
            requests.add(microphone)
            if (microphone && refused) throw SecurityException("not eligible")
        }, logs::add)
        policy.start()
        assertEquals(logs, listOf("fgs error=not eligible", "fgs types=connectedDevice"))
        repeat(2) {
            assertEquals(runCatching { policy.requireMic() }.exceptionOrNull()?.message, "fgs-type: not eligible")
        }
        assertEquals(requests, listOf(true, false, true))
        refused = false
        policy.start()
        policy.requireMic()
        assertEquals(requests, listOf(true, false, true, true))
        assertEquals(logs.last(), "fgs types=connectedDevice|microphone")
    }
}
