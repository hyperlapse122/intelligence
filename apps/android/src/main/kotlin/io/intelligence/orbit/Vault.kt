package io.intelligence.orbit

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal object EncryptedState {
    private const val NONCE_BYTES = 12
    private const val FORMAT = "AES/GCM/NoPadding"

    fun encode(state: Obj, key: SecretKey): ByteArray {
        val cipher = Cipher.getInstance(FORMAT)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        check(cipher.iv.size == NONCE_BYTES)
        return cipher.iv + cipher.doFinal(state.toString().toByteArray())
    }

    fun decode(raw: ByteArray, key: SecretKey): Obj {
        require(raw.size >= NONCE_BYTES + 16)
        val cipher = Cipher.getInstance(FORMAT)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, raw, 0, NONCE_BYTES))
        val plain = cipher.doFinal(raw, NONCE_BYTES, raw.size - NONCE_BYTES)
        return Obj(String(plain, Charsets.UTF_8))
    }
}

internal interface Storage {
    fun load(): Obj
    fun save(state: Obj)
    fun erase()
}

internal class Vault(context: Context) : Storage {
    private val file = AtomicFile(File(context.noBackupFilesDir, "orbit.v1"))
    private val alias = "io.intelligence.orbit.v1"
    private val keys get() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun key(): SecretKey {
        (keys.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance("AES", "AndroidKeyStore")
        generator.init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256).build())
        return generator.generateKey()
    }

    override fun load(): Obj {
        val raw = try { file.readFully() } catch (_: java.io.FileNotFoundException) { return Obj() }
        return EncryptedState.decode(raw, key())
    }

    override fun save(state: Obj) {
        val encrypted = EncryptedState.encode(state, key())
        val stream = file.startWrite()
        try {
            stream.write(encrypted)
            file.finishWrite(stream)
        } catch (error: Exception) {
            file.failWrite(stream)
            throw error
        }
    }

    override fun erase() {
        file.delete()
        keys.deleteEntry(alias)
    }
}
