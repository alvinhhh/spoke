package org.spoke.mail

import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
            assertTrue(vm.finishArchiveNotice(next, performed = true))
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

    @Test fun partialBatchResultsOfferOnlyChangedReceiptsAndUndoThemInReverseOrder() = runTest {
        val fixture = open {
            val basis = fake.thread(quote).last()
            fake.messages.clear()
            fake.messages += (0..1000).map { basis.copy(id = "mail-$it", threadId = "thread-$it", at = NOW - it, folder = "inbox") }
            fake.mutationCounts.addAll(listOf(1, 0, 1))
        }
        val vm = fixture.vm
        while (vm.page!!.more) { vm.more(); runCurrent() }
        vm.selectAll()
        vm.act(Target.Selection, Mutation.archive)
        runCurrent()
        assertTrue(fixture.fake.mutationCounts.isEmpty())
        assertEquals(3, fixture.fake.operations("mutate").size)
        assertEquals(2, fixture.fake.messages.count { it.folder == "archive" })
        assertEquals("2 threads moved to Done", vm.notice!!.text)
        vm.notice!!.perform()
        runCurrent()
        assertEquals(listOf("receipt-3", "receipt-1"), fixture.fake.operations("undo").map { it.getValue("receipt").jsonPrimitive.content })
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
        val notices = ArchiveNotices { true }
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
        val send = Notice("Sending", "Undo") { canceled = true }
        fixture.main.holding = true
        try {
            vm.act(Target.One(quote), Mutation.archive)
            vm.notice = send
            fixture.main.release()
            runCurrent()
            assertSame(send, vm.notice)
            assertFalse(vm.finishArchiveNotice(send, performed = true))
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
        assertTrue(vm.finishArchiveNotice(first, performed = false))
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
}
