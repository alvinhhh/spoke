package org.spoke.mail

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** Sign-in cleanup that is still owed: whether to check Microsoft's stored sign-ins, and Google addresses to clear. */
@Serializable internal data class Cleanup(val microsoft: Boolean = false, val google: Set<String> = emptySet())

/** Which stored Microsoft sign-in belongs to which mailbox, and the cleanup that is still owed. */
internal interface Ledger {
    /** Mailboxes with a stored identifier. Does not read the identifiers. */
    fun bound(): Set<String>
    fun identifier(id: String): String
    fun bind(id: String, identifier: String)
    fun forget(id: String)
    var cleanup: Cleanup
}

// All calls are made from IO workers. Never provision a replacement for lost key material.
internal class Vault(context: Context, sample: Boolean) : Ledger {
    private val name = if (sample) "sample" else "mail"
    private val directory = File(context.noBackupFilesDir, name)
    val store = File(directory, "store")
    private val alias = "org.spoke.mail.$name.v1"
    private val file = AtomicFile(File(directory, "key"))
    private val key: SecretKey by lazy {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(alias, null) as SecretKey?) ?: run {
            check(!file.baseFile.exists() && !store.exists())
            KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
                init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
            }.generateKey()
        }
    }

    fun databaseKey(): String {
        if (!file.baseFile.exists()) {
            check(!store.exists())
            directory.mkdirs()
            val bytes = ByteArray(32).also { SecureRandom().nextBytes(it) }
            try { write(file, "key", bytes) } finally { bytes.fill(0) }
        }
        val bytes = read(file, "key")
        return try {
            check(bytes.size == 32)
            Base64.getEncoder().encodeToString(bytes)
        } finally { bytes.fill(0) }
    }

    private val prefix = "account-"
    private fun entry(id: String) = AtomicFile(File(directory, prefix +
        Base64.getUrlEncoder().withoutPadding().encodeToString(id.toByteArray())))
    override fun bound(): Set<String> = directory.list().orEmpty().filter { it.startsWith(prefix) }
        // An interrupted first write leaves only a .new file, which was never a binding.
        .map { it.removePrefix(prefix).removeSuffix(".bak") }.filterNot { it.endsWith(".new") }
        .mapTo(mutableSetOf()) { Base64.getUrlDecoder().decode(it).decodeToString() }
    override fun identifier(id: String) = read(entry(id), "account:$id").decodeToString()
    override fun bind(id: String, identifier: String) = write(entry(id), "account:$id", identifier.toByteArray())
    override fun forget(id: String) = entry(id).delete()

    private val owed = AtomicFile(File(directory, "cleanup"))
    override var cleanup: Cleanup
        get() = when {
            !owed.baseFile.exists() -> Cleanup()
            // An unreadable record still means that something was owed.
            else -> runCatching { Json.decodeFromString<Cleanup>(read(owed, "cleanup").decodeToString()) }
                .getOrDefault(Cleanup(microsoft = true))
        }
        set(value) = if (value == Cleanup()) owed.delete()
            else write(owed, "cleanup", Json.encodeToString(value).toByteArray())

    private fun write(file: AtomicFile, context: String, data: ByteArray) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        cipher.updateAAD(context.toByteArray())
        val sealed = cipher.iv + cipher.doFinal(data)
        val output = file.startWrite()
        try { output.write(sealed); file.finishWrite(output) }
        catch (error: Exception) { file.failWrite(output); throw error }
    }

    private fun read(file: AtomicFile, context: String): ByteArray {
        val sealed = file.readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, 12))
        cipher.updateAAD(context.toByteArray())
        return cipher.doFinal(sealed, 12, sealed.size - 12)
    }
}
