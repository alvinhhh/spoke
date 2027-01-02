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
    private val both = listOf(home.id, work.id)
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
        assertNull(waiting.historyTotal)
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

    @Test fun gmailProfileCountFollowsTheCurrentListingInAccountAndInbox() {
        val saved = Json.decodeFromString<Status>(
            """{"failed":0,"localAI":false,"historyPending":true,"historyMessages":1200,"historyTotal":9100}""")
        assertEquals(9100L, saved.historyTotal)
        fun progress(status: Status, account: Account = home) = historyNotice(listOf(account), null,
            mapOf(account.id to Health(status = status)), 100, clock)?.progress
        val total = "${count.format(9100)} in Gmail"
        val download = "${count.format(1200)} on device · $total"
        assertEquals("Older mail pending · ${count.format(1200)} messages on device · $total", saved.historyNote(100, clock))
        assertEquals(download, progress(saved))
        val check = saved.copy(historyChecked = 80, historyMessages = null)
        assertEquals("Mail recheck pending · 80 messages checked · $total", check.historyNote(100, clock))
        assertEquals("80 checked · $total", progress(check))
        assertEquals("0 checked · $total", progress(check.copy(historyChecked = 0)))
        val fallback = "${count.format(1200)} messages on device"
        for (invalid in listOf(null, -1L, 0L, 1199L, 1200L)) {
            val status = saved.copy(historyTotal = invalid)
            assertEquals("Older mail pending · $fallback", status.historyNote(100, clock))
            assertEquals(fallback, progress(status))
        }
        assertEquals(fallback, progress(saved, work))
        assertEquals("80 messages checked", progress(check.copy(historyTotal = 80)))
        assertEquals("Older mail pending · $fallback", saved.copy(historyChecked = -1).historyNote(100, clock))
        assertNull(progress(saved.copy(historyMessages = null)))
        assertNull(progress(saved.copy(historyPending = false, historyStalled = true)))
        assertNull(saved.copy(historyPending = false).historyNote(100, clock))
    }

    @Test fun combinedGmailTotalsRequireComparableCountsInEveryActiveMailbox() {
        val gmail = work.copy(provider = Provider.gmail)
        val first = listing.copy(historyTotal = 4000)
        val second = listing.copy(historyTotal = 5100)
        fun progress(a: Status, b: Status, other: Account = gmail) = historyNotice(listOf(home, other), null,
            mapOf(home.id to Health(status = a), other.id to Health(status = b)), 100, clock)?.progress
        val total = "${count.format(9100)} in Gmail"
        assertEquals("10 on device · $total", progress(first, second))
        val check = first.copy(historyChecked = 0)
        assertEquals("80 checked · $total", progress(check, second.copy(historyChecked = 80, historyMessages = null)))
        assertEquals("0 checked · 10 on device", progress(check, second))
        assertEquals("home@example.test · 0 checked", progress(check, second.copy(historyMessages = null)))
        assertEquals("10 on device", progress(first, second, work))
        assertEquals("10 on device · ${count.format(4005)} in Gmail", progress(first, second.copy(historyTotal = 5)))
        assertEquals("10 on device", progress(first.copy(historyTotal = 5), second.copy(historyTotal = 5)))
        assertEquals("5 checked · ${count.format(4005)} in Gmail", progress(check, second.copy(historyChecked = 5, historyTotal = 5)))
        for (invalid in listOf(null, -1L, 4L, Long.MAX_VALUE)) {
            assertEquals("10 on device", progress(first, second.copy(historyTotal = invalid)))
            assertEquals("5 checked", progress(check, second.copy(historyChecked = 5, historyTotal = invalid)))
        }
        assertEquals("10 on device · ${count.format(Long.MAX_VALUE)} in Gmail",
            progress(first, second.copy(historyTotal = Long.MAX_VALUE - 4000)))
        assertNull(progress(first, second.copy(historyMessages = -1)))
        assertNull(progress(check, second.copy(historyChecked = -1)))
        val stalled = second.copy(historyPending = false, historyStalled = true)
        assertEquals("home@example.test · 5 on device · ${count.format(4000)} in Gmail", progress(first, stalled, work))
    }

    @Test fun inboxProgressKeepsSingleMailboxCountsDuringFolderWarnings() {
        fun note(status: Status, scope: String? = home.id) = incompleteMailNote(accounts, scope,
            mapOf(home.id to Health(status = status), work.id to Health(status = listing)), 100, clock)
        assertEquals("5 messages on device", note(listing)?.progress)
        assertEquals("1 message on device", note(listing.copy(historyMessages = 1))?.progress)
        assertEquals("0 messages checked", note(listing.copy(historyChecked = 0))?.progress)
        assertNull(note(listing.copy(historyMessages = -1))?.progress)
        assertNull(note(listing.copy(historyMessages = null))?.progress)
        assertNull(note(listing.copy(historyChecked = -1))?.progress)
        assertEquals("10 on device", note(listing, null)?.progress)
        assertEquals(MailNote("Some folders couldn’t update", historyAccounts = listOf(home.id), progress = "5 messages on device"),
            note(listing.copy(historyStalled = true, historyResumeAt = 120)))
        assertEquals(MailNote("Some folders paused until 00:10", historyAccounts = listOf(home.id), progress = "1 message checked"),
            note(listing.copy(historyStalled = true, historyRetryAfter = 600, historyChecked = 1)))
    }

    @Test fun outlookFolderChecksNeverBecomeOlderMailWhenThePauseEnds() {
        val waiting = Json.decodeFromString<Status>(
            """{"failed":0,"localAI":false,"historyStalled":true,"historyRetryAfter":600,"folderListPaused":true}""")
        val mixed = mapOf(work.id to Health(status = waiting), home.id to Health(status = listing))
        assertEquals("Folder list paused until 00:10", waiting.historyNote(100, clock))
        assertNull(waiting.historyNote(600, clock))
        assertNull(waiting.copy(retryAfter = 700).historyNote(100, clock))
        assertEquals("work@example.test · Folder list paused until 00:10",
            historyNotice(accounts, null, mixed, 100, clock)?.text)
        assertEquals(listOf(home.id), historyNotice(accounts, null, mixed, 600, clock)?.historyAccounts)
        assertNull(incompleteMailNote(accounts, work.id, mixed, 600, clock))
        assertEquals("Older mail pending", waiting.copy(historyPending = true).historyNote(600, clock))
        assertEquals("Some folders couldn’t update", waiting.copy(historyRetryAfter = null).historyNote(100, clock))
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
        assertEquals(MailNote("work@example.test · Some folders paused until 00:10", historyAccounts = listOf(work.id),
            progress = "2 accounts · 12 on device"), historyNotice(accounts, null, mixed, 100, clock))
        assertEquals("Older mail", historyNotice(accounts, home.id, mixed, 100, clock)?.text)
        assertEquals(MailNote("Older mail in 2 accounts", historyAccounts = both, progress = "12 on device"),
            historyNotice(accounts, null, mixed, 600, clock))
        assertEquals(MailNote("Folders paused in 2 accounts", historyAccounts = both,
            progress = "work@example.test · 7 messages on device"),
            historyNotice(accounts, null, mixed + (home.id to Health(status = waiting)), 100, clock))
        val failed = waiting.copy(historyRetryAfter = Long.MAX_VALUE)
        assertEquals(MailNote("home@example.test · Some folders couldn’t update", historyAccounts = listOf(home.id),
            progress = "work@example.test · 7 messages on device"),
            historyNotice(accounts, null, mixed + (home.id to Health(status = failed)), 100, clock))
        assertEquals("Older mail paused", waiting.copy(retryAfter = 700).historyNote(100, clock))
        assertNull(historyNotice(accounts, null, mapOf(work.id to Health(status = waiting.copy(retryAfter = 700))), 100, clock))
    }

    @Test fun folderWarningsDoNotClaimProgressFromASeparateSetOfAccounts() {
        val studio = home.copy(id = "studio", email = "studio@example.test")
        val school = work.copy(id = "school", email = "school@example.test")
        val failed = Health(status = Status(0, false, historyStalled = true))
        val ready = Health(status = listing)
        val health = mapOf(home.id to failed, work.id to failed, studio.id to ready, school.id to ready)
        assertEquals(MailNote("Folder sync issues in 2 accounts", historyAccounts = both,
            progress = "2 other accounts · 10 on device"),
            historyNotice(accounts + studio + school, null, health, 100, clock))
    }

    @Test fun noticeTargetsFollowTheCaptionInMailboxOrderAndRespectHoldsAndScope() {
        val others = List(20) { home.copy(id = "other$it", email = "other$it@example.test") }
        val all = others + work + home
        val failed = Status(0, false, historyStalled = true)
        val paused = failed.copy(historyRetryAfter = 300)
        val health = others.associate { it.id to Health(status = listing) } + mapOf(
            work.id to Health(status = failed), home.id to Health(status = failed),
            others[0].id to Health(status = paused),
            others[1].id to Health(status = failed.copy(retryAfter = 500)),
            others[2].id to Health(refreshProblem = "unauthorized", status = failed),
            others[3].id to Health(status = Status(0, false)),
        )
        fun targets(scope: String? = null, offline: Set<String> = emptySet()) =
            incompleteMailNote(all, scope, health, 100, clock, offline)?.historyAccounts
        assertEquals(listOf(work.id, home.id), targets())
        assertEquals(listOf(home.id), targets(home.id))
        assertEquals(listOf(others[0].id), targets(offline = setOf(work.id, home.id)))
        assertEquals(listOf(others.last().id), targets(others.last().id))
        assertEquals(false, paused.hasFolderFailure(100))
        assertEquals(false, paused.hasFolderFailure(300))
        assertEquals(true, failed.hasFolderFailure(100))
    }

    @Test fun expiredPauseKeepsTheCaptionButDoesNotCountAnIdleMailbox() {
        val paused = listing.copy(historyPending = false, historyStalled = true, historyRetryAfter = 600,
            historyMessages = 900)
        val health = mapOf(work.id to Health(status = paused), home.id to Health(status = listing.copy(historyChecked = 1)))
        val progress = "home@example.test · 1 message checked"
        assertEquals(MailNote("work@example.test · Older mail paused until 00:10", historyAccounts = listOf(work.id), progress = progress),
            historyNotice(accounts, null, health, 599, clock))
        assertEquals(MailNote("Mail history in 2 accounts", historyAccounts = both, progress = progress),
            historyNotice(accounts, null, health, 600, clock))
        for (now in listOf(599L, 600L)) {
            assertNull(historyNotice(accounts, work.id, health, now, clock)?.progress)
            assertEquals("1 message checked", historyNotice(accounts, home.id, health, now, clock)?.progress)
        }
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

    @Test fun combinedMailboxesKeepHistoryTypesSeparateWithoutChangingCaptions() {
        val checking = listing.copy(historyChecked = 2)
        fun summary(status: Status) = historyNotice(accounts, null,
            mapOf(home.id to Health(status = checking), work.id to Health(status = status)), 100, clock)
        assertEquals(MailNote("Mail history in 2 accounts", historyAccounts = both, progress = "2 checked · 10 on device"),
            summary(listing))
        assertEquals(MailNote("Mail recheck in 2 accounts", historyAccounts = both, progress = "${count.format(1234)} checked"),
            summary(checking.copy(historyChecked = 1232)))
        assertEquals(MailNote("Mail history in 2 accounts", historyAccounts = both, progress = "home@example.test · 2 checked"),
            summary(listing.copy(historyMessages = null)))
        assertEquals(MailNote("Mail recheck in 2 accounts", historyAccounts = both),
            summary(checking.copy(historyChecked = Long.MAX_VALUE)))
        assertEquals(MailNote("home@example.test · Mail recheck", historyAccounts = listOf(home.id), progress = "2 messages checked"),
            summary(listing.copy(retryAfter = 200)))
    }

    @Test fun missingInvalidOrOverflowingCountsOnlySuppressTheirOwnTotal() {
        val other = home.copy(id = "other", email = "other@example.test")
        fun progress(first: Status, second: Status, third: Status) = historyNotice(accounts + other, null,
            mapOf(home.id to Health(status = first), work.id to Health(status = second), other.id to Health(status = third)),
            100, clock)?.progress
        val checking = listing.copy(historyChecked = 0)
        val saved = listing.copy(historyMessages = 1234)
        for (bad in listOf(null, -1L, Long.MAX_VALUE)) {
            assertEquals("other@example.test · 0 checked",
                progress(listing, listing.copy(historyMessages = bad), checking))
        }
        for (bad in listOf(-1L, Long.MAX_VALUE)) {
            assertEquals("${count.format(1244)} on device",
                progress(checking.copy(historyChecked = 1), checking.copy(historyChecked = bad), saved))
        }
        assertNull(progress(listing, listing.copy(historyMessages = null), listing.copy(historyMessages = 0)))
        assertEquals("2 accounts · 5 checked",
            progress(checking.copy(historyChecked = 2), checking.copy(historyChecked = 3), saved.copy(historyMessages = null)))
        assertEquals("${count.format(Long.MAX_VALUE)} checked · ${count.format(1244)} on device",
            progress(checking, checking.copy(historyChecked = Long.MAX_VALUE), saved))
        assertEquals("work@example.test · 5 messages on device",
            progress(listing.copy(historyPending = false, historyStalled = true), listing,
                checking.copy(historyPending = false, historyStalled = true)))
    }

    @Test fun onlyEligibleAccountsContributeToTheCombinedCount() {
        val sample = home.copy(id = "sample", sample = true)
        val failed = work.copy(id = "failed")
        val offline = home.copy(id = "offline")
        val delayed = work.copy(id = "delayed")
        val all = accounts + listOf(sample, failed, offline, delayed)
        val health = all.associate { it.id to Health(status = listing) } +
            mapOf(failed.id to Health(refreshProblem = "unauthorized", status = listing),
                delayed.id to Health(status = listing.copy(retryAfter = 101)))
        assertEquals(MailNote("Older mail in 2 accounts", historyAccounts = both, progress = "10 on device"),
            incompleteMailNote(all, null, health, 100, clock, setOf(offline.id)))
    }

    @Test fun offlineMailboxDoesNotReplaceConnectedHistoryOrAnExistingRecovery() {
        val page = Json.decodeFromString<Page>(
            """{"rows":[],"more":false,"incomplete":true,"offline":false,"version":1,"offlineAccounts":["work"]}""")
        val health = accounts.associate { it.id to Health(status = listing) }
        assertEquals("work@example.test · Showing cached mail", offlineNotice(accounts, null, health, page, null))
        assertEquals(MailNote("home@example.test · Older mail", historyAccounts = listOf(home.id), progress = "5 messages on device"),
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
