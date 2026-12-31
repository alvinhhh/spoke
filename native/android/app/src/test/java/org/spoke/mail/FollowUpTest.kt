package org.spoke.mail

import java.time.ZonedDateTime
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class FollowUpTest {
    private val work = ThreadKey("work", "quote")
    private val personal = ThreadKey("personal", "weekend")
    private val early = FollowUp("d1", "opaque-r1", NOW - 60, "client@example.org")
    private val later = FollowUp("d2", "opaque-r2", NOW + 7200)

    private fun TestScope.mailbox(host: TestHost): Mailbox {
        host.fake.install()
        host.fake.followUps[work] = listOf(later, early)
        host.fake.followUps[personal] = listOf(early.copy(due = NOW + 60))
        return Mailbox(host, host.engine, host.scope, host.settings, host.fake.accounts) {}.also { runCurrent() }
    }

    @Test fun folderRowsNeedNoExtraCallsAndEachVisitLoadsOnlyItsOwnFollowUps() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.choose(null, Folder.reminders); runCurrent()
        assertEquals(JsonPrimitive("followUps"), host.fake.operations("list").last()["view"])
        val rows = vm.page!!.rows
        assertEquals(listOf(work, personal), rows.map { it.key })
        assertEquals(early.copy(count = 2), rows.first().followUp)
        assertEquals(listOf("Overdue", "Upcoming"), rows.map { it.followUp!!.section(NOW) })
        assertTrue(host.fake.operations("followUp").isEmpty())
        vm.choose(null, Folder.inbox); runCurrent()
        vm.open(work); runCurrent()
        assertEquals(listOf(early, later), vm.followUps)
        assertEquals(Json.parseToJsonElement("""{"op":"followUp","action":"list","accountId":"work","threadId":"quote"}"""),
            host.fake.operations("followUp").single())
        vm.open(personal)
        assertTrue(vm.followUps.isEmpty())
        runCurrent()
        assertEquals(host.fake.followUps[personal], vm.followUps)
        host.fake.failures["followUp"] = "storage"
        vm.open(work); runCurrent()
        assertTrue(vm.followUpProblem)
        assertFalse(vm.messages.isEmpty())
        assertNull(vm.threadProblem)
    }

    @Test fun onlyUpcomingRemindersMentionTheReplyCondition() {
        val item = later.copy(count = 2)
        assertEquals("10 AM if no reply · 2 follow-ups", item.deadlineLabel(NOW, "10 AM", inList = true))
        assertEquals("Upcoming · June 5, 10 AM if no reply", item.deadlineLabel(NOW, "June 5, 10 AM", inList = false))
        assertEquals("10 AM · 2 follow-ups", item.deadlineLabel(item.due, "10 AM", inList = true))
        assertEquals("Overdue · June 5, 10 AM", item.deadlineLabel(item.due, "June 5, 10 AM", inList = false))
    }

    @Test fun stoppingOneReminderAdvancesToNextDeadlineAndUndoStaysBoundToOriginalAccount() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.choose(null, Folder.reminders); runCurrent()
        val item = vm.page!!.rows.first().followUp!!
        vm.changeFollowUp(work, item)
        vm.changeFollowUp(work, item)
        runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"followUp","action":"dismiss","accountId":"work","threadId":"quote",
            "draftId":"d1","revision":"opaque-r1"}"""), host.fake.operations("followUp").single())
        assertEquals(listOf(personal, work), vm.page!!.rows.map { it.key })
        assertEquals(later, vm.page!!.rows.last().followUp)
        assertTrue(host.fake.operations("mutate").isEmpty())
        val offer = vm.notice!!
        assertEquals("Undo", offer.action)
        vm.choose("work", Folder.inbox); runCurrent()
        assertSame(offer, vm.notice)
        vm.narrow(null); runCurrent()
        assertSame(offer, vm.notice)
        advanceTimeBy(29_000)
        offer.perform(); offer.perform(); runCurrent()
        val undo = host.fake.operations("followUp").last()
        assertEquals(setOf("op", "action", "accountId", "receipt"), undo.keys)
        assertEquals(JsonPrimitive("undo"), undo["action"])
        assertEquals(JsonPrimitive("work"), undo["accountId"])
        assertEquals(2, host.fake.operations("followUp").size)
        assertEquals(listOf(later, early), host.fake.followUps[work])
        assertNull(vm.filter)
    }

    @Test fun switchingAccountsDropsOnlyTheFollowUpNoticeAndInvalidatesItsCallback() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early); runCurrent()
        val offer = vm.notice!!
        vm.narrow("personal")
        assertNull(vm.notice)
        assertNull(vm.followUpUndo)
        vm.choose("work", Folder.reminders); runCurrent()
        offer.perform(); runCurrent()
        assertEquals(listOf(later), host.fake.followUps[work])
        vm.changeFollowUp(work, later); runCurrent()
        assertSame(vm.notice!!, vm.followUpUndo)
        vm.choose("personal")
        assertNull(vm.notice)
        val other = Notice("Search saved")
        vm.notice = other
        vm.narrow("work")
        assertSame(other, vm.notice)
    }

    @Test fun aLateSuccessOrFailureCannotReplaceAnotherAccountsNotice() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early, NOW + 3600)
        vm.choose("personal")
        val other = Notice("Search saved")
        vm.notice = other
        runCurrent()
        assertTrue(NOW + 3600 in host.scheduled)
        assertSame(other, vm.notice)
        assertNull(vm.followUpUndo)
        vm.narrow("work"); vm.open(work); runCurrent()
        host.fake.failures["followUp"] = "storage"
        vm.changeFollowUp(work, later)
        vm.narrow("personal"); runCurrent()
        assertSame(other, vm.notice)
    }

    @Test fun busyUndoIsOfferedAgainUntilTheNextEditSucceeds() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early); runCurrent()
        val offer = vm.notice!!
        vm.changeFollowUp(work, later)
        offer.perform()
        // The snackbar clears an unchanged notice after invoking its action.
        if (vm.notice === offer) vm.notice = null
        val retry = vm.notice!!
        assertSame(retry, vm.followUpUndo)
        assertEquals("Undo", retry.action)
        runCurrent()
        val latest = vm.notice!!
        assertNotSame(retry, latest)
        retry.perform()
        latest.perform(); runCurrent()
        assertEquals(listOf(later), host.fake.followUps[work])
        assertEquals(1, host.fake.operations("followUp").count { it["action"] == JsonPrimitive("undo") })
    }

    @Test fun failedSecondEditLeavesTheBusyUndoUsable() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early); runCurrent()
        val offer = vm.notice!!
        host.fake.failures["followUp"] = "storage"
        vm.changeFollowUp(work, later)
        offer.perform(); runCurrent()
        host.fake.failures.remove("followUp")
        assertTrue(vm.notice!!.text.contains(MailError("storage").description))
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf(later, early), host.fake.followUps[work])
    }

    @Test fun spentRevisionCannotBeTappedBeforeEitherReadFinishes() = runTest {
        val io = object : CoroutineDispatcher() {
            var holding = false
            val pending = ArrayDeque<Runnable>()
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                if (holding) pending.addLast(block) else block.run()
            }
        }
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = mailbox(host)
        vm.choose("work", Folder.reminders); vm.open(work); runCurrent()
        val row = vm.page!!.rows.single().followUp!!
        io.holding = true
        vm.changeFollowUp(work, row); runCurrent()
        io.pending.removeFirst().run(); runCurrent()
        val offer = vm.notice!!
        assertTrue(vm.reading)
        assertFalse(vm.canChangeFollowUp(work, inList = true))
        assertEquals(listOf(later), vm.followUps)
        vm.changeFollowUp(work, row)
        vm.changeFollowUp(work, early, NOW + 3600)
        io.holding = false
        while (io.pending.isNotEmpty()) io.pending.removeFirst().run()
        runCurrent()
        assertSame(offer, vm.notice)
        assertTrue(vm.canChangeFollowUp(work, inList = true))
        assertEquals(later, vm.page!!.rows.single().followUp)
        assertEquals(1, host.fake.operations("followUp").count { it["action"] != JsonPrimitive("list") })
    }

    @Test fun failedListRefreshLeavesSpentActionsDisabledAndUndoAvailable() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.choose("work", Folder.reminders); vm.open(work); runCurrent()
        val row = vm.page!!.rows.single().followUp!!
        host.fake.failures["list"] = "storage"
        vm.changeFollowUp(work, early, NOW + 3600); runCurrent()
        val offer = vm.notice!!
        assertEquals("storage", vm.listProblem)
        assertFalse(vm.canChangeFollowUp(work, inList = true))
        assertTrue(vm.canChangeFollowUp(work, inList = false))
        assertEquals(NOW + 3600, vm.followUps.first().due)
        vm.changeFollowUp(work, row)
        vm.changeFollowUp(work, early)
        runCurrent()
        assertSame(offer, vm.notice)
        assertTrue(host.fake.operations("followUp").none { it["action"] == JsonPrimitive("dismiss") })
        offer.perform(); runCurrent()
        assertEquals(listOf(later, early), host.fake.followUps[work])
        host.fake.failures.remove("list")
        vm.reload(); runCurrent()
        assertTrue(vm.canChangeFollowUp(work, inList = true))
        vm.changeFollowUp(work, vm.page!!.rows.single().followUp!!); runCurrent()
        assertEquals(later, vm.page!!.rows.single().followUp)
    }

    @Test fun rescheduleUsesSecondsAndStaleOrExpiredUndoCannotChangeTheNewRevision() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early, NOW); runCurrent()
        assertEquals(1, host.fake.operations("followUp").size)
        vm.changeFollowUp(work, early, NOW + 3600); runCurrent()
        val change = host.fake.operations("followUp").single { it["action"] == JsonPrimitive("reschedule") }
        assertEquals(JsonPrimitive(NOW + 3600), change["due"])
        assertEquals(JsonPrimitive(early.revision), change["revision"])
        assertEquals(NOW + 3600, vm.followUps.first().due)
        assertTrue(NOW + 3600 in host.scheduled)
        val stale = vm.notice!!
        advanceTimeBy(1000)
        vm.changeFollowUp(work, vm.followUps.first()); runCurrent()
        val latest = vm.notice!!
        stale.perform(); runCurrent()
        advanceTimeBy(29_000); runCurrent()
        assertSame(latest, vm.notice)
        advanceTimeBy(1000); runCurrent()
        assertNull(vm.notice)
        latest.perform(); runCurrent()
        assertTrue(host.fake.operations("followUp").none { it["action"] == JsonPrimitive("undo") })
        assertEquals(listOf(later), vm.followUps)
    }

    @Test fun rejectedUndoRefreshesTheReaderWithoutOverwritingASeparateChange() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        vm.changeFollowUp(work, early); runCurrent()
        val replacement = early.copy(revision = "other-device", due = NOW + 100)
        host.fake.followUps[work] = listOf(replacement)
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf(replacement), vm.followUps)
        assertEquals("This follow-up has changed.", vm.notice!!.text)
        assertNull(vm.notice!!.action)
    }

    @Test fun conflictRefreshesTheReaderAndAnAnswerNeverOffersUndo() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(work); runCurrent()
        val newer = early.copy(revision = "replacement")
        host.fake.followUps[work] = listOf(newer)
        vm.changeFollowUp(work, early); runCurrent()
        assertEquals(listOf(newer), vm.followUps)
        assertNull(vm.notice!!.action)
        host.fake.answers["followUp"] = Json.parseToJsonElement("""{"threadId":"quote","state":"answered","receipt":"ignored"}""")
        vm.closeThread()
        vm.choose("work", Folder.reminders); runCurrent()
        vm.changeFollowUp(work, newer); runCurrent()
        assertEquals("Already answered", vm.notice!!.text)
        assertNull(vm.notice!!.action)
    }

    @Test fun tomorrowUsesLocalMorningAcrossTheClockChange() {
        val start = ZonedDateTime.parse("2026-03-07T23:30:00-08:00[America/Los_Angeles]")
        val times = followUpTimes(start)
        assertEquals(start.toEpochSecond() + 3600, times.first().at)
        assertEquals(ZonedDateTime.parse("2026-03-08T08:00:00-07:00[America/Los_Angeles]").toEpochSecond(), times.last().at)
    }
}
