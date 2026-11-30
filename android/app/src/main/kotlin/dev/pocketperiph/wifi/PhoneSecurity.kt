package dev.pocketperiph.wifi

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import dev.pocketperiph.secure.SecureNative
import dev.pocketperiph.secure.SecureSession
import java.io.*
import java.net.Socket
import java.security.KeyStore
import javax.crypto.*
import javax.crypto.spec.GCMParameterSpec

internal interface Records : Closeable {
    fun encrypt(bytes: ByteArray): ByteArray
    fun decrypt(bytes: ByteArray): ByteArray
}
internal data class PairResult(val records: Records, val key: ByteArray, val first: ByteArray)
internal interface PhoneSecurity {
    fun reconnect(socket: Socket, key: ByteArray): Records
    fun pair(socket: Socket, code: String, hello: ByteArray): PairResult
}

internal class NativePhoneSecurity(private val file: File) : PhoneSecurity {
    private val alias = "pocketperiph.identity.v1"
    @Synchronized private fun secret(): ByteArray {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        val saved = store.getKey(alias, null) as? SecretKey
        if (file.exists()) {
            val blob = file.readBytes()
            if (blob.size != 60 || saved == null) throw IOException("unavailable phone identity")
            cipher.init(Cipher.DECRYPT_MODE, saved, GCMParameterSpec(128, blob, 0, 12))
            return cipher.doFinal(blob, 12, 48)
        }
        val wrapping = saved ?: KeyGenerator.getInstance("AES", "AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
        }.generateKey()
        cipher.init(Cipher.ENCRYPT_MODE, wrapping)
        return SecureNative.generate().also { secret -> replaceFile(file, cipher.iv + cipher.doFinal(secret)) }
    }
    private fun <T> withSecret(block: (ByteArray) -> T): T = try {
        val key = secret(); try { block(key) } finally { key.fill(0) }
    } catch (failure: java.security.GeneralSecurityException) { throw IOException("phone keystore unavailable", failure) }
    fun phoneId() = withSecret { keyId(SecureNative.publicKey(it)) }
    private fun SecureSession.adapt(): Records = object : Records {
        override fun encrypt(bytes: ByteArray) = this@adapt.encrypt(bytes)
        override fun decrypt(bytes: ByteArray) = this@adapt.decrypt(bytes)
        override fun close() = this@adapt.close()
    }
    override fun reconnect(socket: Socket, key: ByteArray) = withSecret {
        SecureSession.reconnect(it, key, socket.getInputStream(), socket.getOutputStream()).adapt()
    }
    override fun pair(socket: Socket, code: String, hello: ByteArray) = withSecret {
        val result = SecureSession.pair(it, code, hello, socket.getInputStream(), socket.getOutputStream())
        PairResult(result.session.adapt(), result.desktopKey, result.firstPlaintext)
    }
}
