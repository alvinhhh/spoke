package org.spoke.mail

import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.os.RemoteException
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.Base64
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.SECONDS
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * A second process saves synthetic mail and is killed while it holds the store open. This process then recovers it.
 * The helper service exists only with -Pspoke.emulatorTests=true. This covers process death, not power loss.
 */
@RunWith(AndroidJUnit4::class)
class RecoveryProcessTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext
    private val directory = File(app.cacheDir, "recovery-process-" + UUID.randomUUID())
    private val vault get() = Vault(object : ContextWrapper(app) {
        override fun getNoBackupFilesDir() = directory
    }, sample = true)
    private var helper: Helper? = null
    private var engine: Engine? = null

    private inner class Helper : ServiceConnection {
        private val connected = LinkedBlockingQueue<IBinder>()
        private val replies = LinkedBlockingQueue<Bundle>()
        private val dead = CountDownLatch(1)
        private val recipient = IBinder.DeathRecipient { dead.countDown() }
        private var service: Messenger? = null

        override fun onServiceConnected(name: ComponentName, binder: IBinder) { connected.add(binder) }
        override fun onServiceDisconnected(name: ComponentName) = Unit

        fun prepare(): Bundle {
            val intent = Intent().setClassName(app, "org.spoke.mail.RecoveryProcessService")
            assertTrue("bind", app.bindService(intent, this, Context.BIND_AUTO_CREATE))
            val binder = checkNotNull(connected.poll(30, SECONDS)) { "The helper did not connect." }
            binder.linkToDeath(recipient, 0)
            val messenger = Messenger(binder).also { service = it }
            messenger.send(Message.obtain(null, 1).apply {
                data = Bundle().apply { putString("directory", directory.absolutePath) }
                replyTo = Messenger(Handler(Looper.getMainLooper()) { replies.add(Bundle(it.data)) })
            })
            return checkNotNull(replies.poll(30, SECONDS)) { "The helper did not answer." }
        }

        /** Asks the helper to kill itself. Only the process first bound here gets the request. */
        fun kill(): Boolean {
            if (dead.count == 0L) return true
            val messenger = service ?: return true
            try { messenger.send(Message.obtain(null, 2)) } catch (_: RemoteException) { /* Already dead. */ }
            return dead.await(10, SECONDS)
        }

        fun unbind() = app.unbindService(this)
    }

    @After fun clean() {
        try {
            helper?.run {
                val ended = kill()
                unbind()
                assertTrue("The helper is still running.", ended)
            }
        } finally {
            runBlocking { engine?.close() }
            assertTrue(directory.deleteRecursively())
        }
    }

    private suspend fun open() = vault.let { openFixture(it.store, it.databaseKey()) }.also { engine = it }

    // Binder may report death before the kernel finishes releasing the file lock.
    private suspend fun reopenAfterDeath(): Engine {
        val key = vault.databaseKey()
        val folder = vault.store
        repeat(40) {
            try { return openFixture(folder, key).also { engine = it } }
            catch (_: IllegalStateException) { delay(25) }
        }
        return open()
    }

    @Test fun draftAndScheduledSendSurviveAKilledProcessWithoutDuplicates() = runBlocking {
        assumeTrue(app.packageName == "org.spoke.mail.devicecheck")
        val process = Helper().also { helper = it }
        val saved = process.prepare()
        assertNull(saved.getString("error"))
        val pid = saved.getInt("pid")
        assertTrue(pid > 0 && pid != Process.myPid())
        val draft = Json.decodeFromString<Draft>(saved.getString("draft")!!)
        val scheduled = Json.decodeFromString<Draft>(saved.getString("scheduled")!!)
        val queued = Json.decodeFromString<Outbox>(saved.getString("queued")!!)
        val sender = saved.getString("sender")!!

        // The helper holds the store's lock until it dies.
        assertTrue(runCatching { open() }.exceptionOrNull() is IllegalStateException)
        assertTrue("The helper did not die.", process.kill())
        process.unbind()
        helper = null
        // A clean close would have folded the write-ahead log into the database.
        assertTrue(directory.walk().any { it.name.endsWith("-wal") && it.length() > 0 })

        var store = reopenAfterDeath()
        assertEquals(setOf("work", "personal"), store.accounts().map { it.id }.toSet())
        assertEquals(listOf(queued), store.outbox())
        assertEquals("queued", queued.state)
        assertEquals("maya@paper.example", queued.toPreview)
        assertEquals(mapOf("work" to scheduled.sendAt), store.deliverySchedule())
        assertEquals(listOf(draft.id), store.draftRows().map { it.id })
        assertEquals(draft, store.openDraft("personal", draft.id))
        assertEquals("alex@harbor.example", store.identity(draft))
        assertEquals("alex@northwind.example", sender)

        // An app that never saw the answer may queue the same reply again.
        val again = runCatching { store.queue(scheduled, sender) }.exceptionOrNull()
        assertEquals("conflict", (again as? MailError)?.code)
        store.close()
        store = open()
        assertEquals(listOf(queued), store.outbox())

        val restored = store.cancelSend(queued)
        assertEquals(scheduled, restored)
        assertEquals("maya@paper.example", restored.to)
        assertEquals("review@paper.example", restored.cc)
        assertEquals("archive@northwind.example", restored.bcc)
        assertEquals(sender, store.identity(restored))
        val file = restored.attachments.single()
        assertEquals("estimate.txt" to "text/plain", file.name to file.mime)
        assertEquals("Synthetic estimate: USD 650", Base64.getDecoder().decode(file.data).decodeToString())
        assertTrue(store.outbox().isEmpty())
        assertEquals(listOf(draft.id, scheduled.id).sorted(), store.draftRows().map { it.id }.sorted())
    }
}
