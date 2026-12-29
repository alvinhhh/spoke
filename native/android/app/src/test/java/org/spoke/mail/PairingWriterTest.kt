package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

private const val WISH = "Accept the quote."
private const val REPLY = "We’d like to go ahead with the USD 700 run."

/** One reply at a time to the made-up print quote. Nothing leaves the test. */
@OptIn(ExperimentalCoroutinesApi::class)
class PairingWriterTest {
    /** The sheet as someone opens it above a reply, after [before]. */
    private class Fixture(scope: TestScope, val editor: Editor, val host: TestHost, before: FakePairing.() -> Unit) {
        val fake = host.fake
        val pairing = FakePairing(fake).apply(before)
        val used = mutableListOf<String>()
        var savable = true
        val writer = PairingWriter(host, host.scope, pairing.client, editor, ::settle, { host.engine.thread(it) }) { used += it }
        private suspend fun settle() = savable && editor.storeForPairing()
        fun field(action: String, name: String) = pairing.asked(action).last().getValue(name).jsonPrimitive.content
        /** What the composer reports for every edit. */
        fun edit(change: Draft.() -> Draft) { editor.edit(change); writer.changed() }
        init { writer.presence.show(); scope.runCurrent() }
    }
    private suspend fun TestScope.open(connected: Provider? = null, before: FakePairing.() -> Unit = { pair(); permitted += "work" }): Fixture {
        val host = testHost()
        host.fake.install(sample = connected == null)
        val owners = host.fake.accounts
        val index = owners.indexOfFirst { it.id == "work" }
        if (connected != null) owners[index] = owners[index].copy(provider = connected)
        val account = owners[index]
        val editor = Editor(host, host.engine, host.scope, account, host.engine.compose("work", Mode.reply, "quote")) {}
        runCurrent()
        return Fixture(this, editor, host, before)
    }
    private fun TestScope.preview(f: Fixture, wish: String = WISH): PairedRequest {
        f.writer.instruction.setTextAndPlaceCursorAtEnd(wish)
        f.writer.prepare(); runCurrent()
        assertEquals(WriterStep.Preview, f.writer.step)
        return checkNotNull(f.writer.request)
    }
    private fun TestScope.send(f: Fixture) {
        f.writer.approve(preview(f)); runCurrent()
        assertEquals(WriterStep.Requesting, f.writer.step)
    }
    private fun TestScope.review(f: Fixture): PairedProposal {
        send(f)
        f.pairing.write(REPLY); runCurrent()
        assertEquals(WriterStep.Review, f.writer.step)
        return checkNotNull(f.writer.proposal)
    }

    // Consent

    @Test fun mailboxIsOffUntilSomeoneAllowsIt() = runTest {
        val f = open { pair() }
        assertTrue(f.writer.consenting)
        f.writer.prepare(); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertTrue(f.pairing.asked("prepare").isEmpty())
        // The computer is not contacted before that either.
        assertTrue(f.pairing.asked("reachability").isEmpty())

        f.writer.permit(true); f.writer.permit(true); runCurrent()
        assertEquals(1, f.pairing.asked("permission").count { "enabled" in it })
        assertEquals(setOf("work"), f.pairing.permitted)
        assertFalse(f.writer.consenting)
        // It does not stand in for the approval of a request.
        preview(f)
        assertTrue(f.pairing.asked("approveRequest").isEmpty())
        f.writer.restart()
        f.writer.permit(false); runCurrent()
        assertTrue(f.writer.consenting)
        assertTrue(f.pairing.permitted.isEmpty())
    }

    @Test fun connectedRepliesSaveTheExactDraftAndWaitForBothApprovals() = runTest {
        for (provider in listOf(Provider.graph, Provider.imap, Provider.pop3)) {
            val f = open(provider) { pair() }
            assertTrue(f.editor.canAskComputer)
            assertTrue(f.writer.consenting)
            f.writer.prepare(); runCurrent()
            assertTrue(f.fake.drafts.isEmpty())
            assertTrue(f.pairing.asked("prepare").isEmpty())
            f.writer.permit(true); runCurrent()
            assertEquals(setOf("work"), f.pairing.permitted)
            val request = preview(f)
            val basis = f.editor.draft
            assertEquals(basis, f.fake.drafts[basis.id])
            assertEquals(JsonPrimitive(-1L), f.fake.operations("save").single()["expectedRevision"])
            assertTrue(f.pairing.asked("approveRequest").isEmpty())
            assertTrue(f.pairing.asked("sendRequest").isEmpty())
            f.writer.approve(request); runCurrent()
            assertEquals(WriterStep.Requesting, f.writer.step)
            assertNull(f.writer.proposal)
            f.pairing.write(REPLY); runCurrent()
            assertTrue(f.used.isEmpty())
            f.writer.accept(); runCurrent()
            assertEquals(listOf(BodyParts(basis.body).with(REPLY)), f.used)
            for (action in listOf("prepare", "approveRequest", "sendRequest", "apply")) {
                val command = f.pairing.asked(action).single()
                assertEquals(JsonPrimitive("work"), command["accountId"])
                assertEquals(basis, Json.decodeFromJsonElement<Draft>(command.getValue("draft")))
            }
            assertTrue(f.fake.operations("queue").isEmpty())
        }
    }

