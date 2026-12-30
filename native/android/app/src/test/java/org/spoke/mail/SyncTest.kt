package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SyncTest {
    private val account = Account("home", Provider.gmail, "home@example.org", "Home", emptyList(), "", false)
    /** Seconds at which each sync started. */
    private val starts = mutableListOf<Long>()
    private fun TestScope.sync(host: TestHost, answer: () -> SyncResult = { SyncResult(false, 0) }): Sync {
        host.fake.accounts += account
        host.fake.sync = { starts += currentTime / 1000; answer() }
        return Sync(host, host.engine, { host.fake.accounts }) {}
    }
    private fun TestScope.advance(seconds: Long) { advanceTimeBy(seconds * 1000); runCurrent() }

    @Test fun syncsAtOnceThenEveryMinuteWhileVisible() = runTest {
        val sync = sync(testHost())
        val visible = launch { sync.run() }
        advance(125)
        assertEquals(listOf(0L, 60L, 120L), starts)
        visible.cancelAndJoin()
        advance(600)
        assertEquals(3, starts.size)
    }

    @Test fun keepsGoingWhileTheProviderHasMore() = runTest {
        var left = 7
        val sync = sync(testHost()) { SyncResult(--left > 0, 1) }
        val visible = launch { sync.run() }
        advance(30)
        assertEquals(listOf(0L, 0L, 0L, 5L, 5L, 5L, 10L), starts)
        visible.cancelAndJoin()
    }

    @Test fun deliveriesRunBetweenImportPagesWithoutRestartingTheImport() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        val work = account.copy(id = "work", email = "work@example.org")
        val other = account.copy(id = "other", email = "other@example.org")
        host.fake.accounts += listOf(work, account, other)
        // The first mailbox discovers its deadline from status. The last has a new send.
        host.fake.outbox["saved"] = Outbox("work", "saved", "Proof", NOW + 4, "queued", "a")
        host.fake.outbox["new"] = Outbox("other", "new", "Proof", NOW + 3, "queued", "b")
        val sync = Sync(host, host.engine, { host.fake.accounts }) {}
        sync.expect("other", NOW + 3)
        val calls = mutableListOf<Pair<String, Long>>()
        host.fake.sync = { id ->
            calls += id to seconds
            if (id == account.id) {
                seconds += 4
                SyncResult(more = true, changed = 1)
            } else {
                host.fake.outbox.values.find { it.accountId == id && it.due <= host.now() }
                    ?.let { host.fake.outbox -= it.draftId }
                SyncResult(false, 0)
            }
        }
        val visible = launch { sync.run() }
        runCurrent()
        assertEquals(listOf("work" to 0L, "home" to 0L, "work" to 4L, "other" to 4L,
            "home" to 4L, "home" to 8L), calls)
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(4, host.fake.operations("status").size)
        visible.cancelAndJoin()
    }

    @Test fun coldStartFindsASavedSendBeforeImportingTheNextPage() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        val work = account.copy(id = "work", email = "work@example.org")
        host.fake.accounts += listOf(account, work)
        host.fake.outbox["saved"] = Outbox("work", "saved", "Proof", NOW + 3, "queued", "a")
        val calls = mutableListOf<Pair<String, Long>>()
        host.fake.sync = { id ->
            calls += id to seconds
            if (id == account.id) {
                seconds += 4
                SyncResult(more = true, changed = 1)
            } else {
                if (host.now() >= NOW + 3) host.fake.outbox -= "saved"
                SyncResult(false, 0)
            }
        }
        // No UI send event or status in this process. The queue is in the last mailbox.
        val sync = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { sync.run() }
        runCurrent()
        assertEquals(listOf("home" to 0L, "work" to 4L, "home" to 4L, "home" to 8L), calls)
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("deliverySchedule").size)
        assertEquals(2, host.fake.operations("status").size)
        visible.cancelAndJoin()
    }

    @Test fun missingSavedScheduleDoesNotStopStartupOrDelayNormalChecks() = runTest {
        val host = testHost()
        val work = account.copy(id = "work", email = "work@example.org")
        host.fake.accounts += listOf(account, work)
        host.fake.failures["deliverySchedule"] = "storage"
        val calls = mutableListOf<String>()
        host.fake.sync = { id -> calls += id; SyncResult(false, 0) }
        val sync = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { sync.run() }
        runCurrent()
        assertEquals(listOf("home", "work"), calls)
        advance(60)
        assertEquals(listOf("home", "work", "home", "work"), calls)
        assertEquals(1, host.fake.operations("deliverySchedule").size)
        visible.cancelAndJoin()
    }

    @Test fun localReadPauseStaysIncompleteUntilThisMailboxResumes() = runTest {
        val host = testHost()
        val other = account.copy(id = "work", email = "work@example.org")
        host.fake.accounts += listOf(account, other)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), host.fake.accounts) {}
        val paused = Json.decodeFromString<SyncResult>(
            """{"more":false,"changed":0,"incomplete":true,"resumeAt":${NOW + 12}}"""
        )
        host.fake.sync = { id ->
            if (id == account.id && host.now() < NOW + 12) paused else SyncResult(false, 0)
        }
        vm.reload()
        val visible = launch { vm.sync.run() }
        advance(1)
        assertNull(vm.sync.health.getValue(account.id).problem)
        assertTrue(vm.page!!.incomplete)
        vm.narrow(other.id); runCurrent()
        assertFalse(vm.page!!.incomplete)
        vm.narrow(account.id); runCurrent()
        advance(10)
        assertTrue(vm.page!!.incomplete)
        assertEquals(2, host.fake.operations("sync").size)
        advance(1)
        assertFalse(vm.page!!.incomplete)
        assertEquals(listOf("home", "work", "home"), host.fake.operations("sync").map {
            it.getValue("accountId").jsonPrimitive.content
        })
        assertTrue(host.scheduled.isEmpty())
        visible.cancelAndJoin()
    }

    @Test fun localReadPauseAllowsDeliveryBeforeReadsResume() = runTest {
        val host = testHost()
        host.fake.outbox["draft"] = Outbox("home", "draft", "Proof", NOW + 8, "queued", "ticket")
        val sync = sync(host) {
            if (host.now() >= NOW + 8) host.fake.outbox.remove("draft")
            if (host.now() < NOW + 30) SyncResult(false, 0, incomplete = true, resumeAt = NOW + 30)
            else SyncResult(false, 0)
        }
        val visible = launch { sync.run() }
        advance(8)
        assertTrue(host.fake.outbox.isEmpty())
        advance(22)
        assertEquals(listOf(0L, 8L, 30L), starts)
        visible.cancelAndJoin()
    }

    @Test fun shortProviderLimitClearsWhenTheAutomaticRetrySucceeds() = runTest {
        val host = testHost()
        val sync = sync(host) {
            if (starts.size == 1) {
                host.fake.retryAfter = NOW + 12
                throw MailError("rateLimited")
            }
            host.fake.retryAfter = null
            SyncResult(false, 0, incomplete = true, resumeAt = NOW + 30)
        }
        val visible = launch { sync.run() }
        advance(11)
        assertEquals(listOf(0L), starts)
        assertEquals("rateLimited", sync.health.getValue(account.id).problem)
        advance(1)
        assertEquals(listOf(0L, 12L), starts)
        assertNull(sync.health.getValue(account.id).problem)
        assertTrue(sync.health.getValue(account.id).incomplete)
        visible.cancelAndJoin()
    }

    @Test fun failuresWaitLongerEachTimeAndReopeningDoesNotHurryThem() = runTest {
        val host = testHost()
        val sync = sync(host) { throw MailError("offline") }
        var visible = launch { sync.run() }
        advance(1100)
        assertEquals(listOf(0L, 60L, 180L, 420L, 720L, 1020L), starts)
        assertEquals("offline", sync.health.getValue("home").problem)
        visible.cancelAndJoin()
        visible = launch { sync.run() }
        advance(10)
        assertEquals(6, starts.size)
        // Asking for it does.
        sync.refresh()
        assertTrue(sync.refreshing)
        advance(1)
        assertEquals(7, starts.size)
        assertFalse(sync.refreshing)
        visible.cancelAndJoin()
    }

    @Test fun reconnectDuringAFailedPullSchedulesAnotherPass() = runTest {
        val host = testHost()
        lateinit var runner: Sync
        runner = sync(host) {
            if (starts.size == 1) {
                runner.refresh()
                runner.refresh()
                throw MailError("offline")
            }
            SyncResult(false, 0)
        }
        val visible = launch { runner.run() }
        advance(2)
        assertEquals(listOf(0L, 0L), starts)
        assertNull(runner.health.getValue("home").problem)
        assertFalse(runner.refreshing)
        visible.cancelAndJoin()
    }

    @Test fun successfulPullKeepsOutgoingAuthenticationFailureVisibleUntilItClears() = runTest {
        val host = testHost()
        val runner = sync(host)
        val queued = Outbox("home", "planned", "Proofs", NOW + 7200, "queued", "ticket", needsSignIn = true)
        host.fake.outbox[queued.draftId] = queued
        host.fake.answers["status"] = Json.parseToJsonElement("""{"failed":0,"localAI":false,"outgoingError":"unauthorized"}""")
        val visible = launch { runner.run() }
        runCurrent()
        assertEquals("unauthorized", runner.health.getValue("home").problem)
        assertEquals(queued, host.fake.outbox.getValue(queued.draftId))

        host.fake.answers.remove("status")
        host.fake.outbox[queued.draftId] = queued.copy(needsSignIn = false)
        runner.refresh(); runCurrent()
        assertNull(runner.health.getValue("home").problem)
        assertEquals(2, starts.size)
        assertEquals("ticket", host.fake.outbox.getValue(queued.draftId).ticket)
        assertNull(host.google.asked)
        visible.cancelAndJoin()
    }

    @Test fun restoredAuthenticationRetriesImmediatelyAndClearsTheFailure() = runTest {
        val host = testHost()
        val runner = sync(host)
        host.google.beforeSilent = { throw MailError("unauthorized") }
        val visible = launch { runner.run() }
        runCurrent()
        assertEquals("unauthorized", runner.health.getValue("home").problem)
        assertTrue(starts.isEmpty())

        host.google.beforeSilent = {}
        runner.refresh(); runCurrent()
        assertNull(runner.health.getValue("home").problem)
        assertEquals(listOf(0L), starts)
        assertNull(host.google.asked)
        visible.cancelAndJoin()
    }

    @Test fun waitsAsLongAsTheProviderAsks() = runTest {
        val host = testHost()
        val sync = sync(host) { throw MailError("rateLimited") }
        host.fake.retryAfter = NOW + 900
        val visible = launch { sync.run() }
        advance(1)
        sync.refresh()
        sync.expect("home", host.now() + 2)
        advance(889)
        assertEquals(1, starts.size)
        advance(20)
        assertEquals(listOf(0L, 900L), starts)
        visible.cancelAndJoin()
    }

    @Test fun queuedMailLeavesWhenItIsDue() = runTest {
        val host = testHost()
        val sync = sync(host)
        val visible = launch { sync.run() }
        advance(2)
        sync.expect("home", host.now() + 10)
        advance(20)
        assertEquals(listOf(0L, 13L), starts)
        visible.cancelAndJoin()
    }

    @Test fun routineSyncDoesNotPostponeQueuedMail() = runTest {
        val host = testHost()
        val sync = sync(host)
        val visible = launch { sync.run() }
        advance(55)
        sync.expect("home", host.now() + 10)
        sync.expect("home", host.now() + 30)
        advance(40)
        assertEquals(listOf(0L, 60L, 66L, 86L), starts)
        visible.cancelAndJoin()
    }

    @Test fun shortProviderPauseOnRestartDoesNotPostponeTheSend() = runTest {
        val host = testHost()
        host.fake.retryAfter = NOW + 10
        host.fake.outbox["staged"] = Outbox("home", "staged", "Proof", NOW + 15, "queued", "ticket")
        val sync = sync(host) {
            if (host.now() < NOW + 10) throw MailError("rateLimited")
            host.fake.outbox.remove("staged")
            SyncResult(false, 0)
        }
        val visible = launch { sync.run() }
        advance(14)
        assertEquals(listOf(0L), starts)
        advance(1)
        assertEquals(listOf(0L, 15L), starts)
        assertTrue(host.fake.outbox.isEmpty())
        visible.cancelAndJoin()
    }

    @Test fun windowHandsAPausedSendBackToWorkManagerBeforeItLeaves() = runTest {
        val host = testHost()
        host.fake.retryAfter = NOW + 900
        host.fake.outbox["staged"] = Outbox("home", "staged", "Proof", NOW, "queued", "ticket")
        val sync = sync(host) { throw MailError("rateLimited") }
        val visible = launch { sync.run() }
        runCurrent()
        assertFalse(host.catchUp(false))
        visible.cancelAndJoin()
        assertEquals(listOf(NOW + 900), host.scheduled)
        assertEquals(listOf(0L), starts)
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
    }

    @Test fun aProviderHoldDuringBackgroundSyncKeepsAnEligibleWake() = runTest {
        val host = testHost()
        host.fake.accounts += account
        host.fake.outbox["staged"] = Outbox("home", "staged", "Proof", NOW, "queued", "ticket")
        host.fake.sync = {
            host.fake.retryAfter = NOW + 600
            throw MailError("rateLimited")
        }
        host.catchUp(false)
        assertEquals(listOf(NOW + 600), host.scheduled)
        assertEquals("queued", host.fake.outbox.getValue("staged").state)
    }

    @Test fun reopensWithAScheduledSendAndDrainsTwoAtTheSameDeadline() = runTest {
        val host = testHost()
        val sync = sync(host) {
            host.fake.outbox.values.find { it.accountId == account.id && it.state == "queued" && it.due <= host.now() }
                ?.let { host.fake.outbox -= it.draftId }
            SyncResult(false, 0)
        }
        for (id in listOf("a", "b")) {
            host.fake.outbox[id] = Outbox("home", id, "Proof", NOW + 10, "queued", "ticket-$id")
        }
        host.fake.outbox["unknown"] = Outbox("home", "unknown", "Old", NOW, "uncertain", "ticket-c")
        host.fake.outbox["work"] = Outbox("work", "work", "Other", NOW + 30, "queued", "ticket-d")
        // Nothing called expect in this process. The schedule lives in the mailbox.
        val visible = launch { sync.run() }
        advance(9)
        assertEquals(listOf(0L), starts)
        advance(35)
        assertEquals(listOf(0L, 10L, 15L), starts)
        assertEquals(setOf("unknown", "work"), host.fake.outbox.keys)
        visible.cancelAndJoin()
    }

    @Test fun backgroundWorkMakesOneLongerCallPerMailbox() = runTest {
        val host = testHost()
        host.fake.accounts += listOf(account, account.copy(id = "second", email = "second@example.org"))
        host.fake.sync = { id -> if (id == "home") throw MailError("offline") else SyncResult(more = true, changed = 1) }
        assertTrue(host.catchUp(sample = false))
        assertEquals(listOf("home" to "token", "second" to "token"), host.fake.operations("backgroundSync").map {
            it.getValue("accountId").jsonPrimitive.content to it.getValue("token").jsonPrimitive.content
        })
        assertTrue(host.fake.operations("sync").isEmpty())
    }

    @Test fun everyMessageThatIsDueLeavesInOneBackgroundPass() = runTest {
        val host = testHost()
        host.fake.accounts += listOf(account, account.copy(id = "second", email = "second@example.org"))
        for ((id, wait) in listOf("a" to 0, "b" to 0, "c" to 0, "later" to 600)) host.fake.outbox[id] = Outbox("home", id, id, NOW + wait, "queued", "send-1")
        // Like the engine, one call sends one message.
        host.fake.sync = { id ->
            host.fake.outbox.values.find { it.accountId == id && it.due <= host.now() }?.let { host.fake.outbox -= it.draftId }
            SyncResult(false, 0)
        }
        assertFalse(host.catchUp(sample = false))
        assertEquals(setOf("later"), host.fake.outbox.keys)
        assertEquals(listOf("home", "second"), host.fake.operations("backgroundSync").map { it.getValue("accountId").jsonPrimitive.content })
    }

    @Test fun backgroundWorkAsksAVisibleWindowInstead() = runTest {
        val host = testHost()
        var offline = true
        val sync = sync(host) { if (offline) throw MailError("offline") else SyncResult(false, 0) }
        val visible = launch { sync.run() }
        advance(70)
        assertEquals(listOf(0L, 60L), starts)
        // The network is back long before the window would try again.
        offline = false
        assertFalse(host.catchUp(sample = false))
        advance(1)
        assertEquals(listOf(0L, 60L, 70L), starts)
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
        visible.cancelAndJoin()
        assertFalse(host.catchUp(sample = false))
        assertEquals(1, host.fake.operations("backgroundSync").size)
    }

    @Test fun aWindowLeavingBeforeDeliveryDoesNotConsumeTheWorkersOnlyWake() = runTest {
        val host = testHost()
        val sync = sync(host) { throw MailError("offline") }
        val visible = launch { sync.run() }
        runCurrent()
        val due = Outbox("home", "d1", "Proof", NOW, "queued", "ticket")
        host.fake.outbox[due.draftId] = due
        assertTrue(host.catchUp(sample = false))
        runCurrent()
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
        visible.cancelAndJoin()

        host.fake.sync = { id ->
            assertEquals(account.id, id)
            host.fake.outbox.remove(due.draftId)
            SyncResult(false, 0)
        }
        assertFalse(host.catchUp(sample = false))
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("backgroundSync").size)
    }

    @Test fun aVisibleWindowNeedsARetryOnlyForOutstandingDelivery() = runTest {
        val host = testHost()
        val sync = sync(host)
        val visible = launch { sync.run() }
        runCurrent()
        val due = Outbox("home", "d1", "Proof", NOW, "sending", "ticket")
        host.fake.outbox[due.draftId] = due
        assertTrue(host.catchUp(sample = false))
        host.fake.outbox[due.draftId] = due.copy(state = "uncertain")
        assertFalse(host.catchUp(sample = false))
        host.fake.outbox[due.draftId] = due.copy(state = "queued", due = NOW + 600)
        assertFalse(host.catchUp(sample = false))
        visible.cancelAndJoin()
    }

    @Test fun mixedStoreStopsBeforeTickOrProviderAccess() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.accounts += account
        assertEquals("wrongAccount", runCatching { host.catchUp(false) }.exceptionOrNull()?.code)
        assertTrue(host.fake.operations("tick").isEmpty())
        assertTrue(host.fake.operations("sync").isEmpty())
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
    }

    @Test fun sampleMailNeverSyncs() = runTest {
        val host = testHost()
        host.fake.install()
        val sync = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { sync.run() }
        sync.refresh()
        advance(300)
        assertFalse(sync.refreshing)
        assertTrue(host.fake.operations("sync").isEmpty())
        visible.cancelAndJoin()
    }
}
