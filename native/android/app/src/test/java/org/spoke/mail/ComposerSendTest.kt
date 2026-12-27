package org.spoke.mail

import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ComposerSendTest {
    @Test fun queueRejectionRefreshesWarningsAndConsentExpiresOnReopenOrEdit() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", body = "Ready", revision = 2)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) { _, _ -> }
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
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) { _, _ -> }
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
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) { _, _ -> }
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