    @Test fun connectedGmailCannotOpenTheWriterOrGrantConsent() = runTest {
        val f = open(Provider.gmail)
        assertFalse(f.editor.canAskComputer)
        f.editor.askComputer()
        assertNull(f.editor.pairedWriter)
        f.writer.permit(true); runCurrent()
        f.writer.prepare(); runCurrent()
        for (action in listOf("permission", "reachability", "prepare", "approveRequest", "sendRequest"))
            assertTrue(f.pairing.asked(action).isEmpty())
    }

    @Test fun missingOrReplacedAccountStopsTheApprovedPreview() = runTest {
        for (replacement in listOf(null, Provider.gmail, Provider.imap)) {
            val f = open(Provider.graph)
            val request = preview(f)
            val owner = f.editor.account
            f.fake.accounts.remove(owner)
            if (replacement != null) f.fake.accounts += owner.copy(provider = replacement)
            f.writer.approve(request); runCurrent()
            assertTrue(f.pairing.asked("approveRequest").isEmpty())
            assertTrue(f.pairing.asked("sendRequest").isEmpty())
            assertEquals(0, f.pairing.open)
        }
    }

    @Test fun connectedPreviewCannotSendAfterAnotherWindowChangedOrQueuedTheDraft() = runTest {
        for (queued in listOf(false, true)) {
            val f = open(Provider.imap)
            val request = preview(f)
            val draft = f.editor.draft
            if (queued) f.fake.outbox[draft.id] = Outbox(draft.accountId, draft.id, draft.subject, NOW + 10, "queued", "ticket")
            else f.fake.drafts[draft.id] = draft.copy(revision = draft.revision + 1)
            f.writer.approve(request); runCurrent()
            assertTrue(f.pairing.asked("sendRequest").isEmpty())
            assertTrue(f.used.isEmpty())
            assertEquals(0, f.pairing.open)
        }
    }

    @Test fun nothingCanBeAskedWithoutAMac() = runTest {
        val f = open { enabled = true }
        assertNotNull(f.writer.status)
        assertFalse(f.writer.consenting)
        f.writer.prepare(); runCurrent()
        assertTrue(f.pairing.asked("prepare").isEmpty())
    }

    @Test fun choiceThatWasNotSavedIsReported() = runTest {
        val f = open()
        f.pairing.failures["permission"] = "storage"
        f.writer.permit(false); runCurrent()
        assertEquals("This mailbox can still use your computer. Try again.", f.writer.problem)
        f.pairing.failures.clear()
        f.writer.retry(); runCurrent()
        assertNull(f.writer.problem)
        assertTrue(f.writer.allowed)
    }

    @Test fun mailboxTurnedOffElsewhereEndsItsRequest() = runTest {
        val f = open()
        send(f)
        f.pairing.client.allow(f.editor.account, false); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertNotNull(f.writer.problem)
        assertTrue(f.writer.consenting)
        assertEquals(0, f.pairing.open)
    }

    @Test fun removedMacEndsItsRequest() = runTest {
        val f = open()
        send(f)
        f.pairing.client.remove(STUDIO); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertNotNull(f.writer.status)
        assertNull(f.writer.status?.device)
        assertEquals(0, f.pairing.open)
    }

    // One request

