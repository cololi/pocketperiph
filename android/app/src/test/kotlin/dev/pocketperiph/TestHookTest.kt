package dev.pocketperiph

import dev.pocketperiph.audio.*
import org.testng.Assert.*
import org.testng.annotations.Test

class TestHookTest {
    @Test fun originalSurvivesRepeatedSetsAndReceiverRecreation() {
        var stored: VolumeLevels? = null
        var volume = 0
        fun hook() = TestVolume({ stored }, { stored = it }, { volume }, { volume = it })
        assertEquals(hook().set(8), 0)
        assertEquals(volume, 8)
        assertEquals(hook().set(5), 0)
        hook().restore()
        assertEquals(volume, 0)
        volume = 3
        hook().restore()
        assertEquals(volume, 3)
    }
    @Test fun explicitRestoreUndoesAPhoneSideChange() {
        var stored: VolumeLevels? = null
        var volume = 0
        fun hook() = TestVolume({ stored }, { stored = it }, { volume }, { volume = it })
        hook().set(13)
        volume = 7 // the phone lowered it during the run
        hook().restore(force = true)
        assertEquals(volume, 0)
        assertNull(stored)
    }
    @Test fun forgetKeepsCurrentVolume() {
        var stored: VolumeLevels? = null
        var volume = 7
        fun hook() = TestVolume({ stored }, { stored = it }, { volume }, { volume = it })
        hook().set(0)
        hook().forget()
        assertNull(stored)
        hook().restore(force = true)
        assertEquals(volume, 0)
    }
    @Test fun userChangeSurvivesRecovery() {
        var stored: VolumeLevels? = null
        var volume = 3
        fun hook() = TestVolume({ stored }, { stored = it }, { volume }, { volume = it })
        hook().set(8)
        volume = 6
        hook().restore()
        assertEquals(volume, 6)
        assertNull(stored)
    }
    @Test fun nativeCreationAndLoadingFailuresFallBack() {
        val messages = mutableListOf<String>()
        for (error in listOf(UnsatisfiedLinkError("load"), IllegalStateException("create"))) {
            assertTrue(createEcho({ throw error }, messages::add) is NoEchoCanceller)
            assertTrue(messages.last().startsWith("aec error=native unavailable:"))
        }
        val echo = NoEchoCanceller()
        assertSame(createEcho({ echo }, messages::add), echo)
        assertEquals(messages.size, 2)
    }
}
