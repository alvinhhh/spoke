package org.spoke.mail

import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SendUndoTest {
    private fun TestScope.open(host: TestHost, window: CoroutineScope = host.scope): Mailbox {
        if (host.fake.accounts.isEmpty()) host.fake.install()
        return Mailbox(host, host.engine, window, Settings(sample = true), host.fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    private fun TestScope.prepare(vm: Mailbox, subject: String, account: String = "work", due: Long? = null): Draft {
        vm.compose(account, Mode.new, vm.account(account)!!.email)
        runCurrent()
        val editor = requireNotNull(vm.editor)
        editor.edit { copy(to = "maya@paper.example", subject = subject, body = "Message for $subject", sendAt = due) }
        runCurrent()
        return editor.draft
    }

    private fun TestScope.queueReply(host: TestHost, vm: Mailbox, account: String): Draft {
        vm.narrow(account)
        val message = host.fake.messages.first { it.accountId == account && it.folder == "inbox" }
        val thread = ThreadKey(account, message.threadId)
        vm.open(thread)
        runCurrent()
        vm.compose(account, Mode.reply, vm.account(account)!!.email)
        runCurrent()
        val editor = requireNotNull(vm.editor)
        editor.edit { copy(body = "Reply from $account") }
        runCurrent()
        val reply = editor.draft
        assertEquals(thread, reply.key)
        vm.send()
        runCurrent()
        assertNull(vm.editor)
        assertEquals("queued", vm.outbox.single { it.draftId == reply.id }.state)
        return reply
    }

    @Test fun switchingMailboxesLetsMeUndoBothRepliesWithoutCancellingTheOtherTicket() = runTest {
        val host = testHost()
        val vm = open(host)
        val work = queueReply(host, vm, "work")
        val workUndo = requireNotNull(vm.notice)
        val personal = queueReply(host, vm, "personal")
        val personalUndo = requireNotNull(vm.notice)
        val queued = vm.outbox.associateBy { it.accountId }
        assertFalse(vm.finishSendNotice(workUndo, performed = true))
        vm.narrow("work"); runCurrent()
        assertFalse(vm.finishSendNotice(personalUndo, performed = true))
        assertTrue(vm.finishSendNotice(workUndo, performed = true))
        vm.narrow("personal")
        assertTrue(vm.finishSendNotice(personalUndo, performed = true))
        runCurrent()

        val cancellations = host.fake.operations("cancelSend")
        assertEquals(2, cancellations.size)
        listOf(work, personal).zip(cancellations).forEach { (reply, request) ->
            assertEquals(JsonPrimitive(reply.accountId), request["accountId"])
            assertEquals(JsonPrimitive(reply.id), request["draftId"])
            assertEquals(JsonPrimitive(queued.getValue(reply.accountId).ticket), request["ticket"])
            assertEquals(reply, host.fake.drafts[reply.id])
        }
        assertEquals(personal, vm.editor!!.draft)
        assertNull(vm.sendUndo)
        assertTrue(vm.outbox.isEmpty())
    }

    @Test fun returningAfterTheCountdownOnlyDeliversTheReplyThatWasNotUndone() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        val vm = open(host)
        val active = backgroundScope.launch { vm.foreground() }
        runCurrent()
        val work = queueReply(host, vm, "work")
        val workUndo = requireNotNull(vm.notice)
        val personal = queueReply(host, vm, "personal")
        val personalUndo = requireNotNull(vm.notice)
        personalUndo.perform(); runCurrent()
        assertEquals(personal, vm.editor!!.draft)
        vm.closeEditor(); runCurrent()
        vm.narrow(null); runCurrent()
        assertSame(workUndo, vm.notice)
        active.cancel(); runCurrent()
        assertFalse(vm.visible)

        // The clocks advance while the app's delayed callbacks are suspended.
        seconds = 12
        backgroundScope.launch { vm.foreground() }
        runCurrent()
        assertTrue(vm.visible)
        assertNull(vm.sendUndo)
        workUndo.perform()
        personalUndo.perform()
        advanceTimeBy(2_500); runCurrent()
        assertEquals(2, host.fake.operations("queue").size)
        assertEquals(JsonPrimitive(personal.id), host.fake.operations("cancelSend").single()["draftId"])
        assertEquals(personal, host.fake.drafts[personal.id])
        assertTrue(vm.outbox.isEmpty())
        val sent = host.fake.messages.single { it.folder == "sent" && it.body == work.body }
        assertEquals(work.key, ThreadKey(sent.accountId, sent.threadId))
        assertFalse(host.fake.messages.any { it.folder == "sent" && it.body == personal.body })
    }

    @Test fun onlyDurableEnqueueLeavesDraftsAndTheSnackbarAndOutboxShareOneCancellation() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.show(Place.Drafts)
        val draft = prepare(vm, "Private subject")
        val editor = vm.editor
        vm.send(); vm.send()
        assertSame(editor, vm.editor)
        assertNull(vm.sendUndo)
        runCurrent()
        assertNull(vm.editor)
        assertEquals(Place.Mail, vm.place)
        assertEquals(1, host.fake.operations("queue").size)
        val item = vm.outbox.single()
        val shown = requireNotNull(vm.notice)
        assertSame(shown, vm.sendUndo)
        assertFalse(shown.text.contains(draft.subject))
        assertTrue(vm.finishSendNotice(shown, performed = true))
        assertFalse(vm.finishSendNotice(shown, performed = true))
        shown.perform()
        vm.recover(item)
        runCurrent()
        val request = host.fake.operations("cancelSend").single()
        assertEquals(JsonPrimitive(item.accountId), request["accountId"])
        assertEquals(JsonPrimitive(item.draftId), request["draftId"])
        assertEquals(JsonPrimitive(item.ticket), request["ticket"])
        assertEquals(draft, vm.editor!!.draft)
        assertTrue(vm.outbox.isEmpty())
        assertNull(vm.sendUndo)
        vm.send(); runCurrent()
        shown.perform(); runCurrent()
        assertNotEquals(item.ticket, vm.outbox.single().ticket)
        assertEquals(1, host.fake.operations("cancelSend").size)
    }

    @Test fun firstSendCompletesFirst() = rapidCompletions(newestFirst = false)
    @Test fun secondSendCompletesFirst() = rapidCompletions(newestFirst = true)

    private fun rapidCompletions(newestFirst: Boolean) = runTest {
        val host = testHost()
        host.fake.install()
        val work = host.fake.accounts.first { it.id == "work" }
        val personal = host.fake.accounts.first { it.id == "personal" }
        val first = Outbox(work.id, "shared", "One", NOW + 10, "queued", "same-ticket")
        val second = first.copy(accountId = personal.id, subject = "Two")
        val taken = mutableListOf<Outbox>()
        lateinit var offers: SendNotices
        offers = SendNotices(backgroundScope, host, { _, _ -> true }) { shown -> offers.take(shown)?.let { taken += it } }
        val one = offers.submit()
        val two = offers.submit()
        fun firstReady() = offers.complete(one, work, first, "Sending")
        fun secondReady() = offers.complete(two, personal, second, "Sending")
        if (newestFirst) secondReady() else firstReady()
        val early = requireNotNull(offers.current)
        if (newestFirst) firstReady() else secondReady()
        val latest = requireNotNull(offers.current)
        assertEquals("Sending · #2", latest.text)
        if (newestFirst) assertSame(early, latest) else {
            early.perform()
            assertTrue(taken.isEmpty())
        }
        latest.perform(); latest.perform()
        assertEquals(listOf(second), taken)
        val remaining = requireNotNull(offers.current)
        assertNotSame(latest, remaining)
        remaining.perform(); remaining.perform()
        assertEquals(listOf(second, first), taken)
        assertNull(offers.current)
    }

    @Test fun twoRapidUndosRestoreBothAndOnlyTheLatestRequestOpensAnEditor() = runTest {
        val host = testHost()
        val vm = open(host)
        val first = prepare(vm, "First")
        vm.send(); runCurrent()
        val older = vm.notice!!
        val second = prepare(vm, "Second")
        vm.send(); runCurrent()
        val newer = vm.notice!!
        assertNotEquals(older.text, newer.text)
        older.perform()
        assertSame(newer, vm.notice)
        newer.perform()
        assertSame(older, vm.notice)
        older.perform()
        runCurrent()
        assertEquals(listOf(second.id, first.id).map { JsonPrimitive(it) },
            host.fake.operations("cancelSend").map { it["draftId"] })
        assertEquals(first, vm.editor!!.draft)
        assertEquals(second, host.fake.drafts[second.id])
        assertTrue(vm.outbox.isEmpty())
        assertNull(vm.sendUndo)
    }

    @Test fun staleActionsCannotCrossAnAccountOrAnInterveningNotice() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = prepare(vm, "Work")
        vm.send(); runCurrent()
        val shown = vm.notice!!
        vm.narrow("personal"); runCurrent()
        assertNull(vm.sendUndo)
        shown.perform()
        vm.recover(vm.outbox.single())
        vm.narrow("work"); runCurrent()
        vm.show(Place.Settings); vm.back()
        vm.notice = Notice("Search saved")
        shown.perform(); runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        vm.notice = null
        assertSame(shown, vm.notice)
        shown.perform()
        vm.compose("work", Mode.new, vm.account("work")!!.email)
        runCurrent()
        assertNotEquals(draft.id, vm.editor!!.draft.id)
        assertEquals(draft, host.fake.drafts[draft.id])
        assertEquals("Not sent. The message is in Drafts.", vm.notice?.text)
        assertEquals(1, host.fake.operations("cancelSend").size)
    }

    @Test fun eachSendKeepsTheWindowSelectedAtSubmissionEvenWhileWaitingForTheQueue() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.change(vm.settings.copy(undoSend = UndoSend.Thirty))
        val first = prepare(vm, "First")
        vm.send()
        vm.change(vm.settings.copy(undoSend = UndoSend.Five))
        runCurrent()
        val older = requireNotNull(vm.sendUndo)
        assertEquals(NOW + 30, host.scheduled.last())
        val second = prepare(vm, "Second")
        vm.send(); runCurrent()
        val newer = requireNotNull(vm.sendUndo)
        assertNotSame(older, newer)
        assertEquals(NOW + 5, host.scheduled.last())
        assertEquals(listOf(JsonPrimitive(30), JsonPrimitive(5)), host.fake.operations("queue").map { it["undoSeconds"] })
        vm.change(vm.settings.copy(undoSend = UndoSend.Twenty))
        advanceTimeBy(5_000); runCurrent()
        newer.perform()
        assertSame(older, vm.sendUndo)
        advanceTimeBy(24_000); runCurrent()
        older.perform(); runCurrent()
        assertEquals(first, vm.editor!!.draft)
        assertEquals(second.id, vm.outbox.single().draftId)
        assertEquals(JsonPrimitive(first.id), host.fake.operations("cancelSend").single()["draftId"])
    }

    @Test fun aReceiptNeverOutlivesItsCapturedWindowOrRemainingQueueTime() = runTest {
        // Keep both clocks still so only the scheduled expiry can retire each offer.
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { 0L }
        host.fake.install()
        val owner = host.fake.accounts.first()
        val offers = SendNotices(backgroundScope, host, { _, _ -> true }) { fail("Expired") }
        val item = Outbox(owner.id, "one", "One", NOW + 30, "queued", "ticket")
        offers.complete(offers.submit(), owner, item, "Sending", UndoSend.Five)
        val short = requireNotNull(offers.current)
        advanceTimeBy(5_000); runCurrent()
        assertNull(offers.take(short))
        offers.complete(offers.submit(), owner, item.copy(due = host.now() + 2, ticket = "new"), "Sending", UndoSend.Thirty)
        val late = requireNotNull(offers.current)
        advanceTimeBy(2_000); runCurrent()
        assertNull(offers.take(late))
        assertNull(offers.current)
    }

    @Test fun reminderMustFollowTheActualSendDelay() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "Reminder")
        val editor = vm.editor!!
        vm.change(vm.settings.copy(undoSend = UndoSend.Thirty))
        editor.edit { copy(remindAt = NOW + 30) }
        vm.send(); runCurrent()
        assertEquals(listOf("Set the reminder after the send time."), editor.problems)
        assertTrue(host.fake.operations("queue").isEmpty())
        vm.change(vm.settings.copy(undoSend = UndoSend.Five))
        editor.edit { copy(remindAt = NOW + 6) }
        vm.send(); runCurrent()
        assertEquals(NOW + 5, vm.outbox.single().due)
    }

    @Test fun nearTermSchedulesAndReschedulesKeepTheirTenSecondMinimum() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.change(vm.settings.copy(undoSend = UndoSend.Thirty))
        prepare(vm, "Soon", due = NOW + 6)
        vm.send(); runCurrent()
        assertFalse("undoSeconds" in host.fake.operations("queue").single())
        val item = vm.outbox.single()
        assertEquals(NOW + 10, item.due)
        vm.change(vm.settings.copy(undoSend = UndoSend.Five))
        vm.reschedule(item, NOW + 9); runCurrent()
        assertTrue(host.fake.operations("rescheduleSend").isEmpty())
        vm.change(vm.settings.copy(undoSend = UndoSend.Thirty))
        vm.reschedule(item, NOW + 11); runCurrent()
        assertFalse("undoSeconds" in host.fake.operations("rescheduleSend").single())
        assertEquals(NOW + 11, vm.outbox.single().due)
        assertNull(vm.sendUndo)
    }

    @Test fun aHiddenOfferAndAScheduledOfferExpireIndependently() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "First")
        vm.send(); runCurrent()
        val first = vm.notice!!
        advanceTimeBy(3_000)
        val scheduled = prepare(vm, "Later", due = NOW + 40)
        vm.send(); runCurrent()
        val second = vm.notice!!
        assertTrue(second.text.startsWith("Scheduled"))
        advanceTimeBy(7_000); runCurrent()
        first.perform()
        assertSame(second, vm.notice)
        advanceTimeBy(3_000); runCurrent()
        assertNull(vm.notice)
        second.perform(); runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertEquals(2, vm.outbox.size)
        vm.recover(vm.outbox.single { it.draftId == scheduled.id }); runCurrent()
        assertEquals(scheduled, vm.editor!!.draft)
    }

    @Test fun deadlineIsCheckedAtTapEvenBeforeTheTimerRuns() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        val vm = open(host)
        prepare(vm, "Delayed")
        vm.send(); runCurrent()
        val shown = vm.notice!!
        seconds = 10
        shown.perform(); runCurrent()
        assertNull(vm.sendUndo)
        assertTrue(host.fake.operations("cancelSend").isEmpty())
    }

    @Test fun undoWithoutAQueuedToNeverReadsTheDraftOrItsCopies() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "Proofs")
        vm.editor!!.edit { copy(cc = "copy@example.org", bcc = "private@example.org") }
        vm.send(); runCurrent()
        assertNull(vm.outbox.single().toPreview)
        val shown = requireNotNull(vm.sendUndo)
        val visuals = NoticeVisuals(shown, androidx.compose.material3.SnackbarDuration.Indefinite, sendText = vm::sendNoticeText)
        assertEquals("Sending · Work", visuals.message)
        vm.narrow("personal"); runCurrent()
        assertNull(vm.sendNoticeText(shown))
        vm.narrow("work"); runCurrent()
        assertSame(shown, vm.sendUndo)
        assertEquals("Sending · Work", visuals.message)
        assertTrue(host.fake.operations("cancelSend").isEmpty())
    }

    @Test fun signInChangesTheNoticeWithoutLosingUndo() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = prepare(vm, "Private subject")
        vm.send(); runCurrent()
        val queued = vm.outbox.single()
        host.fake.outbox[draft.id] = queued.copy(needsSignIn = true)
        vm.loadBoxes(); runCurrent()
        val shown = requireNotNull(vm.sendUndo)
        assertEquals("Sign in again to send", shown.text)
        assertTrue(vm.finishSendNotice(shown, performed = true))
        runCurrent()
        assertEquals(draft, vm.editor!!.draft)
    }

    @Test fun undoPressedDuringASignInChangeCancelsOnlyTheOriginalSend() = runTest {
        for (reconnecting in listOf(false, true)) {
            val host = testHost()
            val vm = open(host)
            val draft = prepare(vm, "Pending")
            vm.send(); runCurrent()
            val queued = vm.outbox.single()
            if (reconnecting) {
                host.fake.outbox[draft.id] = queued.copy(needsSignIn = true)
                vm.loadBoxes(); runCurrent()
            }
            // Material delivers the result to the effect that opened this snackbar.
            val before = requireNotNull(vm.sendUndo)
            val visuals = NoticeVisuals(before, androidx.compose.material3.SnackbarDuration.Indefinite)
            host.fake.outbox[draft.id] = queued.copy(needsSignIn = !reconnecting)
            vm.loadBoxes(); runCurrent()
            assertSame(before, vm.notice)
            assertEquals(if (reconnecting) "Sending" else SIGN_IN_TO_SEND, visuals.message)
            assertTrue(vm.finishSendNotice(before, performed = true))
            runCurrent()
            assertEquals(draft, vm.editor!!.draft)
            assertEquals(1, host.fake.operations("cancelSend").size)
            before.perform(); runCurrent()
            assertEquals(1, host.fake.operations("cancelSend").size)
        }
    }

    @Test fun dismissalOrAChangedOutboxRowRetiresOnlyThatTicket() = runTest {
        for (change in listOf("dismiss", "missing", "replace", "sending", "failed", "uncertain")) {
            val host = testHost()
            val vm = open(host)
            val draft = prepare(vm, change)
            vm.send(); runCurrent()
            val shown = vm.notice!!
            val item = vm.outbox.single()
            when (change) {
                "dismiss" -> assertTrue(vm.finishSendNotice(shown, performed = false))
                "missing" -> host.fake.outbox.clear()
                "replace" -> host.fake.outbox[draft.id] = item.copy(ticket = "another-ticket")
                else -> host.fake.outbox[draft.id] = item.copy(state = change)
            }
            vm.loadBoxes(); runCurrent()
            shown.perform(); runCurrent()
            assertNull(vm.sendUndo)
            assertTrue(host.fake.operations("cancelSend").isEmpty())
            assertNull(vm.editor)
            if (change == "failed") {
                vm.recover(vm.outbox.single()); runCurrent()
                assertEquals(draft, vm.editor!!.draft)
            }
        }
    }

    @Test fun aLostCancellationResponseNeverQueuesAnotherCopyOrReplaysUndo() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = prepare(vm, "Lost response")
        vm.send(); runCurrent()
        val shown = vm.notice!!
        host.fake.loseReply += "cancelSend"
        shown.perform(); runCurrent()
        shown.perform(); runCurrent()
        assertNull(vm.editor)
        assertNull(vm.sendUndo)
        assertEquals("Couldn’t confirm Undo. Check Drafts, Outbox and Sent.", vm.notice?.text)
        assertEquals(draft.id, vm.drafts.single().id)
        assertTrue(vm.outbox.isEmpty())
        assertEquals(1, host.fake.operations("cancelSend").size)
        assertEquals(1, host.fake.operations("queue").size)
    }

    @Test fun aLateCancellationErrorCannotReplaceANewerAction() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "In flight")
        vm.send(); runCurrent()
        val shown = vm.notice!!
        host.fake.failures["cancelSend"] = "uncertain"
        shown.perform()
        val next = Notice("Follow-up done", "Undo")
        vm.notice = next
        runCurrent()
        assertSame(next, vm.notice)
        assertNull(vm.editor)
        assertEquals(1, host.fake.operations("cancelSend").size)
        assertEquals(1, vm.outbox.size)
    }

    @Test fun failedOrAmbiguousQueueRepliesNeverOfferUndo() = runTest {
        for (state in listOf("failed", "uncertain", "queued")) {
            val host = testHost()
            val vm = open(host)
            val draft = prepare(vm, state)
            host.fake.answers["queue"] = Json.encodeToJsonElement(Outbox(draft.accountId, draft.id, draft.subject,
                NOW + 10, state, if (state == "queued") "" else "ticket"))
            vm.send(); vm.send(); runCurrent()
            assertNull(vm.sendUndo)
            assertNull(vm.editor)
            assertEquals("Open Outbox", vm.notice?.action)
            assertEquals(1, host.fake.operations("queue").size)
            assertTrue(host.fake.operations("cancelSend").isEmpty())
        }
    }

    @Test fun rejectedTimeKeepsTheOriginalUndoWithoutExtendingIt() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "Later", due = NOW + 3600)
        vm.send(); runCurrent()
        val original = vm.sendUndo!!
        val item = vm.outbox.single()
        advanceTimeBy(3_000)
        host.fake.failures["rescheduleSend"] = "invalid"
        vm.reschedule(item, NOW + 7200)
        assertNull(vm.sendUndo)
        original.perform()
        runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertEquals("Choose a future time before the follow-up.", vm.notice?.text)
        vm.notice = null
        assertSame(original, vm.notice)
        assertEquals(item, vm.outbox.single())
        advanceTimeBy(7_000); runCurrent()
        assertNull(vm.sendUndo)
        original.perform()
        runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty())
    }

    @Test fun changingTheTimeKeepsTheMessageQueuedAndRetiresItsOldTicket() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = prepare(vm, "Later", due = NOW + 3600)
        vm.send(); runCurrent()
        val shown = vm.notice!!
        val item = vm.outbox.single().copy(threadId = "quote", doneAfterSend = true)
        host.fake.outbox[draft.id] = item
        vm.loadBoxes(); runCurrent()
        assertSame(shown, vm.sendUndo)

        vm.reschedule(item, NOW + 7200)
        assertNull(vm.sendUndo)
        assertFalse(vm.canChangeSend(item))
        // Further taps wait for the first answer.
        vm.reschedule(item, NOW + 9000)
        vm.recover(item)
        shown.perform()
        runCurrent()
        val moved = vm.outbox.single()
        assertEquals(item.copy(due = NOW + 7200, ticket = moved.ticket), moved)
        assertNotEquals(item.ticket, moved.ticket)
        assertTrue(vm.canChangeSend(moved))
        assertEquals(NOW + 7200, host.scheduled.last())
        assertEquals("Send time changed", vm.notice?.text)
        assertNull(vm.notice?.action)
        assertNull(vm.editor)
        shown.perform(); runCurrent()
        assertEquals(1, host.fake.operations("rescheduleSend").size)
        assertEquals(1, host.fake.operations("queue").size)
        assertTrue(host.fake.operations("cancelSend").isEmpty())

        // Editing it afterwards starts from the new time.
        vm.recover(moved); runCurrent()
        assertEquals(draft.copy(sendAt = NOW + 7200), vm.editor!!.draft)
        assertTrue(vm.outbox.isEmpty())
    }

    @Test fun aRefusedTimeLeavesTheSendAsItWas() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", remindAt = NOW + 9000, revision = 1)
        val item = Outbox("work", "d", "Proofs", NOW + 3600, "queued", "ticket")
        host.fake.drafts[draft.id] = draft
        host.fake.outbox[draft.id] = item
        vm.loadBoxes(); runCurrent()

        vm.reschedule(item, item.due)
        vm.reschedule(item, NOW + 9)
        assertEquals("Choose a future time.", vm.notice?.text)
        vm.narrow("personal"); vm.reschedule(item, NOW + 7200); runCurrent()
        assertTrue(host.fake.operations("rescheduleSend").isEmpty())
        vm.narrow("work"); runCurrent()

        vm.reschedule(item, NOW + 9000); runCurrent()
        assertEquals("Choose a future time before the follow-up.", vm.notice?.text)
        host.fake.failures["rescheduleSend"] = "uncertain"
        vm.reschedule(item, NOW + 7200); runCurrent()
        assertEquals("Too late to change the time. This message is already being sent.", vm.notice?.text)
        host.fake.failures.clear()
        assertEquals(listOf(item), vm.outbox)
        assertTrue(vm.canChangeSend(item))

        // Another window moved it first.
        val elsewhere = item.copy(due = NOW + 5000, ticket = "newer")
        host.fake.outbox[draft.id] = elsewhere
        vm.reschedule(item, NOW + 7200); runCurrent()
        assertEquals("Send changed elsewhere. Check Drafts and Outbox.", vm.notice?.text)
        assertEquals(listOf(elsewhere), vm.outbox)
        assertTrue(host.scheduled.isEmpty())
    }

    @Test fun aLostTimeChangeStillWakesForTheNewTimeAndShowsWhatWasSaved() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "Lost", due = NOW + 3600)
        vm.send(); runCurrent()
        val item = vm.outbox.single()
        host.fake.loseReply += "rescheduleSend"
        vm.reschedule(item, NOW + 1800); runCurrent()
        assertEquals("Couldn’t confirm the new time. Check Outbox.", vm.notice?.text)
        assertEquals(NOW + 1800, host.scheduled.last())
        assertEquals(NOW + 1800, vm.outbox.single().due)
        assertNotEquals(item.ticket, vm.outbox.single().ticket)
        assertEquals(1, host.fake.operations("rescheduleSend").size)
    }

    @Test fun canceledReplyLeavesOutboxEvenIfReloadFails() = runTest {
        val host = testHost()
        val vm = open(host)
        val reply = queueReply(host, vm, "work")
        val item = vm.outbox.single()
        host.fake.failures["mailboxOverview"] = "storage"
        vm.recover(item)
        runCurrent()
        assertEquals(reply, vm.editor?.draft)
        assertEquals("storage", vm.boxProblem)
        assertTrue(vm.outbox.isEmpty())
        assertEquals(1, host.fake.operations("cancelSend").size)
        assertNull(vm.sendUndo)
    }

    @Test fun cancelingAReplyAndMovingOnRestoresOneDraftWithoutTakingOverTheReader() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = queueReply(host, vm, "work")
        val item = vm.outbox.single()
        val source = requireNotNull(vm.opened)
        vm.recover(item)
        vm.recover(item)
        vm.open(source)
        runCurrent()
        assertEquals(1, host.fake.operations("cancelSend").size)
        assertEquals(draft, host.fake.drafts[draft.id])
        assertEquals(draft.id, vm.drafts.single().id)
        assertTrue(vm.outbox.isEmpty())
        assertNull(vm.editor)
        assertEquals(source, vm.opened)
    }

    private class HeldStore : CoroutineDispatcher() {
        private val pending = ArrayDeque<Runnable>()
        var holding = false
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holding) pending.addLast(block) else block.run()
        }
        fun release() {
            holding = false
            while (pending.isNotEmpty()) pending.removeFirst().run()
        }
    }

    /** A queued message in a window of its own, about to be taken back while another edit occupies the store. */
    private inner class ClosingWindow(val test: TestScope, private val action: String) {
        val store = HeldStore()
        val host = TestHost(test.backgroundScope, store) { 0 }
        val window = CoroutineScope(test.backgroundScope.coroutineContext + Job())
        val vm = test.open(host, window)
        val op = if (action == "Edit again") "abandon" else "cancelSend"
        val draft: Draft
        val queued: Outbox
        private val undo: Notice?
        private val earlier = Draft("earlier", "personal", subject = "Earlier edit", revision = 1)
        init {
            draft = test.prepare(vm, "Proofs", due = if (action == "Cancel and edit") NOW + 3600 else null)
            vm.send(); test.runCurrent()
            undo = vm.sendUndo
            if (action == "Edit again") {
                host.fake.outbox[draft.id] = host.fake.outbox.getValue(draft.id).copy(state = "uncertain")
                vm.loadBoxes(); test.runCurrent()
                assertNull(vm.notice)
            } else assertEquals(action, undo?.action)
            queued = vm.outbox.single()
        }
        fun tap() {
            if (action == "Edit again") vm.editAgain(UncertainSend("work", draft.id, "id-1", replied = false))
            else requireNotNull(undo).perform()
        }
        fun holdStore() {
            store.holding = true
            test.backgroundScope.launch { host.engine.save(earlier) }
            test.runCurrent()
        }
        /** The earlier edit finishes first, then whatever waited behind it. */
        fun releaseStore() {
            store.release(); test.runCurrent()
            assertEquals(earlier.subject, host.fake.drafts[earlier.id]?.subject)
        }
        fun assertStillQueued() {
            assertTrue(host.fake.operations(op).isEmpty())
            assertEquals(queued, host.fake.outbox[draft.id])
        }
        fun assertNothingShown() {
            assertNull(vm.editor)
            assertNull(vm.notice)
        }
    }
    private val takeBacks = listOf("Undo send", "Cancel and edit", "Edit again")

    @Test fun takingASendBackSurvivesTheWindowClosingWhileAnotherEditIsSaved() = runTest {
        for (action in takeBacks) with(ClosingWindow(this, action)) {
            holdStore()
            tap(); runCurrent()
            assertStillQueued()
            window.cancel(); runCurrent()
            assertStillQueued()
            val wakes = host.scheduled.toList()

            releaseStore()
            assertEquals(action, 1, host.fake.operations(op).size)
            assertTrue(action, host.fake.outbox.isEmpty())
            assertEquals(draft, host.fake.drafts[draft.id])
            assertNothingShown()
            // The wake-up for the old time stays, as it does with the window open. It finds nothing to send.
            assertEquals(wakes, host.scheduled)
            assertEquals(1, host.fake.operations("queue").size)

            val next = open(host)
            next.loadBoxes(); runCurrent()
            assertTrue(next.outbox.isEmpty())
            assertTrue(next.drafts.any { it.id == draft.id })
            assertNull(next.editor)
            assertNull(next.notice)
        }
    }

    @Test fun aWindowOpenedBeforeTakeBackFinishesRefreshesWithoutWaitingForAPoll() = runTest {
        for (action in takeBacks) for (lost in listOf(false, true)) with(ClosingWindow(this, action)) {
            holdStore()
            // Only the save stays parked. The edit lock must hold up the take-back but let reads pass.
            store.holding = false
            if (lost) host.fake.loseReply += op
            tap(); runCurrent()
            assertStillQueued()
            window.cancel(); runCurrent()

            val next = open(host)
            next.narrow("work")
            val visible = backgroundScope.launch { next.foreground() }
            runCurrent()
            assertStillQueued()
            assertEquals(action, listOf(queued), next.shownOutbox)
            assertTrue(action, next.shownDrafts.isEmpty())
            val reads = host.fake.operations("mailboxOverview").size

            releaseStore()
            assertEquals(action, 1, host.fake.operations(op).size)
            assertEquals(action, reads + 1, host.fake.operations("mailboxOverview").size)
            assertTrue(action, next.outbox.isEmpty())
            assertEquals(action, "work", next.filter)
            assertEquals(action, listOf(draft.accountId to draft.id), next.shownDrafts.map { it.accountId to it.id })
            assertNull(next.editor)
            assertNull(next.notice)
            assertNothingShown()
            visible.cancel()
        }
    }

    @Test fun aNewWindowSeesTheRescheduledTicketEvenWhenTheAnswerIsLost() = runTest {
        for (lost in listOf(false, true)) with(ClosingWindow(this, "Cancel and edit")) {
            holdStore()
            store.holding = false
            if (lost) host.fake.loseReply += "rescheduleSend"
            vm.reschedule(queued, NOW + 7200)
            test.runCurrent()
            window.cancel()
            val next = open(host)
            assertEquals(queued, next.outbox.single())
            val reads = host.fake.operations("mailboxOverview").size

            releaseStore()
            val moved = next.outbox.single()
            assertEquals(NOW + 7200, moved.due)
            assertNotEquals(queued.ticket, moved.ticket)
            assertEquals(1, host.fake.operations("rescheduleSend").size)
            assertEquals(reads + 1, host.fake.operations("mailboxOverview").size)
            assertEquals(moved.due, host.scheduled.last())
            assertNull(next.notice)
            assertNull(next.editor)
            assertNothingShown()
        }
    }

    @Test fun aCommittedRetryWakesDeliveryAndRefreshesTheReplacementEvenIfTheReplyIsLost() = runTest {
        for (lost in listOf(false, true)) {
            val store = HeldStore()
            val host = TestHost(backgroundScope, store) { 0 }
            val window = CoroutineScope(backgroundScope.coroutineContext + Job())
            val vm = open(host, window)
            if (lost) host.fake.loseReply += "retry"
            store.holding = true
            vm.retry("work"); runCurrent()
            store.holding = false
            val next = open(host)
            assertTrue(next.outbox.isEmpty())
            val reads = host.fake.operations("mailboxOverview").size

            // Run the store call, then close before its result reaches the window.
            store.release()
            assertEquals(JsonPrimitive("work"), host.fake.operations("retry").single()["accountId"])
            // FakeEngine records Retry but leaves its effect on delivery to the test.
            val queued = Outbox("work", "again", "Retry", NOW, "queued", "send-1")
            host.fake.outbox["again"] = queued
            window.cancel(); runCurrent()
            assertEquals(listOf(NOW), host.scheduled)
            assertEquals(reads + 1, host.fake.operations("mailboxOverview").size)
            assertEquals(listOf(queued), next.outbox)
            assertEquals(1, host.fake.operations("retry").size)
            assertTrue(host.fake.operations("queue").isEmpty())
            assertNull(vm.notice)
            assertNull(next.notice)
        }
    }

    private fun TestScope.withoutBackgroundWork() = testHost().apply { backgroundUnavailable = true }

    @Test fun aFailedWakeCannotHideUndoOrLeaveAQueuedMessageOpenForEditing() = runTest {
        val host = withoutBackgroundWork()
        val vm = open(host)
        val draft = prepare(vm, "Wake unavailable")
        vm.send(); runCurrent()
        assertNull(vm.editor)
        val undo = requireNotNull(vm.sendUndo)
        assertSame(undo, vm.notice)
        assertEquals(draft.id, vm.outbox.single().draftId)
        undo.perform(); runCurrent()
        assertEquals(draft, vm.editor?.draft)
        assertTrue(vm.outbox.isEmpty())
        assertEquals(1, host.fake.operations("queue").size)
        assertEquals(1, host.fake.operations("cancelSend").size)
    }

    @Test fun aFailedWakeStillRefreshesTheOutboxAfterRetry() = runTest {
        val host = withoutBackgroundWork()
        val vm = open(host)
        val queued = Outbox("work", "again", "Retry", NOW, "queued", "send-1")
        host.fake.outbox["again"] = queued
        vm.retry("work"); runCurrent()
        assertEquals(listOf(queued), vm.outbox)
        assertEquals(1, host.fake.operations("retry").size)
        assertEquals("Keep Spoke open. Background updates are unavailable.", vm.notice?.text)
        vm.notice = null
        assertNull(vm.notice)
    }

    @Test fun aFailedWakeDoesNotLeaveTheOriginalSendTimeOrUndoTicketActive() = runTest {
        val host = withoutBackgroundWork()
        val vm = open(host)
        prepare(vm, "Later", due = NOW + 3600)
        vm.send(); runCurrent()
        val old = vm.outbox.single()
        val undo = requireNotNull(vm.sendUndo)
        assertSame(undo, vm.notice)
        vm.reschedule(old, NOW + 7200); runCurrent()
        undo.perform(); runCurrent()
        val moved = vm.outbox.single()
        assertEquals(NOW + 7200, moved.due)
        assertNotEquals(old.ticket, moved.ticket)
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertNull(vm.editor)
    }

    @Test fun retryIgnoresStaleAndDuplicateTapsAndWakesOnceAfterALostReply() = runTest {
        val host = testHost()
        val window = CoroutineScope(backgroundScope.coroutineContext + Job())
        val vm = open(host, window)
        vm.retry("unknown")
        vm.narrow("work")
        vm.retry("personal")
        runCurrent()
        assertTrue(host.fake.operations("retry").isEmpty())
        val reads = host.fake.operations("mailboxOverview").size
        host.fake.loseReply += "retry"
        vm.retry("work"); vm.retry("work"); runCurrent()
        assertEquals(listOf(NOW), host.scheduled)
        assertEquals(reads + 1, host.fake.operations("mailboxOverview").size)
        assertEquals(MailError("storage").description, vm.notice?.text)
        window.cancel()
        vm.retry("work"); runCurrent()
        assertEquals(JsonPrimitive("work"), host.fake.operations("retry").single()["accountId"])
        assertEquals(listOf(NOW), host.scheduled)
    }

    @Test fun aSendCallbackFromAClosedWindowCannotSubmitTheDraft() = runTest {
        val host = testHost()
        val window = CoroutineScope(backgroundScope.coroutineContext + Job())
        val vm = open(host, window)
        val draft = prepare(vm, "For review")
        advanceTimeBy(2000)
        runCurrent()
        val editor = requireNotNull(vm.editor)
        window.cancel()
        vm.send(editor, draft.revision)
        runCurrent()
        assertTrue(host.fake.operations("queue").isEmpty())
        assertEquals(draft, host.fake.drafts[draft.id])
        assertNull(vm.notice)
    }

    @Test fun sendingFromAClosingWindowRefreshesTheReplacementAndKeepsTheWake() = runTest {
        for (lost in listOf(false, true)) for (due in listOf(null, NOW + 3600)) {
            val store = HeldStore()
            val host = TestHost(backgroundScope, store) { 0 }
            val window = CoroutineScope(backgroundScope.coroutineContext + Job())
            val vm = open(host, window)
            val draft = prepare(vm, "Travel", due = due)
            advanceTimeBy(2000)
            runCurrent()
            assertEquals(draft.id, host.fake.drafts[draft.id]?.id)
            store.holding = true
            backgroundScope.launch { host.engine.save(Draft("earlier", "personal", subject = "Earlier", revision = 1)) }
            runCurrent()
            store.holding = false
            if (lost) host.fake.loseReply += "queue"
            vm.send()
            runCurrent()
            window.cancel()
            val next = open(host)
            next.narrow("work")
            runCurrent()
            assertTrue(next.outbox.isEmpty())
            assertEquals(draft.id, next.shownDrafts.single().id)
            val reads = host.fake.operations("mailboxOverview").size

            store.release()
            runCurrent()
            assertEquals(1, host.fake.operations("queue").size)
            assertEquals(reads + 1, host.fake.operations("mailboxOverview").size)
            assertTrue(next.shownDrafts.isEmpty())
            val sent = next.shownOutbox.single()
            assertEquals(draft.id, sent.draftId)
            assertEquals(due ?: NOW + 10, sent.due)
            assertTrue(sent.due in host.scheduled)
            assertNull(vm.notice)
            assertNull(next.notice)
            assertNull(next.editor)
        }
    }

    @Test fun aFailedTakeBackReportsNothingToAClosedWindow() = runTest {
        for (action in takeBacks) for (code in listOf("conflict", "sending", "storage")) with(ClosingWindow(this, action)) {
            holdStore()
            tap(); runCurrent()
            window.cancel(); runCurrent()
            host.fake.failures[op] = code
            releaseStore()
            assertEquals("$action $code", 1, host.fake.operations(op).size)
            assertEquals(queued, host.fake.outbox[draft.id])
            assertNothingShown()
        }
    }

    @Test fun aClosedWindowAcceptsNoFurtherTakeBacks() = runTest {
        for (action in takeBacks) with(ClosingWindow(this, action)) {
            window.cancel(); runCurrent()
            tap(); vm.recover(queued); runCurrent()
            assertStillQueued()
            assertNothingShown()
        }
    }

    @Test fun aLateTimeChangeKeepsTheMailboxAndActionThatFollowedIt() = runTest {
        val host = testHost()
        val vm = open(host)
        prepare(vm, "Later", due = NOW + 3600)
        vm.send(); runCurrent()
        vm.reschedule(vm.outbox.single(), NOW + 7200)
        vm.narrow("personal")
        val next = Notice("Follow-up done", "Undo")
        vm.notice = next
        runCurrent()
        assertSame(next, vm.notice)
        assertEquals("personal", vm.filter)
        assertTrue(vm.shownOutbox.isEmpty())
        assertEquals(NOW + 7200, vm.outbox.single().due)
        assertEquals(NOW + 7200, host.scheduled.last())

        // The row has its new ticket even when the outbox cannot be read again.
        vm.notice = null
        vm.narrow("work"); runCurrent()
        host.fake.failures["mailboxOverview"] = "storage"
        vm.reschedule(vm.outbox.single(), NOW + 9000); runCurrent()
        assertEquals(host.fake.outbox.values.toList(), vm.outbox)
        assertEquals("Send time changed", vm.notice?.text)
    }

    @Test fun filingAndStarringMailKeepImmediateAndScheduledSendActionsAvailable() = runTest {
        for (scheduled in listOf(false, true)) {
            val host = testHost()
            val vm = open(host)
            val draft = prepare(vm, "Print run", due = if (scheduled) NOW + 3600 else null)
            vm.send()
            runCurrent()
            val send = requireNotNull(vm.sendUndo)
            assertEquals(if (scheduled) "Cancel and edit" else "Undo send", send.action)
            val quote = Target.One(ThreadKey("work", "quote"))
            vm.act(quote, Mutation.archive)
            runCurrent()
            vm.act(quote, Mutation.move("inbox"))
            runCurrent()
            vm.act(Target.One(ThreadKey("personal", "weekend")), Mutation.star(true))
            runCurrent()
            assertSame(send, vm.notice)
            assertTrue(vm.finishSendNotice(send, performed = true))
            runCurrent()
            assertEquals(draft.id, vm.editor!!.draft.id)
            assertEquals(1, host.fake.operations("cancelSend").size)
            assertTrue(host.fake.operations("undo").isEmpty())
        }
    }
}