    @Test fun macGetsOnlyWhatSomeoneApproved() = runTest {
        val f = open()
        val draft = f.editor.draft
        val request = preview(f)
        assertEquals(WISH, request.brief.instruction)
        assertEquals(f.fake.thread(checkNotNull(draft.key)).map { it.body }, request.brief.excerpts.map { it.text })
        assertEquals(STUDIO, request.device)
        advanceTimeBy(60_000); runCurrent()
        assertTrue(f.pairing.asked("approveRequest").isEmpty() && f.pairing.asked("sendRequest").isEmpty())

        f.writer.approve(request); f.writer.approve(request); runCurrent()
        assertEquals(1, f.pairing.asked("sendRequest").size)
        f.pairing.write(REPLY); runCurrent()
        assertEquals(REPLY, f.writer.message.text.toString())
        assertEquals(listOf("q2"), f.writer.sources.map { it.id })
        assertEquals("USD 700", f.writer.proposal!!.warnings.single().text)
        assertFalse(f.writer.edited)
        // So far the draft is as it was, on screen and in the store.
        assertSame(draft, f.editor.draft)
        assertTrue(f.used.isEmpty())

        f.writer.accept(); f.writer.accept(); runCurrent()
        assertEquals(listOf(BodyParts(draft.body).with(REPLY)), f.used)
        // An unchanged text needs no second copy.
        assertFalse("message" in f.pairing.asked("apply").single())
        assertEquals(0, f.pairing.open)
        assertTrue(f.fake.operations("queue").isEmpty())
    }

    @Test fun onlyTheRequestOnScreenCanBeApproved() = runTest {
        val f = open()
        val old = preview(f)
        f.writer.restart()
        val new = preview(f, "Ask for a later date.")
        f.writer.approve(old); runCurrent()
        assertEquals(WriterStep.Preview, f.writer.step)
        assertTrue(f.pairing.asked("approveRequest").isEmpty())
        f.writer.approve(new); runCurrent()
        assertEquals(new.requestId, f.field("approveRequest", "requestId"))
        assertEquals(old.requestId, f.pairing.asked("dismiss").first().getValue("handle").jsonPrimitive.content)
    }

    @Test fun changedMessageIsWhatGoesIntoTheDraft() = runTest {
        val f = open()
        review(f)
        f.writer.message.setTextAndPlaceCursorAtEnd("Please go ahead.")
        assertTrue(f.writer.edited)
        f.writer.accept(); runCurrent()
        assertEquals("Please go ahead.", f.field("apply", "message"))
        assertEquals(listOf(BodyParts(f.editor.draft.body).with("Please go ahead.")), f.used)
    }

    @Test fun emptyMessageIsNotUsed() = runTest {
        val f = open()
        review(f)
        f.writer.message.setTextAndPlaceCursorAtEnd(" \n")
        f.writer.accept(); runCurrent()
        assertTrue(f.pairing.asked("apply").isEmpty() && f.used.isEmpty())
        assertEquals(WriterStep.Review, f.writer.step)
    }

    @Test fun unsavedOrLongTextStaysHere() = runTest {
        val f = open()
        f.savable = false
        f.writer.prepare(); runCurrent()
        assertEquals("This draft isn’t saved. Save it first, then try again.", f.writer.problem)
        f.savable = true
        // The engine counts bytes, not letters.
        f.writer.instruction.setTextAndPlaceCursorAtEnd("é".repeat(513))
        assertTrue(f.writer.tooLong)
        f.writer.prepare(); runCurrent()
        assertTrue(f.pairing.asked("prepare").isEmpty())
        preview(f, "é".repeat(512))
    }

    // What ends a request

    @Test fun editEndsARequestAtEveryStep() = runTest {
        val f = open()
        val request = preview(f)
        f.edit { copy(subject = "Another subject") }; runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertNull(f.writer.request)
        assertNotNull(f.writer.problem)
        assertEquals(request.requestId, f.field("dismiss", "handle"))
        f.writer.approve(request); runCurrent()
        assertTrue(f.pairing.asked("approveRequest").isEmpty())

        send(f)
        f.edit { copy(cc = "press@paper.example") }; runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertEquals(listOf("sendRequest"), f.pairing.abandoned)
        assertEquals(0, f.pairing.open)

        review(f)
        f.writer.message.setTextAndPlaceCursorAtEnd("My own words")
        f.edit { copy(body = "Hello") }; runCurrent()
        // What someone wrote can still be read and copied, but not used.
        assertEquals(WriterStep.Review, f.writer.step)
        assertEquals("My own words", f.writer.message.text.toString())
        assertNotNull(f.writer.problem)
        f.writer.accept(); runCurrent()
        assertTrue(f.pairing.asked("apply").isEmpty() && f.used.isEmpty())
        assertEquals("Hello", f.editor.draft.body)
        assertEquals(0, f.pairing.open)
    }

