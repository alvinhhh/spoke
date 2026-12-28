package org.spoke.mail

import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ArchiveReceiptTest {
    private val quote = ThreadKey("work", "quote")
    private val weekend = ThreadKey("personal", "weekend")

    private object Immediate : CoroutineDispatcher() {
        override fun dispatch(context: CoroutineContext, block: Runnable) = block.run()
    }

    /** Reorder submitted mailbox jobs without threads or wall-clock waits. */
    private class HeldMain : CoroutineDispatcher() {
        private val pending = mutableListOf<Runnable>()
        var holding = false
        val size get() = pending.size
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holding) pending += block else block.run()
        }
        fun release(index: Int = 0) {
            val block = pending.removeAt(index)
            holding = false
            try { block.run() } finally { holding = true }
        }
        fun resume() {
            holding = false
            while (pending.isNotEmpty()) pending.removeAt(0).run()
        }
    }

    private class Fixture(val host: TestHost, val vm: Mailbox, val main: HeldMain) {
        val fake get() = host.fake
    }

    private fun TestScope.open(preview: InboxPreview = InboxPreview.None, prepare: TestHost.() -> Unit = {}): Fixture {
        val host = TestHost(backgroundScope, Immediate) { 0 }
        host.fake.install()
        host.prepare()
        val main = HeldMain()
        val scope = CoroutineScope(backgroundScope.coroutineContext + main)
        val vm = Mailbox(host, host.engine, scope, Settings(sample = true, preview = preview), host.fake.accounts.toList()) {}
        runCurrent()
        return Fixture(host, vm, main)
    }

    @Test fun firstSubmissionFinishingFirstPreservesBothReceipts() = completionOrder(secondFirst = false)
    @Test fun secondSubmissionFinishingFirstPreservesBothReceiptsAndSubmissionNumbers() = completionOrder(secondFirst = true)

    private fun completionOrder(secondFirst: Boolean) = runTest {
        val (host, vm, main) = open().let { Triple(it.host, it.vm, it.main) }
        main.holding = true
        try {
            vm.act(Target.One(quote), Mutation.archive)
            vm.act(Target.One(weekend), Mutation.archive)
            assertEquals(2, main.size)
            assertNull(vm.notice)
            main.release(if (secondFirst) 1 else 0)
            runCurrent()
            val first = vm.notice!!
            assertEquals("Moved to Done · Action ${if (secondFirst) 2 else 1}", first.text)
            main.release()
            runCurrent()
            assertSame(first, vm.notice)
            assertEquals(if (secondFirst) "2 of 2" else "1 of 2", vm.mailActions.position(first))
            main.holding = false
            first.perform()
            runCurrent()
            val restored = if (secondFirst) weekend else quote
            val waiting = if (secondFirst) quote else weekend
            assertTrue(host.fake.thread(restored).all { it.folder == "inbox" })
            assertTrue(host.fake.thread(waiting).all { it.folder == "archive" })
            val next = vm.notice!!
            assertEquals("Moved to Done · Action ${if (secondFirst) 1 else 2}", next.text)
            first.perform()
            runCurrent()
            assertEquals(1, host.fake.operations("undo").size)
            assertTrue(vm.mailActions.finish(next, performed = true))
            runCurrent()
            assertTrue(host.fake.thread(waiting).all { it.folder == "inbox" })
            assertEquals(2, host.fake.operations("undo").size)
            assertNull(vm.notice)
        } finally { main.resume() }
    }

    @Test fun previewsDisabledBeforeCompletionNeverShowTheCapturedSampleName() = runTest {
        val fixture = open(preview = InboxPreview.One)
        val vm = fixture.vm
        fixture.main.holding = true
        try {
            vm.act(Target.One(quote), Mutation.archive)
            vm.change(vm.settings.copy(preview = InboxPreview.None))
            fixture.main.release()
            runCurrent()
            assertEquals("Moved to Done", vm.notice!!.text)
            fixture.main.holding = false
            vm.notice!!.perform()
            runCurrent()
            assertTrue(fixture.fake.thread(quote).all { it.folder == "inbox" })
        } finally { fixture.main.resume() }
    }

    @Test fun aPartlyChangedSelectionCountsAndUndoesOnlyWhatMoved() = runTest {
        val fixture = open {
            val basis = fake.thread(quote).last()
            fake.messages.clear()
            fake.messages += (0..1000).map { basis.copy(id = "mail-$it", threadId = "thread-$it", at = NOW - it, folder = "inbox") }
            fake.mutationCounts.addLast(2)
        }
        val vm = fixture.vm
        while (vm.page!!.more) { vm.more(); runCurrent() }
        vm.selectAll()
        vm.act(Target.Selection, Mutation.archive)
        runCurrent()
        assertEquals(500, fixture.fake.operations("mutate").single().getValue("keys").jsonArray.size)
        assertEquals(2, fixture.fake.messages.count { it.folder == "archive" })
        assertEquals("2 threads moved to Done", vm.notice!!.text)
        vm.notice!!.perform()
        runCurrent()
        assertEquals(listOf("receipt-1"), fixture.fake.operations("undo").map { it.getValue("receipt").jsonPrimitive.content })
        assertTrue(fixture.fake.messages.all { it.folder == "inbox" })
        assertNull(vm.notice)
    }

    @Test fun zeroChangesDoNotNumberAnUnrelatedUndo() = runTest {
        val fixture = open()
        fixture.fake.mutationCounts.addLast(0)
        fixture.vm.act(Target.One(quote), Mutation.archive)
        runCurrent()
        assertNull(fixture.vm.notice)
        fixture.vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        assertEquals("Moved to Done", fixture.vm.notice!!.text)
        fixture.vm.notice!!.perform()
        runCurrent()
        assertEquals(1, fixture.fake.operations("undo").size)
        assertTrue(fixture.fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(fixture.fake.thread(weekend).all { it.folder == "inbox" })
    }

    @Test fun onlyOverlappingMovesNeedNumbersAndStaleCompletionsCannotReenterTheQueue() {
        val notices = MailActionNotices { true }
        val first = notices.submit()
        notices.complete(first, 1) {}
        val original = notices.current!!
        assertEquals("Moved to Done", original.text)
        val second = notices.submit()
        val third = notices.submit()
        notices.complete(third, 1) {}
        notices.complete(second, 0) {}
        notices.complete(second, 1) { fail("Duplicate completion") }
        assertSame(original, notices.current)
        assertTrue(notices.dismiss(original))
        val waiting = notices.current!!
        assertEquals("Moved to Done · Action 3", waiting.text)
        assertTrue(notices.dismiss(waiting))
        assertNull(notices.current)

        val next = notices.submit()
        notices.complete(next, 1) {}
        assertEquals("Moved to Done", notices.current!!.text)
        assertFalse(notices.finish(original, true))
        assertFalse(notices.finish(waiting, true))
        assertTrue(notices.finish(notices.current!!, true))
    }

    @Test fun lateCompletionDoesNotDisplaceAnOfferToUndoSending() = runTest {
        val fixture = open()
        val vm = fixture.vm
        var canceled = false
        val send = Notice("Sending", "Undo send") { canceled = true }
        fixture.main.holding = true
        try {
            vm.act(Target.One(quote), Mutation.archive)
            vm.notice = send
            fixture.main.release()
            runCurrent()
            assertSame(send, vm.notice)
            assertFalse(vm.mailActions.finish(send, performed = true))
            vm.notice = null
            send.perform()
            assertTrue(canceled)
            assertEquals("Moved to Done", vm.notice?.text)
            assertTrue(fixture.fake.operations("undo").isEmpty())
        } finally { fixture.main.resume() }
    }

    @Test fun unrelatedNoticesDoNotDiscardQueuedArchiveReceipts() = runTest {
        val fixture = open()
        val vm = fixture.vm
        vm.act(Target.One(quote), Mutation.archive)
        runCurrent()
        val first = vm.notice!!
        vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        val other = Notice("Settings saved")
        vm.notice = other
        assertSame(other, vm.notice)
        first.perform()
        assertTrue(fixture.fake.operations("undo").isEmpty())
        vm.notice = null
        assertSame(first, vm.notice)
        vm.notice!!.perform()
        runCurrent()
        assertEquals("Moved to Done · Action 2", vm.notice!!.text)
        vm.notice!!.perform()
        runCurrent()
        assertEquals(2, fixture.fake.operations("undo").size)
    }

    @Test fun expiryAdvancesToTheNextOfferWithoutUndoingEitherArchive() = runTest {
        val fixture = open()
        val vm = fixture.vm
        vm.act(Target.One(quote), Mutation.archive)
        vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        val first = vm.notice!!
        assertTrue(vm.mailActions.finish(first, performed = false))
        assertEquals("Moved to Done · Action 2", vm.notice!!.text)
        first.perform()
        runCurrent()
        assertTrue(fixture.fake.operations("undo").isEmpty())
        vm.notice!!.perform()
        runCurrent()
        assertTrue(fixture.fake.thread(quote).all { it.folder == "archive" })
        assertTrue(fixture.fake.thread(weekend).all { it.folder == "inbox" })
        assertEquals(1, fixture.fake.operations("undo").size)
    }

    @Test fun twoRestoresCanBeUndoneInEitherOrderWithoutRetargetingTheButton() = runTest {
        val fixture = open {
            fake.messages.replaceAll { if (it.threadId in setOf("quote", "weekend")) it.copy(folder = "archive") else it }
        }
        val vm = fixture.vm
        vm.choose(null, Folder.archive)
        runCurrent()
        vm.act(Target.One(quote), Mutation.move("inbox"))
        runCurrent()
        val first = vm.notice!!
        assertEquals("Moved to Inbox", first.text)
        vm.act(Target.One(weekend), Mutation.move("inbox"))
        runCurrent()
        assertSame(first, vm.notice)
        assertEquals("1 of 2", vm.mailActions.position(first))
        vm.mailActions.next(first)
        val second = vm.notice!!
        assertEquals("Moved to Inbox · Action 2", second.text)
        assertEquals("2 of 2", vm.mailActions.position(second))
        vm.mailActions.next(first)
        first.perform()
        runCurrent()
        assertSame(second, vm.notice)
        assertTrue(fixture.fake.operations("undo").isEmpty())
        second.perform()
        runCurrent()
        assertSame(first, vm.notice)
        assertNull(vm.mailActions.position(first))
        assertTrue(fixture.fake.thread(weekend).all { it.folder == "archive" })
        assertTrue(fixture.fake.thread(quote).all { it.folder == "inbox" })
        first.perform()
        runCurrent()
        assertTrue(fixture.fake.thread(quote).all { it.folder == "archive" })
        assertNull(vm.notice)
    }

    @Test fun menuDoneThenInboxOnlyOffersTheRestoreAndNeverResurrectsTheStaleReceipt() = runTest {
        val fixture = open()
        val vm = fixture.vm
        vm.act(Target.One(quote), Mutation.move("archive"))
        runCurrent()
        val done = vm.notice!!
        assertEquals("Moved to Done", done.text)
        vm.choose("work", Folder.archive)
        runCurrent()
        vm.act(Target.One(quote), Mutation.move("inbox"))
        runCurrent()
        val restore = vm.notice!!
        assertTrue(restore.text.startsWith("Moved to Inbox"))
        assertNull(vm.mailActions.position(restore))
        done.perform()
        runCurrent()
        assertSame(restore, vm.notice)
        assertTrue(fixture.fake.operations("undo").isEmpty())
        restore.perform()
        runCurrent()
        assertNull(vm.notice)
        assertTrue(fixture.fake.thread(quote).all { it.folder == "archive" })
    }

    @Test fun switchingMailboxesHidesOtherReceiptsAndRejectsTheirDelayedClicks() = runTest {
        val fixture = open()
        val vm = fixture.vm
        vm.act(Target.One(quote), Mutation.archive)
        runCurrent()
        val work = vm.notice!!
        vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        vm.narrow("personal")
        runCurrent()
        val personal = vm.notice!!
        assertNotSame(work, personal)
        assertNull(vm.mailActions.position(personal))
        work.perform()
        assertFalse(vm.mailActions.finish(work, performed = false))
        runCurrent()
        assertTrue(fixture.fake.operations("undo").isEmpty())
        personal.perform()
        runCurrent()
        assertNull(vm.notice)
        vm.narrow(null)
        runCurrent()
        assertSame(work, vm.notice)
        assertTrue(fixture.fake.thread(weekend).all { it.folder == "inbox" })
        assertTrue(fixture.fake.thread(quote).all { it.folder == "archive" })
    }

    @Test fun lateDoneFailureCannotCoverAnotherAccountsUndo() = failedAfterSwitch(undo = false)
    @Test fun lateUndoConflictCannotCoverAnotherAccountsUndo() = failedAfterSwitch(undo = true)

    private fun failedAfterSwitch(undo: Boolean) = runTest {
        val fixture = open()
        val vm = fixture.vm
        if (undo) {
            vm.act(Target.One(quote), Mutation.archive)
            runCurrent()
        }
        vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        fixture.main.holding = true
        try {
            if (undo) {
                fixture.fake.failures["undo"] = "conflict"
                vm.notice!!.perform()
            } else {
                fixture.fake.failures["mutate"] = "offline"
                vm.act(Target.One(quote), Mutation.archive)
            }
            vm.narrow(weekend.accountId)
            val personal = vm.notice!!
            fixture.main.resume()
            runCurrent()
            assertSame(personal, vm.notice)
            fixture.fake.failures.clear()
            personal.perform()
            runCurrent()
            assertTrue(fixture.fake.thread(weekend).all { it.folder == "inbox" })
            assertTrue(fixture.fake.thread(quote).all { it.folder == if (undo) "archive" else "inbox" })
            assertNull(vm.notice)
        } finally { fixture.main.resume() }
    }

    @Test fun partialUndoFailureStillAppearsInTheOnlyAccountThatChanged() = runTest {
        val fixture = open()
        val vm = fixture.vm
        fixture.fake.mutationCounts.addLast(1)
        vm.toggle(quote)
        vm.toggle(weekend)
        vm.act(Target.Selection, Mutation.archive)
        runCurrent()
        val moved = listOf(quote, weekend).single { key -> fixture.fake.thread(key).all { it.folder == "archive" } }
        vm.narrow(moved.accountId)
        runCurrent()
        fixture.fake.failures["undo"] = "offline"
        vm.notice!!.perform()
        runCurrent()
        assertEquals(MailError("offline").description, vm.notice?.text)
    }

    @Test fun staleCompletionAfterDismissalCannotRestoreAnObsoleteUndo() {
        val queue = MailActionNotices { true }
        val first = queue.submit()
        val next = queue.submit()
        queue.complete(next, 1, listOf(quote), Folder.inbox, "Moved to Inbox") {}
        assertTrue(queue.dismiss(queue.current!!))
        queue.complete(first, 1, listOf(quote)) { fail("Stale Undo") }
        assertNull(queue.current)
    }

    @Test fun partialBatchDoesNotRetireTheMiddleReceiptOrIncludeItsAccount() {
        val last = ThreadKey("work", "launch")
        var selected: String? = null
        val queue = MailActionNotices(inScope = { selected == null || selected == it.accountId }) { true }
        queue.complete(queue.submit(), 1, listOf(weekend)) {}
        val prior = queue.current!!
        val keys = listOf(quote, weekend, last)
        val receipt = Receipt("batch", 2, listOf(quote, last))
        queue.complete(queue.submit(), receipt.changed, receipt.affected(keys)) {}
        assertEquals("1 of 2", queue.position(prior))
        selected = "work"
        val batch = queue.current!!
        assertTrue(batch.text.startsWith("2 threads moved to Done"))
        assertNull(queue.position(batch))
        selected = "personal"
        assertSame(prior, queue.current)
    }

    @Test fun newestDistinctActionTakesPriorityOverAnOlderUndo() = runTest {
        val fixture = open()
        val vm = fixture.vm
        val starred = fixture.fake.thread(weekend).map { it.starred }
        vm.act(Target.One(quote), Mutation.trash)
        runCurrent()
        val trash = vm.notice!!
        vm.act(Target.One(weekend), Mutation.star(true))
        runCurrent()
        val latest = vm.notice!!
        assertTrue(latest.text.startsWith("Starred"))
        trash.perform()
        assertTrue(fixture.fake.operations("undo").isEmpty())
        latest.perform()
        runCurrent()
        assertEquals(starred, fixture.fake.thread(weekend).map { it.starred })
        assertTrue(fixture.fake.thread(quote).all { it.folder == "trash" })
        assertSame(trash, vm.notice)
    }

    @Test fun staleReceiptsExpireWhileHiddenEvenWhenTheMoveFinishesOffscreen() {
        var elapsed = 10L
        var selected: String? = "work"
        val queue = MailActionNotices({ selected == it.accountId }, { elapsed }) { true }
        queue.complete(queue.submit(), 1, listOf(quote)) { fail("Expired") }
        val first = queue.current!!
        val later = queue.submit()
        selected = "personal"
        queue.scopeChanged()
        assertNull(queue.current)
        queue.complete(later, 1, listOf(ThreadKey("work", "launch"))) { fail("Also expired") }
        elapsed += 60_000
        selected = "work"
        queue.scopeChanged()
        first.perform()
        assertNull(queue.current)
        queue.complete(queue.submit(), 1, listOf(quote)) {}
        assertEquals("Moved to Done", queue.current!!.text)
    }

    @Test fun latestOfManyIdenticalMovesIsOneTapAway() {
        val queue = MailActionNotices { true }
        var restored = -1
        repeat(5) { n -> queue.complete(queue.submit(), 1, listOf(ThreadKey("work", "thread-$n"))) { restored = n } }
        val first = queue.current!!
        assertEquals("1 of 5", queue.position(first))
        queue.next(first)
        assertEquals("5 of 5", queue.position(queue.current!!))
        queue.current!!.perform()
        assertEquals(4, restored)
    }
}
