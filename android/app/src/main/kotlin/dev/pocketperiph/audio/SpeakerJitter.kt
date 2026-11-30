package dev.pocketperiph.audio

internal sealed interface Playout {
    data class Packet(val bytes: ByteArray, val fec: Boolean = false, val arrivalUs: Long? = null) : Playout
    data object Plc : Playout
    data object Silence : Playout
}

internal class SpeakerJitter(private var next: UInt = 0u, private val usb: Boolean = false) {
    private val packets = HashMap<UInt, Playout.Packet>()
    private var playing = false
    private var missing = 0L
    private var recv = 0L
    private var lost = 0L
    private var late = 0L
    private var fec = 0L
    private var plc = 0L
    private var resync = 0L
    private var trimmed = 0L
    private var deepTicks = 0
    private val target = if (usb) 2 else 4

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
            deepTicks = 0
            ahead = 0
        }
        if (ahead >= 12) {
            deepTicks = 0
            next = seq - (target - 1).toUInt()
            packets.keys.removeAll { it - next >= target.toUInt() }
        }
        packets[seq] = Playout.Packet(packet, arrivalUs = System.nanoTime() / 1000)
        if (ahead >= target - 1) playing = true
    }

    @Synchronized fun tick(): Playout {
        if (!playing) return Playout.Silence
        if (usb && packets.size > target + 2) {
            while (packets.size > target) if (packets.remove(next++) != null) trimmed++
        }
        packets.remove(next++)?.let { packet ->
            missing = 0
            deepTicks = if (!usb && packets.size > 6) deepTicks + 1 else 0
            if (deepTicks == 100) {
                while (packets.size > 4) if (packets.remove(next++) != null) trimmed++
                deepTicks = 0
            }
            return packet
        }
        deepTicks = 0
        lost++
        missing++
        packets[next]?.let { fec++; return it.copy(fec = true, arrivalUs = null) }
        if (missing > 20) return Playout.Silence
        plc++
        return Playout.Plc
    }

    @Synchronized fun stats() = "speaker stats recv=$recv lost=$lost late=$late fec=$fec plc=$plc buffer_ms=${packets.size * 10} trimmed=$trimmed resync=$resync"
}