    @Test fun editThatWasNotReportedIsNoticedAnyway() = runTest {
        val f = open()
        review(f)
        f.editor.edit { copy(body = "Hello") }
        f.writer.accept(); runCurrent()
        assertTrue(f.pairing.asked("apply").isEmpty() && f.used.isEmpty())
        assertNotNull(f.writer.problem)
    }

    @Test fun newMailInTheConversationIsNotWrittenOver() = runTest {
        val f = open()
        review(f)
        f.fake.deliver(f.fake.messages.first { it.id == "q2" }.copy(id = "q3", at = NOW, body = "The price is now USD 710."))
        // The engine compares the thread itself, even if nobody has told this window.
        f.writer.accept(); runCurrent()
        assertEquals(1, f.pairing.asked("apply").size)
        assertTrue(f.used.isEmpty())
        assertEquals(WriterStep.Review, f.writer.step)
        assertNotNull(f.writer.problem)
    }

    @Test fun requestAndSuggestionExpire() = runTest {
        val f = open()
        preview(f)
        advanceTimeBy(900_000); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertEquals("The time ran out. Review a new request.", f.writer.problem)
        // The computer's owner never looks.
        send(f)
        advanceTimeBy(900_000); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertEquals("The time ran out. Review a new request.", f.writer.problem)
        review(f)
        advanceTimeBy(900_000); runCurrent()
        assertEquals(WriterStep.Review, f.writer.step)
        assertEquals("The time ran out. Review a new request.", f.writer.problem)
        f.writer.accept(); runCurrent()
        assertTrue(f.used.isEmpty())
        assertEquals(0, f.pairing.open)
    }

    @Test fun leavingSpokeEndsARequestButTurningDoesNot() = runTest {
        val f = open()
        send(f)
        f.writer.presence.hide(turning = true); advanceTimeBy(1000); runCurrent()
        f.writer.presence.show(); runCurrent()
        assertEquals(WriterStep.Requesting, f.writer.step)
        f.writer.presence.hide(); runCurrent()
        assertFalse(f.pairing.session)
        assertEquals(WriterStep.Task, f.writer.step)
        assertNull(f.writer.request)
        assertNull(f.writer.status)
        f.writer.presence.show(); runCurrent()
        assertEquals("The request ended when you left Spoke. Review a new one.", f.writer.problem)
        // The instructions are still there.
        assertEquals(WISH, f.writer.instruction.text.toString())
        assertTrue(f.writer.allowed)
    }

    @Test fun waitingCanBeStopped() = runTest {
        val f = open()
        send(f)
        f.writer.cancel(); runCurrent()
        assertEquals(listOf("sendRequest"), f.pairing.abandoned)
        assertEquals(1, f.pairing.asked("dismiss").size)
        assertEquals(0, f.pairing.open)
        assertFalse(f.pairing.session)
        assertNull(f.writer.proposal)
    }

    @Test fun refusalLeavesRoomForAnotherRequest() = runTest {
        val f = open()
        send(f)
        // Nothing is left to dismiss, which is no problem of its own.
        f.pairing.failures["dismiss"] = "unavailable"
        f.pairing.refuseWriting("declined"); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertEquals("Your computer declined this request.", f.writer.problem)
        assertEquals(WISH, f.writer.instruction.text.toString())
        review(f)
        assertNull(f.writer.problem)
    }

    // Answers that do not fit

    @Test fun draftThatComesBackChangedIsRefused() = runTest {
        val f = open()
        val changes = listOf<Draft.() -> Draft>(
            { copy(to = "someone@else.example") }, { copy(accountId = "personal") }, { copy(revision = revision + 1) }, { copy(sendAt = NOW + 60) },
        )
        for (change in changes) {
            f.pairing.tamper = change
            review(f)
            f.writer.accept(); runCurrent()
            assertEquals(WriterStep.Review, f.writer.step)
            assertNotNull(f.writer.problem)
            f.writer.restart(); runCurrent()
        }
        assertTrue(f.used.isEmpty())
    }

    @Test fun suggestionWithoutItsSourcesIsRefused() = runTest {
        val f = open { pair(); permitted += "work"; sources = listOf("q2", "w4") }
        send(f)
        f.pairing.write(REPLY); runCurrent()
        assertEquals(WriterStep.Task, f.writer.step)
        assertNull(f.writer.proposal)
        assertNotNull(f.writer.problem)
        assertEquals(0, f.pairing.open)
    }
}
