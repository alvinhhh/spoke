package org.spoke.mail

import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ComposerSendTest {
    private suspend fun TestScope.reply(): Pair<TestHost, Mailbox> {
        val host = testHost()
        host.fake.install()
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
        vm.open(ThreadKey("work", "quote")); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        requireNotNull(vm.editor).edit { copy(body = "Please use the corrected price.") }
        runCurrent()
        return host to vm
    }

    @Test fun sendAndDoneUsesTheSameExactQueueFieldsAndUndoThenNormalSend() = runTest {
        val (host, vm) = reply()
        val editor = requireNotNull(vm.editor)
        val requested = editor.draft
        val sender = editor.from
        val original = host.fake.thread(ThreadKey("work", "quote"))
        val mutations = host.fake.operations("mutate")
        vm.send(andDone = true); vm.send(andDone = true); runCurrent()

        val done = host.fake.operations("queueAndDone").single()
        assertEquals(setOf("op", "draft", "sender", "expectedRevision"), done.keys)
        assertEquals(requested, Json.decodeFromJsonElement<Draft>(done.getValue("draft")))
        assertEquals(JsonPrimitive(requested.revision), done["expectedRevision"])
        assertEquals(JsonPrimitive(sender), done["sender"])
        assertTrue(host.fake.operations("queue").isEmpty())
        assertEquals(mutations, host.fake.operations("mutate"))
        assertEquals(original, host.fake.thread(ThreadKey("work", "quote")))
        assertNull(vm.editor)
        val item = host.fake.outbox.values.single()
        assertEquals(NOW + 10, host.scheduled.last())
        assertEquals("Queued · Done after sending", vm.notice?.text)
        assertEquals("Undo send", vm.notice?.action)
        vm.notice!!.perform(); runCurrent()
        val undo = host.fake.operations("cancelSend").single()
        assertEquals(JsonPrimitive(item.ticket), undo["ticket"])
        assertEquals(JsonPrimitive(requested.id), undo["draftId"])
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(requested, requireNotNull(vm.editor).draft)
        assertNull(vm.editor!!.pendingSendReview)

        vm.send(); runCurrent()
        val normal = host.fake.operations("queue").single()
        assertEquals(JsonObject(done + ("op" to JsonPrimitive("queue"))), normal)
        assertEquals(1, host.fake.operations("queueAndDone").size)
    }

    @Test fun scheduledReplyKeepsItsVisibleTimeForEitherExplicitAction() = runTest {
        val (host, vm) = reply()
        vm.change(vm.settings.copy(undoSend = UndoSend.Thirty))
        val due = NOW + 3600
        vm.editor!!.edit { copy(sendAt = due) }
        vm.send(); runCurrent()
        val normal = host.fake.operations("queue").single()
        assertFalse("undoSeconds" in normal)
        assertEquals(due, Json.decodeFromJsonElement<Draft>(normal.getValue("draft")).sendAt)
        assertEquals(due, host.scheduled.last())
        assertEquals("Scheduled in Outbox" to "Cancel and edit", vm.notice?.text to vm.notice?.action)
        assertTrue(host.fake.operations("queueAndDone").isEmpty())
        vm.notice!!.perform(); runCurrent()

        vm.send(andDone = true); runCurrent()
        val done = host.fake.operations("queueAndDone").single()
        assertEquals(JsonObject(normal + ("op" to JsonPrimitive("queueAndDone"))), done)
        assertEquals(due, host.scheduled.last())
        assertEquals("Scheduled in Outbox · Done after sending · #2", vm.notice?.text)
        assertEquals("Cancel and edit", vm.notice?.action)
        advanceTimeBy(10_000); runCurrent()
        assertNull(vm.sendUndo)
        assertEquals(due, vm.outbox.single().due)
    }

    @Test fun sendAndDoneCanStillBeUndoneAfterTenSecondsWithALongerPreference() = runTest {
        val (host, vm) = reply()
        val original = vm.editor!!.draft
        vm.change(vm.settings.copy(undoSend = UndoSend.Twenty))
        vm.send(andDone = true); runCurrent()
        assertEquals(JsonPrimitive(20), host.fake.operations("queueAndDone").single()["undoSeconds"])
        assertEquals(NOW + 20, host.scheduled.last())
        advanceTimeBy(19_000); runCurrent()
        vm.sendUndo!!.perform(); runCurrent()
        assertEquals(original, vm.editor!!.draft)
        assertTrue(vm.outbox.isEmpty())
    }

    @Test fun doneReviewCarriesMissingRetryIntentButNeverGrantsNormalSendConsent() = runTest {
        val (host, vm) = reply()
        val editor = requireNotNull(vm.editor)
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
        host.fake.failures["queueAndDone"] = "draftMissing"
        vm.send(andDone = true) { rejected ->
            editor.pendingSendReview = vm.sendCautions(rejected, clock, missingAtQueue = true, andDone = true)
        }
        runCurrent()
        val review = requireNotNull(editor.pendingSendReview)
        assertTrue(review.andDone)
        assertTrue(review.acknowledgesMissing(editor, andDone = true))
        assertFalse(review.acknowledgesMissing(editor))
        assertFalse(editor.busy)
        assertTrue(host.fake.outbox.isEmpty())
        assertNull(host.fake.operations("queueAndDone").single()["acknowledgeMissing"])
        host.fake.failures.remove("queueAndDone")

        vm.send(editor, review.revision, review, andDone = review.andDone); runCurrent()
        assertNull(editor.pendingSendReview)
        val retry = host.fake.operations("queueAndDone").last()
        assertEquals(JsonPrimitive(true), retry["acknowledgeMissing"])
        assertEquals(host.fake.operations("queueAndDone").first().getValue("draft"), retry["draft"])
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun reviewIntentExpiresOnEditAndCannotConfirmADifferentAction() = runTest {
        val (_, vm) = reply()
        val editor = requireNotNull(vm.editor)
        editor.edit { copy(subject = "") }
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
        val done = requireNotNull(vm.sendCautions(editor.draft, clock, andDone = true))
        editor.pendingSendReview = done
        assertNull(vm.sendCautions(editor.draft, clock, done, andDone = true))
        val normal = requireNotNull(vm.sendCautions(editor.draft, clock, done))
        assertFalse(normal.andDone)
        assertNotNull(vm.sendCautions(editor.draft, clock, normal, andDone = true))
        editor.edit { copy(body = "Please pause the order.") }
        assertNull(editor.pendingSendReview)
        assertNotNull(vm.sendCautions(editor.draft, clock, done, andDone = true))
    }

    @Test fun newAndForwardEditorsCannotQueueAndDone() = runTest {
        val host = testHost()
        host.fake.install()
        val account = host.fake.accounts.first { it.id == "work" }
        val draft = Draft("d", account.id, to = "maya@paper.example", subject = "Proofs", body = "Ready", revision = 1)
        for ((basis, forwarding) in listOf(draft to false, draft.copy(threadId = "quote") to true)) {
            host.fake.drafts[basis.id] = basis
            val editor = Editor(host, host.engine, host.scope, account, basis, forwarding = forwarding) {}
            runCurrent()
            assertTrue(editor.canStartWriting)
            assertFalse(editor.canSendAndDone)
            editor.send(andDone = true) { fail("Only replies can use Send & Done") }
            runCurrent()
            assertFalse(editor.busy)
        }
        assertTrue(host.fake.operations("queueAndDone").isEmpty())
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun lostDoneQueueResponseRetainsTheExistingDuplicateProtection() = runTest {
        val (host, vm) = reply()
        val editor = requireNotNull(vm.editor)
        host.fake.loseReply += "queueAndDone"
        vm.send(andDone = true); vm.send(); runCurrent()
        assertNull(vm.editor)
        assertEquals("Open Outbox", vm.notice?.action)
        editor.send(andDone = true) { fail("A finished editor cannot queue again") }
        runCurrent()
        assertEquals(1, host.fake.operations("queueAndDone").size)
        assertTrue(host.fake.operations("queue").isEmpty())
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertEquals(editor.draft.id, host.fake.outbox.values.single().draftId)
    }

    @Test fun doneUsesTheShownTrackingOptionsAndWaitsForThemToBeStored() = runTest {
        val (host, vm) = reply()
        val editor = requireNotNull(vm.editor)
        editor.tracking.requestReceipt(true)
        host.fake.tracking.failures["choose"] = "storage"
        vm.send(andDone = true); runCurrent()
        assertSame(editor, vm.editor)
        assertTrue(host.fake.operations("queueAndDone").isEmpty())
        assertTrue(host.fake.outbox.isEmpty())

        host.fake.tracking.failures.remove("choose")
        vm.send(andDone = true); runCurrent()
        assertEquals(FakeTracking.Saved(receipt = true), host.fake.tracking.queued["work" to editor.draft.id])
        assertEquals(1, host.fake.operations("queueAndDone").size)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun doneUsesTheSameExplicitRecipientAndEmptyReplyValidation() = runTest {
        val (host, vm) = reply()
        val editor = requireNotNull(vm.editor)
        editor.edit { copy(to = "incomplete") }
        vm.send(andDone = true); runCurrent()
        assertTrue(editor.checked)
        assertSame(editor, vm.editor)
        assertTrue(host.fake.operations("queueAndDone").isEmpty())

        editor.edit { copy(to = "maya@paper.example", body = "") }
        vm.send(andDone = true); runCurrent()
        assertTrue(editor.emptyReply)
        assertSame(editor, vm.editor)
        assertTrue(host.fake.operations("queueAndDone").isEmpty())
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun queueRejectionRefreshesWarningsAndConsentExpiresOnReopenOrEdit() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", body = "Ready", revision = 2)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
        vm.show(Place.Drafts); runCurrent()
        vm.edit(vm.drafts.single()); runCurrent()
        val first = requireNotNull(vm.editor)
        assertNull(vm.sendCautions(first.draft, clock))
        val prior = EarlierSend("d", 120, unchanged = true)
        host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("d", "missing")), emptyList(), listOf(prior))
        var warning: SendCautions? = null
        vm.send { rejected -> warning = vm.sendCautions(rejected, clock) }
        runCurrent()
        val shown = requireNotNull(warning)
        assertEquals(2, shown.messages.size)
        assertTrue(shown.acknowledgesMissing(first))
        assertEquals(1, host.fake.operations("queue").size)
        assertTrue(host.fake.outbox.isEmpty())
        assertSame(first, vm.editor)
        assertFalse(first.busy)

        vm.closeEditor(); runCurrent()
        vm.edit(vm.drafts.single()); runCurrent()
        val reopened = requireNotNull(vm.editor)
        assertFalse(shown.acknowledgesMissing(reopened))
        val again = requireNotNull(vm.sendCautions(reopened.draft, clock, shown))
        reopened.edit { copy(body = "Updated") }
        assertFalse(again.acknowledgesMissing(reopened))
        assertNotNull(vm.sendCautions(reopened.draft, clock, again))
    }

    @Test fun queueMissingRequiresFreshConsentAfterNoSubjectDelayEvenWhenStatusStaysClear() = runTest {
        val host = testHost()
        host.fake.install()
        val draft = Draft("d", "work", to = "maya@paper.example", subject = "", body = "Ready", revision = 2)
        host.fake.drafts[draft.id] = draft
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
        vm.show(Place.Drafts); runCurrent()
        vm.edit(vm.drafts.single()); runCurrent()
        val editor = requireNotNull(vm.editor)
        val noSubject = requireNotNull(vm.sendCautions(editor.draft, clock))
        assertEquals(listOf("No subject."), noSubject.messages)
        assertFalse(noSubject.acknowledgesMissing(editor))

        advanceTimeBy(3000); runCurrent()
        assertNull(vm.trouble(draft.accountId, draft.id))
        assertNull(vm.sendCautions(editor.draft, clock, noSubject))
        host.fake.failures["queue"] = "draftMissing"
        var warning: SendCautions? = null
        vm.send(editor, draft.revision, noSubject) { rejected ->
            assertSame(editor.draft, rejected)
            assertEquals(draft, rejected)
            assertNull(vm.trouble(rejected.accountId, rejected.id))
            warning = vm.sendCautions(rejected, clock, missingAtQueue = true)
        }
        runCurrent()

        val missing = requireNotNull(warning)
        assertEquals(noSubject.messages + "The provider’s draft is missing. This message may already have been sent from another device.", missing.messages)
        assertSame(editor, missing.owner)
        assertEquals(draft.revision, missing.revision)
        assertTrue(missing.acknowledgesMissing(editor))
        assertSame(editor, vm.editor)
        assertFalse(editor.busy)
        assertTrue(host.fake.outbox.isEmpty())
        assertNull(vm.trouble(draft.accountId, draft.id))
        assertFalse("acknowledgeMissing" in host.fake.operations("queue").single())

        host.fake.failures.remove("queue")
        assertNull(vm.sendCautions(editor.draft, clock, missing))
        vm.send(editor, missing.revision, missing); runCurrent()
        val attempts = host.fake.operations("queue")
        assertEquals(2, attempts.size)
        for (request in attempts) {
            assertEquals(draft, Json.decodeFromJsonElement<Draft>(request.getValue("draft")))
            assertEquals(JsonPrimitive(draft.revision), request["expectedRevision"])
        }
        assertEquals(JsonPrimitive(true), attempts.last()["acknowledgeMissing"])
        assertEquals(draft.accountId to draft.id, host.fake.outbox.values.single().let { it.accountId to it.draftId })
        assertNull(vm.editor)
    }

    @Test fun providerChangesRequireFreshConsentWithoutEditingTheDraft() = runTest {
        val host = testHost()
        host.fake.install(true)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
        runCurrent()
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
        val draft = Draft("d", "work", to = "maya@paper.example", subject = "", body = "Ready", revision = 2)
        val shown = requireNotNull(vm.sendCautions(draft, clock))
        assertEquals(listOf("No subject."), shown.messages)

        val missing = DeliveryIssues(listOf(DraftTrouble("d", "missing")), emptyList(), emptyList())
        host.fake.issues["work"] = missing
        vm.loadBoxes(); runCurrent()
        val updated = requireNotNull(vm.sendCautions(draft, clock, shown))
        assertEquals(shown.messages + "The provider’s draft is missing. This message may already have been sent from another device.", updated.messages)
        assertNull(vm.sendCautions(draft, clock, updated))

        val prior = EarlierSend("d", 120, unchanged = true)
        host.fake.issues["work"] = DeliveryIssues(emptyList(), emptyList(), listOf(prior))
        vm.loadBoxes(); runCurrent()
        val sent = requireNotNull(vm.sendCautions(draft, clock, updated))
        assertEquals(shown.messages + "This message was already sent ${clock.full(prior.sentAt)}.", sent.messages)
        host.fake.issues["work"] = DeliveryIssues(emptyList(), emptyList(), listOf(prior.copy(sentAt = 121)))
        vm.loadBoxes(); runCurrent()
        assertNotNull(vm.sendCautions(draft, clock, sent))

        host.fake.issues.remove("work")
        vm.loadBoxes(); runCurrent()
        assertNull(vm.sendCautions(draft, clock, sent))
    }
}
