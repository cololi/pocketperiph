package dev.pocketperiph.audio

internal sealed interface Playout {
    data class Packet(val bytes: ByteArray, val fec: Boolean = false) : Playout
    data object Plc : Playout
    data object Silence : Playout
}

internal class SpeakerJitter(private var next: UInt = 0u) {
    private val packets = HashMap<UInt, ByteArray>()
    private var playing = false
    private var missing = 0L
    private var recv = 0L
    private var lost = 0L
    private var late = 0L
    private var fec = 0L
    private var plc = 0L
    private var resync = 0L

    @Synchronized fun push(seq: UInt, packet: ByteArray) {
        recv++
        var ahead = (seq - next).toInt()
        if (ahead < 0) {
            late++
            if (missing == 0L && ahead >= -4) return
            resync++
            next = seq
            packets.clear()
            missing = 0
            playing = false
            ahead = 0
        }
        if (ahead >= 12) {
            next = seq - 3u
            packets.keys.removeAll { it - next >= 4u }
        }
        packets[seq] = packet
        if (ahead >= 3) playing = true
    }

    @Synchronized fun tick(): Playout {
        if (!playing) return Playout.Silence
        packets.remove(next++)?.let { missing = 0; return Playout.Packet(it) }
        lost++
        missing++
        packets[next]?.let { fec++; return Playout.Packet(it, true) }
        if (missing > 20) return Playout.Silence
        plc++
        return Playout.Plc
    }

    @Synchronized fun stats() = "speaker stats recv=$recv lost=$lost late=$late fec=$fec plc=$plc buffer_ms=${packets.size * 10} resync=$resync"
}
