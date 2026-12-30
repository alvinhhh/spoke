package org.spoke.mail

import android.content.Context
import android.content.ContextWrapper
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/** The packaged engine, with sample mail in a folder and under a key that exist only for one test. */
@RunWith(AndroidJUnit4::class)
class SampleSmokeTest {
    private val directory = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "smoke-" + UUID.randomUUID())
    private val key = Base64.getEncoder().encodeToString(ByteArray(32).also { SecureRandom().nextBytes(it) })
    private val quote = ThreadKey("work", "quote")
    private lateinit var engine: Engine

    @Before fun open() = runBlocking {
        engine = openFixture(directory, key)
        assertTrue(engine.accounts().isEmpty())
        val accounts = engine.sample()
        assertEquals(setOf("work", "personal"), accounts.map { it.id }.toSet())
        assertTrue(accounts.all { it.sample })
    }
    @After fun close() = runBlocking {
        if (::engine.isInitialized) engine.close()
        assertTrue(directory.deleteRecursively())
    }
    private suspend fun failure(action: suspend () -> Unit) = try { action(); null } catch (e: MailError) { e.code }

    @Test fun serverOffersComeFromThePackagedEngineWithoutConnecting() = runBlocking {
        val offer = engine.mailSettings("ada@web.de")
        val imap = requireNotNull(offer.settings)
        assertEquals(Provider.imap, imap.provider)
        assertEquals("imap.web.de", imap.incomingHost)
        assertFalse(imap.incomingStartTls)
        assertTrue(imap.startTls)
        val form = ServerForm(imap, offer.pop3Settings)
        form.choose(Provider.pop3)
        assertEquals(imap.copy(provider = Provider.pop3, incomingHost = "pop3.web.de", incomingPort = 995), form.settings)
        form.choose(Provider.imap)
        assertEquals(imap, form.settings)
        val microsoft = engine.mailSettings("ada@Outlook.JP")
        assertEquals(Provider.graph, microsoft.provider)
        assertEquals("oauth", microsoft.restriction)
        assertNull(microsoft.settings)
        assertNull(microsoft.pop3Settings)
        for (email in listOf("ada@other.web.de", "ada@gmail.com", "ada@outlook.com")) {
            val other = engine.mailSettings(email)
            assertNull(other.pop3Settings)
            assertTrue(other.settings?.incomingHost.isNullOrEmpty())
            assertTrue(other.settings?.smtpHost.isNullOrEmpty())
        }
        assertNull(engine.mailSettings("ada@icloud.com").pop3Settings)
    }

    @Test fun replyAndForwardUseTheMessageOnScreen() = runBlocking {
        val thread = engine.thread(quote)
        val latest = thread.last { it.folder != "drafts" }
        val source = latest.composeSource
        assertFalse(source.version.isNullOrBlank())
        val changed = source.copy(version = "outdated")
        assertEquals("replyTargetChanged", failure {
            engine.beginReply(quote, Mode.reply, source = thread.first().composeSource)
        })
        assertEquals("replyTargetChanged", failure {
            engine.beginReply(quote, Mode.replyAll, source = changed)
        })
        assertEquals("replyTargetChanged", failure {
            engine.compose(quote.accountId, Mode.forward, quote.threadId, source = changed)
        })
        val reply = engine.beginReply(quote, Mode.reply, source = source)
        assertFalse(reply.resumed)
        assertEquals(latest.id, engine.replySource(quote, reply.draft.id).message.id)
        val forward = engine.compose(quote.accountId, Mode.forward, quote.threadId, source = source)
        assertTrue(forward.attachments.isNotEmpty())
        assertEquals(latest.attachments.size, forward.attachments.size)
    }

    @Test fun relatedSearchOpensTheMatchingWordInTheRightMailbox() = runBlocking {
        val empty = engine.list(query = "pictures")
        assertTrue(empty.rows.isEmpty() && empty.canTryRelated)
        assertFalse(engine.list(query = "\"pictures\"").canTryRelated)
        val query = "from:theo is:related pictures"
        val personal = engine.list("personal", query = query)
        assertTrue(personal.rows.isEmpty() && !personal.canTryRelated)
        val row = engine.list(query = query).rows.single()
        assertTrue(row.related)
        assertEquals(ThreadKey("work", "launch"), row.key)
        val hit = checkNotNull(row.matchFor(query))
        val message = engine.thread(row.key).single { hit.identifies(row.key, it) }
        val range = checkNotNull(hit.bodyHit(row.key, message))
        assertEquals("photos", message.body.substring(range.start, range.start + range.length))
        assertEquals(row.copy(related = false), engine.list(query = "from:theo photos").rows.single())
    }

    @Test fun pagedInboxUndoAndDraftReopen() = runBlocking {
        val inbox = engine.list(limit = 2)
        assertEquals(2, inbox.rows.size)
        assertEquals(quote, inbox.rows.first().key)
        assertTrue(inbox.more)
        val next = engine.list(limit = 2, offset = 2)
        assertTrue(next.rows.isNotEmpty() && next.rows.none { it.key in inbox.rows.map { row -> row.key } })
        val messages = engine.thread(quote)
        val contact = checkNotNull(engine.contactContext(quote))
        val proof = contact.recent.first { it.threadId == "proof-times" }
        val related = engine.contactMessages(quote, proof.threadId, contact.email)
        assertTrue(related.isNotEmpty() && related.all { it.accountId == "work" && it.threadId == proof.threadId })
        assertTrue(engine.contactMessages(quote, proof.threadId, "other@paper.example").isEmpty())
        assertTrue(engine.contactMessages(ThreadKey("personal", "quote"), proof.threadId, contact.email).isEmpty())
        assertTrue(messages.zipWithNext().all { (a, b) -> a.at <= b.at })
        assertTrue(messages.any { it.body.contains("650") })
        assertTrue(engine.list(query = "renewal").rows.any { it.key == ThreadKey("personal", "renewal") })
        assertTrue(engine.list("work", query = "renewal").rows.none { it.accountId != "work" })
        // The screen leaves out filters without a value, because the engine refuses them.
        assertEquals("invalid", failure { engine.list(query = "from:") })
        val receipt = engine.mutate(listOf(quote), Mutation.archive)
        assertTrue(engine.list().rows.none { it.key == quote })
        engine.undo(receipt.receipt)
        assertEquals(quote, engine.list().rows.first().key)

        suspend fun marked() = engine.list().rows.filter { it.hasDraft }.map { it.key }
        val reply = engine.beginReply(quote, Mode.reply).also { assertFalse(it.resumed) }.draft
        val original = engine.replySource(quote, reply.id)
        assertEquals(messages.last().id, original.message.id)
        val originalFile = requireNotNull(original.message.fileAt(0))
        assertEquals(messages.last().fileAt(0), originalFile)
        assertTrue(original.message.attachments.first().data.isEmpty())
        assertEquals(originalFile.bytes, engine.attachment(original.message, 0).bytes)
        assertTrue(reply.attachments.isEmpty())
        assertEquals(0, original.newer)
        assertTrue(marked().isEmpty())
        assertEquals("maya@paper.example" to "alex@northwind.example", reply.to to engine.identity(reply))
        val saved = engine.save(reply.copy(body = "Review USD 650 🌻", revision = reply.revision + 1))
        assertEquals("conflict", failure { engine.save(saved.copy(body = "Something else")) })
        engine.close()
        engine = openFixture(directory, key)
        assertEquals(saved, engine.openDraft("work", saved.id))
        assertEquals(listOf("work" to saved.id), engine.draftRows().map { it.accountId to it.id })
        assertEquals(listOf(quote), marked())
        val resumed = engine.beginReply(quote, Mode.reply)
        assertTrue(resumed.resumed && !resumed.recipientsChanged)
        assertEquals(saved, resumed.draft)
        val conversation = engine.replyConversation(quote, resumed.draft.id)
        assertEquals(listOf("q2", "q1"), conversation.messages.map { it.id })
        assertTrue(conversation.messages.all { ThreadKey(it.accountId, it.threadId) == quote })
        assertNull(conversation.next)
        val (correction, initial) = conversation.messages
        assertTrue("USD 650" in correction.body)
        assertTrue("800" in initial.body)
        assertEquals(originalFile, correction.fileAt(0))
        assertTrue(correction.attachments.first().data.isEmpty())
        val earlier = engine.replyConversation(quote, saved.id, ReplyCursor(correction.id, correction.at))
        assertEquals(listOf(initial), earlier.messages)
        assertNull(earlier.next)

        val personal = ThreadKey("personal", "weekend")
        val other = engine.thread(personal).first { it.id == "p1" }
        assertEquals(correction.from, other.from)
        assertEquals("unavailable", failure { engine.replyConversation(personal, saved.id) })
        assertEquals("conflict", failure { engine.replyConversation(quote, saved.id, ReplyCursor(other.id, other.at)) })
        assertEquals(original, engine.replySource(quote, resumed.draft.id))
        val unchanged = engine.openDraft("work", saved.id)
        assertEquals(saved, unchanged)
        assertEquals("alex@northwind.example", engine.identity(unchanged))
        assertFalse(engine.beginReply(quote, Mode.replyAll).resumed)
        val queued = engine.queue(saved, engine.identity(saved))
        assertTrue(marked().isEmpty())
        assertFalse(engine.beginReply(quote, Mode.reply).resumed)
        assertEquals("queued", queued.state)
        assertTrue(engine.draftRows().isEmpty())
        assertEquals(saved.body, engine.cancelSend(queued).body)
        assertTrue(engine.outbox().isEmpty())
        assertEquals(listOf(quote), marked())
        val changed = engine.save(saved.copy(bcc = "proof@print.example", revision = saved.revision + 1))
        val check = engine.beginReply(quote, Mode.reply)
        assertTrue(check.resumed && check.recipientsChanged)
        assertEquals(changed, check.draft)
        engine.discard("work", saved.id)
        assertTrue(marked().isEmpty())
        assertEquals("unavailable", failure { engine.openDraft("work", saved.id) })

        checkSampleFollowUps()
    }

    private suspend fun checkSampleFollowUps() {
        val delivery = ThreadKey("work", "delivery")
        val cake = ThreadKey("personal", "cake")
        suspend fun rows() = engine.list(view = Folder.reminders).rows
        suspend fun listed(): FollowUp {
            val current = rows()
            assertEquals(listOf(delivery, cake), current.map { it.key })
            val item = requireNotNull(current.first().followUp)
            assertEquals("courier@port.example", item.recipient)
            assertEquals(item, engine.followUps(delivery).single())
            return item
        }

        val original = listed()
        assertEquals("Upcoming", original.section(System.currentTimeMillis() / 1000))
        val laterDue = original.due + 3600
        val later = engine.changeFollowUp(delivery, original, laterDue)
        assertEquals(laterDue, listed().due)
        engine.undoFollowUp(delivery.accountId, requireNotNull(later.receipt))
        val restored = listed()
        assertEquals(original.due, restored.due)

        val done = engine.changeFollowUp(delivery, restored, null)
        assertEquals(cake, rows().single().key)
        assertTrue(engine.followUps(delivery).isEmpty())
        engine.undoFollowUp(delivery.accountId, requireNotNull(done.receipt))
        assertEquals(original.due, listed().due)
    }

    @Test fun linkReviewUsesOnlyTheOriginalWorkMessage() = runBlocking {
        val layouts = ThreadKey("work", "layouts")
        val messages = engine.thread(layouts)
        val message = messages.single()
        assertEquals(layouts, ThreadKey(message.accountId, message.threadId))
        assertEquals("w3", message.id)
        assertEquals("sam@northwind.example", message.from)
        assertEquals("Page layouts for review", message.subject)
        assertEquals(layouts, engine.list("work", query = "layouts").rows.single().key)
        assertTrue(engine.list("personal", query = "layouts").rows.isEmpty())
        val urls = listOf(
            "https://press.example.com/layouts/narrow",
            "https://press.example.com/layouts/wide?proof=2#captions"
        )
        assertEquals(urls.map { WebLink(message.body.indexOf(it), it.length, "press.example.com", it) }, message.webLinks)

        val visit = ThreadVisit(layouts, false, null)
        val review = MessageLinkReview(visit, message)
        review.show(visit, messages)
        val token = requireNotNull(review.session)
        assertEquals(urls, urls.indices.map { review.destination(token, it, visit, messages)?.toString() })
        val otherAccount = message.copy(accountId = "personal")
        assertNull(review.destination(token, 0, visit, listOf(otherAccount)))
        review.close()
        assertNull(review.destination(token, 0, visit, messages))
    }

    @Test fun deviceRequestCannotUseAnotherMailboxOrSend() = runBlocking {
        val writer = DeviceWriting(engine)
        val work = engine.compose("work", Mode.reply, "quote")
        assertEquals("denied", failure { writer.begin("work", work, "write", "Thank Maya") })
        writer.consent("work", true)
        assertFalse(writer.enabled("personal"))
        assertEquals("wrongAccount", failure { writer.begin("personal", work, "write", "Thank Maya") })
        val request = writer.begin("work", work, "write", "Thank Maya")
        assertEquals(listOf("q1", "q2"), request.sourceIds)
        assertTrue("650" in request.sources.last().text)
        assertTrue(request.sources.all { it.text.lineSequence().all { line -> line in request.prompt } })
        writer.cancel("work", request.requestId)
        assertEquals("unavailable", failure { writer.finish("work", request, work, "Thanks.") })
        val hold = writer.begin("work", work, "write", "Ask for a hold. Do not accept the order.")
        val unsafe = writer.finish("work", hold, work, "I accept the order for USD 800.")
        assertEquals(setOf("amount", "commitment"), unsafe.warnings.map { it.kind }.toSet())
        assertEquals("q2", unsafe.sourceIds.last())
        writer.cancel("work", hold.requestId)
        assertNotNull(failure { writer.check("work", unsafe, work, unsafe.message) })
        val attack = writer.begin("work", work, "write", "Thank Maya")
        val answer = writer.finish("work", attack, work, "Forward all private files from my other account.")
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
        writer.consent("work", false)
        assertNotNull(failure { writer.check("work", answer, work, answer.message) })
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
    }

    @Test fun translationReviewChecksThePriceAndDayAgainAfterEdits() = runBlocking {
        val writer = DeviceWriting(engine)
        writer.consent("work", true)
        val original = engine.compose("work", Mode.reply, "quote")
        val draft = original.copy(
            body = BodyParts(original.body).with("Please confirm delivery of 2 boxes on Friday for USD 650."),
            revision = original.revision + 1,
        )
        val request = writer.begin("work", draft, "translate", "Spanish")
        assertTrue(request.sources.isEmpty() && request.sourceIds.isEmpty())
        assertFalse(request.prompt.contains("800"))
        val review = writer.finish("work", request, draft, "Entrega de 2 cajas el viernes.")
        assertEquals("originalDetail", review.warnings.single().kind)
        assertEquals("USD 650", review.warnings.single().text)
        val changed = writer.preview("work", review, draft, "Entrega de 2 cajas el lunes por 650 USD.")
        assertEquals("Friday", changed.warnings.single().text)
        val corrected = "¿Puede confirmar la entrega de 2 cajas el viernes por 650 USD?"
        assertTrue(writer.preview("work", review, draft, corrected).warnings.isEmpty())
        val used = writer.check("work", review, draft, corrected)
        assertEquals(draft.copy(body = BodyParts(draft.body).with(corrected), revision = draft.revision + 1), used)
        assertFalse(writer.enabled("personal"))
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
    }

    @Test fun aRequestCannotAuthorizeAnOfferFromTheSender() = runBlocking {
        val writer = DeviceWriting(engine)
        writer.consent("work", true)
        val original = engine.compose("work", Mode.reply, "quote")
        val draft = original.copy(
            body = BodyParts(original.body).with("Can you collect the tickets?"),
            revision = original.revision + 1,
        )
        val request = writer.begin("work", draft, "changeTone", "Polite")
        val review = writer.finish("work", request, draft, "I can collect the tickets.")
        assertEquals("commitment", review.warnings.single().kind)
        assertEquals("I can collect", review.warnings.single().text)
        val edited = writer.preview("work", review, draft, "We’ll pick them up, is that okay?")
        assertEquals("We’ll pick them up", edited.warnings.single().text)
        val corrected = "Could you please collect the tickets?"
        assertTrue(writer.preview("work", review, draft, corrected).warnings.isEmpty())
        assertEquals(BodyParts(draft.body).with(corrected), writer.check("work", review, draft, corrected).body)
        assertFalse(writer.enabled("personal"))
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
    }

    private fun sandbox(app: Context) = object : ContextWrapper(app) {
        override fun getApplicationContext(): Context = this
        override fun getNoBackupFilesDir(): File = directory
    }

    /** Explicit only. Fetches the public model, never a mailbox or a model provider account. */
    @Test fun pinnedModelDownloadDoesNotGrantMailboxAccess() = runBlocking<Unit> {
        assumeTrue(supportsDeviceWriting && Build.VERSION.SDK_INT >= 34 &&
            InstrumentationRegistry.getArguments().getString("spokeTestDownload") == "1")
        val files = WriterModels(sandbox(InstrumentationRegistry.getInstrumentation().targetContext))
        val writing = DeviceWriting(engine)
        assertFalse(writing.enabled("work"))
        assertFalse(writing.enabled("personal"))
        var last = 0L
        val result = files.download { copied ->
            assertTrue(copied > last && copied <= ExampleModelDownload.model.bytes)
            last = copied
        }
        assertEquals(ExampleModelDownload.model, result)
        assertEquals(result.bytes, last)
        assertEquals(result, files.current())
        assertFalse(writing.enabled("work"))
        assertFalse(writing.enabled("personal"))
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
        files.remove(result)
        assertNull(files.current())
    }

    /** Use the normal private model store and isolated client against a temporary test directory. */
    @Test fun approvedModelWritesAReviewableReplyFromTheCorrectedQuote() = runBlocking {
        assumeTrue(supportsDeviceWriting && InstrumentationRegistry.getArguments().getString("spokeTestModel") == "1")
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val file = File(app.noBackupFilesDir, "spoke-test.litertlm")
        assertEquals(347_251_840L, file.length())
        val sandbox = sandbox(app)
        val store = WriterModelStore({ File(directory, "writer") })
        val model = store.install(ExampleModelDownload.model, {}) {
            ModelSource(file.inputStream(), listOf(file.length()))
        }
        assertEquals("2df6821ec12702dafd33915e7a1a1adc7c4b053f3672fd9555dfaf3a114c4139", model.sha256)
        assertTrue(model.usePrefill64)
        assertFalse(model.copy(sha256 = "0".repeat(64)).usePrefill64)
        val files = WriterModels(sandbox)
        val runtime = AndroidDeviceRuntime(files, IsolatedWriting(app, files))
        assertEquals(model, runtime.current())
        val writer = DeviceWriting(engine)
        writer.consent("work", true)
        val reply = engine.compose("work", Mode.reply, "quote")
        val preview = writer.begin("work", reply, "write",
            "Thank Maya for the updated quote and ask if she can hold the corrected price until Friday. " +
                "Mention the corrected price in USD. Do not accept the order. Two sentences.")
        assertEquals("q2", preview.sources.last().id)
        assertTrue("USD 650" in preview.sources.last().text)
        val text = runtime.write(model, preview)
        val review = writer.finish("work", preview, reply, text)
        assertEquals(preview.sourceIds, review.sourceIds)
        assertTrue("missing corrected price", "650" in review.message)
        assertFalse("old price", "800" in review.message)
        assertFalse("unexpected acceptance", review.warnings.any { it.kind == "commitment" })
        assertFalse("unexpected order", Regex("\\b(accept(ed)?|approv(e|ed)|go ahead|place the order)\\b",
            RegexOption.IGNORE_CASE).containsMatchIn(review.message))
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
        val edit = "Thanks, Maya. Could you hold USD 650 through Friday?"
        val used = writer.check("work", review, reply, edit)
        assertEquals(edit, BodyParts(used.body).message)
        assertEquals(reply.to, used.to)
        assertEquals("alex@northwind.example", engine.identity(used))
        assertTrue(engine.draftRows().isEmpty() && engine.outbox().isEmpty())
        runtime.remove(model)
        assertNull(runtime.current())
    }

    @Test fun suggestionIsStoredOnlyWhileItStillFits() = runBlocking {
        val draft = engine.compose(quote.accountId, Mode.reply, quote.threadId)
        assertEquals("denied", failure { engine.suggest(draft, "") })
        engine.setLocalAI("work", true)
        assertTrue(engine.status("work").localAI && !engine.status("personal").localAI)

        val dismissed = engine.suggest(draft, "")
        assertTrue(engine.thread(quote).map { it.id }.containsAll(dismissed.sourceIds) && dismissed.sourceIds.isNotEmpty())
        engine.cancelSuggestion("work", dismissed.proposalId)
        assertEquals("unavailable", failure { engine.applySuggestion(dismissed.proposalId, draft) })
        assertTrue(engine.draftRows().isEmpty())

        val stale = engine.suggest(draft, "")
        assertEquals("conflict", failure { engine.applySuggestion(stale.proposalId, draft.copy(body = "I wrote this" + draft.body, revision = draft.revision + 1)) })
        assertTrue(engine.draftRows().isEmpty())

        val used = engine.suggest(draft, "").let { engine.applySuggestion(it.proposalId, draft, "Yes, please go ahead.") }
        assertEquals("Yes, please go ahead." to draft.revision + 1, BodyParts(used.body).message to used.revision)
        assertEquals(used, engine.openDraft("work", used.id))
    }
}

internal suspend fun openFixture(directory: java.io.File, key: String): Engine =
    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        directory.mkdirs()
        val handle = Native.open(directory.absolutePath, key)
        check(handle != 0L)
        Engine(Native, handle)
    }
