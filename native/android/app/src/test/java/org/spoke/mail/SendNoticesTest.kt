package org.spoke.mail

import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SendNoticesTest {
    private class ClockHost(private val test: TestScope) : TestHost(
        test.backgroundScope, StandardTestDispatcher(test.testScheduler), { test.testScheduler.currentTime / 1000 },
    ) {
        var wallShift = 0L
        override fun nowMillis() = NOW * 1000 + 750 + test.testScheduler.currentTime + wallShift
        override fun elapsedMillis() = 1_000_900L + test.testScheduler.currentTime
        override fun now() = nowMillis() / 1000
        override fun elapsed() = elapsedMillis() / 1000
    }

    private class Sends(test: TestScope) {
        val host = ClockHost(test)
        private val owner = host.fake.install().accounts.first()
        val offers = SendNotices(test.backgroundScope, host, { _, _ -> true }, ::perform)
        val taken = mutableListOf<String>()
        private fun perform(shown: Notice) {
            offers.take(shown)?.let { taken.add(it.ticket) }
        }

        fun send(due: Long, ticket: String = "ticket"): Notice {
            val item = Outbox(owner.id, "draft", "Message", due, "queued", ticket)
            offers.complete(offers.submit(), owner, item, "Sending", UndoSend.Five)
            return requireNotNull(offers.current)
        }
    }

    @Test fun undoNamesOnlyTheFirstQueuedToAndCountsCompleteDistinctAddresses() {
        val item = Outbox("work", "one", "Private subject", NOW + 10, "queued", "ticket",
            toPreview = "\"Patel, Maya\" <maya@paper.example>, alex@example.org; orders@example.org",
            fromPreview = "sender@example.org")
        fun summary(preview: String?) = item.copy(toPreview = preview).sendNoticeText("Sending", true).message
        assertEquals("Sending, To maya@paper.example and 2 more", summary(item.toPreview))
        assertEquals("Sending, To maya@paper.example", summary("maya@paper.example, Maya <MAYA@paper.example>"))
        assertEquals("Sending, To maya@paper.example", summary("maya@paper.example, alex@example.org, ord…"))
        assertEquals("Sending, To maya@paper.example", summary("maya@paper.example, incomplete@"))
        assertEquals("Sending", item.sendNoticeText("Sending", false).message)
        for (value in listOf(null, "   ", "not an address", "long@exam…", "unfinished@, other@example.org")) {
            assertEquals("Sending", summary(value))
        }
    }

    @Test fun aReplacedOrExpiredNoticeCannotShowAnotherTicketsRecipient() = runTest {
        val sends = Sends(this)
        val old = sends.send(NOW + 10, "old")
        val next = sends.send(NOW + 10, "next")
        assertNull(sends.offers.itemFor(old))
        assertEquals("next", sends.offers.itemFor(next)?.ticket)
        assertSame(next, sends.offers.current)
        advanceTimeBy(5_000)
        assertNull(sends.offers.itemFor(next))
        assertTrue(sends.taken.isEmpty())
    }

    @Test fun composeObservesExpiryAtTheFractionalDueTime() = runTest {
        val sends = Sends(this)
        val shown = sends.send(NOW + 1)
        val observed = mutableListOf<Notice?>()
        backgroundScope.launch { snapshotFlow { sends.offers.current }.collect { observed.add(it) } }
        runCurrent()
        advanceTimeBy(249); runCurrent()
        Snapshot.sendApplyNotifications(); runCurrent()
        assertEquals(listOf(shown), observed)
        advanceTimeBy(1)
        assertNull(sends.offers.take(shown)) // The timer is ready but has not run.
        runCurrent()
        Snapshot.sendApplyNotifications(); runCurrent()
        assertEquals(listOf(shown, null), observed)
    }

    @Test fun scheduledSendKeepsTheFullWindowAcrossAnElapsedSecondBoundary() = runTest {
        val sends = Sends(this)
        val shown = sends.send(NOW + 60)
        advanceTimeBy(4_999); runCurrent()
        assertSame(shown, sends.offers.current)
        advanceTimeBy(1)
        assertNull(sends.offers.take(shown))
    }

    @Test fun turningTheClockBackCannotExtendTheOriginalRemainingQueueTime() = runTest {
        val sends = Sends(this)
        val shown = sends.send(NOW + 1)
        sends.host.wallShift = -60_000
        advanceTimeBy(249); runCurrent()
        assertSame(shown, sends.offers.current)
        advanceTimeBy(1)
        assertNull(sends.offers.take(shown))
    }

    @Test fun jumpingPastDueRejectsTapsAndRetiresTheOfferBeforeTheOriginalTimer() = runTest {
        val sends = Sends(this)
        val shown = sends.send(NOW + 5)
        runCurrent()
        sends.host.wallShift = 60_000
        assertNull(sends.offers.take(shown))
        advanceTimeBy(250); runCurrent()
        sends.host.wallShift = 0
        assertNull(sends.offers.current)
    }

    @Test fun expiredTimerAndCallbackCannotTakeAReplacementForTheSameDraft() = runTest {
        val sends = Sends(this)
        val old = sends.send(NOW + 1)
        advanceTimeBy(100)
        val replacement = sends.send(NOW + 60, "new")
        advanceTimeBy(150); runCurrent()
        old.perform()
        assertTrue(sends.taken.isEmpty())
        assertSame(replacement, sends.offers.current)
        replacement.perform()
        assertEquals(listOf("new"), sends.taken)
    }
}
