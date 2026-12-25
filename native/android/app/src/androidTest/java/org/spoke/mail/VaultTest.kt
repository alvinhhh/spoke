package org.spoke.mail

import android.content.Context
import android.content.ContextWrapper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

/** App passwords under a real Android Keystore key, in a folder that exists only for one test. */
@RunWith(AndroidJUnit4::class)
class VaultTest {
    private val app: Context = InstrumentationRegistry.getInstrumentation().targetContext
    private val directory = File(app.cacheDir, "vault-" + UUID.randomUUID())
    private fun vault() = Vault(object : ContextWrapper(app) { override fun getNoBackupFilesDir() = directory }, sample = true)
    @After fun delete() { directory.deleteRecursively() }

    @Test fun appPasswordsAreEncryptedAndLeaveWithTheirMailbox() {
        val secret = "synthetic-app-password"
        vault().run {
            passwords.write("imap-1", "first"); passwords.write("imap-1", secret); passwords.write("pop3-1", "other")
            microsoft.write("imap-1", "identifier")
        }
        assertEquals(setOf("imap-1", "pop3-1"), vault().passwords.ids())
        assertEquals(secret, vault().passwords.read("imap-1"))
        assertEquals("identifier", vault().microsoft.read("imap-1"))
        val files = directory.walk().filter { it.isFile }.toList()
        assertTrue(files.isNotEmpty() && files.none { secret in it.readBytes().toString(Charsets.ISO_8859_1) })

        // An interrupted write leaves a second file, which has to go as well.
        val folder = files.first().parentFile!!
        files.filter { it.name.startsWith("password-") }.forEach { it.copyTo(File(folder, it.name + ".new")) }
        vault().passwords.keepOnly(setOf("pop3-1"))
        assertEquals(setOf("pop3-1"), vault().passwords.ids())
        assertEquals("other", vault().passwords.read("pop3-1"))
        vault().passwords.keepOnly(emptySet())
        assertTrue(folder.list()!!.none { it.startsWith("password-") })
        assertEquals("identifier", vault().microsoft.read("imap-1"))
    }

    @Test fun aSecretOnlyOpensForItsOwnMailbox() {
        vault().passwords.write("imap-1", "first")
        val file = directory.walk().single { it.name.startsWith("password-") }
        vault().passwords.write("imap-2", "second")
        val other = directory.walk().single { it.name.startsWith("password-") && it != file }
        file.copyTo(other, overwrite = true)
        assertThrows(Exception::class.java) { vault().passwords.read("imap-2") }
    }
}
