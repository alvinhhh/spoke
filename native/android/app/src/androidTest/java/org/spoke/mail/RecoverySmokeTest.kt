package org.spoke.mail

import android.content.ContextWrapper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.NetworkType
import androidx.work.WorkInfo
import androidx.work.WorkManager
import androidx.work.await
import java.io.File
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.job
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/** Reopen the same sample store through JNI without reseeding it or running delivery. */
@RunWith(AndroidJUnit4::class)
class RecoverySmokeTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext
    private val directory = File(app.cacheDir, "recovery-" + UUID.randomUUID())
    private lateinit var engine: Engine

    // Recreate the vault each time. Nothing in the test holds the database key across a restart.
    private suspend fun openStore(): Engine {
        val vault = Vault(object : ContextWrapper(app) {
            override fun getNoBackupFilesDir() = directory
        }, sample = true)
        return openFixture(vault.store, vault.databaseKey())
    }

    @Before fun open() = runBlocking {
        engine = openStore()
        assertTrue(engine.accounts().isEmpty())
        val accounts = engine.sample()
        assertEquals(setOf("work", "personal"), accounts.map { it.id }.toSet())
        assertTrue(accounts.all { it.sample })
    }

    private suspend fun reopen() {
        engine.close()
        engine = openStore()
    }

    @After fun close() = runBlocking {
        if (::engine.isInitialized) engine.close()
        assertTrue(directory.deleteRecursively())
    }

    private suspend fun expectError(code: String, action: suspend () -> Unit) {
        try {
            action()
            fail("Expected MailError($code)")
        } catch (e: MailError) {
            assertEquals(code, e.code)
        }
    }

    @Test fun alertChoicesSurviveReopenAndRejectUnknownDeliveries() = runBlocking {
        suspend fun checkAlerts(work: Boolean, personal: Boolean) {
            assertEquals(setOf(
                AlertMailbox("work", work, null, null, false),
                AlertMailbox("personal", personal, null, null, false),
            ), engine.alertList().validated().toSet())
        }
        checkAlerts(false, false)
        engine.setAlerts("work", true)
        reopen()
        checkAlerts(true, false)
        for (account in listOf("work", "personal")) {
            expectError("conflict") { engine.acknowledgeAlert(account, "a".repeat(32), "b".repeat(32)) }
        }
        checkAlerts(true, false)
        engine.setAlerts("personal", true)
        engine.setAlerts("work", false)
        reopen()
        checkAlerts(false, true)
    }

    @Test fun savedSearchesAndArchiveStayWithTheirMailboxAcrossReopen() = runBlocking {
        val quote = ThreadKey("work", "quote")
        val weekend = ThreadKey("personal", "weekend")
        engine.saveSearch("work", "Maya", "revised quote")
        engine.saveSearch("personal", "Maya", "ceramics")
        val receipt = engine.mutate(listOf(quote), Mutation.archive)
        reopen()
        assertTrue(engine.list("work").rows.none { it.key == quote })
        assertTrue(engine.list("personal").rows.any { it.key == weekend })
        val work = engine.searches("work").getValue("Maya")
        val personal = engine.searches("personal").getValue("Maya")
        val hit = engine.list("work", Folder.all, work).rows.single()
        assertEquals(quote, hit.key)
        assertEquals("archive", hit.folder)
        assertEquals(weekend, engine.list("personal", Folder.all, personal).rows.single().key)
        assertTrue(engine.list("personal", Folder.all, work).rows.isEmpty())
        assertTrue(engine.list("work", Folder.all, personal).rows.isEmpty())
        engine.undo(receipt.receipt)
        engine.saveSearch("work", "Maya", null)
        reopen()
        assertTrue(engine.list("work").rows.any { it.key == quote })
        assertFalse(engine.searches("work").containsKey("Maya"))
        assertEquals("ceramics", engine.searches("personal")["Maya"])
    }

    @Test fun undoDiscardReopensOnlyTheOriginalReplyFromTheSameMailbox() = runBlocking {
        val thread = ThreadKey("work", "quote")
        val started = engine.beginReply(thread, Mode.reply)
        val original = engine.save(started.draft.copy(body = "Hold this quote through Friday.", revision = 1,
            sendAt = System.currentTimeMillis() / 1000 + 86400))
        val sender = engine.identity(original)
        val parent = engine.replySource(thread, original.id)
        engine.discard("work", original.id, original.revision)
        reopen()
        val recoveryId = UUID.randomUUID().toString().replace("-", "")
        val copy = engine.recoverDraft(original, sender, recoveryId, undoDiscard = true)
        assertNotEquals(original.id, copy.id)
        assertNull(copy.sendAt)
        assertEquals(thread, copy.key)
        reopen()
        val resumed = engine.beginReply(thread, Mode.reply)
        assertTrue(resumed.resumed)
        assertEquals(copy, resumed.draft)
        assertEquals(sender, engine.identity(copy))
        assertEquals(parent.message.id, engine.replySource(thread, copy.id).message.id)
        assertEquals(copy, engine.recoverDraft(original, sender, recoveryId, undoDiscard = true))
        assertFalse(engine.beginReply(ThreadKey("personal", "weekend"), Mode.reply).resumed)
        assertFalse(engine.beginReply(thread, Mode.replyAll).resumed)
        assertEquals(listOf(copy.id), engine.draftRows().map { it.id })
        assertTrue(engine.outbox().isEmpty())
    }

    @Test fun undoWindowAndRecipientSurviveRescheduling() = runBlocking {
        val draft = engine.compose("work", Mode.reply, "quote")
        val reply = engine.save(draft.copy(
            body = "Please hold the estimate until Friday." + draft.body,
            cc = "review@paper.example", bcc = "archive@northwind.example",
            revision = draft.revision + 1,
        ))
        val sender = engine.identity(reply)
        val start = System.currentTimeMillis() / 1000
        val queued = engine.queue(reply, sender, andDone = true, undoSend = UndoSend.Thirty)
        val end = System.currentTimeMillis() / 1000
        assertTrue(queued.due in (start + 30)..(end + 30))
        assertTrue(queued.doneAfterSend)
        assertEquals(reply.to, queued.toPreview)
        assertTrue(engine.outbox("personal").isEmpty())

        assertEquals(mapOf("work" to queued.due), engine.deliverySchedule())
        assertEquals(queued.due, engine.status("work").nextSendAt)
        assertNull(engine.status("personal").nextSendAt)
        val moved = engine.rescheduleSend(queued, end + 3600)
        assertEquals(queued.toPreview, moved.toPreview)
        assertEquals(end + 3600, moved.due)
        reopen()
        assertEquals(listOf(moved), engine.outbox("work"))
        assertEquals(mapOf("work" to moved.due), engine.deliverySchedule())
        expectError("conflict") { engine.cancelSend(queued) }
        assertEquals(moved.due, engine.status("work").nextSendAt)
        val restored = engine.cancelSend(moved)
        assertEquals(reply.body, restored.body)
        assertEquals(reply.to, restored.to)
        assertEquals(reply.cc, restored.cc)
        assertEquals(reply.bcc, restored.bcc)
        assertEquals(sender, engine.identity(restored))
        assertTrue(engine.outbox().isEmpty())
        assertTrue(engine.deliverySchedule().isEmpty())
        assertNull(engine.status("work").nextSendAt)
    }

    @Test fun deliveryDeadlinesSurviveReopenAndCancelIndependently() = runBlocking {
        val later = System.currentTimeMillis() / 1000 + 3600
        suspend fun schedule(account: String, thread: String, at: Long): Outbox {
            val draft = engine.compose(account, Mode.reply, thread)
            val reply = engine.save(draft.copy(
                body = "Friday works." + draft.body, sendAt = at, revision = draft.revision + 1,
            ))
            return engine.queue(reply, engine.identity(reply))
        }
        val work = schedule("work", "quote", later)
        val home = schedule("personal", "weekend", later + 90)
        reopen()
        assertEquals(mapOf("work" to later, "personal" to later + 90), engine.deliverySchedule())
        val first = engine.rescheduleSend(home, later - 60)
        assertEquals(mapOf("work" to later, "personal" to first.due), engine.deliverySchedule())
        engine.cancelSend(first)
        reopen()
        assertNull(engine.status("personal").nextSendAt)
        assertEquals(mapOf("work" to work.due), engine.deliverySchedule())
        assertEquals(work, engine.outbox().single())
        engine.cancelSend(work)
        assertTrue(engine.deliverySchedule().isEmpty())
    }

    @Test fun restoredDeadlineEnqueuesOneNetworkWake() = runBlocking {
        // WorkManager uses the application database. Only touch the isolated device test package.
        assumeTrue(app.packageName == "org.spoke.mail.devicecheck")
        val host = app as Spoke
        val draft = engine.compose("work", Mode.reply, "quote")
        val reply = engine.save(draft.copy(
            body = "Friday works." + draft.body, sendAt = host.now() + 3600,
            revision = draft.revision + 1,
        ))
        val queued = engine.queue(reply, engine.identity(reply))
        reopen()
        val due = engine.deliverySchedule().getValue("work")
        assertEquals(queued.due, due)
        val manager = WorkManager.getInstance(app)
        val name = "mail-false-$due"
        suspend fun pending() = withTimeout(10_000) {
            manager.getWorkInfosForUniqueWorkFlow(name).first().filterNot { it.state.isFinished }
        }
        assertTrue(pending().isEmpty())
        try {
            host.keepDeliveryWake(due)
            val first = pending().single()
            assertEquals(WorkInfo.State.ENQUEUED, first.state)
            assertEquals(NetworkType.CONNECTED, first.constraints.requiredNetworkType)
            assertTrue(MailWorker::class.java.name in first.tags)
            assertTrue(first.nextScheduleTimeMillis in due * 1000L..due * 1000L + 15_000)
            host.keepDeliveryWake(due)
            assertEquals(first.id, pending().single().id)
        } finally {
            manager.cancelUniqueWork(name).await()
        }
        assertTrue(pending().isEmpty())
    }

    @Test fun twoRecipientDraftKeepsItsFooterOffAcrossRestartWithoutSending() = runBlocking {
        val recipients = listOf("maya@paper.example", "jo@paper.example")
        val sent = engine.list(view = Folder.sent).rows.map { it.key }
        val defaults = engine.tracking.defaults(engine.accounts().single { it.id == "work" }).settings
        assertTrue(defaults.spokeFooter)
        assertFalse(defaults.pixel)
        assertFalse(defaults.receipt)
        val withoutFooter = defaults.copy(spokeFooter = false)

        suspend fun edit(draft: Draft, fresh: Boolean, change: (Editor) -> Unit) = coroutineScope {
            // Keep the window reads and the saves that outlive it inside this test's store lifetime.
            val host = object : Host by (app as Spoke) { override val scope = this@coroutineScope }
            val account = engine.accounts().single { it.id == draft.accountId }
            val editor = Editor(host, engine, this, account, draft, newMessage = fresh) { fail("Unexpected editor notice") }
            coroutineContext.job.children.toList().joinAll()
            change(editor)
            var closed = false
            editor.close { closed = true }
            coroutineContext.job.children.toList().joinAll()
            assertTrue("Save and close failed", closed)
            editor.draft
        }

        val saved = edit(engine.compose("work", Mode.new), fresh = true) { editor ->
            editor.edit { copy(to = recipients.joinToString(", "), subject = "Paper proofs", body = "Are these final?") }
            assertEquals(defaults, editor.tracking.shown)
            editor.tracking.includeFooter(false)
            // Close immediately, without waiting for a separate delivery settings write.
        }
        suspend fun assertUnsent() {
            assertEquals(listOf("work" to saved.id), engine.draftRows().map { it.accountId to it.id })
            assertTrue(engine.outbox().isEmpty())
            assertTrue(engine.deliverySchedule().isEmpty())
            assertEquals(sent, engine.list(view = Folder.sent).rows.map { it.key })
        }
        assertUnsent()
        reopen()
        val restored = engine.openDraft("work", saved.id)
        assertEquals(saved, restored)
        assertNull(restored.sendAt)
        edit(restored, fresh = false) { editor ->
            assertEquals(withoutFooter, editor.tracking.shown)
            val review = requireNotNull(editor.separateSend)
            assertEquals(recipients, review.recipients)
            assertEquals(withoutFooter, review.delivery)
            assertNull(editor.pendingSendReview)
        }
        assertEquals(defaults, engine.tracking.defaults(engine.accounts().single { it.id == "work" }).settings)
        assertUnsent()
    }

    @Test fun sameRecipientKeepsSeparateSendersAndRecoverableDrafts() = runBlocking {
        val work = engine.compose("work", Mode.reply, "quote")
        val personal = engine.compose("personal", Mode.reply, "weekend")
        assertEquals("maya@paper.example", work.to)
        assertEquals(work.to, personal.to)
        assertTrue(work.body.contains("Northwind Studio") && !work.body.contains("Cheers,"))
        assertTrue(personal.body.contains("Cheers,") && !personal.body.contains("Northwind Studio"))
        val fromWork = engine.identity(work)
        val fromPersonal = engine.identity(personal)
        assertEquals("alex@northwind.example", fromWork)
        assertEquals("alex@harbor.example", fromPersonal)

        val coffee = engine.save(personal.copy(body = "Coffee sounds good." + personal.body, revision = personal.revision + 1))
        val estimate = engine.save(work.copy(body = "Please confirm the estimate." + work.body, revision = work.revision + 1))
        val corrected = engine.save(estimate.copy(
            body = "Can you hold USD 650 through Friday?" + work.body,
            revision = estimate.revision + 1,
            sendAt = System.currentTimeMillis() / 1000 + 86400,
        ))
        expectError("conflict") { engine.queue(estimate, fromWork) }
        expectError("wrongAccount") { engine.queue(corrected, fromPersonal) }
        assertTrue(engine.outbox().isEmpty())
        val queued = engine.queue(corrected, fromWork)
        assertEquals("queued", queued.state)
        assertEquals(requireNotNull(corrected.sendAt), queued.due)

        reopen()
        assertEquals(listOf(queued), engine.outbox("work"))
        assertTrue(engine.outbox("personal").isEmpty())
        assertEquals(listOf("personal" to coffee.id), engine.draftRows().map { it.accountId to it.id })
        assertTrue(queued.ticket.isNotBlank())
        expectError("conflict") { engine.cancelSend(queued.copy(accountId = "personal")) }
        expectError("conflict") { engine.cancelSend(queued.copy(ticket = "")) }
        assertEquals(listOf(queued), engine.outbox())
        assertEquals(corrected, engine.cancelSend(queued))
        val replacement = engine.queue(corrected, fromWork, expectedRevision = corrected.revision)
        assertEquals(queued.draftId, replacement.draftId)
        assertTrue(queued.ticket != replacement.ticket)
        reopen()
        expectError("conflict") { engine.cancelSend(queued) }
        assertEquals(listOf(replacement), engine.outbox("work"))
        assertEquals(corrected, engine.cancelSend(replacement))
        reopen()
        assertTrue(engine.outbox().isEmpty())
        for ((draft, sender) in listOf(corrected to fromWork, coffee to fromPersonal)) {
            val recovered = engine.openDraft(draft.accountId, draft.id)
            assertEquals(draft, recovered)
            assertEquals(sender, engine.identity(recovered))
        }
    }

    @Test fun correctedQuoteCitesWorkMailAndCannotReplaceANewerSavedEdit() = runBlocking {
        engine.setLocalAI("work", true)
        val draft = engine.compose("work", Mode.reply, "quote")
        val proposal = engine.suggest(draft, "Reply asking whether they can hold the corrected quote through Friday.")
        assertTrue(proposal.message.contains("USD 650"))
        assertFalse(proposal.message.contains("800"))
        assertEquals(listOf("q2"), proposal.sourceIds)
        assertTrue(proposal.warnings.isEmpty())
        val wrong = engine.suggestionWarnings(proposal.proposalId, draft, "Would EUR 650 or USD 800 work by Monday?")
        assertEquals(setOf("EUR 650", "USD 800", "Monday"), wrong.map { it.text }.toSet())
        assertTrue(engine.suggestionWarnings(proposal.proposalId, draft, "Is USD 650 due on Friday?").isEmpty())
        val source = proposal.sourceIds.single()
        val message = engine.thread(ThreadKey("work", "quote")).single { it.id == source }
        val info = requireNotNull(message.fileAt(0))
        assertTrue(message.attachments.first().data.isEmpty())
        expectError("unavailable") { engine.attachment(message.copy(accountId = "personal"), 0) }
        expectError("conflict") {
            engine.attachment(message.copy(attachmentInfo = listOf(info.copy(version = "stale"))), 0)
        }
        val file = engine.attachment(message, 0)
        assertEquals(info.bytes, Base64.getDecoder().decode(file.data).size.toLong())
        assertTrue(Base64.getDecoder().decode(file.data).decodeToString().contains("USD 650"))
        val edited = engine.save(draft.copy(
            body = "I need another day to review." + draft.body,
            attachments = listOf(file),
            revision = draft.revision + 1,
        ))
        // The old window still has the exact revision that the suggestion was made for.
        expectError("conflict") { engine.applySuggestion(proposal.proposalId, draft) }
        reopen()
        assertEquals(edited, engine.openDraft("work", edited.id))
        expectError("unavailable") { engine.openDraft("personal", edited.id) }
        assertTrue(engine.outbox().isEmpty())
    }
}
