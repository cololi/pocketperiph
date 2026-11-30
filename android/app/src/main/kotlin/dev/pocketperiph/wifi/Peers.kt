package dev.pocketperiph.wifi

import dev.pocketperiph.proto.*
import java.io.*
import java.net.InetSocketAddress
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class Desktop(val id: String, val name: String, val address: InetSocketAddress)
internal data class Peer(val id: String, val name: String, val key: ByteArray)

internal fun keyId(key: ByteArray): String {
    require(key.size == 32)
    return MessageDigest.getInstance("SHA-256").digest(key).take(8).joinToString("") { "%02x".format(it) }
}

internal fun replaceFile(file: File, bytes: ByteArray) {
    val temp = File.createTempFile("pp-", null, file.parentFile)
    try {
        FileOutputStream(temp).use { it.write(bytes); it.fd.sync() }
        Files.move(temp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    } finally { temp.delete() }
}

internal class PeerStore(private val file: File) {
    private val entries = MutableStateFlow(if (!file.exists()) emptyMap() else DataInputStream(file.inputStream()).use { input ->
        buildMap<String, Peer> {
            repeat(input.readInt().also { if (it !in 0..65535) throw IOException("invalid paired store") }) {
                val name = input.readUTF(); val key = ByteArray(32).also(input::readFully)
                val id = keyId(key); put(id, Peer(id, name, key))
            }
        }
    })
    val peers = entries.asStateFlow()
    fun lookup(id: String) = entries.value[id]
    @Synchronized fun put(peer: Peer) {
        require(peer.id == keyId(peer.key)); save(entries.value + (peer.id to peer))
    }
    @Synchronized fun forget(id: String) = save(entries.value - id)
    private fun save(next: Map<String, Peer>) {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use { output ->
            output.writeInt(next.size)
            next.values.forEach { output.writeUTF(it.name); output.write(it.key) }
        }
        replaceFile(file, buffer.toByteArray()); entries.value = next
    }
}

internal fun validatedAck(frame: Frame): ControlMessage.HelloAck {
    val ack = if (frame.channel == Channel.Control) ControlMessage.decode(frame.payload) as? ControlMessage.HelloAck else null
    if (ack == null || ack.status != HelloStatus.Ok || ack.protoVersion != 1.toUShort() || ack.role != Role.Desktop)
        throw IOException("handshake rejected")
    return ack
}

internal fun confirmPair(id: String, key: ByteArray, first: ByteArray, store: PeerStore): Peer {
    var ack: ControlMessage.HelloAck? = null
    FrameDecoder().feed(first) { if (ack == null) ack = validatedAck(it) }
    val name = ack?.name ?: throw IOException("missing HELLO_ACK")
    if (key.size != 32 || keyId(key) != id) throw IOException("desktop identity mismatch")
    return Peer(id, name, key).also(store::put)
}
