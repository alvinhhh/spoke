package org.spoke.mail

import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class EditorTest {
    private val signature = "\n\n-- \nBest,\nAlex Chen\nNorthwind Studio"
    private val file = Attachment("plan.txt", "text/plain", "cGxhbg==")
    private class Setup(val host: TestHost, val editor: Editor) {
        val fake = host.fake
        val notices = mutableListOf<Notice>()
        fun saves() = fake.operations("save").map { it.getValue("draft").jsonObject }
        fun expected(op: String) = fake.operations(op).map { it.getValue("expectedRevision").jsonPrimitive.long }
        val stored get() = fake.drafts[editor.draft.id]
    }
    /** A reply in the sample quote thread, with suggestions turned on. */
    private suspend fun TestScope.reply(window: CoroutineScope = backgroundScope, sample: Boolean = true): Setup {
        val host = testHost()
        host.fake.install(sample); host.fake.assisted += "work"
        lateinit var setup: Setup
        val draft = host.engine.compose("work", Mode.reply, "quote")
        setup = Setup(host, Editor(host, host.engine, window, host.fake.accounts.first(), draft) { setup.notices += it })
        runCurrent()
        return setup
    }
    private fun JsonObject.revision() = getValue("revision").jsonPrimitive.long
    private suspend fun Setup.reviewed(scope: TestScope) = apply { editor.suggest(""); scope.runCurrent(); assertEquals(Assist.Reviewing, editor.assist) }

    @Test fun anUnavailableSenderNeverFallsBackToThePrimaryAddress() = runTest {
        val host = testHost()
        host.fake.install()
        val account = host.fake.accounts.first { it.id == "work" }
        val alias = "studio@northwind.example"
        val draft = host.engine.compose(account.id, Mode.new, sender = alias)
        host.fake.failures["identity"] = "offline"
        val editor = Editor(host, host.engine, host.scope, account, draft) {}
        assertEquals("", editor.from)
        assertFalse(editor.canStartWriting)
        editor.send { fail("Cannot queue until the sender is known") }
        runCurrent()
        assertTrue(editor.senderUnavailable)
        assertEquals("", editor.from)
        editor.edit { copy(to = "press@print.example", body = "Please check the count.") }
        editor.flush()
        runCurrent()
        assertEquals(editor.draft, host.fake.drafts[draft.id])
        assertFalse(editor.check())
        editor.send { fail("Cannot send without an identity") }
        assertTrue(host.fake.operations("queue").isEmpty())

        host.fake.failures.remove("identity")
        host.fake.answers["identity"] = JsonPrimitive("alex@harbor.example")
        editor.retrySender()
        runCurrent()
        assertEquals("", editor.from)
        assertTrue(editor.senderUnavailable)
        host.fake.answers["identity"] = JsonPrimitive(alias)
        editor.retrySender()
        editor.retrySender()
        runCurrent()
        assertEquals(alias, editor.from)
        assertFalse(editor.senderUnavailable)
        assertTrue(editor.canStartWriting)
        assertEquals(3, host.fake.operations("identity").size)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun stopDuringGenerationAndAskAgainAfterAStaleReviewBothReturnToInstructions() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.suggest("shorten")
        assertEquals(Assist.Writing, editor.assist)
        editor.ask()
        runCurrent()
        assertEquals(Assist.Asking, editor.assist)
        assertNull(editor.review)
        fixture.reviewed(this)
        editor.edit { copy(body = "New text") }
        assertNotNull(editor.review!!.stale)
        editor.ask()
        runCurrent()
        assertEquals(Assist.Asking, editor.assist)
        assertNull(editor.review)
        assertTrue(fixture.fake.operations("cancelSuggestion").isNotEmpty())
        assertTrue(fixture.fake.operations("queue").isEmpty())
    }

    // Saving

    @Test fun typingIsSavedOnceAfterAPause() = runTest {
        val it = reply()
        assertFalse(it.editor.saved)
        for (text in listOf("T", "Th", "Thanks")) { it.editor.edit { copy(body = text) }; advanceTimeBy(100) }
        assertTrue(it.saves().isEmpty())
        assertFalse(it.editor.saved)
        advanceTimeBy(300); runCurrent()
        assertEquals(listOf(3L), it.saves().map { save -> save.revision() })
        assertEquals("Thanks", it.stored?.body)
        assertTrue(it.editor.saved)
        it.editor.edit { copy(body = "Thanks again") }
        assertFalse(it.editor.saved)
    }

    @Test fun replyShowsTheNewestMailWithoutSendingIt() = runTest {
        val it = reply()
        assertEquals("q2", it.editor.latest?.id)
        it.fake.deliver(it.fake.thread(ThreadKey("work", "quote")).last().copy(id = "q3", body = "One more thing.", at = NOW))
        it.editor.threadChanged()
        assertEquals("q3", it.editor.latest?.id)
        it.editor.edit { copy(body = "Thanks.$signature") }
        launch { it.editor.send {} }; runCurrent()
        assertFalse("One more thing" in it.stored!!.body)
        val host = testHost()
        host.fake.install()
        val fresh = Editor(host, host.engine, host.scope, host.fake.accounts.first(), host.engine.compose("work", Mode.new)) {}
        runCurrent()
        assertNull(fresh.latest)
        assertEquals("unavailable", runCatching { fresh.original() }.exceptionOrNull()?.code)
        assertTrue(host.fake.operations("replySource").isEmpty())
    }

    @Test fun composerMovesAttachUpBeforeWrappingTheSendControlsTogether() {
        fun layout(width: Int, done: Int? = null) = composerLayout(width.dp, 84.dp, 32.dp, 65.dp, done?.dp)
        assertEquals(ComposerLayout.WithAttachment, layout(411))
        assertEquals(ComposerLayout.Inline, layout(320))
        assertEquals(ComposerLayout.Inline, layout(411, 81))
        assertEquals(ComposerLayout.Stacked, layout(320, 81))
        assertEquals(ComposerLayout.Stacked, composerLayout(411.dp, 150.dp, 160.dp, 130.dp, null))
        assertEquals(ComposerLayout.WithAttachment, composerLayout(720.dp, 150.dp, 160.dp, 130.dp, null))
    }

    @Test fun conversationActionUsesOnlyTheNonDraftMailInTheCurrentWindow() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        val latest = checkNotNull(editor.latest).copy(attachments = emptyList())
        val earlier = latest.copy(id = "earlier", at = latest.at - 1)
        val draft = latest.copy(id = "draft", folder = "drafts", attachments = listOf(file))
        val before = fake.calls.size
        suspend fun window(vararg messages: Message) {
            fake.answers["thread"] = Json.encodeToJsonElement(messages.toList())
            editor.threadChanged()
        }

        window(earlier.copy(attachments = listOf(file)), latest, draft)
        assertEquals(latest, editor.latest)
        assertEquals("View earlier messages and attachments", editor.conversationAction)
        window(earlier, latest, draft)
        assertEquals("View earlier messages", editor.conversationAction)
        window(latest.copy(attachments = listOf(file)))
        assertEquals("View message and attachments", editor.conversationAction)
        window(latest, draft)
        assertEquals("Review conversation", editor.conversationAction)
        window(draft)
        assertNull(editor.latest)
        assertEquals("Review conversation", editor.conversationAction)
        assertEquals(List(5) { "thread" }, fake.calls.drop(before).map { it.getValue("op").jsonPrimitive.content })
    }

    @Test fun originalIsReadOnlyOnRequestAndNeverFallsBackToTheLatestMessage() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        val original = checkNotNull(editor.latest)
        fake.deliver(original.copy(id = "q3", body = "A later message", at = NOW))
        editor.threadChanged()
        assertEquals("q3", editor.latest?.id)
        editor.edit { copy(body = "Unsaved text", attachments = listOf(file)) }
        val draft = editor.draft
        assertTrue(fake.operations("replySource").isEmpty())
        val before = fake.calls.size
        fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(original, 1))
        val source = editor.original()
        assertEquals(original, source.message)
        assertEquals("1 newer message in this conversation", source.notice)
        assertEquals("q3", editor.latest?.id)
        for (error in listOf("conflict", "unavailable")) {
            fake.failures["replySource"] = error
            assertEquals(error, runCatching { editor.original() }.exceptionOrNull()?.code)
        }
        assertEquals(List(3) { buildJsonObject {
            put("op", "replySource"); put("accountId", "work"); put("threadId", "quote"); put("draftId", draft.id)
        } }, fake.calls.drop(before))
        assertEquals(draft, editor.draft)
        assertNull(fixture.stored)
    }

    @Test fun draftKeepsItsAccountAndThread() = runTest {
        val it = reply()
        it.editor.edit { copy(id = "other", accountId = "personal", threadId = "renewal", body = "Moved") }
        assertEquals(listOf("work", "quote"), listOf(it.editor.draft.accountId, it.editor.draft.threadId))
        assertNotEquals("other", it.editor.draft.id)
    }

    @Test fun failedSaveIsReportedAndClosingAsksFirst() = runTest {
        val it = reply()
        it.fake.failures["save"] = "storage"
        it.editor.edit { copy(body = "Keep me") }
        advanceTimeBy(300); runCurrent()
        assertEquals("storage", it.editor.problem)
        assertFalse(it.editor.saved)
        var closed = false
        it.editor.close { closed = true }; runCurrent()
        assertTrue(it.editor.unsaved && !closed)
        it.fake.failures.clear()
        it.editor.close { closed = true }; runCurrent()
        assertTrue(closed)
        assertEquals("Keep me", it.stored?.body)
    }

    @Test fun aSuccessfulBackgroundRetryClearsTheFailedClosePrompt() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "Keep me") }
        it.fake.failures["save"] = "storage"
        it.editor.close { fail("A failed save must leave the editor open") }; runCurrent()
        assertTrue(it.editor.unsaved)
        it.fake.failures.clear()
        it.editor.flush(); runCurrent()
        assertTrue(it.editor.saved)
        assertFalse(it.editor.unsaved)
        assertEquals(it.editor.draft, it.stored)
    }

    @Test fun olderWindowNeverOverwritesANewerVersion() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "First") }
        advanceTimeBy(300); runCurrent()
        it.fake.drafts[it.editor.draft.id] = it.editor.draft.copy(body = "From another window", revision = 2)
        repeat(20) { index -> it.editor.edit { copy(body = "Edit $index") } }
        advanceTimeBy(300); runCurrent()
        assertEquals("conflict", it.editor.problem)
        assertEquals("From another window", it.stored?.body)
        assertEquals("Edit 19", it.editor.draft.body)
        assertEquals(listOf(-1L, 1L), it.expected("save"))
        it.editor.discard { fail("The other window's version must remain") }; runCurrent()
        assertEquals(listOf(1L), it.expected("discard"))
        assertEquals("From another window", it.stored?.body)
    }

    @Test fun lostRecoveryReplyReusesTheExactRequestAndSavesLaterEditsOnTheDetachedCopy() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "Original") }
        editor.flush(); runCurrent()
        fixture.host.engine.discard(editor.account.id, editor.draft.id, expectedRevision = 1)
        editor.edit { copy(body = "First edit", sendAt = NOW + 300, remindAt = NOW + 600) }
        editor.flush(); runCurrent()
        assertEquals("conflict", editor.problem)
        fake.loseReply += "recoverDraft"
        editor.recover { fail("The first response was lost") }; runCurrent()
        assertTrue(editor.recoveryPending)
        assertFalse(editor.needsNewCopy)
        assertFalse(editor.prepareNewCopy(editor.draft))
        val first = fake.drafts.values.single()
        val request = fake.operations("recoverDraft").single()
        assertTrue(request.getValue("recoveryId").jsonPrimitive.content.matches(Regex("[0-9a-f]{32}")))
        assertEquals(JsonPrimitive(editor.from), request["sender"])
        assertEquals(editor.draft, Json.decodeFromJsonElement<Draft>(request.getValue("draft")))
        editor.edit { copy(body = "New text", bcc = "pat@example.org", attachments = listOf(file)) }
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        assertEquals(listOf(request, request), fake.operations("recoverDraft"))
        assertEquals(editor.draft.copy(id = first.id, threadId = null, sendAt = null, remindAt = null, revision = 2), opened)
        assertEquals(opened, fake.drafts.values.single())
        assertEquals(1L, fixture.expected("save").last())
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun undoSendDoesNotResumeWritesToTheOriginalDuringRecovery() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "Original") }
        editor.flush(); runCurrent()
        val original = editor.draft
        val sent = editor.engine.queue(original, editor.from, expectedRevision = original.revision)
        editor.edit { copy(body = "Local edits") }
        editor.flush(); runCurrent()
        assertEquals("conflict", editor.problem)
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val request = fake.operations("recoverDraft").single()
        // The recorder includes the refused write that discovered the conflict.
        val beforeUndo = fixture.saves()
        assertEquals(listOf("Original", "Local edits"), beforeUndo.map { it.getValue("body").jsonPrimitive.content })
        assertTrue(beforeUndo.all { it.getValue("id").jsonPrimitive.content == original.id })
        assertEquals(listOf(-1L, original.revision), fixture.expected("save"))
        assertEquals(original, editor.engine.cancelSend(sent))
        editor.edit { copy(body = "After undo") }
        advanceTimeBy(500); runCurrent()
        editor.flush(); runCurrent()
        editor.close { fail("Close must wait for a decision") }; runCurrent()
        assertTrue(editor.unsaved)
        editor.edit { copy(body = "After the close prompt") }
        assertFalse(editor.unsaved)
        editor.send { fail("Cannot send the original") }; runCurrent()
        editor.discard { fail("Cannot discard the original") }; runCurrent()
        assertTrue(editor.recoveryPending)
        assertFalse(editor.needsNewCopy)
        assertFalse(editor.saved)
        assertEquals("conflict", editor.problem)
        val copy = fake.drafts.values.single { it.id != original.id }
        assertEquals("After undo", copy.body)
        val afterUndo = fixture.saves().drop(beforeUndo.size)
        assertEquals(copy, Json.decodeFromJsonElement<Draft>(afterUndo.single()))
        assertEquals(1L, fixture.expected("save").last())
        assertEquals(1, fake.operations("queue").size)
        assertTrue(fake.operations("discard").isEmpty())
        assertEquals(original, fixture.stored)
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        assertEquals(listOf(request, request), fake.operations("recoverDraft"))
        assertEquals("After the close prompt", opened?.body)
        assertEquals(copy.id, opened?.id)
        assertEquals(2L, fixture.expected("save").last())
        assertEquals(listOf(copy, opened), fixture.saves().drop(beforeUndo.size).map { Json.decodeFromJsonElement<Draft>(it) })
        assertNotEquals(original.id, opened?.id)
        assertEquals(original, fixture.stored)
    }

    @Test fun stoppingAfterARefusedCopyRetriesTheExactRequestWithoutAnotherKeystroke() = runTest {
        val window = CoroutineScope(backgroundScope.coroutineContext + Job())
        val fixture = reply(window)
        val editor = fixture.editor
        editor.edit { copy(body = "Not yet stored", attachments = listOf(file)) }
        fixture.fake.failures["recoverDraft"] = "storage"
        editor.recover { fail() }; runCurrent()
        assertTrue(fixture.fake.drafts.isEmpty())
        val request = fixture.fake.operations("recoverDraft").single()
        fixture.fake.failures.clear()
        editor.flush()
        window.cancel(); runCurrent()
        val copy = fixture.fake.drafts.values.single()
        assertNotEquals(editor.draft.id, copy.id)
        assertEquals(listOf(request, request), fixture.fake.operations("recoverDraft"))
        assertEquals(editor.draft.body, copy.body)
        assertEquals(listOf(file), copy.attachments)
        assertTrue(fixture.saves().isEmpty())
    }

    @Test fun stopSavesLaterEditsOnTheSameRecoveryAfterTheWindowIsGone() = runTest {
        val window = CoroutineScope(backgroundScope.coroutineContext + Job())
        val fixture = reply(window)
        val editor = fixture.editor
        editor.edit { copy(body = "First", sendAt = NOW + 300) }
        fixture.fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val first = fixture.fake.drafts.values.single()
        editor.edit { copy(body = "Second") }
        fixture.fake.loseReply += "save"
        editor.flush(); runCurrent()
        assertEquals("Second", fixture.fake.drafts.values.single().body)
        editor.edit { copy(body = "Last", attachments = listOf(file)) }
        editor.flush()
        window.cancel()
        runCurrent()
        val requests = fixture.fake.operations("recoverDraft")
        assertEquals(listOf(requests.first(), requests.first()), requests)
        assertEquals(first.copy(body = "Last", attachments = listOf(file), revision = 3), fixture.fake.drafts.values.single())
        assertEquals(listOf(1L, 2L), fixture.expected("save"))
        assertNull(fixture.stored)
        assertTrue(editor.recoveryPending)
        assertFalse(editor.saved)
    }

    @Test fun stopNeverForksOrChangesAnUnconfirmedOrRejectedCopy() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "First") }
        fixture.fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val first = fixture.fake.drafts.values.single()
        editor.edit { copy(body = "Keep locally") }
        fixture.fake.failures["recoverDraft"] = "storage"
        editor.flush(); runCurrent()
        assertEquals(first, fixture.fake.drafts.values.single())
        assertFalse(editor.needsNewCopy)
        fixture.fake.failures.clear()
        val other = first.copy(body = "Other window", revision = 2)
        fixture.fake.drafts[first.id] = other
        editor.flush(); runCurrent()
        assertTrue(editor.needsNewCopy)
        editor.edit { copy(body = "Last") }
        editor.flush(); advanceTimeBy(500); runCurrent()
        val requests = fixture.fake.operations("recoverDraft")
        assertEquals(List(3) { requests.first() }, requests)
        assertEquals(other, fixture.fake.drafts.values.single())
        assertEquals("Last", editor.draft.body)
        assertTrue(fixture.saves().isEmpty())
    }

    @Test fun retiringTheOriginalAfterALostReplyStillReplaysThePristineCopy() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "Original") }
        editor.flush(); runCurrent()
        editor.edit { copy(body = "Keep this reply") }
        fixture.fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        editor.engine.discard(editor.account.id, editor.draft.id, expectedRevision = 1)
        val copy = fixture.fake.drafts.values.single()
        assertNotNull(copy.threadId)
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        assertEquals(copy, opened)
        assertEquals(copy, fixture.fake.drafts.values.single())
        assertEquals(listOf(-1L), fixture.expected("save"))
    }

    @Test fun aChangedRecoveryCopyDoesNotTriggerANewCopyOrOverwrite() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "First") }
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val first = fake.drafts.values.single()
        val other = first.copy(body = "Other window", revision = 2)
        fake.drafts[first.id] = other
        editor.edit { copy(body = "Latest") }
        editor.recover { fail() }; runCurrent()
        val requests = fake.operations("recoverDraft")
        assertEquals(listOf(requests.first(), requests.first()), requests)
        assertEquals(MailError("conflict").description, fixture.notices.last().text)
        assertEquals(other, fake.drafts.values.single())
        assertEquals("Latest", editor.draft.body)
        assertTrue(fixture.saves().isEmpty())
        assertTrue(editor.needsNewCopy)
        val oldPrompt = editor.draft
        editor.edit { copy(body = "Latest after conflict", attachments = listOf(file)) }
        assertFalse(editor.prepareNewCopy(oldPrompt))
        editor.recover { fail("Retry cannot create another copy") }; runCurrent()
        assertEquals(requests, fake.operations("recoverDraft"))
        assertTrue(editor.prepareNewCopy(editor.draft))
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        val fresh = fake.operations("recoverDraft").last()
        assertNotEquals(requests.first()["recoveryId"], fresh["recoveryId"])
        assertEquals(editor.draft, Json.decodeFromJsonElement<Draft>(fresh.getValue("draft")))
        assertEquals("Latest after conflict", opened?.body)
        assertEquals(listOf(file), opened?.attachments)
        assertEquals(other, fake.drafts[first.id])
        assertEquals(2, fake.drafts.size)
    }

    @Test fun discardedRecoveryCopyRequiresExplicitNewCopyAndRetriesItsOwnLostReply() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "First") }
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val first = fake.drafts.values.single()
        editor.engine.discard(first.accountId, first.id, expectedRevision = first.revision)
        editor.recover { fail() }; runCurrent()
        assertTrue(editor.needsNewCopy)
        assertTrue(fake.drafts.isEmpty())
        editor.edit { copy(body = "Replacement") }
        assertTrue(editor.prepareNewCopy(editor.draft))
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        assertFalse(editor.needsNewCopy)
        assertFalse(editor.prepareNewCopy(editor.draft))
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        val requests = fake.operations("recoverDraft")
        assertEquals(4, requests.size)
        assertEquals(requests[0], requests[1])
        assertNotEquals(requests[1]["recoveryId"], requests[2]["recoveryId"])
        assertEquals(requests[2], requests[3])
        assertEquals("Replacement", opened?.body)
        assertEquals(opened, fake.drafts.values.single())
        assertNotEquals(first.id, opened?.id)
    }

    @Test fun invalidRecoveryCanBeReplacedOnlyAfterAnExplicitChoice() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "First") }
        fixture.fake.failures["recoverDraft"] = "invalid"
        editor.recover { fail() }; runCurrent()
        assertTrue(editor.needsNewCopy)
        fixture.fake.failures.clear()
        editor.edit { copy(body = "Corrected") }
        editor.flush(); advanceTimeBy(500); runCurrent()
        assertTrue(fixture.fake.drafts.isEmpty())
        assertTrue(editor.prepareNewCopy(editor.draft))
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        assertEquals("Corrected", opened?.body)
        val requests = fixture.fake.operations("recoverDraft")
        assertNotEquals(requests.first()["recoveryId"], requests.last()["recoveryId"])
    }

    @Test fun queuedCopyAfterLostSaveCannotBeReopenedOrOverwritten() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "First") }
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        editor.edit { copy(body = "Second") }
        fake.loseReply += "save"
        editor.recover { fail() }; runCurrent()
        val committed = fake.drafts.values.single()
        val queued = editor.engine.queue(committed, editor.from, expectedRevision = committed.revision)
        editor.edit { copy(body = "Keep locally") }
        editor.recover { fail() }; runCurrent()
        assertTrue(editor.needsNewCopy)
        assertEquals("Keep locally", editor.draft.body)
        assertEquals(queued, fake.outbox.values.single())
        assertEquals(committed, fake.drafts.values.single())
        assertEquals(listOf(1L), fixture.expected("save"))
    }

    @Test fun lostSaveReplyReopensOnlyTheKnownCopyBeforeSavingFurtherEdits() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "First") }
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        editor.edit { copy(body = "Second") }
        fake.loseReply += "save"
        editor.recover { fail() }; runCurrent()
        val committed = fake.drafts.values.single()
        assertEquals("Second", committed.body)
        assertEquals(2L, committed.revision)
        editor.edit { copy(body = "Third") }
        var opened: Draft? = null
        editor.recover { opened = it }; runCurrent()
        assertEquals(committed.copy(body = "Third", revision = 3), opened)
        assertEquals(opened, fake.drafts.values.single())
        assertEquals(JsonPrimitive(committed.id), fake.operations("openDraft").single()["draftId"])
        assertEquals(2, fake.operations("recoverDraft").size)
        assertEquals(listOf(1L, 2L), fixture.expected("save"))
    }

    @Test fun aDifferentSenderOrChangedCopyCannotReceivePendingEdits() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val fake = fixture.fake
        editor.edit { copy(body = "First") }
        fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val first = fake.drafts.values.single()
        editor.edit { copy(body = "Second") }
        fake.draftSenders[first.id] = "different@example.org"
        editor.recover { fail() }; runCurrent()
        assertEquals(MailError("wrongAccount").description, fixture.notices.last().text)
        assertTrue(fixture.saves().isEmpty())
        fake.draftSenders[first.id] = editor.from
        fake.loseReply += "save"
        editor.recover { fail() }; runCurrent()
        val other = first.copy(body = "Other window", revision = 2)
        fake.drafts[first.id] = other
        editor.edit { copy(body = "Keep locally") }
        editor.recover { fail() }; runCurrent()
        assertEquals(MailError("conflict").description, fixture.notices.last().text)
        assertEquals(other, fake.drafts.values.single())
        assertEquals("Keep locally", editor.draft.body)
        assertEquals(listOf(1L), fixture.expected("save"))
        assertEquals(1, fake.operations("openDraft").size)
    }

    @Test fun retryOfAnIdenticalWriteAcknowledgesThatVersionBeforeTheNextSave() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "First") }
        // The store committed, but the first response never reached this editor.
        it.fake.drafts[it.editor.draft.id] = it.editor.draft
        it.editor.flush(); runCurrent()
        it.editor.edit { copy(body = "Second") }
        it.editor.flush(); it.editor.flush(); runCurrent()
        assertEquals(listOf(-1L, 1L), it.expected("save"))
        assertEquals("Second", it.stored?.body)
        assertNull(it.editor.problem)
    }

    @Test fun lostFirstSaveIsAcknowledgedBeforeSavingLaterEditsOrDiscarding() = runTest {
        for (discard in listOf(false, true)) {
            val fixture = reply()
            val editor = fixture.editor
            editor.edit { copy(body = "First") }
            fixture.fake.loseReply += "save"
            editor.flush(); runCurrent()
            assertEquals("storage", editor.problem)
            assertFalse(editor.saved)
            assertEquals(editor.draft, fixture.stored)
            editor.edit { copy(body = "Second", attachments = listOf(file)) }
            if (discard) {
                var closed = false
                editor.discard { closed = true }; runCurrent()
                assertTrue(closed)
                assertNull(fixture.stored)
                assertEquals(listOf(1L), fixture.expected("discard"))
                assertEquals(listOf(-1L), fixture.expected("save"))
            } else {
                editor.flush(); runCurrent()
                assertEquals(editor.draft, fixture.stored)
                assertTrue(editor.saved)
                assertEquals(listOf(-1L, 1L), fixture.expected("save"))
            }
        }
    }

    @Test fun lostSaveCannotAuthorizeChangingOrDiscardingAnUnknownVersion() = runTest {
        for (queued in listOf(false, true)) {
            val fixture = reply()
            val editor = fixture.editor
            editor.edit { copy(body = "First") }
            fixture.fake.loseReply += "save"
            editor.flush(); runCurrent()
            val committed = checkNotNull(fixture.stored)
            if (queued) editor.engine.queue(committed, editor.from, expectedRevision = 1)
            else fixture.fake.drafts[committed.id] = committed.copy(bcc = "other@example.org")
            val existing = fixture.stored
            editor.edit { copy(body = "Latest") }
            editor.flush(); runCurrent()
            editor.discard { fail() }; runCurrent()
            assertEquals("conflict", editor.problem)
            assertEquals("Latest", editor.draft.body)
            assertEquals(existing, fixture.stored)
            assertEquals(listOf(-1L), fixture.expected("save"))
            assertTrue(fixture.fake.operations("discard").isEmpty())
            assertEquals(queued, fixture.fake.outbox.isNotEmpty())
        }
    }

    @Test fun failedWriteCanRetryOnlyAgainstTheExactPriorDraft() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "First") }
        editor.flush(); runCurrent()
        val prior = checkNotNull(fixture.stored)
        fixture.fake.failures["save"] = "storage"
        editor.edit { copy(body = "Second") }
        editor.flush(); runCurrent()
        fixture.fake.failures.clear()
        editor.edit { copy(body = "Third") }
        fixture.fake.drafts[prior.id] = prior.copy(subject = "Different")
        editor.flush(); runCurrent()
        editor.discard { fail() }; runCurrent()
        assertEquals("conflict", editor.problem)
        assertEquals("Different", fixture.stored?.subject)
        assertTrue(fixture.fake.operations("discard").isEmpty())
        fixture.fake.drafts[prior.id] = prior
        editor.flush(); runCurrent()
        assertEquals(editor.draft, fixture.stored)
        assertEquals(listOf(-1L, 1L, 1L), fixture.expected("save"))
    }

    @Test fun lostDiscardReplyRetriesTheSameRequestAndClosesOnce() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "First") }
        editor.flush(); runCurrent()
        fixture.fake.loseReply += "discard"
        var closed = 0
        editor.discard { closed++ }; editor.flush(); runCurrent()
        assertEquals(1, closed)
        assertNull(fixture.stored)
        val requests = fixture.fake.operations("discard")
        assertEquals(listOf(requests.first(), requests.first()), requests)
        assertEquals(listOf(1L, 1L), fixture.expected("discard"))
    }

    @Test fun unknownDiscardCannotCloseOrSendAnAlreadyDeletedDraft() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "Keep until confirmed") }
        editor.flush(); runCurrent()
        val confirmed = checkNotNull(fixture.stored)
        fixture.fake.lostReplies += "discard"
        editor.discard { fail() }; runCurrent()
        assertNull(fixture.stored)
        assertFalse(editor.saved)
        assertEquals(listOf(1L, 1L), fixture.expected("discard"))
        fixture.fake.failures["openDraft"] = "storage"
        editor.close { fail("Read failed") }; runCurrent()
        assertTrue(editor.unsaved)
        assertEquals("storage", editor.problem)
        fixture.fake.failures.clear()
        editor.close { fail("The draft is missing") }; runCurrent()
        assertEquals("conflict", editor.problem)
        editor.send { fail() }; runCurrent()
        assertTrue(fixture.fake.operations("queue").isEmpty())
        assertEquals(confirmed, editor.draft)
        assertNull(fixture.stored)
        fixture.fake.lostReplies.clear()
        var closed = false
        editor.discard { closed = true }; runCurrent()
        assertTrue(closed)
        assertEquals(listOf(1L, 1L, 1L), fixture.expected("discard"))
    }

    @Test fun failedDiscardRequiresTheExactSavedValueBeforeClosing() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "Keep me") }
        editor.flush(); runCurrent()
        val confirmed = checkNotNull(fixture.stored)
        fixture.fake.failures["discard"] = "storage"
        editor.discard { fail() }; runCurrent()
        fixture.fake.failures.clear()
        fixture.fake.drafts[confirmed.id] = confirmed.copy(body = "Different, same revision")
        editor.close { fail() }; runCurrent()
        assertEquals("conflict", editor.problem)
        assertEquals(confirmed, editor.draft)
        fixture.fake.drafts[confirmed.id] = confirmed
        var closed = false
        editor.close { closed = true }; runCurrent()
        assertTrue(closed)
        assertNull(editor.problem)
        assertEquals(1, fixture.saves().size)
    }

    @Test fun anAbsentUnsavedDraftDoesNotProveDiscardSucceeded() = runTest {
        val fixture = reply()
        fixture.editor.edit { copy(body = "Keep this") }
        fixture.fake.failures["discard"] = "storage"
        fixture.editor.discard { fail() }; runCurrent()
        assertNull(fixture.stored)
        assertEquals(listOf(-1L, -1L), fixture.expected("discard"))
        fixture.editor.flush(); runCurrent()
        assertEquals("Keep this", fixture.stored?.body)
    }

    @Test fun discardWaitsForAnInFlightSaveAndPreventsLaterAutosaves() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "First") }
        it.editor.flush()
        var closed = false
        it.editor.discard { closed = true }
        it.editor.flush()
        runCurrent()
        assertTrue(closed)
        assertEquals(listOf(1L), it.expected("discard"))
        it.editor.edit { copy(body = "Late edit") }
        it.editor.flush(); advanceTimeBy(1000); runCurrent()
        assertEquals(listOf(-1L), it.expected("save"))
        assertNull(it.stored)
    }

    @Test fun queueChecksTheAcknowledgedVersionEvenAfterASuccessfulSave() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "First") }
        it.fake.tracking.before = { action ->
            if (action == "choose") it.fake.drafts[it.editor.draft.id] = it.editor.draft.copy(body = "Other", revision = 2)
        }
        it.editor.send { fail("A changed draft must not be queued") }; runCurrent()
        assertEquals(listOf(-1L), it.expected("save"))
        assertEquals(listOf(1L), it.expected("queue"))
        assertEquals("conflict", it.editor.problem)
        assertEquals("Other", it.stored?.body)
        assertTrue(it.fake.outbox.isEmpty())
    }

    @Test fun applyingASuggestionCannotRestoreADeletedDraft() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "First") }
        it.editor.flush(); runCurrent()
        it.reviewed(this)
        it.fake.drafts.clear()
        it.editor.edit { copy(subject = "Update") }
        it.editor.accept(); runCurrent()
        assertEquals(listOf(1L), it.expected("applySuggestion"))
        assertNotNull(it.editor.review?.stale)
        assertNull(it.stored)
    }

    @Test fun fileThatArrivesDuringASaveIsKept() = runTest {
        val it = reply()
        val (first, second) = List(2) { CompletableDeferred<Attachment>() }
        it.editor.edit { copy(body = "With the plan") }
        it.editor.add(listOf({ first.await() }, { second.await() })); runCurrent()
        assertEquals(2, it.editor.importing)
        assertFalse(it.editor.check())
        var closed = false
        it.editor.close { closed = true }
        first.complete(file); runCurrent()
        assertFalse(closed)
        assertFalse(it.editor.unsaved)
        assertEquals(1, it.editor.importing)
        assertEquals("With the plan", it.stored?.body)
        assertEquals("Files are loading. Wait or cancel the import.", it.notices.single().text)
        second.completeExceptionally(MailError("attachment"))
        advanceTimeBy(300); runCurrent()
        assertEquals(0, it.editor.importing)
        assertEquals("With the plan" to listOf(file), it.stored?.run { body to attachments })
        assertEquals("Cannot open file. Choose a readable file.", it.notices.last().text)
        assertFalse(closed)
        it.editor.close { closed = true }; runCurrent()
        assertTrue(closed)
    }

    @Test fun cancelledReadsCannotAffectANewImportInTheSameEditor() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val (slow, broken, fresh) = List(3) { CompletableDeferred<Attachment>() }
        editor.add(listOf({ file }, { withContext(NonCancellable) { slow.await() } },
            { error("Cancelled batch started another file") }))
        editor.add(listOf({ withContext(NonCancellable) { broken.await() } }))
        runCurrent()
        assertEquals(3, editor.importing)
        editor.cancelImport()
        assertEquals(0, editor.importing)
        editor.add(listOf({ fresh.await() }))
        slow.complete(file.copy(name = "old.txt"))
        broken.completeExceptionally(MailError("attachment"))
        runCurrent()
        assertEquals(1, editor.importing)
        assertEquals(listOf(file), editor.draft.attachments)
        assertTrue(fixture.notices.isEmpty())
        editor.send { fail("New import still pending") }; runCurrent()
        assertTrue(fixture.fake.operations("queue").isEmpty())
        val replacement = file.copy(name = "new.txt")
        fresh.complete(replacement); runCurrent()
        assertEquals(0, editor.importing)
        editor.close {}; runCurrent()
        assertEquals(listOf(file, replacement), fixture.stored?.attachments)
    }

    @Test fun overlappingImportsShareTheEncodedByteLimitAtCompletion() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        val account = host.fake.accounts.first().copy(provider = Provider.graph)
        val full = file.copy(data = "AAAA".repeat(((account.fileBudget - file.data.length) / 4).toInt()))
        val draft = Draft("d", account.id)
        val notices = mutableListOf<Notice>()
        val editor = Editor(host, host.engine, backgroundScope, account, draft) { notices += it }
        runCurrent()
        editor.edit { copy(attachments = listOf(full)) }
        val slow = CompletableDeferred<Attachment>()
        val winner = file.copy(name = "first.txt")
        editor.add(listOf({ room -> assertEquals(6L, room); slow.await() }))
        editor.add(listOf({ room -> assertEquals(6L, room); winner }))
        runCurrent()
        slow.complete(file); runCurrent()
        assertEquals(0, editor.importing)
        assertEquals(listOf(full, winner), editor.draft.attachments)
        assertEquals(account.fileLimit.description, notices.single().text)
        editor.finish()
    }

    @Test fun discardStopsALateReadFromRecreatingTheDraft() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        val slow = CompletableDeferred<Attachment>()
        editor.edit { copy(body = "Discard this") }
        editor.flush(); runCurrent()
        editor.add(listOf({ withContext(NonCancellable) { slow.await() } })); runCurrent()
        var closed = false
        editor.discard { closed = true }; runCurrent()
        assertTrue(closed)
        assertEquals(0, editor.importing)
        slow.complete(file); advanceTimeBy(500); runCurrent()
        assertNull(fixture.stored)
        assertTrue(editor.draft.attachments.isEmpty())
        assertEquals(1, fixture.saves().size)
    }

    @Test fun blockedCloseFlushesOnlyThePendingRecoveryCopy() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "First") }
        fixture.fake.loseReply += "recoverDraft"
        editor.recover { fail() }; runCurrent()
        val copy = fixture.fake.drafts.values.single()
        val slow = CompletableDeferred<Attachment>()
        editor.edit { copy(body = "Second") }
        editor.add(listOf({ slow.await() }))
        editor.close { fail() }; runCurrent()
        assertTrue(editor.recoveryPending)
        assertFalse(editor.unsaved)
        assertNull(fixture.stored)
        assertEquals("Second", fixture.fake.drafts.getValue(copy.id).body)
        editor.cancelImport()
        editor.close { fail() }; runCurrent()
        assertTrue(editor.unsaved)
        assertTrue(editor.recoveryPending)
    }

    // Suggestions

    @Test fun sampleAndConnectedLocalSuggestionsKeepSourcesAndEditedTextWithoutProviderAccess() = runTest {
        for (sample in listOf(true, false)) {
            val f = reply(sample = sample)
            for (operation in listOf("sync", "backgroundSync", "endpoint", "pairing")) f.fake.failures[operation] = "offline"
            val before = f.editor.draft
            f.reviewed(this)
            assertEquals(listOf("q2"), f.editor.review!!.sources.map { it.id })
            assertEquals(before, f.editor.draft)
            assertTrue(f.saves().isEmpty())
            f.editor.editSuggestion("Could you confirm availability?")
            advanceTimeBy(200); runCurrent()
            f.editor.accept(); runCurrent()

            assertEquals(before.copy(body = "Could you confirm availability?$signature", revision = before.revision + 1), f.editor.draft)
            assertEquals(f.editor.draft, f.stored)
            assertTrue(f.editor.saved)
            for (operation in listOf("sync", "backgroundSync", "endpoint", "pairing", "queue")) {
                assertTrue(f.fake.operations(operation).isEmpty())
            }
        }
    }

    @Test fun suggestionsReadTheTextButNoFiles() = runTest {
        val it = reply()
        it.editor.edit { copy(attachments = listOf(file)) }
        it.reviewed(this)
        val suggestion = it.fake.operations("suggest").single()
        assertEquals("true", suggestion.getValue("hasAttachments").jsonPrimitive.content)
        val request = suggestion.getValue("draft").jsonObject
        assertTrue(request.getValue("attachments").jsonArray.isEmpty())
        assertEquals(signature, request.getValue("body").jsonPrimitive.content)
        assertEquals(listOf("q2"), it.editor.review!!.sources.map { source -> source.id })
        // Nothing is replaced before someone says so.
        assertEquals(signature, it.editor.draft.body)
        assertEquals(listOf(file), it.editor.draft.attachments)
    }

    @Test fun usingASuggestionReplacesTheMessageAndKeepsEverythingElse() = runTest {
        val it = reply()
        it.editor.edit { copy(attachments = listOf(file)) }
        it.reviewed(this)
        // The subject, files and times can change while the text is reviewed.
        it.editor.edit { copy(subject = "Quote") }
        assertNull(it.editor.review!!.stale)
        it.editor.editSuggestion("Does that include delivery?")
        advanceTimeBy(200); runCurrent()
        val before = it.editor.draft
        it.editor.accept(); runCurrent()

        val request = it.fake.operations("applySuggestion").single()
        assertEquals(listOf(-1L), it.expected("applySuggestion"))
        assertEquals("Does that include delivery?", request["editedBody"]?.jsonPrimitive?.content)
        assertEquals(1, request.getValue("draft").jsonObject.getValue("attachments").jsonArray.size)
        assertEquals(before.copy(body = "Does that include delivery?$signature", revision = before.revision + 1), it.editor.draft)
        assertEquals(it.editor.draft, it.stored)
        assertEquals(Assist.Closed, it.editor.assist)
        // The engine has stored this version already.
        it.editor.flush(); runCurrent()
        assertTrue(it.saves().isEmpty())
    }

    @Test fun unchangedSuggestionIsNotSentBackAsAnEdit() = runTest {
        val it = reply().reviewed(this)
        it.editor.accept(); runCurrent()
        assertNull(it.fake.operations("applySuggestion").single()["editedBody"])
        assertTrue(it.editor.draft.body.startsWith("Thank you for the quote of USD 650."))
    }

    @Test fun noEarlierAutosaveCanReplaceAUsedSuggestion() = runTest {
        val it = reply().reviewed(this)
        // This edit is still waiting for its autosave.
        it.editor.edit { copy(subject = "Quote") }
        advanceTimeBy(100)
        it.editor.accept()
        it.editor.flush()
        it.editor.edit { copy(body = "Typed while the suggestion was applied") }
        runCurrent(); advanceTimeBy(5000); runCurrent()
        val used = it.editor.draft
        assertEquals("Quote", used.subject)
        assertTrue(used.body.startsWith("Thank you for the quote"))
        assertEquals(used, it.stored)
        assertTrue(it.saves().all { save -> save.revision() < used.revision })
        it.editor.edit { copy(body = "Later") }
        advanceTimeBy(300); runCurrent()
        assertEquals("Later" to used.revision + 1, it.stored!!.body to it.stored!!.revision)
        assertEquals(used.revision, it.expected("save").last())
    }

    @Test fun usedSuggestionCanBeUndone() = runTest {
        val it = reply()
        it.editor.edit { copy(body = "My own words. And more.$signature") }
        it.editor.suggest("shorten"); runCurrent()
        assertEquals("My own words.", it.editor.review!!.text)
        it.editor.accept(); runCurrent()
        assertEquals("My own words.$signature", it.editor.draft.body)
        it.notices.last().perform()
        advanceTimeBy(300); runCurrent()
        assertEquals("My own words. And more.$signature", it.stored?.body)

        it.notices.last().perform()
        assertEquals("The message has changed since. Nothing was undone.", it.notices.last().text)
    }

    @Test fun lostApplicationReplyShowsTheExactEditedSuggestionAndOffersUndo() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "Before$signature", attachments = listOf(file)) }
        fixture.reviewed(this)
        editor.editSuggestion("Reviewed")
        advanceTimeBy(200); runCurrent()
        val before = editor.draft
        fixture.fake.loseReply += "applySuggestion"
        editor.accept(); runCurrent()
        assertEquals(before.copy(body = "Reviewed$signature", revision = 2), editor.draft)
        assertEquals(editor.draft, fixture.stored)
        assertTrue(editor.saved)
        assertEquals(Assist.Closed, editor.assist)
        val undo = fixture.notices.single()
        assertEquals("Undo", undo.action)
        undo.perform(); editor.flush(); runCurrent()
        assertEquals(before.copy(revision = 3), fixture.stored)
        assertEquals(listOf(2L), fixture.expected("save"))
    }

    @Test fun lateSuggestionReceiptLeavesNewerWordingVisibleForCopying() = runTest {
        val fixture = reply().reviewed(this)
        val editor = fixture.editor
        val review = checkNotNull(editor.review)
        fixture.fake.failures["openDraft"] = "storage"
        fixture.fake.loseReply += "applySuggestion"
        editor.accept(); runCurrent()
        val earlier = checkNotNull(fixture.stored)
        editor.editSuggestion("Different wording")
        fixture.fake.failures.clear()
        editor.flush(); advanceTimeBy(500); runCurrent()
        assertSame(review, editor.review)
        assertEquals("Different wording", review.text)
        assertNotNull(review.stale)
        assertFalse(review.canUse)
        assertEquals(Assist.Reviewing, editor.assist)
        assertEquals(earlier, editor.draft)
        assertEquals("Earlier wording saved", fixture.notices.last().text)
        editor.accept(); editor.send { fail() }; runCurrent()
        assertEquals(1, fixture.fake.operations("applySuggestion").size)
        assertTrue(fixture.fake.operations("queue").isEmpty())
        assertEquals(earlier, fixture.stored)
    }

    @Test fun deferredApplicationCannotSendTextThatWasNotVisibleWhenSendWasTapped() = runTest {
        for (flushFirst in listOf(false, true)) {
            val fixture = reply()
            val editor = fixture.editor
            editor.edit { copy(body = "Before$signature") }
            editor.flush(); runCurrent()
            fixture.reviewed(this)
            fixture.fake.failures["openDraft"] = "storage"
            fixture.fake.loseReply += "applySuggestion"
            editor.accept(); runCurrent()
            assertFalse(editor.saved)
            assertNotEquals(editor.draft, fixture.stored)
            editor.dismiss()
            fixture.fake.failures.clear()
            if (flushFirst) editor.flush()
            editor.send { fail("The new body must be shown first") }; runCurrent()
            assertTrue(fixture.fake.operations("queue").isEmpty())
            assertEquals(editor.draft, fixture.stored)
            assertTrue(editor.saved)
            assertEquals("Undo", fixture.notices.last().action)
            editor.send {}; runCurrent()
            assertEquals(listOf(2L), fixture.expected("queue"))
        }
    }

    @Test fun deferredApplicationNeverAdoptsAQueuedOrChangedSuggestion() = runTest {
        for (queued in listOf(false, true)) {
            val fixture = reply().reviewed(this)
            val editor = fixture.editor
            fixture.fake.failures["openDraft"] = "storage"
            fixture.fake.loseReply += "applySuggestion"
            val before = editor.draft
            editor.accept(); runCurrent()
            val committed = checkNotNull(fixture.stored)
            if (queued) editor.engine.queue(committed, editor.from, expectedRevision = committed.revision)
            else fixture.fake.drafts[committed.id] = committed.copy(subject = "Elsewhere")
            val existing = fixture.stored
            fixture.fake.failures.clear()
            editor.flush(); runCurrent()
            editor.discard { fail() }; runCurrent()
            assertFalse(editor.saved)
            assertEquals("conflict", editor.problem)
            assertEquals(before, editor.draft)
            assertEquals(existing, fixture.stored)
            assertTrue(fixture.fake.operations("discard").isEmpty())
            assertTrue(fixture.notices.none { it.action == "Undo" })
        }
    }

    @Test fun delayedApplicationPreservesBothLaterTypingAndTheStoredSuggestion() = runTest {
        val fixture = reply().reviewed(this)
        val editor = fixture.editor
        fixture.fake.failures["openDraft"] = "storage"
        fixture.fake.loseReply += "applySuggestion"
        editor.accept(); runCurrent()
        val committed = checkNotNull(fixture.stored)
        editor.dismiss()
        editor.edit { copy(body = "Newer typing") }
        assertEquals(committed.revision, editor.draft.revision)
        fixture.fake.failures.clear()
        editor.flush(); runCurrent()
        editor.send { fail() }; runCurrent()
        assertEquals("conflict", editor.problem)
        assertFalse(editor.saved)
        assertEquals("Newer typing", editor.draft.body)
        assertEquals(committed, fixture.stored)
        assertTrue(fixture.saves().isEmpty())
        assertTrue(fixture.fake.operations("queue").isEmpty())
    }

    @Test fun aStaleSuggestionUndoCannotRestoreADiscardedDraft() = runTest {
        val fixture = reply().reviewed(this)
        val editor = fixture.editor
        editor.accept(); runCurrent()
        val undo = fixture.notices.single()
        val used = editor.draft
        editor.discard {}; runCurrent()
        undo.perform()
        editor.flush(); advanceTimeBy(500); runCurrent()
        assertEquals(used, editor.draft)
        assertNull(fixture.stored)
        assertEquals(listOf(undo), fixture.notices)
        assertTrue(fixture.saves().isEmpty())
    }

    @Test fun suggestionGoesStaleWhenWhatItAnswersChanges() = runTest {
        val edited = "You changed the message or its recipients."
        val changes = listOf<Pair<String, suspend Setup.() -> Unit>>(
            edited to { editor.edit { copy(body = "Typed") } },
            edited to { editor.edit { copy(cc = "theo@northwind.example") } },
            "This thread has changed." to {
                fake.deliver(fake.thread(ThreadKey("work", "quote")).last().copy(id = "q3", body = "That offer no longer stands.", at = NOW))
                editor.threadChanged()
            },
        )
        for ((reason, change) in changes) {
            val it = reply().reviewed(this)
            it.change()
            assertEquals(reason, it.editor.review!!.stale)
            val before = it.editor.draft
            it.editor.accept(); runCurrent()
            assertTrue(it.fake.operations("applySuggestion").isEmpty())
            assertEquals(before, it.editor.draft)
        }
    }

    @Test fun suggestionExpires() = runTest {
        val it = reply().reviewed(this)
        advanceTimeBy(899_000); runCurrent()
        assertNull(it.editor.review!!.stale)
        advanceTimeBy(2000); runCurrent()
        assertEquals("This suggestion has expired.", it.editor.review!!.stale)
    }

    @Test fun refusedSuggestionLeavesTheDraftAlone() = runTest {
        val it = reply().reviewed(this)
        // The engine sees mail that this window has not loaded yet.
        it.fake.deliver(it.fake.thread(ThreadKey("work", "quote")).last().copy(id = "q3", body = "Never mind.", at = NOW))
        val before = it.editor.draft
        it.editor.accept(); runCurrent()
        assertEquals("The draft or thread has changed.", it.editor.review!!.stale)
        assertEquals(before, it.editor.draft)
        assertTrue(it.saves().isEmpty() && it.stored == null)
    }

    @Test fun aRejectedSuggestionKeepsTheAutosaveForOtherEdits() = runTest {
        val it = reply().reviewed(this)
        it.editor.edit { copy(subject = "Updated quote", attachments = listOf(file)) }
        val local = it.editor.draft
        it.fake.failures["applySuggestion"] = "conflict"
        it.editor.accept(); runCurrent()
        assertNotNull(it.editor.review?.stale)
        advanceTimeBy(300); runCurrent()
        assertEquals(local, it.stored)
        assertEquals(listOf(-1L), it.expected("save"))
        assertTrue(it.fake.operations("queue").isEmpty())
    }

    @Test fun stoppingDuringApplyFlushesLocalEditsEvenAfterTheWindowIsGone() = runTest {
        val window = CoroutineScope(backgroundScope.coroutineContext + Job())
        val it = reply(window)
        it.editor.edit { copy(body = "My response") }
        it.editor.flush(); runCurrent()
        it.reviewed(this)
        it.editor.edit { copy(subject = "Updated quote", attachments = listOf(file)) }
        val local = it.editor.draft
        it.fake.failures["applySuggestion"] = "storage"
        it.editor.accept()
        assertTrue(it.editor.busy)
        it.editor.flush()
        window.cancel()
        runCurrent()
        assertEquals(listOf(1L), it.expected("applySuggestion"))
        assertEquals(listOf(-1L, 1L), it.expected("save"))
        assertEquals(local, it.host.engine.openDraft("work", local.id))
        assertTrue(it.fake.operations("queue").isEmpty())
    }

    @Test fun dismissingReleasesTheSuggestionAndKeepsTheDraft() = runTest {
        val it = reply().reviewed(this)
        val before = it.editor.draft
        val id = it.editor.review!!.proposal.proposalId
        it.editor.dismiss(); runCurrent()
        assertEquals(id, it.fake.operations("cancelSuggestion").single()["proposalId"]?.jsonPrimitive?.content)
        assertEquals(Assist.Closed to null, it.editor.assist to it.editor.review)
        assertEquals(before, it.editor.draft)
    }

    @Test fun typingWinsOverASuggestionInProgress() = runTest {
        val it = reply()
        it.editor.suggest("")
        it.editor.edit { copy(body = "I will write this myself") }
        runCurrent()
        assertNull(it.editor.review)
        assertEquals(Assist.Asking, it.editor.assist)
        assertEquals("I will write this myself", it.editor.draft.body)
    }

    @Test fun refusalsExplainThemselves() = runTest {
        val it = reply()
        it.editor.suggest("tell them about the weather"); runCurrent()
        assertEquals(MailError("instruction").description, it.editor.assistProblem)
        it.fake.assisted.clear()
        it.editor.suggest(""); runCurrent()
        assertEquals(MailError("suggestionsOff").description, it.editor.assistProblem)
    }

    @Test fun onlyTheNewestEditedSuggestionIsCheckedAndCanBeUsed() = runTest {
        val it = reply().reviewed(this)
        val review = it.editor.review!!
        assertTrue(review.warnings.isEmpty())
        it.fake.editWarnings = listOf(DraftWarning("amount", "USD 600"), DraftWarning("detail", "Monday"))
        it.editor.editSuggestion("Can you do USD 600 by Friday?")
        advanceTimeBy(65)
        it.editor.editSuggestion("Can you do USD 600 by Monday?")
        it.editor.accept(); runCurrent()
        assertTrue(it.fake.operations("applySuggestion").isEmpty())
        assertFalse(review.canUse)
        advanceTimeBy(200); runCurrent()
        assertTrue(review.canUse)
        assertEquals(it.fake.editWarnings, review.warnings)
        val sent = it.fake.operations("suggestionWarnings").single()
        assertEquals(review.proposal.proposalId, sent["proposalId"]?.jsonPrimitive?.content)
        assertEquals(review.text, sent["editedBody"]?.jsonPrimitive?.content)
        it.editor.editSuggestion(review.proposal.message)
        assertTrue(review.canUse)
        assertTrue(review.warnings.isEmpty())
        it.editor.editSuggestion("Can you do USD 600 by Thursday?")
        it.editor.dismiss()
        advanceTimeBy(250); runCurrent()
        assertEquals(1, it.fake.operations("suggestionWarnings").size)
        assertTrue(it.fake.operations("applySuggestion").isEmpty())
    }

    // Sending

    @Test fun signatureWithoutAReplyCannotBeSent() {
        val reply = Draft("d", "work", "quote", subject = "Re: Quote")
        val current = "  Best,\r\nAlex Chen\rNorthwind Studio \n"
        for (body in listOf("", " \t\r\n", "--", "  -- \r\n", signature, signature.replace("\n", "\r\n"),
            "\r \t--  \t\r  Best,\rAlex Chen\rNorthwind Studio \r")) {
            assertTrue(body, reply.copy(body = body).isEmptyReply(current))
            assertFalse(reply.copy(threadId = null, body = body).isEmptyReply(current))
            assertFalse(reply.copy(body = body, attachments = listOf(file)).isEmptyReply(current))
        }
        for (body in listOf("Thanks$signature", "$signature\nP.S. Call me.", "$signature\n> Original",
            "> Original", "--\nAlex", "-- revised", current, signature.replace("Alex Chen", "Alex  Chen"))) {
            val draft = reply.copy(body = body)
            assertFalse(body, draft.isEmptyReply(current))
            assertTrue(body, draft.cautions().isEmpty())
        }
        assertTrue(reply.copy(body = "--\n ").isEmptyReply(" "))
        assertTrue(reply.copy(body = "--\n ").isEmptyReply(""))
    }

    @Test fun blankRepliesStayEditableButCannotBeSentOrScheduled() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        assertTrue(editor.emptyReply)
        assertFalse(editor.checked)
        assertTrue(editor.canStartWriting)
        assertTrue(fixture.notices.isEmpty())
        editor.send { fail("Sent the prefilled signature") }; runCurrent()
        assertFalse(editor.check())
        assertEquals(listOf("Write a reply or attach a file."), editor.problems)
        editor.edit { copy(body = "Yes$signature", sendAt = NOW + 600) }
        assertTrue(editor.check())
        // A previous successful check cannot authorize sending after the text is removed.
        editor.edit { copy(body = " \r\n\t") }
        editor.send { fail("Scheduled a blank reply") }; runCurrent()
        assertFalse(editor.check())
        assertTrue(fixture.fake.operations("queue").isEmpty())
        editor.add(listOf({ file })); runCurrent()
        assertTrue(editor.check())
        editor.edit { copy(attachments = emptyList()) }
        assertTrue(editor.emptyReply)
        editor.edit { copy(body = signature, attachments = listOf(file)) }
        assertTrue(editor.check())
        editor.send {}; runCurrent()
        assertEquals(NOW + 600, fixture.fake.outbox.values.single().due)
    }

    @Test fun emptyReplyRejectionKeepsTheDraftEvenWhenReopeningWouldFail() = runTest {
        val fixture = reply()
        val editor = fixture.editor
        editor.edit { copy(body = "--\nChanged signature") }
        fixture.fake.failures["queue"] = "emptyReply"
        fixture.fake.failures["openDraft"] = "storage"
        editor.send(unconfirmed = { fail("Definite rejection") }) { fail("Rejected") }; runCurrent()
        assertEquals("Write a reply or attach a file.", fixture.notices.single().text)
        assertTrue(fixture.fake.operations("openDraft").isEmpty())
        assertTrue(fixture.fake.outbox.isEmpty())
        assertEquals(editor.draft, fixture.stored)
        fixture.fake.failures.clear()
        editor.edit { copy(body = "Please proceed.") }
        editor.send {}; runCurrent()
        assertEquals("Please proceed.", fixture.stored?.body)
        assertEquals(listOf(1L, 2L), fixture.expected("queue"))
        assertEquals(editor.draft.id, fixture.fake.outbox.values.single().draftId)
    }

    @Test fun incompleteDraftIsNotQueued() = runTest {
        val it = reply()
        it.editor.edit { copy(to = "maya@paper", cc = "nobody", body = "Yes") }
        assertFalse(it.editor.check())
        assertEquals(listOf("“nobody” is not a complete address."), it.editor.problems)
        assertTrue(it.fake.operations("queue").isEmpty())
    }

    @Test fun trailingCommasDoNotBlockSending() = runTest {
        val it = reply()
        it.editor.edit { copy(to = "maya@paper.example, ", body = "Yes") }
        var queued: Outbox? = null
        launch { it.editor.send { item -> queued = item } }; runCurrent()
        assertEquals("maya@paper.example", it.stored?.to)
        assertEquals(it.editor.draft.id, queued?.draftId)
    }
}
