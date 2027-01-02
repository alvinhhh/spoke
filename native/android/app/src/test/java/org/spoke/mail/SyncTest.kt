package org.spoke.mail

import androidx.compose.material3.SnackbarHostState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test
import kotlin.coroutines.CoroutineContext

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

    private fun TestHost.addOutlook() = account.copy(id = "office", provider = Provider.graph,
        email = "office@example.org").also {
        fake.accounts += it
        ledger.microsoft.secrets[it.id] = "test-office"
        microsoft.kept += "test-office"
    }

    private fun TestScope.withNetwork(states: MutableStateFlow<Boolean>) =
        object : TestHost(backgroundScope, StandardTestDispatcher(testScheduler), { currentTime / 1000 }) {
            override val networkAvailable = states
        }

    private fun FakeEngine.priorities(id: String) = operations("sync")
        .filter { it["accountId"] == JsonPrimitive(id) }.map { it["inboxFirst"] }

    @Test fun openingAndPullingDuringAnOutlookImportPrioritizeOnePageEach() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        host.fake.sync = { SyncResult(more = true, changed = 1) }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        advanceTimeBy(5_000)
        runner.refresh(); runner.refresh(); runCurrent()
        advance(Sync.MORE)
        val first = listOf(JsonPrimitive(true), null, null)
        assertEquals(first + first + listOf(null, null, null), host.fake.priorities(office.id))
        assertFalse(runner.refreshing)
        visible.cancelAndJoin()
    }

    @Test fun aTapDuringHistoryStartsOneFreshPassAndDoesNotMarkTheNextHistoryPage() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        var pages = 0
        host.fake.sync = {
            if (++pages == 2) {
                runner.refreshAccount(office)
                runner.refreshAccount(office)
            }
            SyncResult(more = true, changed = 1)
        }
        val visible = launch { runner.run() }
        runCurrent()
        val first = JsonPrimitive(true)
        assertEquals(listOf(first, null, first, null, null), host.fake.priorities(office.id))
        assertTrue(runner.refreshingAccounts.isEmpty())
        visible.cancelAndJoin()
    }

    @Test fun filteredAndAccountRefreshStayWithTheRequestedOutlookLogin() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        val other = office.copy(id = "other", email = "other@example.org")
        host.ledger.microsoft.secrets[other.id] = "test-other"
        host.microsoft.kept += "test-other"
        host.fake.accounts += listOf(other, account)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), host.fake.accounts) {}
        val visible = launch { vm.foreground() }
        runCurrent()
        vm.narrow(office.id)
        val snackbar = SnackbarHostState()
        assertTrue(CommandSession(vm, snackbar).perform(MailCommand.Refresh, vm, snackbar) { fail() })
        runCurrent()
        vm.sync.refreshAccount(other); runCurrent()
        vm.narrow(account.id); vm.refresh(); runCurrent()
        vm.narrow(null); vm.refresh(); runCurrent()
        val first = JsonPrimitive(true)
        assertEquals(listOf(first, first, null, first), host.fake.priorities(office.id))
        assertEquals(listOf(first, null, first, null, first), host.fake.priorities(other.id))
        assertEquals(listOf(null, null, null, null), host.fake.priorities(account.id))
        visible.cancelAndJoin()
    }

    @Test fun providerAndReadHoldsCannotMovePriorityToTheAutomaticRetry() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        host.fake.retryAfter = NOW + 10
        host.fake.sync = {
            if (host.now() < NOW + 30) SyncResult(true, 0, incomplete = true, resumeAt = NOW + 30)
            else SyncResult(false, 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        assertFalse(runner.canRefresh(office))
        runner.refresh(); runner.refreshAccount(office); advance(9)
        assertTrue(host.fake.operations("sync").isEmpty())
        advance(1)
        runner.refresh(); runner.refreshAccount(office); advance(19)
        assertEquals(listOf(null), host.fake.priorities(office.id))
        advance(1)
        runner.refreshAccount(office); runCurrent()
        assertEquals(listOf(null, null, JsonPrimitive(true)), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun deliveryReconnectBackgroundAndOtherProvidersNeverRequestInboxPriority() = runTest {
        val network = MutableStateFlow(false)
        val host = withNetwork(network)
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        runner.expect(office.id, NOW + 2); advance(3)
        network.value = true; runCurrent()
        host.catchUp(sample = false); runCurrent()
        assertEquals(listOf(JsonPrimitive(true), null, null, null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
        host.fake.accounts += account
        host.auth.refresh(host.engine, account, inboxFirst = true)
        host.auth.refresh(host.engine, host.atServers(), inboxFirst = true)
        host.auth.refresh(host.engine, office, background = true, inboxFirst = true)
        host.auth.checkReplies(host.engine, office) { true }
        host.auth.refresh(host.engine, office.copy(email = "old@example.org"), inboxFirst = true)
        assertEquals(1, host.fake.calls.count { "inboxFirst" in it })
    }

    @Test fun aManualCheckInterruptedByReconnectKeepsPriorityForOneRetry() = runTest {
        val network = MutableStateFlow(true)
        val host = withNetwork(network)
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        val pending = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { pending.await() }
        var attempts = 0
        host.fake.sync = {
            if (++attempts == 1) throw MailError("offline")
            SyncResult(more = attempts == 2, changed = 1)
        }
        runner.refresh(); runCurrent()
        network.value = false; runCurrent()
        network.value = true; runCurrent()
        pending.complete(Unit); runCurrent()
        val first = JsonPrimitive(true)
        assertEquals(listOf(first, first, first, null), host.fake.priorities(office.id))
        assertNull(runner.health.getValue(office.id).problem)
        assertFalse(runner.refreshing)
        advance(15)
        assertEquals(listOf(first, first, first, null, null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun reconnectAfterAnOfflineLaunchChecksRecentInboxMail() = runTest {
        checkLateReconnect(launch = true, credentials = false)
    }

    @Test fun reconnectAfterAnOfflineLaunchSignInChecksRecentInboxMail() = runTest {
        checkLateReconnect(launch = true, credentials = true)
    }

    @Test fun reconnectAfterAnOfflineManualRefreshChecksRecentInboxMail() = runTest {
        checkLateReconnect(launch = false, credentials = false)
    }

    @Test fun reconnectAfterAnOfflineManualSignInChecksRecentInboxMail() = runTest {
        checkLateReconnect(launch = false, credentials = true)
    }

    private suspend fun TestScope.checkLateReconnect(launch: Boolean, credentials: Boolean) {
        val network = MutableStateFlow(!launch)
        val host = withNetwork(network)
        val office = host.addOutlook()
        val first = JsonPrimitive(true)
        host.fake.inboxCheckedAt[office.id] = NOW - 5
        host.microsoft.beforeSilent = { if (credentials && !network.value) throw MailError("offline") }
        host.fake.sync = { id ->
            if (!network.value) throw MailError("offline")
            if (host.fake.priorities(id).last() == first) host.fake.inboxCheckedAt[id] = host.now()
            SyncResult(false, 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = backgroundScope.launch { runner.run() }
        runCurrent()
        if (!launch) {
            advance(5)
            network.value = false; runCurrent()
            runner.refresh(); runCurrent()
        }
        // Restore connectivity only after the failing pass has published its final status.
        val failed = runner.health.getValue(office.id)
        assertEquals("offline", failed.refreshProblem)
        assertEquals(host.now() - 5, failed.status?.inboxCheckedAt)
        assertFalse(runner.refreshing)
        val before = buildList {
            if (!launch) add(first) // Successful launch before the manual refresh.
            if (!credentials) add(first) // The offline request reached the engine.
        }
        assertEquals(before, host.fake.priorities(office.id))
        network.value = true; runCurrent()
        assertEquals(before + first, host.fake.priorities(office.id))
        assertEquals(host.now(), runner.health.getValue(office.id).status?.inboxCheckedAt)
        advance(15)
        assertEquals(before + listOf(first, null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun reconnectDoesNotRetryRefusedOutlookCredentialsOrCarryPriorityPastTheFailure() = runTest {
        val network = MutableStateFlow(false)
        val host = withNetwork(network)
        val office = host.addOutlook()
        host.microsoft.beforeSilent = { throw MailError("unauthorized") }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = backgroundScope.launch { runner.run() }
        runCurrent()
        assertEquals("unauthorized", runner.health.getValue(office.id).refreshProblem)
        host.microsoft.beforeSilent = {}
        network.value = true; advance(Sync.IDLE - 1)
        assertTrue(host.fake.operations("sync").isEmpty())
        advance(1)
        assertEquals(listOf(null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun anInterruptedInboxCheckCannotFollowAChangedLoginOrOutliveAHold() = runTest {
        val network = MutableStateFlow(true)
        val host = withNetwork(network)
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        val first = JsonPrimitive(true)
        fun offline(hold: Long? = null) {
            network.value = false; runCurrent()
            host.fake.sync = { host.fake.retryAfter = hold; throw MailError("offline") }
            runner.refresh(); runCurrent()
            host.fake.sync = { SyncResult(false, 0) }
        }
        offline()
        host.fake.accounts[0] = office.copy()
        network.value = true; runCurrent()
        assertEquals(listOf(first, first, null), host.fake.priorities(office.id))
        offline(hold = NOW + 30)
        network.value = true; advance(29)
        assertEquals(listOf(first, first, null, first), host.fake.priorities(office.id))
        advance(1)
        assertEquals(listOf(first, first, null, first, null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun aSecondOfflineFailureReturnsToOrdinaryBackoff() = runTest {
        val network = MutableStateFlow(true)
        val host = withNetwork(network)
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        network.value = false; runCurrent()
        host.fake.sync = { throw MailError("offline") }
        runner.refreshAccount(office); runCurrent()
        network.value = true; runCurrent()
        advance(Sync.IDLE - 1)
        assertEquals(List(3) { JsonPrimitive(true) }, host.fake.priorities(office.id))
        advance(1)
        assertEquals(List(3) { JsonPrimitive(true) } + listOf(null), host.fake.priorities(office.id))
        visible.cancelAndJoin()
    }

    @Test fun outlookRefreshesAtLaunchWhileOpenAndOnReturnWithoutDuplicatingTheLaunch() = runTest {
        val host = testHost()
        host.addOutlook()
        host.fake.sync = { starts += currentTime / 1000; SyncResult(false, 0) }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        var visible = launch { runner.run() }
        runCurrent()
        runner.resume(); runCurrent()
        advance(31)
        assertEquals(listOf(0L, 15L, 30L), starts)
        advance(5)
        runner.resume(); runner.resume(); runCurrent()
        assertEquals(listOf(0L, 15L, 30L, 36L), starts)
        visible.cancelAndJoin()
        advance(20)
        assertEquals(4, starts.size)
        visible = launch { runner.run() }
        runCurrent()
        assertEquals(listOf(0L, 15L, 30L, 36L, 56L), starts)
        assertEquals(listOf(JsonPrimitive(true), null, null, null, null), host.fake.priorities("office"))
        assertNull(host.microsoft.asked)
        visible.cancelAndJoin()
        val another = launch { Sync(host, host.engine, { host.fake.accounts }) {}.run() }
        runCurrent()
        assertEquals(6, starts.size)
        assertNull(host.fake.priorities("office").last())
        another.cancelAndJoin()
    }

    @Test fun queuedImportYieldsToTheNextMailboxAndManualRefreshStartsWithTheSelection() = runTest {
        val host = testHost()
        val other = account.copy(id = "other", email = "other@example.org")
        host.fake.accounts += listOf(account, other)
        val office = host.addOutlook()
        val order = mutableListOf<String>()
        var importing = true
        host.fake.sync = { id ->
            order += id
            SyncResult(more = importing && id == account.id, changed = 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        var selected: String? = null
        val visible = launch { runner.run { selected } }
        runCurrent()
        assertEquals(listOf(account.id, other.id, office.id), order)
        importing = false
        advance(Sync.MORE)
        assertEquals(listOf(account.id, other.id, office.id, account.id), order)
        // The selection is third in the list. It must get one of the first two slots
        // even if both earlier accounts are waiting for the same provider.
        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        order.clear()
        selected = office.id
        runner.refresh(); runCurrent()
        assertEquals(listOf(office.id), order)
        assertTrue(runner.refreshing)
        gate.complete(Unit); runCurrent()
        assertEquals(office.id, order.first())
        assertEquals(listOf(account.id, other.id).sorted(), order.drop(1).sorted())
        assertFalse(runner.refreshing)
        visible.cancelAndJoin()
    }

    @Test fun slowImportPagesCannotKeepTheLastMailboxFromGettingItsFirstTurn() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        host.fake.accounts += account
        host.google.beforeSilent = { awaitCancellation() }
        val office = host.addOutlook()
        for (id in listOf("next", "last")) {
            host.fake.accounts += office.copy(id = id, email = "$id@example.org")
            host.ledger.microsoft.secrets[id] = "test-$id"
            host.microsoft.kept += "test-$id"
        }
        val order = mutableListOf<String>()
        host.fake.sync = { id ->
            order += id
            // The first account's next page is already due before the second page request ends.
            if (order.size <= 3) seconds += Sync.MORE + 1
            SyncResult(more = true, changed = 1)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = backgroundScope.launch { runner.run { office.id } }
        runCurrent()
        assertEquals(listOf(office.id, "next", "last"), order.take(3))
        visible.cancelAndJoin()
    }

    @Test fun sameRouteRetryChecksOverdueOutlookWhileAnotherMailboxImports() = runTest {
        val host = withNetwork(MutableStateFlow(true)) // No validation change when the route starts working again.
        val office = host.addOutlook()
        host.fake.accounts += account
        val due = Outbox(office.id, "due", "Proof", NOW - 5, "queued", "ticket")
        val later = due.copy(draftId = "later", due = NOW + 90, ticket = "later")
        val unknown = due.copy(draftId = "unknown", state = "uncertain", ticket = "unknown")
        for (item in listOf(due, later, unknown)) host.fake.outbox[item.draftId] = item
        val history = CompletableDeferred<Unit>()
        var pages = 0
        host.google.beforeSilent = { if (pages > 0) history.await() }
        var online = false
        host.fake.sync = { id ->
            if (id == account.id) SyncResult(more = ++pages == 1, changed = 0) else {
                starts += host.now() - NOW
                if (!online) throw MailError("offline")
                host.fake.outbox.values.firstOrNull { it.state == "queued" && it.due <= host.now() }
                    ?.let { host.fake.outbox.remove(it.draftId) }
                SyncResult(false, 0)
            }
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = backgroundScope.launch { runner.run() }
        advance(5)
        online = true
        advance(4)
        assertEquals(listOf(0L), starts)
        assertEquals(due, host.fake.outbox[due.draftId])
        advance(1)
        assertEquals(listOf(0L, 10L), starts)
        assertEquals(1, pages)
        assertEquals(setOf(later, unknown), host.fake.outbox.values.toSet())
        assertTrue(host.fake.operations("retry").isEmpty())
        assertNull(runner.health.getValue(office.id).problem)
        history.complete(Unit); runCurrent()
        assertEquals(2, pages)
        visible.cancelAndJoin()
    }

    @Test fun sameRouteReturnAfterOfflineChecksAgainWithoutRestartingTheApp() = runTest {
        checkOfflineReturn(stopped = true)
    }

    @Test fun sameRouteResumeAfterOfflineChecksOnceEvenWhenStillStarted() = runTest {
        checkOfflineReturn(stopped = false)
    }

    private suspend fun TestScope.checkOfflineReturn(stopped: Boolean) {
        // Android's last network snapshot can stay unvalidated even after the route recovers.
        val host = withNetwork(MutableStateFlow(false))
        val office = host.addOutlook()
        host.microsoft.beforeSilent = {
            starts += host.now() - NOW
            if (host.now() < NOW + 25) throw MailError("offline")
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        var visible = backgroundScope.launch { runner.run() }
        advance(11)
        if (stopped) visible.cancelAndJoin()
        advance(9)
        if (stopped) { visible = backgroundScope.launch { runner.run() }; runCurrent() }
        runner.resume(); runCurrent()
        runner.resume(); runCurrent()
        assertEquals(listOf(0L, 10L, 20L), starts)
        advance(9)
        assertEquals(3, starts.size)
        advance(1)
        assertEquals(listOf(0L, 10L, 20L, 30L), starts)
        assertNull(runner.health.getValue(office.id).problem)
        visible.cancelAndJoin()
    }

    @Test fun sameRouteRetryHonorsAProviderHoldSavedDuringTheWait() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        host.microsoft.beforeSilent = {
            starts += host.now() - NOW
            if (starts.size == 1) throw MailError("offline")
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(5)
        host.fake.retryAfter = NOW + 35
        advance(5)
        assertFalse(runner.canRefresh(office))
        runner.refreshAccount(office); runner.resume()
        advance(24)
        assertEquals(listOf(0L), starts)
        advance(1)
        assertEquals(listOf(0L, 35L), starts)
        assertEquals(listOf(null), host.fake.priorities(office.id))
    }

    @Test fun aProviderHoldDefersTheOfflineRecheckWithoutGrantingAnotherOne() = runTest {
        val host = testHost()
        host.addOutlook()
        host.microsoft.beforeSilent = {
            starts += host.now() - NOW
            throw MailError("offline")
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(5)
        host.fake.retryAfter = NOW + 35
        advance(25)
        // A second window extends the hold before the deferred check runs.
        host.fake.retryAfter = NOW + 50
        advance(20)
        assertEquals(listOf(0L, 50L), starts)
        advance(Sync.IDLE)
        assertEquals(listOf(0L, 50L, 60L), starts)
    }

    @Test fun anOfflineRecheckDeferredPastTheMinuteDoesNotRunTwiceOnRelease() = runTest {
        val host = testHost()
        val runner = sync(host) {
            if (starts.size == 1) host.fake.retryAfter = NOW + 75
            throw MailError("offline")
        }
        backgroundScope.launch { runner.run() }
        advance(74)
        assertEquals(listOf(0L), starts)
        advance(60)
        assertEquals(listOf(0L, 75L), starts)
        advance(121)
        assertEquals(listOf(0L, 75L, 135L, 255L), starts)
    }

    @Test fun anOfflineRecheckFinishingAtTheMinuteDoesNotRepeatImmediately() = runTest {
        val host = testHost()
        host.addOutlook()
        val finish = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = {
            starts += host.now() - NOW
            if (starts.size == 2) finish.await()
            throw MailError("offline")
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(60)
        finish.complete(Unit); runCurrent()
        advance(59)
        assertEquals(listOf(0L, 10L), starts)
        advance(1)
        assertEquals(listOf(0L, 10L, 120L), starts)
    }

    @Test fun aForegroundReturnJustBeforeTheOrdinaryRetryKeepsItsDeadline() = runTest {
        val runner = sync(testHost()) { throw MailError("offline") }
        backgroundScope.launch { runner.run() }
        advance(55)
        runner.resume(); runCurrent()
        advance(10)
        assertEquals(listOf(0L, 10L, 55L, 60L), starts)
    }

    @Test fun sameRouteFailedDeliveryKeepsTheUnexpiredReadBudgetDeadline() = runTest {
        val network = MutableStateFlow(true)
        val host = withNetwork(network)
        val office = host.addOutlook()
        host.fake.outbox["due"] = Outbox(office.id, "due", "Proof", NOW + 5, "queued", "ticket")
        host.fake.sync = {
            starts += host.now() - NOW
            when (starts.size) {
                1 -> SyncResult(true, 0, incomplete = true, resumeAt = NOW + 120)
                2 -> throw MailError("offline")
                else -> { host.fake.outbox.clear(); SyncResult(false, 0) }
            }
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(5)
        assertEquals(listOf(0L, 5L), starts)
        assertFalse(runner.canRefresh(office))
        network.value = false; runCurrent()
        network.value = true; runCurrent()
        runner.refresh(); runner.refreshAccount(office); runner.resume()
        advance(114)
        assertEquals(listOf(0L, 5L), starts)
        advance(1)
        assertEquals(listOf(0L, 5L, 120L), starts)
        assertTrue(runner.canRefresh(office))
    }

    @Test fun sameRouteSlowOlderPageWaitsFromFailureWithoutRepeatingInboxPriority() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        val older = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { if (starts.size == 1) older.await() }
        host.fake.sync = {
            starts += host.now() - NOW
            if (starts.size == 2) throw MailError("offline")
            SyncResult(more = starts.size == 1, changed = 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(17)
        assertEquals(listOf(0L), starts)
        older.complete(Unit); runCurrent()
        advance(9)
        assertEquals(listOf(0L, 17L), starts)
        advance(1)
        assertEquals(listOf(0L, 17L, 27L), starts)
        assertEquals(listOf(JsonPrimitive(true), null, null), host.fake.priorities(office.id))
    }

    @Test fun sameRouteOfflineTriesOnceBeforeNormalBackoff() = runTest {
        val runner = sync(testHost()) { throw MailError("offline") }
        backgroundScope.launch { runner.run() }
        advance(1100)
        assertEquals(listOf(0L, 10L, 60L, 180L, 420L, 720L, 1020L), starts)
    }

    @Test fun sameRouteRecoveryAfterTheEarlyRecheckKeepsTheOriginalMinute() = runTest {
        val host = withNetwork(MutableStateFlow(true))
        val office = host.addOutlook()
        val due = Outbox(office.id, "late", "Proof", NOW - 5, "queued", "ticket")
        host.fake.outbox[due.draftId] = due
        var online = false
        host.fake.sync = {
            starts += host.now() - NOW
            if (!online) throw MailError("offline")
            host.fake.outbox.remove(due.draftId)
            SyncResult(false, 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        backgroundScope.launch { runner.run() }
        advance(35)
        online = true
        advance(24)
        assertEquals(listOf(0L, 10L), starts)
        assertEquals(due, host.fake.outbox[due.draftId])
        advance(1)
        assertEquals(listOf(0L, 10L, 60L), starts)
        assertTrue(host.fake.outbox.isEmpty())
        assertTrue(host.fake.operations("retry").isEmpty())
    }

    @Test fun aRealReconnectReplacesTheTimedRecheckAndSuccessResetsIt() = runTest {
        val network = MutableStateFlow(false)
        val host = withNetwork(network)
        val runner = sync(host) {
            if (starts.size == 1 || starts.size == 3) throw MailError("offline")
            SyncResult(false, 0)
        }
        backgroundScope.launch { runner.run() }
        advance(4)
        network.value = true; runCurrent()
        assertEquals(listOf(0L, 4L), starts)
        advance(Sync.IDLE)
        assertEquals(listOf(0L, 4L, 64L), starts)
        advance(10)
        assertEquals(listOf(0L, 4L, 64L, 74L), starts)
    }

    @Test fun aValidatedConnectionRestoresOfflineMailOnceEvenIfTheWindowWasStopped() = runTest {
        val network = MutableStateFlow(false)
        val host = withNetwork(network)
        val runner = sync(host) {
            if (!network.value) throw MailError("offline")
            SyncResult(false, 0)
        }
        var visible = launch { runner.run() }
        advance(3)
        network.value = true; runCurrent()
        assertEquals(listOf(0L, 3L), starts)
        assertNull(runner.health.getValue(account.id).problem)
        assertFalse(runner.refreshing)
        network.value = false; runCurrent()
        runner.refresh(); runCurrent()
        assertEquals("offline", runner.health.getValue(account.id).problem)
        visible.cancelAndJoin()
        assertEquals(0, network.subscriptionCount.value)
        network.value = true
        advance(3)
        visible = launch { runner.run() }
        runCurrent()
        assertEquals(listOf(0L, 3L, 3L, 6L), starts)
        assertNull(runner.health.getValue(account.id).problem)
        visible.cancelAndJoin()
    }

    @Test fun recoveryAndResumeRespectBothProviderAndLocalReadDeadlines() = runTest {
        val network = MutableStateFlow(true)
        val host = withNetwork(network)
        host.addOutlook()
        host.fake.sync = {
            starts += currentTime / 1000
            if (starts.size == 1) {
                host.fake.retryAfter = NOW + 25
                throw MailError("rateLimited")
            }
            host.fake.retryAfter = null
            if (starts.size == 2) SyncResult(true, 1, incomplete = true, resumeAt = NOW + 75)
            else SyncResult(false, 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        var visible = launch { runner.run() }
        advance(10)
        network.value = false; runCurrent()
        network.value = true; runCurrent()
        runner.resume(); runner.refresh(); runCurrent()
        advance(15)
        assertEquals(listOf(0L, 25L), starts)
        advance(10)
        runner.resume(); runCurrent()
        network.value = false; runCurrent()
        network.value = true; runCurrent()
        visible.cancelAndJoin()
        visible = launch { runner.run() }
        advance(40)
        assertEquals(listOf(0L, 25L, 75L), starts)
        visible.cancelAndJoin()
    }

    /** The first request after a provider hold starts offline at 30s. Connectivity returns at 31s. */
    private inner class InterruptedOutlook(private val scope: TestScope) {
        val network = MutableStateFlow(true)
        val host = scope.withNetwork(network)
        val office = host.addOutlook()
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val delivered = mutableListOf<Pair<String, Long>>()

        fun store(ticket: String, due: Long, state: String = "queued") =
            Outbox(office.id, ticket, "Proof", NOW + due, state, ticket).also { host.fake.outbox[it.draftId] = it }

        fun reconnect(failure: Exception = MailError("offline"), beforeResult: () -> Unit = {}) {
            val interrupted = CompletableDeferred<Unit>()
            host.fake.retryAfter = NOW + 30
            host.microsoft.beforeSilent = {
                starts += host.now() - NOW
                // A saved hold prevents even silent sign-in until the deadline.
                if (starts.size == 1) {
                    interrupted.await()
                    throw failure
                }
            }
            host.fake.sync = {
                if (host.now() < requireNotNull(host.fake.retryAfter)) throw MailError("rateLimited")
                host.fake.outbox.values.firstOrNull { it.state == "queued" && it.due <= host.now() }?.let {
                    delivered += it.ticket to (host.now() - NOW)
                    host.fake.outbox.remove(it.draftId)
                }
                SyncResult(false, 0)
            }
            scope.backgroundScope.launch { runner.run() }
            scope.advance(1)
            network.value = false; scope.advance(29)
            assertEquals(listOf(30L), starts)
            scope.advance(1)
            network.value = true; scope.runCurrent()
            beforeResult(); scope.runCurrent()
            interrupted.complete(Unit); scope.runCurrent()
        }
    }

    @Test fun reconnectingDuringTheFirstAttemptAfterAProviderHoldWakesOnlyDueMail() = runTest {
        val mail = InterruptedOutlook(this)
        // Reopened with two stored deadlines and no in-memory send timers.
        mail.store("first", 10)
        mail.store("second", 20)
        val unknown = mail.store("unconfirmed", 0, "uncertain")
        mail.reconnect()
        advance(5)
        assertEquals(listOf("first" to 31L, "second" to 36L), mail.delivered)
        assertEquals(listOf(30L, 31L, 36L), starts)
        assertEquals(listOf(unknown), mail.host.fake.outbox.values.toList())
        assertTrue(mail.host.fake.operations("retry").isEmpty())
    }

    @Test fun reconnectingWithAnEmptyQueueRefreshesOnceAndDoesNotDelayTheNextSend() = runTest {
        val mail = InterruptedOutlook(this)
        mail.reconnect()
        advance(9)
        val queued = mail.store("new", 50)
        mail.runner.expect(mail.office.id, queued.due)
        advance(9)
        assertEquals(queued, mail.host.fake.outbox[queued.draftId])
        assertTrue(mail.delivered.isEmpty())
        advance(2)
        assertEquals(listOf("new" to 50L), mail.delivered)
        assertEquals(listOf(30L, 31L, 46L, 50L), starts)
        assertNull(mail.runner.health.getValue(mail.office.id).problem)
    }

    @Test fun reconnectingAsTheProviderCancelsRefreshesOnceWithoutRetryingUncertainMail() = runTest {
        val mail = InterruptedOutlook(this)
        val unknown = mail.store("unconfirmed", 0, "uncertain")
        mail.reconnect(CancellationException("provider cancelled"))
        advance(14)
        assertEquals(listOf(30L, 31L), starts)
        assertNull(mail.runner.health.getValue(mail.office.id).problem)
        assertEquals(listOf(unknown), mail.host.fake.outbox.values.toList())
        assertTrue(mail.host.fake.operations("retry").isEmpty())
        assertTrue(mail.delivered.isEmpty())
        advance(1)
        assertEquals(listOf(30L, 31L, 46L), starts)
    }

    @Test fun aRenewedProviderHoldStillAppliesAfterReconnecting() = runTest {
        val mail = InterruptedOutlook(this)
        mail.store("queued", 10)
        mail.reconnect { mail.host.fake.retryAfter = NOW + 60 }
        advance(28)
        assertEquals(listOf(30L), starts)
        assertTrue(mail.delivered.isEmpty())
        advance(1)
        assertEquals(listOf(30L, 60L), starts)
        assertEquals(listOf("queued" to 60L), mail.delivered)
    }

    @Test fun aSecondDisconnectPreventsThePendingRetryUntilTheNextConnection() = runTest {
        val mail = InterruptedOutlook(this)
        val queued = mail.store("queued", 10)
        mail.reconnect { mail.network.value = false }
        advance(20)
        assertEquals(listOf(30L), starts)
        assertEquals(queued, mail.host.fake.outbox[queued.draftId])
        mail.network.value = true; runCurrent()
        assertEquals(listOf(30L, 51L), starts)
        assertEquals(listOf("queued" to 51L), mail.delivered)
    }

    @Test fun oneReconnectCannotRepeatASecondFailedPull() = runTest {
        val mail = InterruptedOutlook(this)
        mail.reconnect { mail.host.fake.sync = { throw MailError("offline") } }
        advance(59)
        assertEquals(listOf(30L, 31L), starts)
        assertEquals("offline", mail.runner.health.getValue(mail.office.id).refreshProblem)
        advance(1)
        assertEquals(listOf(30L, 31L, 91L), starts)
    }

    @Test fun aNewWakeDuringDeliveryCannotBeMistakenForTheOldFallback() = runTest {
        val host = testHost()
        val due = NOW + 10
        host.fake.outbox["one"] = Outbox(account.id, "one", "Proof", due, "queued", "one")
        lateinit var runner: Sync
        runner = sync(host) {
            if (host.fake.outbox.isNotEmpty() && host.now() >= due) {
                host.fake.outbox.clear()
                // Retrying a draft also calls expect, but has no queued send in the store.
                runner.expect(account.id, host.now())
            }
            SyncResult(false, 0)
        }
        runner.expect(account.id, due)
        backgroundScope.launch { runner.run() }
        advance(12)
        assertEquals(listOf(0L, 10L, 11L), starts)
    }

    @Test fun theFallbackWakeSurvivesAnOutstandingDeadlineOrAMissingStatus() = runTest {
        val host = testHost()
        val runner = sync(host) {
            when (host.now() - NOW) {
                11L -> host.fake.outbox.remove("one")
                20L -> host.fake.loseReply += "status"
                21L -> host.fake.outbox.remove("two")
            }
            SyncResult(false, 0)
        }
        for ((ticket, due) in listOf("one" to 10L, "two" to 20L)) {
            host.fake.outbox[ticket] = Outbox(account.id, ticket, "Proof", NOW + due, "queued", ticket)
            runner.expect(account.id, NOW + due)
        }
        backgroundScope.launch { runner.run() }
        advance(22)
        assertEquals(listOf(0L, 10L, 11L, 20L, 21L), starts)
        assertTrue(host.fake.outbox.isEmpty())
    }

    @Test fun providerCancellationDoesNotStopOtherMailboxesOrSwallowWindowCancellation() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        host.fake.accounts += account
        host.microsoft.beforeSilent = { throw CancellationException("provider canceled") }
        val order = mutableListOf<String>()
        host.fake.sync = { id -> order += id; SyncResult(false, 0) }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = launch { runner.run() }
        runCurrent()
        assertEquals(listOf(account.id), order)
        assertEquals("cancelled", runner.health.getValue(office.id).problem)
        host.microsoft.beforeSilent = {}
        runner.refresh(); runCurrent()
        assertEquals(listOf(account.id, office.id).sorted(), order.drop(1).sorted())
        assertNull(runner.health.getValue(office.id).problem)
        val waiting = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { waiting.await() }
        runner.refresh(); runCurrent()
        assertTrue(runner.refreshing)
        assertEquals(3, order.count { it == account.id })
        assertEquals(1, order.count { it == office.id })
        visible.cancelAndJoin()
        waiting.complete(Unit)
        advance(120)
        assertFalse(runner.refreshing)
        assertEquals(4, order.size)
    }

    @Test fun aDuplicateDeliveryWaitsBehindItsMailboxWithoutTakingTheOtherSlot() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val third = host.atServers()
        val homeGate = CompletableDeferred<Unit>()
        val officeGate = CompletableDeferred<Unit>()
        var homeStarts = 0
        var officeStarts = 0
        host.google.beforeSilent = { homeStarts++; homeGate.await() }
        host.microsoft.beforeSilent = { officeStarts++; officeGate.await() }
        val queued = Outbox(account.id, "a", "Proof", NOW, "queued", "one")
        host.fake.outbox[queued.draftId] = queued
        val calls = mutableListOf<String>()
        val delivered = mutableListOf<String>()
        host.fake.sync = { id ->
            calls += id
            if (id == account.id) host.fake.outbox.remove(queued.draftId)?.let { delivered += it.ticket }
            SyncResult(false, 0)
        }
        fun refresh(owner: Account, background: Boolean = false) = backgroundScope.launch {
            host.auth.refresh(host.engine, owner, background)
        }
        val first = refresh(account)
        val duplicate = refresh(account, background = true)
        val cancelled = refresh(account)
        val second = refresh(office)
        val last = refresh(third)
        runCurrent()
        assertEquals(1, homeStarts)
        assertEquals(1, officeStarts)
        assertTrue(calls.isEmpty())
        cancelled.cancelAndJoin()
        officeGate.complete(Unit); runCurrent()
        assertEquals(listOf(office.id, third.id), calls)
        assertEquals(1, homeStarts)
        homeGate.complete(Unit); runCurrent()
        assertTrue(listOf(first, duplicate, second, last).all { it.isCompleted && !it.isCancelled })
        assertEquals(2, homeStarts)
        assertEquals(listOf(office.id, third.id, account.id, account.id), calls)
        assertEquals(listOf(queued.ticket), delivered)
        assertEquals(1, host.fake.operations("backgroundSync").size)
    }

    private fun incompleteMessage(owner: Account) = Message(owner.id, "earlier", "thread", from = "lee@example.org",
        senderName = "Lee", to = listOf(owner.email), cc = emptyList(), subject = "Review", body = "", at = NOW,
        unread = true, starred = false, folder = "inbox", labels = listOf("spoke:body-unavailable"),
        attachments = emptyList(), revision = "1")

    @Test fun messageLoadWaitsOnlyForItsOwnMailboxDuringSignIn() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val third = host.atServers()
        host.fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":1}""")
        val homeGate = CompletableDeferred<Unit>()
        val officeGate = CompletableDeferred<Unit>()
        var homeStarts = 0
        host.google.beforeSilent = { homeStarts++; homeGate.await() }
        host.microsoft.beforeSilent = { officeGate.await() }
        val sync = launch { host.auth.refresh(host.engine, account) }
        runCurrent()
        var needed = true
        val same = async { host.auth.loadMessage(host.engine, account, incompleteMessage(account)) { needed } }
        val other = async { host.auth.loadMessage(host.engine, office, incompleteMessage(office)) { true } }
        val thirdSync = launch { host.auth.refresh(host.engine, third) }
        val replies = launch { host.auth.checkReplies(host.engine, office) { true } }
        runCurrent()
        assertEquals(1, homeStarts)
        assertTrue(host.fake.operations("syncStandard").isEmpty())
        officeGate.complete(Unit); runCurrent()
        assertTrue(other.isCompleted && thirdSync.isCompleted)
        assertEquals(SyncResult(false, 1), other.await())
        assertEquals(JsonPrimitive(office.id), host.fake.operations("loadMessage").single()["accountId"])
        assertTrue(sync.isActive && same.isActive && replies.isActive)
        assertTrue(host.fake.operations("checkReplies").isEmpty())

        needed = false
        homeGate.complete(Unit); runCurrent()
        assertNull(same.await())
        assertEquals(1, homeStarts)
        assertEquals(1, host.fake.operations("loadMessage").size)
        assertEquals(1, host.fake.operations("checkReplies").size)
    }

    @Test fun engineMessageLoadUsesTheFreeSlotAndRechecksEligibilityAfterSameMailboxSync() = runTest {
        val io = PausableDispatcher(StandardTestDispatcher(testScheduler))
        val host = TestHost(backgroundScope, io) { currentTime / 1000 }
        val office = host.addOutlook()
        host.fake.accounts += account
        host.fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":1}""")
        io.holdNext = true
        val sync = launch { host.engine.sync(account.id, "fixture") }
        runCurrent()
        var needed = true
        val same = async {
            runCatching { host.engine.loadMessage(account, incompleteMessage(account), "fixture") { needed } }
        }
        val other = async { host.engine.loadMessage(office, incompleteMessage(office), "fixture") }
        val replies = launch { host.engine.checkReplies(office, "fixture") }
        try {
            runCurrent()
            assertTrue(sync.isActive && same.isActive && replies.isActive)
            assertTrue(other.isCompleted)
            assertEquals(SyncResult(false, 1), other.await())
            assertEquals(JsonPrimitive(office.id), host.fake.operations("loadMessage").single()["accountId"])
            assertTrue(host.fake.operations("checkReplies").isEmpty())
        } finally {
            needed = false
            io.resume?.invoke()
            runCurrent()
        }
        assertEquals("conflict", same.await().exceptionOrNull()?.code)
        assertEquals(1, host.fake.operations("loadMessage").size)
        assertEquals(1, host.fake.operations("checkReplies").size)
    }

    @Test fun aWorkerWakeCannotBlockOutlookBehindAStalledForegroundSignIn() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        host.google.beforeSilent = { awaitCancellation() }
        host.fake.sync = { id ->
            assertEquals(office.id, id)
            starts += currentTime / 1000
            SyncResult(false, 0)
        }
        val runner = Sync(host, host.engine, { host.fake.accounts }) {}
        val visible = backgroundScope.launch { runner.run() }
        advance(1)
        val worker = backgroundScope.launch { assertFalse(host.catchUp(false)) }
        advance(16)
        assertEquals(listOf(0L, 1L, 16L), starts)
        assertTrue(worker.isCompleted)
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
        visible.cancelAndJoin()
    }

    @Test fun cancellingAnAccountChangeReleasesTheOtherRefreshSlot() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        host.google.beforeSilent = { awaitCancellation() }
        val slow = backgroundScope.launch { host.auth.refresh(host.engine, account) }
        runCurrent()
        val removal = backgroundScope.launch { host.auth.remove(host.engine, account, discardUnsent = false) }
        runCurrent()
        val waiting = backgroundScope.launch { host.auth.refresh(host.engine, office) }
        runCurrent()
        assertTrue(host.fake.operations("remove").isEmpty())
        assertTrue(host.fake.operations("sync").isEmpty())
        removal.cancelAndJoin()
        runCurrent()
        assertTrue(slow.isActive)
        assertTrue(waiting.isCompleted && !waiting.isCancelled)
        assertEquals(office.id, host.fake.operations("sync").single().getValue("accountId").jsonPrimitive.content)
        assertTrue(account in host.fake.accounts)
        slow.cancelAndJoin()
    }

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
        assertEquals(listOf("work" to 0L, "home" to 0L), calls.take(2))
        // Both due sends must start before the next import page, in either order.
        assertEquals(setOf("work" to 4L, "other" to 4L), calls.subList(2, 4).toSet())
        assertEquals(listOf("home" to 4L, "home" to 8L), calls.drop(4))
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

    @Test fun signInFailuresWaitLongerEachTimeAndReopeningDoesNotHurryThem() = runTest {
        val host = testHost()
        val sync = sync(host) { throw MailError("unauthorized") }
        var visible = launch { sync.run() }
        advance(1100)
        assertEquals(listOf(0L, 60L, 180L, 420L, 720L, 1020L), starts)
        assertEquals("unauthorized", sync.health.getValue("home").problem)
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

    @Test fun aScheduledReplySurvivesClosingItsWindowAndALateWakeInAFreshProcess() = runTest {
        checkLateReplyAfterRestart(uncertain = false)
    }

    @Test fun anotherWakeDoesNotResubmitAnUnconfirmedReplyAfterRestart() = runTest {
        checkLateReplyAfterRestart(uncertain = true)
    }

    private suspend fun TestScope.checkLateReplyAfterRestart(uncertain: Boolean) {
        val host = testHost()
        host.fake.install(sample = false)
        host.ledger.microsoft.secrets["work"] = "test-work"
        host.microsoft.kept += "test-work"
        val window = CoroutineScope(backgroundScope.coroutineContext + SupervisorJob(backgroundScope.coroutineContext.job))
        val vm = Mailbox(host, host.engine, window, Settings(), host.fake.accounts.toList()) {}
        val visible = window.launch { vm.foreground() }
        vm.open(ThreadKey("work", "quote")); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val due = NOW + 300
        requireNotNull(vm.editor).edit { copy(body = "Please use the corrected price.", sendAt = due) }
        vm.send(); runCurrent()
        val item = host.fake.outbox.values.single()
        assertEquals(due, item.due)
        assertTrue(due in host.scheduled)
        window.cancel()
        visible.join()
        assertEquals(0, host.engine.windows.subscriptionCount.value)

        // Restore just the stored records, without any window, timer, or in-memory sync state.
        advance(due - host.now() + 15 * 60)
        val restarted = object : TestHost(backgroundScope, StandardTestDispatcher(testScheduler), { currentTime / 1000 }) {
            override fun elapsed() = 2L
        }
        restarted.fake.accounts += host.fake.accounts
        restarted.fake.outbox.putAll(host.fake.outbox)
        restarted.ledger.microsoft.secrets["work"] = "test-work"
        restarted.microsoft.kept += "test-work"
        assertEquals(15 * 60L, restarted.now() - item.due)
        val attempts = mutableListOf<String>()
        restarted.fake.sync = { id ->
            val pending = restarted.fake.outbox[item.draftId]
            if (id == item.accountId && pending?.state == "queued" && restarted.now() >= pending.due) {
                attempts += pending.ticket
                if (uncertain) {
                    restarted.fake.outbox[pending.draftId] = pending.copy(state = "uncertain")
                    throw MailError("uncertain")
                }
                restarted.fake.outbox.remove(pending.draftId)
            }
            SyncResult(false, 0)
        }
        val retry = restarted.catchUp(false, due)
        if (!uncertain) assertFalse(retry)
        assertEquals(listOf(item.ticket), attempts)
        assertFalse(restarted.catchUp(false, due))
        assertEquals(listOf(item.ticket), attempts)
        // A routine background refresh can still run. No second delivery pass or new queue entry.
        val passes = restarted.fake.operations("sync").map { it.getValue("accountId").jsonPrimitive.content }
        assertEquals(listOf(item.accountId), passes)
        if (uncertain) assertEquals(item.copy(state = "uncertain"), restarted.fake.outbox.values.single())
        else assertTrue(restarted.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("queue").size)
        assertTrue(restarted.scheduled.none { it != null })
        for (op in listOf("queue", "queueAndDone", "rescheduleSend", "retry"))
            assertTrue(op, restarted.fake.operations(op).isEmpty())
    }

    @Test fun aTimedOutMailboxDoesNotStrandItsDeliveryOrBlockOtherBackgroundChecks() = runTest {
        val host = testHost()
        val office = host.addOutlook()
        host.fake.accounts += account
        val item = Outbox(office.id, "a", "Proof", NOW, "queued", "one")
        host.fake.outbox[item.draftId] = item
        host.microsoft.beforeSilent = { withTimeout(100) { awaitCancellation() } }
        val calls = mutableListOf<String>()
        host.fake.sync = { id ->
            calls += id
            if (id == office.id) host.fake.outbox.remove(item.draftId)
            SyncResult(false, 0)
        }
        assertTrue(host.catchUp(false, item.due))
        assertEquals(listOf(account.id), calls)
        assertEquals(item, host.fake.outbox[item.draftId])
        host.microsoft.beforeSilent = {}
        assertFalse(host.catchUp(false, item.due))
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("sync").size)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun reopeningRestoresUniqueEligibleWakesEvenIfTheWindowClosesImmediately() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val item = Outbox(account.id, "a", "Proof", NOW + 90, "queued", "one")
        host.fake.outbox["a"] = item
        host.fake.outbox["b"] = item.copy(accountId = office.id, draftId = "b", ticket = "two")
        host.fake.outbox["c"] = item.copy(draftId = "c", state = "uncertain", due = NOW)
        val window = CoroutineScope(backgroundScope.coroutineContext + SupervisorJob(backgroundScope.coroutineContext.job))
        val vm = Mailbox(host, host.engine, window, Settings(), host.fake.accounts.toList()) {}
        vm.restoreDeliveryWakes()
        window.cancel()
        runCurrent()
        assertEquals(listOf(item.due), host.scheduled)
        assertTrue(host.fake.operations("sync").isEmpty() && host.fake.operations("queue").isEmpty())
    }

    @Test fun aWorkerKeepsItsOwnEarlyWakeAndSchedulesOtherDeadlines() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val item = Outbox(office.id, "a", "Proof", NOW + 60, "queued", "one")
        host.fake.outbox[item.draftId] = item
        host.fake.outbox["b"] = item.copy(accountId = account.id, draftId = "b", due = NOW + 600)
        assertTrue(host.catchUp(false, item.due))
        assertEquals(listOf(NOW + 600), host.scheduled)
        assertTrue(host.fake.operations("sync").isEmpty())
        host.fake.calls.clear()
        val calls = mutableListOf<String>()
        host.fake.sync = { id ->
            calls += id
            if (id == office.id) host.fake.outbox.remove(item.draftId)
            SyncResult(false, 0)
        }
        advance(60)
        assertFalse(host.catchUp(false, item.due))
        assertEquals(office.id, calls.first())
        assertEquals(setOf("b"), host.fake.outbox.keys)
        assertEquals(1, host.fake.operations("sync").size)
    }

    @Test fun aStalledSignInCannotHoldAnotherBackgroundSendAtTheSameDeadline() = runTest {
        checkSimultaneousSends(download = false)
    }

    @Test fun aStalledDownloadCannotHoldAnotherBackgroundSendAtTheSameDeadline() = runTest {
        checkSimultaneousSends(download = true)
    }

    private class PausableDispatcher(private val dispatcher: CoroutineDispatcher) : CoroutineDispatcher() {
        var holdNext = false
        var resume: (() -> Unit)? = null
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holdNext) {
                holdNext = false
                resume = { dispatcher.dispatch(context, block) }
            } else dispatcher.dispatch(context, block)
        }
    }

    private suspend fun TestScope.checkSimultaneousSends(download: Boolean) {
        val io = PausableDispatcher(StandardTestDispatcher(testScheduler))
        val host = TestHost(backgroundScope, io) { currentTime / 1000 }
        host.fake.accounts += account
        val office = host.addOutlook()
        val homeMail = Outbox(account.id, "a", "Proof", NOW, "queued", "one")
        val workMail = homeMail.copy(accountId = office.id, draftId = "b", ticket = "two")
        for (item in listOf(homeMail, workMail)) host.fake.outbox[item.draftId] = item
        val signIn = CompletableDeferred<Unit>()
        var homeSignIns = 0
        host.google.beforeSilent = {
            // Hold the first sign-in or the engine call immediately after it, inside the refresh slot.
            if (++homeSignIns == 1) {
                if (download) io.holdNext = true else signIn.await()
            }
        }
        val sent = mutableListOf<String>()
        host.fake.sync = { id ->
            host.fake.outbox.values.singleOrNull { it.accountId == id }?.let {
                sent += it.ticket
                host.fake.outbox.remove(it.draftId)
            }
            SyncResult(false, 0)
        }
        advance(30)
        val worker = backgroundScope.async { host.catchUp(false, homeMail.due) }
        runCurrent()
        try {
            assertTrue(worker.isActive)
            assertEquals(1, homeSignIns)
            assertEquals(download, io.resume != null)
            assertEquals(listOf(workMail.ticket), sent)
            assertEquals(listOf(homeMail), host.fake.outbox.values.toList())
        } finally {
            signIn.complete(Unit)
            io.resume?.invoke()
            runCurrent()
        }
        assertTrue(worker.isCompleted)
        assertFalse(worker.await())
        assertEquals(listOf(workMail.ticket, homeMail.ticket), sent)
        assertEquals(2, host.fake.operations("sync").size)
        assertEquals(2, host.fake.operations("backgroundSync").size)
        assertTrue(host.fake.outbox.isEmpty())
    }

    @Test fun aFreeWorkerSlotTakesTheNextOverdueMailboxAndKeepsTheProviderRetry() = runTest {
        val host = testHost()
        // Reverse the deadline order in the account list.
        val third = host.atServers()
        val office = host.addOutlook()
        host.fake.accounts += account
        val first = Outbox(account.id, "a", "Proof", NOW - 60, "queued", "one")
        val second = Outbox(office.id, "b", "Follow-up", NOW - 40, "queued", "two")
        val last = Outbox(third.id, "c", "Plans", NOW - 10, "queued", "three")
        for (item in listOf(first, second, last)) host.fake.outbox[item.draftId] = item
        val slow = CompletableDeferred<Unit>()
        val next = CompletableDeferred<Unit>()
        host.google.beforeSilent = { slow.await() }
        host.microsoft.beforeSilent = { next.await() }
        val sent = mutableListOf<String>()
        host.fake.sync = { id ->
            if (id == account.id) {
                host.fake.retryAfter = NOW + 600
                throw MailError("rateLimited")
            }
            host.fake.outbox.values.singleOrNull { it.accountId == id }?.let {
                sent += it.ticket
                host.fake.outbox.remove(it.draftId)
            }
            SyncResult(false, 0)
        }
        fun started() = host.fake.operations("outbox").map { it.getValue("accountId").jsonPrimitive.content }
        val worker = backgroundScope.async { host.catchUp(false, first.due) }
        runCurrent()
        assertEquals(listOf(account.id, office.id), started())
        assertTrue(sent.isEmpty())
        next.complete(Unit); runCurrent()
        assertTrue(worker.isActive)
        assertEquals(listOf(account.id, office.id, third.id), started())
        assertEquals(listOf(second.ticket, last.ticket), sent)
        slow.complete(Unit); runCurrent()
        assertTrue(worker.await())
        assertEquals(listOf(first), host.fake.outbox.values.toList())
        assertEquals(listOf(NOW + 600), host.scheduled)
    }

    @Test fun aLaterDueMailboxCannotDelayAnEarlierSendOnReconnect() = runTest {
        checkOverdueSendOrder(reopen = false)
    }

    @Test fun aSecondScheduleReadRestoresTheEarliestOfThreeDeadlines() = runTest {
        checkOverdueSendOrder(reopen = false, loseSchedule = true)
    }

    @Test fun anEmptyScheduleKeepsOrdinaryBackgroundChecksInOrder() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val waiting = CompletableDeferred<Unit>()
        host.google.beforeSilent = { waiting.await() }
        val worker = backgroundScope.async { host.catchUp(false) }
        runCurrent()
        assertEquals(1, host.fake.operations("deliverySchedule").size)
        assertEquals(1, host.fake.operations("outbox").size)
        assertTrue(host.fake.operations("backgroundSync").isEmpty())
        waiting.complete(Unit)
        assertFalse(worker.await())
        assertEquals(listOf(account.id, office.id), host.fake.operations("backgroundSync").map {
            it.getValue("accountId").jsonPrimitive.content
        })
    }

    @Test fun twoLostScheduleReadsDoNotStrandALateSendBehindAnotherSignIn() = runTest {
        val host = testHost()
        host.fake.accounts += account
        val office = host.addOutlook()
        val due = Outbox(office.id, "proof", "Proof", NOW + 60, "queued", "one")
        val later = due.copy(draftId = "later", ticket = "two", due = NOW + 3600)
        val uncertain = due.copy(draftId = "check", ticket = "three", state = "uncertain")
        for (item in listOf(due, later, uncertain)) host.fake.outbox[item.draftId] = item
        val waiting = CompletableDeferred<Unit>()
        host.google.beforeSilent = { waiting.await(); throw MailError("unauthorized") }
        val sent = mutableListOf<String>()
        host.fake.sync = { id ->
            assertEquals(office.id, id)
            host.fake.outbox.values.firstOrNull {
                it.accountId == id && it.state == "queued" && it.due <= host.now()
            }?.let {
                sent += it.ticket
                host.fake.outbox.remove(it.draftId)
            }
            SyncResult(false, 0)
        }
        // The app remains closed until a network wake fifteen minutes past the deadline.
        advance(960)
        host.fake.lostReplies += "deliverySchedule"
        val wake = backgroundScope.async { host.catchUp(false, due.due) }
        runCurrent()
        assertTrue(wake.isActive)
        assertEquals(listOf(due.ticket), sent)
        assertEquals(2, host.fake.operations("deliverySchedule").size)
        val duplicate = backgroundScope.async { host.catchUp(false, due.due) }
        runCurrent()
        assertEquals(4, host.fake.operations("deliverySchedule").size)
        assertEquals(2, host.fake.operations("backgroundSync").size)
        // The final check for future wakes is a separate read after the workers finish syncing.
        host.fake.lostReplies -= "deliverySchedule"
        waiting.complete(Unit)
        assertFalse(wake.await())
        duplicate.await()
        assertEquals(1, host.fake.operations("sync").size)
        assertEquals(listOf(due.ticket), sent)
        assertEquals(listOf(later, uncertain), host.fake.outbox.values.toList())
        assertEquals(setOf(later.due), host.scheduled.toSet())
    }

    @Test fun reopeningDoesNotPutTwoLaterSendsAheadOfTheOldestDeadline() = runTest {
        checkOverdueSendOrder(reopen = true)
    }

    private suspend fun TestScope.checkOverdueSendOrder(reopen: Boolean, loseSchedule: Boolean = false) {
        val host = testHost()
        host.fake.accounts += account
        val other = account.copy(id = "other", email = "other@example.org")
        host.fake.accounts += other
        val office = host.addOutlook()
        val early = Outbox(office.id, "first", "Proof", NOW + 10, "queued", "one")
        val later = Outbox(account.id, "second", "Follow-up", NOW + 60, "queued", "two")
        val last = Outbox(other.id, "third", "Plans", NOW + 80, "queued", "three")
        for (item in listOf(early, later, last)) host.fake.outbox[item.draftId] = item
        advance(90)
        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        val sent = mutableListOf<String>()
        host.fake.sync = { id ->
            host.fake.outbox.values.firstOrNull { it.accountId == id && it.due <= host.now() }?.let {
                sent += it.ticket
                host.fake.outbox.remove(it.draftId)
            }
            SyncResult(false, 0)
        }
        if (loseSchedule) host.fake.loseReply += "deliverySchedule"
        val job = backgroundScope.launch {
            if (reopen) Sync(host, host.engine, { host.fake.accounts }) {}.run { other.id }
            else host.catchUp(false, later.due)
        }
        runCurrent()
        assertEquals(listOf("one"), sent)
        if (loseSchedule) assertEquals(2, host.fake.operations("deliverySchedule").size)
        gate.complete(Unit); runCurrent()
        if (reopen) job.cancelAndJoin() else assertTrue(job.isCompleted)
        assertEquals(3, sent.size)
        assertEquals(setOf("one", "two", "three"), sent.toSet())
        assertTrue(host.fake.outbox.isEmpty())
    }

    @Test fun aDeadlineCrossedDuringAnotherMailboxesPullRequiresAFollowUpWake() = runTest {
        var seconds = 0L
        val host = TestHost(backgroundScope, StandardTestDispatcher(testScheduler)) { seconds }
        host.fake.accounts += account
        val office = host.addOutlook()
        val item = Outbox(account.id, "a", "Proof", NOW + 4, "queued", "one")
        host.fake.outbox[item.draftId] = item
        host.fake.sync = { id ->
            if (id == office.id) seconds += 6
            if (id == account.id && host.now() >= item.due) host.fake.outbox.remove(item.draftId)
            SyncResult(false, 0)
        }
        assertTrue(host.catchUp(false))
        assertEquals(item, host.fake.outbox[item.draftId])
        assertFalse(host.catchUp(false))
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("sync").size)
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
        advance(55)
        assertEquals(listOf(0L, 10L), starts)
        // The worker wakes the window just before its ordinary retry.
        offline = false
        assertFalse(host.catchUp(sample = false))
        advance(6)
        assertEquals(listOf(0L, 10L, 55L), starts)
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
