package org.spoke.mail

import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.text.NumberFormat
import java.time.ZoneOffset
import java.util.Locale

class MailHistoryTest {
    private val home = Account("home", Provider.gmail, "home@example.test", "Home", emptyList(), "", false)
    private val work = Account("work", Provider.graph, "work@example.test", "Work", emptyList(), "", false)
    private val accounts = listOf(home, work)
    private val listing = Status(0, false, historyPending = true, historyMessages = 5)
    private val count = NumberFormat.getIntegerInstance()
    private val clock = Clock(ZoneOffset.UTC, Locale.US, true) { if (it == "Hm") "HH:mm" else it }

    @Test fun timedPausesLeaveTheOtherFoldersAndAccountsRunning() {
        val waiting = Json.decodeFromString<Status>(
            """{"failed":0,"localAI":false,"historyStalled":true,"historyRetryAfter":600}""")
        assertNull(waiting.retryAfter)
        assertEquals("Older mail paused until 00:10", waiting.historyNote(100, clock))
        val paused = waiting.copy(historyPending = true, historyMessages = 7)
        assertEquals("Older mail pending · 7 messages on device · Some folders paused until 00:10",
            paused.historyNote(100, clock))
        assertEquals("Older mail pending · 7 messages on device", paused.historyNote(600, clock))
        assertEquals("Older mail pending", waiting.historyNote(600, clock))
        val mixed = mapOf(work.id to Health(status = paused), home.id to Health(status = listing))
        assertEquals("work@example.test · Some folders paused until 00:10",
            historyNotice(accounts, null, mixed, 100, clock))
        assertEquals("Older mail", historyNotice(accounts, home.id, mixed, 100, clock))
        assertEquals("Older mail in 2 accounts", historyNotice(accounts, null, mixed, 600, clock))
        assertEquals("Folders paused in 2 accounts",
            historyNotice(accounts, null, mixed + (home.id to Health(status = waiting)), 100, clock))
        val failed = waiting.copy(historyRetryAfter = Long.MAX_VALUE)
        assertEquals("home@example.test · Some folders couldn’t update",
            historyNotice(accounts, null, mixed + (home.id to Health(status = failed)), 100, clock))
        assertEquals("Older mail paused", waiting.copy(retryAfter = 700).historyNote(100, clock))
        assertNull(historyNotice(accounts, null, mapOf(work.id to Health(status = waiting.copy(retryAfter = 700))), 100, clock))
    }

    @Test fun isolatedGapsStayQuietAndRechecksCountVerifiedMail() {
        assertNull(Status(0, false).historyNote(100, clock))
        assertEquals("Older mail pending · ${count.format(5)} messages on device", listing.historyNote(100, clock))
        val checking = listing.copy(historyChecked = 1)
        assertEquals("Mail recheck pending · ${count.format(1)} message checked", checking.historyNote(100, clock))
        assertEquals("Mail recheck paused · ${count.format(1)} message checked", checking.copy(retryAfter = 101).historyNote(100, clock))
        assertNull(checking.copy(historyPending = false).historyNote(100, clock))
    }

    @Test fun aStuckFolderDoesNotMakeEveryMailboxLookBusy() {
        val mixed = mapOf(home.id to Health(status = listing), work.id to Health(status = Status(0, false, historyStalled = true)))
        assertEquals("work@example.test · Some folders couldn’t update",
            historyNotice(accounts, null, mixed, 100, clock))
        assertEquals("Some folders couldn’t update", historyNotice(accounts, work.id, mixed, 100, clock))
        assertEquals("Older mail", historyNotice(accounts, home.id, mixed, 100, clock))
        assertNull(historyNotice(listOf(home), null, mixed - home.id, 100, clock))
        assertNull(historyNotice(accounts, "missing", mixed, 100, clock))
        val settled = mixed + (work.id to Health(status = Status(0, false)))
        assertEquals("home@example.test · Older mail", historyNotice(accounts, null, settled, 100, clock))
        val busy = mixed + (work.id to Health(status = listing))
        assertEquals("Older mail in 2 accounts", historyNotice(accounts, null, busy, 100, clock))
    }

    @Test fun repairsAndExplicitRefreshErrorsDoNotBringBackTheGenericImportFooter() {
        val isolated = Health(status = Status(0, false), incomplete = true)
        val paused = Health(refreshProblem = "rateLimited", status = listing, incomplete = true)
        val health = mapOf(home.id to isolated, work.id to paused)
        assertNull(incompleteMailNote(accounts, null, health, 100, clock))
        assertNull(incompleteMailNote(accounts, home.id, health, 100, clock))
        assertNull(incompleteMailNote(accounts, work.id, health, 100, clock))
        assertEquals(MailNote("Some mail has not been downloaded yet."), incompleteMailNote(accounts, null, emptyMap(), 100, clock))
        assertEquals("Older mail pending · 5 messages on device · Some folders couldn’t update",
            listing.copy(historyStalled = true).historyNote(100, clock))
    }

    @Test fun combinedMailboxesKeepHistoryTypesSeparateWithoutChangingTotals() {
        val checking = listing.copy(historyChecked = 2)
        fun summary(status: Status) = historyNotice(accounts, null,
            mapOf(home.id to Health(status = checking), work.id to Health(status = status)), 100, clock)
        assertEquals("Mail history in 2 accounts", summary(listing))
        assertEquals("Mail recheck in 2 accounts", summary(checking))
        assertEquals("Mail history in 2 accounts", summary(listing.copy(historyMessages = null)))
        assertEquals("Mail recheck in 2 accounts", summary(checking.copy(historyChecked = Long.MAX_VALUE)))
        assertEquals("home@example.test · Mail recheck", summary(listing.copy(retryAfter = 200)))
    }

    @Test fun offlineMailboxDoesNotReplaceConnectedHistoryOrAnExistingRecovery() {
        val page = Json.decodeFromString<Page>(
            """{"rows":[],"more":false,"incomplete":true,"offline":false,"version":1,"offlineAccounts":["work"]}""")
        val health = accounts.associate { it.id to Health(status = listing) }
        assertEquals("work@example.test · Showing cached mail", offlineNotice(accounts, null, health, page, null))
        assertEquals(MailNote("home@example.test · Older mail", history = true),
            incompleteMailNote(accounts, null, health, 100, clock, page.offlineAccounts))
        assertNull(incompleteMailNote(accounts, null, emptyMap(), 100, clock, page.offlineAccounts))
        assertNull(offlineNotice(accounts, home.id, health, page, null))
        assertNull(offlineNotice(accounts, null, health, page, work))
        val expired = health + (work.id to Health(refreshProblem = "unauthorized"))
        assertNull(offlineNotice(accounts, null, expired, page, null))
        assertEquals("Offline. Showing mail saved on this device.",
            offlineNotice(accounts, null, health, page.copy(offline = true, offlineAccounts = emptySet()), null))
        val connected = page.copy(offlineAccounts = emptySet())
        assertNull(offlineNotice(accounts, null, health, connected, null))
        val failed = health + (home.id to Health(refreshProblem = "offline"))
        assertEquals("home@example.test · Showing cached mail", offlineNotice(accounts, null, failed, connected, null))
    }
}
