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
    private val clock = Clock(ZoneOffset.UTC, Locale.US, true) {
        when (it) {
            "Hm" -> "HH:mm"
            "Hms" -> "HH:mm:ss"
            else -> it
        }
    }

    @Test fun localListingPauseIsBriefAndUsesLocalSeconds() {
        val waiting = Json.decodeFromString<Status>(
            """{"failed":0,"localAI":false,"historyPending":true,"historyMessages":1234,"historyResumeAt":160}""")
        val saved = "${count.format(1234)} messages on device"
        assertNull(waiting.retryAfter)
        assertEquals("Older mail resumes after 00:02:40 · $saved", waiting.historyNote(100, clock))
        val local = Clock(ZoneOffset.ofHours(-5), Locale.US, false) { if (it == "hms") "h:mm:ss a" else it }
        assertEquals("Mail recheck resumes after 7:02:40 PM · 1 message checked",
            waiting.copy(historyChecked = 1).historyNote(159, local))
        for (deadline in listOf(0L, 99L, 100L, 161L, Long.MAX_VALUE)) {
            assertEquals("Older mail pending · $saved", waiting.copy(historyResumeAt = deadline).historyNote(100, clock))
        }
        assertNull(waiting.copy(historyPending = false).historyNote(100, clock))
        assertEquals("Older mail paused · $saved", waiting.copy(retryAfter = 200).historyNote(100, clock))
        assertEquals("Older mail resumes after 00:02:40 · $saved · Some folders couldn’t update",
            waiting.copy(historyStalled = true).historyNote(100, clock))
    }

    @Test fun inboxProgressOnlyDescribesOnePendingMailboxWithoutWarnings() {
        fun note(status: Status, scope: String? = home.id) = incompleteMailNote(accounts, scope,
            mapOf(home.id to Health(status = status), work.id to Health(status = listing)), 100, clock)
        assertEquals("5 messages on device", note(listing)?.progress)
        assertEquals("0 messages checked", note(listing.copy(historyChecked = 0))?.progress)
        assertNull(note(listing.copy(historyMessages = -1))?.progress)
        assertNull(note(listing.copy(historyMessages = null))?.progress)
        assertNull(note(listing, null)?.progress)
        assertEquals(MailNote("Some folders couldn’t update", history = true),
            note(listing.copy(historyStalled = true, historyResumeAt = 120)))
    }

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
            historyNotice(accounts, null, mixed, 100, clock)?.text)
        assertEquals("Older mail", historyNotice(accounts, home.id, mixed, 100, clock)?.text)
        assertEquals("Older mail in 2 accounts", historyNotice(accounts, null, mixed, 600, clock)?.text)
        assertEquals("Folders paused in 2 accounts",
            historyNotice(accounts, null, mixed + (home.id to Health(status = waiting)), 100, clock)?.text)
        val failed = waiting.copy(historyRetryAfter = Long.MAX_VALUE)
        assertEquals("home@example.test · Some folders couldn’t update",
            historyNotice(accounts, null, mixed + (home.id to Health(status = failed)), 100, clock)?.text)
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
            historyNotice(accounts, null, mixed, 100, clock)?.text)
        assertEquals("Some folders couldn’t update", historyNotice(accounts, work.id, mixed, 100, clock)?.text)
        assertEquals("Older mail", historyNotice(accounts, home.id, mixed, 100, clock)?.text)
        assertNull(historyNotice(listOf(home), null, mixed - home.id, 100, clock))
        assertNull(historyNotice(accounts, "missing", mixed, 100, clock))
        val settled = mixed + (work.id to Health(status = Status(0, false)))
        assertEquals("home@example.test · Older mail", historyNotice(accounts, null, settled, 100, clock)?.text)
        val busy = mixed + (work.id to Health(status = listing))
        assertEquals("Older mail in 2 accounts", historyNotice(accounts, null, busy, 100, clock)?.text)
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
            mapOf(home.id to Health(status = checking), work.id to Health(status = status)), 100, clock)?.text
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
        assertEquals(MailNote("home@example.test · Older mail", history = true, progress = "5 messages on device"),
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
