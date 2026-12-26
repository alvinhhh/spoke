package org.spoke.mail

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
    private suspend fun TestScope.reply(): Setup {
        val host = testHost()
        host.fake.install(); host.fake.assisted += "work"
        lateinit var setup: Setup
        val draft = host.engine.compose("work", Mode.reply, "quote")
        setup = Setup(host, Editor(host, host.engine, host.scope, host.fake.accounts.first(), draft) { setup.notices += it })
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
        assertTrue(closed)
        second.completeExceptionally(MailError("attachment"))
        advanceTimeBy(300); runCurrent()
        assertEquals(0, it.editor.importing)
        assertEquals("With the plan" to listOf(file), it.stored?.run { body to attachments })
        assertEquals("Cannot open file. Choose a readable file.", it.notices.single().text)
    }

    // Suggestions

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

    @Test fun incompleteDraftIsNotQueued() = runTest {
        val it = reply()
        it.editor.edit { copy(to = "maya@paper", cc = "nobody") }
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
