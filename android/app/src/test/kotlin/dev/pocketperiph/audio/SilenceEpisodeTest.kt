package dev.pocketperiph.audio

import org.testng.Assert.assertEquals
import org.testng.annotations.Test

class SilenceEpisodeTest {
    @Test fun onlySustainedSilenceNotifiesOnceUntilRecovery() {
        val events = mutableListOf<Boolean>()
        val episode = SilenceEpisode(events::add)
        episode.silenced(0); episode.silenced(3000); episode.clear()
        episode.silenced(3050); episode.silenced(6050)
        assertEquals(events.size, 0)
        episode.silenced(6051); episode.silenced(9052)
        episode.clear(); episode.clear(); episode.silenced(9500); episode.silenced(12600)
        assertEquals(events, listOf(true, false, true))
    }
}
