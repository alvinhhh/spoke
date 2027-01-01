package org.spoke.mail

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.text.NumberFormat

class MailHistoryTest {
    private val home = Account("home", Provider.gmail, "home@example.test", "Home", emptyList(), "", false)
    private val work = Account("work", Provider.graph, "work@example.test", "Work", emptyList(), "", false)
    private val accounts = listOf(home, work)
    private val listing = Status(0, false, historyPending = true, historyMessages = 5)
    private val count = NumberFormat.getIntegerInstance()

    @Test fun isolatedGapsStayQuietAndRechecksCountVerifiedMail() {
        assertNull(Status(0, false).historyNote(100))
        assertEquals("Older mail pending · ${count.format(5)} messages on device", listing.historyNote(100))
        val checking = listing.copy(historyChecked = 1)
        assertEquals("Mail recheck pending · ${count.format(1)} message checked", checking.historyNote(100))
        assertEquals("Mail recheck paused · ${count.format(1)} message checked", checking.copy(retryAfter = 101).historyNote(100))
        assertNull(checking.copy(historyPending = false).historyNote(100))
    }

    @Test fun aStuckFolderDoesNotMakeEveryMailboxLookBusy() {
        val mixed = mapOf(home.id to Health(status = listing), work.id to Health(status = Status(0, false, historyStalled = true)))
        assertEquals("home@example.test · ${listing.historyNote(100)}\nwork@example.test · Some folders couldn’t update",
            historyNotice(accounts, null, mixed, 100))
        assertEquals("Some folders couldn’t update", historyNotice(accounts, work.id, mixed, 100))
        assertEquals(listing.historyNote(100), historyNotice(accounts, home.id, mixed, 100))
        assertNull(historyNotice(listOf(home), null, mixed - home.id, 100))
        assertNull(historyNotice(accounts, "missing", mixed, 100))
        val settled = mixed + (work.id to Health(status = Status(0, false)))
        assertEquals("home@example.test · ${listing.historyNote(100)}", historyNotice(accounts, null, settled, 100))
        val busy = mixed + (work.id to Health(status = listing))
        assertEquals("Older mail in 2 accounts · ${count.format(10)} on device", historyNotice(accounts, null, busy, 100))
    }

    @Test fun repairsAndExplicitRefreshErrorsDoNotBringBackTheGenericImportFooter() {
        val isolated = Health(status = Status(0, false), incomplete = true)
        val paused = Health(refreshProblem = "rateLimited", status = listing, incomplete = true)
        val health = mapOf(home.id to isolated, work.id to paused)
        assertNull(incompleteMailNote(accounts, null, health, 100))
        assertNull(incompleteMailNote(accounts, home.id, health, 100))
        assertNull(incompleteMailNote(accounts, work.id, health, 100))
        assertEquals("Some mail has not been downloaded yet.", incompleteMailNote(accounts, null, emptyMap(), 100))
        assertEquals("Older mail pending · 5 messages on device · Some folders couldn’t update",
            listing.copy(historyStalled = true).historyNote(100))
    }

    @Test fun combinedMailboxesCountOneMeasureAndSkipPartialTotals() {
        val checking = listing.copy(historyChecked = 2)
        fun summary(status: Status) = historyNotice(accounts, null,
            mapOf(home.id to Health(status = checking), work.id to Health(status = status)), 100)
        assertEquals("Older mail in 2 accounts · ${count.format(10)} on device", summary(listing))
        assertEquals("Older mail in 2 accounts · ${count.format(4)} checked", summary(checking))
        assertEquals("Older mail in 2 accounts", summary(listing.copy(historyMessages = null)))
        assertEquals("Older mail in 2 accounts", summary(checking.copy(historyChecked = Long.MAX_VALUE)))
    }
}
