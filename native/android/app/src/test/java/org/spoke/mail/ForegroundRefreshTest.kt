package org.spoke.mail

import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.text.format.DateFormat
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.time.Instant
import java.time.LocalTime
import java.time.ZoneId
import java.util.concurrent.TimeUnit
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities

private fun TestHost.withOutlookSecond(): FakeEngine {
    settings = Settings(sample = false)
    fake.install(sample = false)
    fake.accounts.sortBy { it.id == "work" }
    ledger.microsoft.secrets["work"] = "test-work"
    microsoft.kept += "test-work"
    return fake
}

@OptIn(ExperimentalCoroutinesApi::class)
class ForegroundRefreshTest {
    private val quote = ThreadKey("work", "quote")
    private val renewal = ThreadKey("personal", "renewal")

    private fun TestScope.open(host: TestHost): Mailbox {
        host.fake.install()
        return Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    @Test fun comingBackAfterDoneWaitsForTheShownMailboxButRoutinePollsStayQuiet() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val vm = Mailbox(host, host.engine, host.scope, host.settings, fake.accounts.toList()) {}
        val visible = backgroundScope.launch { vm.foreground() }
        runCurrent()
        assertTrue(vm.page!!.rows.isNotEmpty())
        vm.selectAll()
        vm.act(Target.Selection, Mutation.archive)
        runCurrent()
        assertTrue(vm.page!!.rows.isEmpty())
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())

        val poll = CompletableDeferred<Unit>()
        var polling = false
        host.microsoft.beforeSilent = { polling = true; poll.await() }
        advanceTimeBy(15_000); runCurrent()
        assertTrue(polling)
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        poll.complete(Unit); runCurrent()
        visible.cancelAndJoin()

        val returning = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { returning.await() }
        val back = backgroundScope.launch { vm.foreground() }
        runCurrent()
        assertEquals(InboxEmptyState.Checking, vm.emptyInboxState())
        vm.narrow("personal"); runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        vm.narrow("work"); runCurrent()
        assertEquals(InboxEmptyState.Checking, vm.emptyInboxState())
        returning.complete(Unit); runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())

        // A short trip away can pause without stopping the Activity.
        val resumed = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { resumed.await() }
        advanceTimeBy(6_000)
        vm.sync.resume(); runCurrent()
        assertEquals(InboxEmptyState.Checking, vm.emptyInboxState())
        resumed.complete(Unit); runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        back.cancelAndJoin()
    }

    @Test fun settingsReadsTheSavedServerMailboxTimeWithoutRequiringASuccessfulPull() = runTest {
        val host = testHost()
        val owner = host.atServers()
        val vm = Mailbox(host, host.engine, host.scope, Settings(), listOf(owner)) {}
        runCurrent()
        val saved = NOW - 7200
        host.fake.answers["status"] = Json.parseToJsonElement("""{"failed":0,"localAI":false,"lastSyncedAt":$saved}""")
        vm.show(Place.Settings); runCurrent()
        assertEquals(saved, vm.sync.health.getValue(owner.id).status?.lastSyncedAt)
        for (reply in listOf("""{"failed":0,"localAI":false}""", """{"failed":0,"localAI":false,"lastSyncedAt":null}""")) {
            host.fake.answers["status"] = Json.parseToJsonElement(reply)
            vm.sync.reread(owner.id)
            assertNull(vm.sync.health.getValue(owner.id).status?.lastSyncedAt)
        }
        assertTrue(host.fake.operations("sync").isEmpty())
    }

    /** Hold just the return to the chooser, after the local store has answered. */
    private fun TestScope.holdChooserRead(sync: Sync, account: Account): () -> Unit {
        val pending = mutableListOf<Runnable>()
        val chooser = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) { pending += block }
        }
        val read = backgroundScope.launch(chooser, start = CoroutineStart.UNDISPATCHED) {
            sync.readMissingStatus(account)
        }
        runCurrent()
        assertFalse(read.isCompleted)
        return {
            pending.single().run()
            assertTrue(read.isCompleted && !read.isCancelled)
        }
    }

    @Test fun aLateChooserReadCannotOverwriteANewerInboxCheckOrDeliveryDeadline() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val sync = Sync(host, host.engine, { listOf(office) }) {}
        fake.inboxCheckedAt[office.id] = NOW - 3600
        val release = holdChooserRead(sync, office)
        assertEquals(1, fake.operations("status").size)
        assertNull(sync.health[office.id])
        val queued = Outbox(office.id, "proof", "Proof", NOW + 8, "queued", "one")
        fake.outbox[queued.draftId] = queued
        fake.sync = {
            fake.inboxCheckedAt[it] = NOW
            SyncResult(false, 0, incomplete = true)
        }
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        val latest = sync.health.getValue(office.id)
        assertEquals(NOW, latest.status?.inboxCheckedAt)
        assertEquals(queued.due, latest.status?.nextSendAt)
        assertTrue(latest.incomplete)
        release()
        assertEquals(latest, sync.health[office.id])
        // The chooser, the startup hold check, and the result of the sync.
        assertEquals(3, fake.operations("status").size)
        visible.cancelAndJoin()
    }

    @Test fun aLateChooserReadCannotFollowARemovedOrReplacedAccount() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val sync = Sync(host, host.engine, { fake.accounts }) {}
        fake.inboxCheckedAt[office.id] = NOW - 3600
        val removed = holdChooserRead(sync, office)
        fake.accounts.remove(office)
        removed()
        assertNull(sync.health[office.id])
        fake.accounts += office
        val replaced = holdChooserRead(sync, office)
        fake.accounts.remove(office)
        fake.accounts += office.copy(email = "new@northwind.example")
        replaced()
        assertNull(sync.health[office.id])
        // Reconnecting the same address can recreate the account with identical visible fields.
        fake.accounts.removeAll { it.id == office.id }
        fake.accounts += office
        val reconnected = holdChooserRead(sync, office)
        fake.accounts.replaceAll { if (it === office) office.copy() else it }
        reconnected()
        assertNull(sync.health[office.id])
        sync.readMissingStatus(office)
        assertEquals(3, fake.operations("status").size)
        assertTrue(fake.operations("sync").isEmpty())
    }

    @Test fun theChooserOnlyFillsMissingStatusAndExplicitRereadsStillUpdateIt() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val sync = Sync(host, host.engine, { listOf(office) }) {}
        fake.sync = {
            fake.loseReply += "status"
            throw MailError("offline")
        }
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        assertNull(sync.health.getValue(office.id).status)
        val reads = fake.operations("status").size
        fake.inboxCheckedAt[office.id] = NOW - 60
        sync.readMissingStatus(office)
        assertEquals("offline", sync.health.getValue(office.id).refreshProblem)
        fake.inboxCheckedAt[office.id] = NOW
        sync.readMissingStatus(office)
        assertEquals(NOW - 60, sync.health.getValue(office.id).status?.inboxCheckedAt)
        assertEquals(reads + 1, fake.operations("status").size)
        sync.reread(office.id)
        assertEquals(NOW, sync.health.getValue(office.id).status?.inboxCheckedAt)
        assertEquals(reads + 2, fake.operations("status").size)
        visible.cancelAndJoin()
    }

    @Test fun readerRecoveryRequiresANewUnpausedCheckOfTheSameLoginWithNoPartialPage() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val personal = fake.accounts.single { it.id == "personal" }
        val sync = Sync(host, host.engine, { fake.accounts }) {}
        val gate = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { gate.await() }
        val good = SyncResult(false, 0, incomplete = true)
        fake.sync = { good }
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        val recovered = sync.afterNextCheck(office)
        gate.complete(Unit)
        runCurrent()
        assertFalse(recovered())
        sync.refreshAccount(personal); runCurrent()
        sync.reread(office.id)
        assertFalse(recovered())

        var pages = 0
        fake.sync = {
            if (++pages == 1) Json.decodeFromString<SyncResult>(
                """{"more":true,"changed":0,"incomplete":true,"partial":true}""") else good
        }
        sync.refreshAccount(office); runCurrent()
        assertEquals(2, pages)
        assertFalse(recovered())
        fake.sync = { throw MailError("offline") }
        sync.refreshAccount(office); runCurrent()
        assertFalse(recovered())
        fake.sync = { fake.retryAfter = NOW + 25; good }
        sync.refreshAccount(office); runCurrent()
        assertFalse(sync.canRefresh(office))
        assertFalse(recovered())
        fake.retryAfter = null
        fake.sync = { good }
        advanceTimeBy(25_000); runCurrent()
        sync.refreshAccount(office); runCurrent()
        assertTrue(recovered())
        fake.accounts.replaceAll { if (it === office) office.copy() else it }
        assertFalse(recovered())
        visible.cancelAndJoin()
    }

    @Test fun incompletePassesPickUpChangesToOnlyTheInboxCheck() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val sync = Sync(host, host.engine, { listOf(office) }) {}
        fake.sync = { SyncResult(false, 0, incomplete = true) }
        fun status(checked: Long?) {
            fake.answers["status"] = Json.parseToJsonElement(
                """{"failed":0,"localAI":false,"lastSyncedAt":$NOW,"inboxCheckedAt":$checked}""")
        }
        status(NOW - 3600)
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        val previous = sync.health.getValue(office.id)
        assertTrue(previous.incomplete)
        assertEquals(NOW - 3600, previous.status?.inboxCheckedAt)
        status(NOW - 60)
        sync.refreshAccount(office); runCurrent()
        val updated = sync.health.getValue(office.id)
        assertEquals(previous.copy(status = previous.status!!.copy(inboxCheckedAt = NOW - 60)), updated)
        status(null)
        sync.reread(office.id)
        assertNull(sync.health.getValue(office.id).status?.inboxCheckedAt)
        assertEquals(NOW, sync.health.getValue(office.id).status?.lastSyncedAt)
        visible.cancelAndJoin()
    }

    @Test fun anOutlookPollShowsTheSavedInboxCheckBeforeHistoryFinishes() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val history = CompletableDeferred<Unit>()
        val opening = CompletableDeferred<Unit>()
        host.google.beforeSilent = { opening.await() }
        var pulls = 0
        host.microsoft.beforeSilent = { if (pulls == 2) history.await() }
        fake.sync = { id ->
            assertEquals("work", id)
            fake.inboxCheckedAt[id] = host.now()
            SyncResult(more = ++pulls == 2, changed = 0)
        }
        val sync = Sync(host, host.engine, { fake.accounts }) {}
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        assertEquals(NOW, sync.health.getValue("work").status?.inboxCheckedAt)
        advanceTimeBy(15_000); runCurrent()
        assertEquals(2, pulls)
        assertEquals(NOW + 15, sync.health.getValue("work").status?.inboxCheckedAt)
        assertEquals(setOf("personal"), sync.checkingOnOpen)
        assertTrue(sync.refreshingAccounts.isEmpty())
        history.complete(Unit); runCurrent()
        assertEquals(3, pulls)
        visible.cancelAndJoin()
    }

    @Test fun aMissedProgressReadDoesNotInterruptTheHistoryImport() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        var pages = 0
        fake.sync = {
            pages++
            if (pages == 1) {
                fake.inboxCheckedAt[office.id] = NOW
                fake.loseReply += "status"
            }
            SyncResult(more = pages == 1, changed = 0, incomplete = true)
        }
        val sync = Sync(host, host.engine, { listOf(office) }, showingAccounts = { true }) {}
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        assertEquals(2, pages)
        val health = sync.health.getValue(office.id)
        assertNull(health.problem)
        assertEquals(NOW, health.status?.inboxCheckedAt)
        assertNull(health.status?.lastSyncedAt)
        visible.cancelAndJoin()
    }

    @Test fun providerSearchCannotAdvanceTheLastSyncAndClosingSettingsCannotLeaveRefreshBusy() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val previous = NOW - 900
        fake.lastSyncedAt[office.id] = previous
        val vm = Mailbox(host, host.engine, host.scope, host.settings, fake.accounts.toList()) {}
        vm.choose(office.id)
        vm.openSearch()
        vm.search("proof", 0); runCurrent()
        vm.searchProvider(); runCurrent()
        assertEquals(1, fake.operations("remoteSearch").size)
        vm.show(Place.Settings); runCurrent()
        assertEquals(previous, vm.sync.health.getValue(office.id).status?.lastSyncedAt)
        val gate = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { gate.await() }
        val visible = backgroundScope.launch { vm.foreground() }
        runCurrent()
        vm.sync.refreshAccount(office)
        assertEquals(setOf("work"), vm.sync.refreshingAccounts)
        visible.cancelAndJoin()
        assertTrue(vm.sync.refreshingAccounts.isEmpty())
        assertEquals(previous, vm.sync.health.getValue(office.id).status?.lastSyncedAt)
    }

    @Test fun renewingAServerAccountFromMailKeepsTheAllAccountsSearchAndChecksOnlyThatAccount() = runTest {
        val host = testHost()
        val owner = host.atServers()
        host.atServers(FASTMAIL.copy(email = "other@example.test"))
        host.fake.refused += owner.id
        val vm = Mailbox(host, host.engine, host.scope, Settings(), host.fake.accounts.toList()) {}
        val visible = backgroundScope.launch { vm.foreground() }
        runCurrent()
        assertEquals("appPassword", vm.sync.health.getValue(owner.id).refreshProblem)
        vm.choose(null, Folder.starred)
        vm.openSearch()
        vm.search("invoice", 0)
        vm.connectServers(owner)
        runCurrent()
        val pulls = mutableListOf<String>()
        host.fake.sync = { id -> pulls += id; SyncResult(false, 0) }
        requireNotNull(vm.setup).connect()
        runCurrent()
        assertNull(vm.setup)
        assertEquals(Place.Mail, vm.place)
        assertNull(vm.filter)
        assertEquals(Folder.starred, vm.folder)
        assertTrue(vm.searching)
        assertEquals("invoice", vm.query)
        assertEquals(listOf(owner.id), pulls)
        assertNull(vm.sync.health.getValue(owner.id).refreshProblem)
        visible.cancelAndJoin()
    }

    @Test fun aServerPageFinishingAfterSignInCannotConsumeTheFreshCheck() = runTest {
        val host = testHost()
        val owner = host.atServers()
        var pulls = 0
        host.fake.sync = {
            if (++pulls == 1) throw MailError("unauthorized")
            SyncResult(false, 0)
        }
        lateinit var sync: Sync
        sync = Sync(host, host.engine, { listOf(owner) }) {
            // The old page has returned, but its pass has yet to record the error and retry time.
            if (pulls == 1) sync.refreshAccount(owner, manual = false)
            else assertEquals(setOf(owner.id), sync.refreshingAccounts)
        }
        sync.refreshAccount(owner)
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        assertEquals(2, pulls)
        assertNull(sync.health.getValue(owner.id).refreshProblem)
        assertTrue(sync.refreshingAccounts.isEmpty())
        visible.cancelAndJoin()
    }

    @Test fun refreshingOneAccountJoinsAnActivePullAndRespectsProviderAndImportPauses() = runTest {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val office = fake.accounts.single { it.id == "work" }
        val old = NOW - 600
        fake.lastSyncedAt[office.id] = old
        val gate = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { gate.await() }
        val pulls = mutableListOf<String>()
        fake.sync = { id ->
            pulls += id
            when {
                id != office.id -> SyncResult(false, 0)
                pulls.count { it == office.id } == 1 -> {
                    fake.retryAfter = NOW + 25
                    throw MailError("rateLimited")
                }
                else -> {
                    fake.retryAfter = null
                    SyncResult(more = true, changed = 1, incomplete = true, resumeAt = NOW + 75)
                }
            }
        }
        val sync = Sync(host, host.engine, { fake.accounts }) {}
        val visible = backgroundScope.launch { sync.run() }
        runCurrent()
        sync.refreshAccount(office)
        sync.refreshAccount(office)
        assertEquals(setOf(office.id), sync.refreshingAccounts)
        assertFalse(sync.refreshing)
        gate.complete(Unit); runCurrent()
        assertEquals("rateLimited", sync.health.getValue(office.id).problem)
        assertTrue(sync.refreshingAccounts.isEmpty())
        assertFalse(sync.canRefresh(office))
        sync.refreshAccount(office); runCurrent()
        assertEquals(listOf("personal", "work"), pulls)
        advanceTimeBy(25_000); runCurrent()
        assertTrue(sync.health.getValue(office.id).incomplete)
        assertEquals(old, sync.health.getValue(office.id).status?.lastSyncedAt)
        assertFalse(sync.canRefresh(office))
        sync.refreshAccount(office); runCurrent()
        assertEquals(listOf("personal", "work", "work"), pulls)
        visible.cancelAndJoin()
    }

    @Test fun outlookAppearsWhileTheFirstMailboxWaitsForSignIn() = runTest {
        checkOutlookRefresh(duringImport = false)
    }

    @Test fun outlookKeepsReceivingWhileAnotherMailboxImportsHistory() = runTest {
        checkOutlookRefresh(duringImport = true)
    }

    @Test fun openingDuringABackgroundSignInStillShowsOutlookMail() = runTest {
        checkOutlookRefresh(duringImport = false, workerFirst = true)
    }

    @Test fun reopeningAfterAnOlderDownloadCannotStrandAnOutlookSend() = runTest {
        checkOverlappingWakes(download = true)
    }

    @Test fun reopeningAfterAnOlderSignInCannotStrandAnOutlookSend() = runTest {
        checkOverlappingWakes(download = false)
    }

    @Test fun anEarlyWorkerWakeDoesNotBlockReopeningOrSendFutureMail() = runTest {
        checkOverlappingWakes(download = true, sendDue = false)
    }

    private suspend fun TestScope.checkOverlappingWakes(download: Boolean, sendDue: Boolean = true) {
        val host = object : TestHost(backgroundScope, StandardTestDispatcher(testScheduler), { currentTime / 1000 }) {
            override val networkAvailable = MutableStateFlow(false)
        }
        val fake = host.withOutlookSecond()
        val early = Outbox("work", "first", "Proof", NOW + if (sendDue) 10 else 90, "queued", "one")
        val later = Outbox("personal", "later", "Follow-up", NOW + 600, "queued", "two")
        for (item in listOf(early, later)) fake.outbox[item.draftId] = item
        fake.inboxCheckedAt["work"] = NOW - 600
        val news = fake.thread(quote).last().copy(id = "delivery", threadId = "proof", at = NOW + 10)
        fake.sync = { throw MailError("offline") }
        val vm = Mailbox(host, host.engine, host.scope, host.settings, fake.accounts.toList()) {}
        val initial = backgroundScope.launch { vm.foreground() }
        runCurrent()
        assertEquals(NOW - 600, vm.sync.health.getValue("work").status?.inboxCheckedAt)
        initial.cancelAndJoin()

        // A periodic worker starts before the send is due. Hold either the sign-in or the
        // return from the first mailbox's download, with its refresh slot still occupied.
        val signIn = CompletableDeferred<Unit>()
        val old = object : CoroutineDispatcher() {
            var waiting = false
            var result: Runnable? = null
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                if (waiting) result = block else block.run()
            }
        }
        if (!download) host.google.beforeSilent = { signIn.await() }
        val sent = mutableListOf<Long>()
        fake.sync = { id ->
            if (id == "personal" && old.result == null) old.waiting = download
            if (id == "work") {
                if (host.now() >= early.due && fake.outbox.remove(early.draftId) != null) sent += host.now()
                fake.inboxCheckedAt[id] = host.now()
                if (fake.messages.none { it.id == news.id }) fake.deliver(news)
            }
            SyncResult(false, 1)
        }
        host.networkAvailable.value = true
        val periodic = backgroundScope.launch(old) { host.catchUp(false) }
        runCurrent()
        try {
            assertTrue(periodic.isActive)
            assertEquals(download, old.result != null)
            host.ledger.debts = Cleanup(microsoft = true)
            host.microsoft.kept += "unused"
            advanceTimeBy(10_000)
            val wake = backgroundScope.launch { host.catchUp(false, early.due) }
            runCurrent()
            val visible = backgroundScope.launch { vm.foreground() }
            advanceTimeBy(500); runCurrent()
            assertTrue(periodic.isActive)
            assertEquals(if (sendDue) listOf(early.due) else emptyList(), sent)
            assertEquals(NOW + 10, vm.sync.health.getValue("work").status?.inboxCheckedAt)
            assertTrue(vm.page!!.rows.any { it.key == ThreadKey(news.accountId, news.threadId) })
            assertEquals(if (sendDue) listOf(later) else listOf(early, later), fake.outbox.values.toList())
            assertTrue("unused" in host.microsoft.kept)
            visible.cancelAndJoin()
            wake.cancelAndJoin()
        } finally {
            old.waiting = false
            old.result?.run()
            signIn.complete(Unit)
            runCurrent()
            periodic.cancelAndJoin()
        }
        assertTrue(host.auth.settle(host.engine, onlyIfIdle = true))
        assertEquals(listOf("test-work"), host.microsoft.kept)
    }

    private suspend fun TestScope.checkOutlookRefresh(duringImport: Boolean, workerFirst: Boolean = false) {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val gate = CompletableDeferred<Unit>()
        var waiting = false
        var imported = 0
        host.google.beforeSilent = {
            if (!duringImport || imported > 0) {
                waiting = true
                gate.await()
            }
        }
        val incoming = ThreadKey("work", "proof")
        val news = fake.thread(quote).last().copy(id = "proof", threadId = incoming.threadId, at = NOW + 1)
        var outlook = 0
        fake.sync = { id ->
            if (id == "personal") {
                imported++
                SyncResult(more = duringImport && imported == 1, changed = 0)
            } else {
                outlook++
                if (waiting) fake.deliver(news)
                SyncResult(false, if (waiting) 1 else 0)
            }
        }
        val worker = if (workerFirst) backgroundScope.launch { host.catchUp(false) } else null
        if (workerFirst) {
            runCurrent()
            assertTrue(waiting)
        }
        host.ledger.debts = Cleanup(microsoft = true)
        host.microsoft.kept += "unused"
        val vm = Mailbox(host, host.engine, host.scope, host.settings, fake.accounts.toList()) {}
        runCurrent()
        assertEquals(workerFirst, "unused" in host.microsoft.kept)
        assertFalse(vm.page!!.rows.any { it.key == incoming })
        val visible = backgroundScope.launch { vm.foreground() }
        advanceTimeBy(if (duringImport) 15_500 else 500)
        runCurrent()
        assertTrue(waiting)
        assertFalse(gate.isCompleted)
        assertTrue("Outlook is missing while the first mailbox waits", vm.page!!.rows.any { it.key == incoming })
        assertEquals(if (duringImport) 2 else 1, outlook)
        assertEquals(if (duringImport) 1 else 0, imported)
        visible.cancelAndJoin()
        worker?.cancelAndJoin()
        gate.complete(Unit)
        runCurrent()
        assertEquals(if (duringImport) 1 else 0, imported)
        if (workerFirst) {
            assertTrue(host.auth.settle(host.engine, onlyIfIdle = true))
            assertEquals(listOf("test-work"), host.microsoft.kept)
        }
    }

    @Test fun listRefreshWhilePausedCannotHideAReplyFromTheOpenThread() = runTest {
        val host = testHost()
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.open(quote); runCurrent()
        val version = vm.page!!.version
        val reply = host.fake.thread(quote).last().copy(id = "reply", at = NOW + 1, body = "New details")
        host.fake.deliver(reply)
        vm.afterSync(); runCurrent()
        visible.cancelAndJoin()
        advanceTimeBy(350); runCurrent()
        assertTrue(vm.page!!.version > version)
        assertFalse(vm.messages.any { it.id == reply.id })

        host.fake.calls.clear()
        val resumed = launch { vm.foreground() }
        runCurrent()
        assertEquals(reply.id, vm.messages.last().id)
        advanceTimeBy(5_100); runCurrent()
        assertEquals(1, host.fake.operations("thread").size)
        assertTrue(host.fake.operations("list").isEmpty())
        resumed.cancelAndJoin()
    }

    @Test fun savedSearchBackFindsNewMailAboveTheRestoredInboxRow() = runTest {
        for (origin in listOf(null, "work", "personal")) checkSavedSearchReturn(origin, back = true)
    }

    @Test fun savedSearchBackFindsMailBelowTheOtherAccountsUnchangedFirstRow() = runTest {
        checkSavedSearchReturn(null, back = true, arrival = NOW - 30, openHit = false)
        checkSavedSearchReturn(null, back = true, arrival = NOW - 30)
    }

    @Test fun savedSearchInboxCommandShowsArrivalsFromTheTop() = runTest {
        for (origin in listOf(null, "work", "personal")) checkSavedSearchReturn(origin, back = false)
    }

    @Test fun savedSearchReturnStaysQuietWithoutArrivalsOrAtTheTop() = runTest {
        checkSavedSearchReturn("work", back = true, arrival = null)
        checkSavedSearchReturn(null, back = true, scrolled = false)
    }

    private suspend fun TestScope.checkSavedSearchReturn(origin: String?, back: Boolean, arrival: Long? = NOW,
                                                         scrolled: Boolean = true, openHit: Boolean = true) {
        val host = testHost()
        val fake = host.withOutlookSecond()
        val receiver = origin ?: "work"
        val bookmark = if (receiver == "work") "personal" else "work"
        val mail = fake.messages.first().copy(accountId = receiver, folder = "inbox", unread = true)
        fake.messages.clear()
        repeat(20) { i -> fake.messages += mail.copy(id = "m$i", threadId = "t$i", at = NOW - 60 - i) }
        if (origin == null) fake.messages += mail.copy(accountId = bookmark, id = "first", threadId = "first",
            subject = "Receipt", body = "Print order", at = NOW - 10)
        fake.messages += mail.copy(accountId = bookmark, id = "plan", threadId = "plan", subject = "Plan", folder = "archive")
        host.engine.saveSearch(bookmark, "Plan", "plan")
        val vm = Mailbox(host, host.engine, host.scope, host.settings.copy(markReadOnOpen = false), fake.accounts.toList()) {}
        vm.choose(origin, Folder.inbox)
        val visible = backgroundScope.launch { vm.foreground() }
        advanceTimeBy(500); runCurrent()
        val list = if (scrolled) LazyListState(7, 19) else LazyListState()
        val held = HeldPlace(list)
        // A notice precedes the first section. Neither should be counted as a message.
        fun display(): MailItems {
            val rows = vm.page!!.rows
            val items = MailItems(mapOf("Today" to rows), inbox = !vm.searching)
            held.update(vm.listing, items, 1, vm.takeReturnPosition())
            return items
        }
        val original = display()
        val originalFirst = vm.page!!.rows.first()
        val anchor = vm.page!!.rows[5].key
        vm.openSearch()
        vm.rememberSearchPosition {
            // No layout in this host test, so supply the visible row's key.
            val p = held.position()
            p.copy(key = original.keys.getOrNull(p.index - 1))
        }
        vm.run(vm.searches.single()); runCurrent()
        list.requestScrollToItem(0); display()
        val hit = vm.page!!.rows.single()
        if (openHit) { vm.open(hit); runCurrent() }
        var checked = false
        fake.sync = { id ->
            val incoming = arrival?.takeIf { id == receiver && !checked }
            if (id == receiver) checked = true
            if (incoming != null) fake.deliver(mail.copy(id = "new", threadId = "arrival", at = incoming))
            SyncResult(false, if (incoming != null) 1 else 0)
        }
        advanceTimeBy(if (receiver == "work") 16_000 else 61_000); runCurrent()
        assertTrue(checked)
        assertEquals(hit.key.takeIf { openHit }, vm.opened)
        assertEquals(bookmark, vm.filter)
        assertEquals(listOf(hit.key), vm.page!!.rows.map { it.key })
        if (back) {
            if (openHit) { vm.back(); runCurrent() }
            assertTrue(vm.searching)
            assertEquals(bookmark, vm.filter)
            vm.back()
        } else vm.chooseFolder(Folder.inbox)
        runCurrent(); display()
        assertEquals(origin to Folder.inbox, vm.filter to vm.folder)
        assertFalse(vm.searching)
        assertNull(vm.opened)
        assertTrue(fake.operations("remoteSearch").isEmpty())
        val rows = vm.page!!.rows
        val behind = arrival != null && arrival < originalFirst.at
        if (arrival != null) {
            if (behind) assertEquals(originalFirst, rows.first())
            val arrived = rows[if (behind) 1 else 0]
            assertEquals(ThreadKey(receiver, "arrival"), arrived.key)
            assertTrue(arrived.unread)
        }
        if (back && scrolled) {
            assertEquals(anchor, rows[list.firstVisibleItemIndex - 2].key)
            assertEquals(19, list.firstVisibleItemScrollOffset)
        } else assertEquals(0, list.firstVisibleItemIndex)
        display()
        if (arrival != null && back && scrolled) {
            assertNotNull(held.jumpToNewMail)
            held.jumpToNewMail!!.invoke()
            assertEquals(if (behind) 3 else 1, list.firstVisibleItemIndex)
            assertEquals(0, list.firstVisibleItemScrollOffset)
            display()
        }
        assertNull(held.jumpToNewMail)
        visible.cancelAndJoin()
    }

    @Test fun savedSearchReturnNeverTreatsUndoOrAnotherInboxAsAnArrival() = runTest {
        val vm = open(testHost())
        val held = HeldPlace(LazyListState(2, 10))
        fun display(returning: MailPosition? = null) {
            val rows = vm.page!!.rows
            held.update(vm.listing, MailItems(mapOf("Today" to rows), true), 0, returning)
        }
        display()
        val original = vm.page!!.rows.first()
        vm.act(Target.One(original.key), Mutation.archive); runCurrent()
        display()
        val position = held.position()
        held.update("search", MailItems(emptyMap(), false), 1)
        display(position)
        vm.notice!!.perform(); runCurrent()
        display()
        assertEquals(original.key, vm.page!!.rows.first().key)
        assertNull(held.jumpToNewMail)
        held.update("other inbox", MailItems(mapOf("Today" to listOf(original.copy(at = NOW + 1))), true), 0, position)
        assertNull(held.jumpToNewMail)
    }

    @Test fun switchingAccountsDuringASyncRefreshKeepsOnlyTheNewSearchAndReader() = runTest {
        val host = testHost()
        val vm = open(host)
        // Count only reads caused by navigation and sync, without a read-state edit on open.
        vm.change(vm.settings.copy(markReadOnOpen = false))
        val visible = launch { vm.foreground() }
        vm.choose("work"); vm.openSearch(); vm.open(quote); runCurrent()
        host.fake.calls.clear()
        host.fake.changed(listOf(quote))
        vm.afterSync()
        vm.search("quote", 400)
        advanceTimeBy(310); runCurrent() // The sync refresh is waiting on the old search.
        vm.narrow("personal"); vm.search("renewal", 80)
        advanceTimeBy(100); runCurrent()
        assertNull(vm.opened)
        assertTrue(vm.messages.isEmpty())
        assertEquals(listOf(renewal), vm.page!!.rows.map { it.key })
        vm.open(renewal)
        advanceTimeBy(2_500); runCurrent()
        assertEquals(renewal, vm.opened)
        assertEquals(host.fake.thread(renewal).map { it.id }, vm.messages.map { it.id })
        assertEquals(1, host.fake.operations("thread").size)
        assertEquals(1, host.fake.operations("list").size)
        visible.cancelAndJoin()
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ForegroundRefreshScreenTest {
    @get:Rule val rule = createEmptyComposeRule()

    @Test fun anExpiredOutlookAccountCanSignInFromTheSwitcherWithoutLeavingGmail() = checkSwitcherSignIn()

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun switcherSignInKeepsTheCheckedTimeAndGmailSelectionAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        checkSwitcherSignIn()
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun switcherSignInFitsAtLargeTextInDarkMode() {
        RuntimeEnvironment.setFontScale(2f)
        checkSwitcherSignIn()
    }

    private fun checkSwitcherSignIn() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val zone = ZoneId.systemDefault()
        val checked = Instant.ofEpochSecond(NOW).atZone(zone).minusDays(1).with(LocalTime.of(17, 0)).toEpochSecond()
        fake.inboxCheckedAt["work"] = checked
        fake.lastSyncedAt["work"] = NOW - 60
        var silent = 0
        host.microsoft.beforeSilent = {
            silent++
            if (host.microsoft.asked == null) throw MailError("unauthorized")
        }
        val consent = CompletableDeferred<Unit>()
        host.microsoft.asking = { consent.await(); Grant("work", "test-work") }
        val pulls = mutableListOf<String>()
        fake.sync = { id -> pulls += id; fake.inboxCheckedAt[id] = NOW; SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            lateinit var stamp: String
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.narrow("personal")
                val locale = it.resources.configuration.locales[0]
                val clock = Clock(zone, locale, DateFormat.is24HourFormat(it)) { pattern ->
                    DateFormat.getBestDateTimePattern(locale, pattern)
                }
                stamp = requireNotNull(clock.lastSync(null, NOW, checked))
            }
            rule.waitForIdle()
            pulls.clear()
            val before = silent
            val switcher = rule.onNodeWithContentDescription("Switch account")
            switcher.assert(hasStateDescription("alex@harbor.example")).performClick()
            val sheet = hasAnyAncestor(isDialog())
            val home = rule.onNode(sheet and hasText("alex@harbor.example") and hasClickAction())
            val work = rule.onNode(sheet and hasText("alex@northwind.example") and hasClickAction())
            home.assertIsSelected()
            work.assertIsNotSelected().assert(hasText("Sign-in expired") and hasText(stamp))
            rule.onNode(sheet and hasText(stamp), useUnmergedTree = true).performScrollTo().assertIsDisplayed()
            assertEquals(before, silent)
            assertNull(host.microsoft.asked)
            assertNull(host.google.asked)
            val signIn = rule.onNode(sheet and hasContentDescription("Sign in again to Northwind") and hasClickAction())
            signIn.performScrollTo().assertIsDisplayed().assertIsEnabled()
            signIn.assert(hasText("Sign in to Northwind"))
            val lines = mutableListOf<TextLayoutResult>()
            rule.onNode(sheet and hasText("Sign in to Northwind"), useUnmergedTree = true)
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(lines) }
            val line = lines.single()
            assertEquals(1, line.lineCount)
            assertFalse(line.isLineEllipsized(0))
            assertEquals(line.layoutInput.text.length, line.getLineEnd(0, visibleEnd = true))
            assertTrue(line.getLineLeft(0) >= -0.5f && line.getLineRight(0) <= line.size.width + 0.5f)
            assertTrue(line.getLineBottom(0) <= line.size.height + 0.5f)
            val target = signIn.fetchSemanticsNode().touchBoundsInRoot
            val minimum = with(rule.density) { 48.dp.toPx() } - 1
            assertTrue(target.width >= minimum && target.height >= minimum)
            assertTrue(target.top >= work.fetchSemanticsNode().touchBoundsInRoot.bottom - 1)
            rule.onAllNodes(sheet and hasText("Sign in", substring = true) and hasClickAction()).assertCountEquals(1)
            signIn.performTouchInput { click() }
            rule.waitForIdle()
            assertEquals("alex@northwind.example", host.microsoft.asked)
            assertEquals(before, silent)
            assertEquals("personal", vm.filter)
            activity.onActivity { consent.complete(Unit) }
            rule.waitForIdle()
            assertNull(host.google.asked)
            assertEquals(listOf("work"), pulls)
            assertEquals("personal", vm.filter)
            assertEquals(Folder.inbox, vm.folder)
            switcher.assert(hasStateDescription("alex@harbor.example")).performClick()
            home.assertIsSelected()
            work.assertIsNotSelected().assert(hasText("Sign-in expired").not() and hasText(stamp).not())
            signIn.assertDoesNotExist()
        }
    }

    @Test fun oneAccountKeepsTheShortSignInLabel() = checkShortSignInLabel(single = true)

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun aSharedDomainDoesNotRepeatTheAddressInTheSignInButton() {
        RuntimeEnvironment.setFontScale(2f)
        checkShortSignInLabel(single = false)
    }

    private fun checkShortSignInLabel(single: Boolean) {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        if (single) fake.accounts.removeAll { it.id != "work" }
        else fake.accounts.replaceAll {
            it.copy(email = if (it.id == "work") "alex.print.proofs@northwind.example" else "personal@northwind.example")
        }
        val address = fake.accounts.single { it.id == "work" }.email
        val name = if (single) "Northwind" else address
        host.microsoft.beforeSilent = { throw MailError("unauthorized") }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription(if (single) "Accounts" else "Switch account").performClick()
            val sheet = hasAnyAncestor(isDialog())
            rule.onNode(sheet and hasContentDescription("Sign in again to $name"))
                .performScrollTo().assertIsDisplayed().assertTextEquals("Sign in again")
            rule.onAllNodes(sheet and hasText(address, substring = true), useUnmergedTree = true).assertCountEquals(1)
            assertNull(host.microsoft.asked)
        }
    }

    @Test fun delayedSwitcherActionRejectsARemovedOrReplacedAccount() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val accounts = host.withOutlookSecond().accounts.toMutableList()
        val office = accounts.single { it.id == "work" }
        host.microsoft.beforeSilent = { throw MailError("unauthorized") }
        val vm = Mailbox(host, host.engine, host.scope, host.settings, accounts) {}
        val visible = host.scope.launch { vm.sync.run() }
        try {
            Robolectric.buildActivity(ComponentActivity::class.java).setup().use { owner ->
                val pending = mutableListOf<() -> Unit>()
                owner.get().setContent { AccountChoices(vm) { pending += it } }
                val button = rule.onNodeWithContentDescription("Sign in again to Northwind")
                repeat(3) { button.performClick() }
                rule.runOnIdle {
                    assertEquals(3, pending.size)
                    assertNull(host.microsoft.asked)
                    accounts.remove(office)
                    pending[0]()
                    assertNull(host.microsoft.asked)
                    accounts += office.copy()
                    pending[1]()
                    assertNull(host.microsoft.asked)
                    accounts[accounts.lastIndex] = office
                    pending[2]()
                }
                rule.waitForIdle()
                assertEquals(office.email, host.microsoft.asked)
            }
        } finally { visible.cancel() }
    }

    @Test fun cancelingSwitcherSignInLeavesGmailSelectedAndTheOutlookRowStillNavigates() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        host.microsoft.beforeSilent = { throw MailError("unauthorized") }
        var requests = 0
        host.microsoft.asking = { requests++; throw MailError("cancelled") }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.narrow("personal")
            }
            val switcher = rule.onNodeWithContentDescription("Switch account")
            val sheet = hasAnyAncestor(isDialog())
            val signIn = rule.onNode(sheet and hasContentDescription("Sign in again to Northwind"))
            switcher.performClick()
            signIn.performClick()
            signIn.assertDoesNotExist()
            assertEquals("personal", vm.filter)
            switcher.performClick()
            signIn.assertIsEnabled()
            rule.onNode(sheet and hasText("alex@northwind.example") and hasClickAction()).performTouchInput { click() }
            rule.waitForIdle()
            assertEquals("work", vm.filter)
            assertEquals(1, requests)
            assertTrue(fake.operations("connect").isEmpty())
        }
    }

    @Test fun accountChoosersShowTheLastInboxCheckAndRefreshFailureBeforeSwitching() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val previous = NOW - 86400
        fake.inboxCheckedAt["work"] = previous
        fake.lastSyncedAt["work"] = NOW - 60 // Finishing a history page is not a new Inbox check.
        fake.inboxCheckedAt["personal"] = NOW - 600
        var expired = true
        fake.sync = { id ->
            if (id == "work") {
                if (expired) throw MailError("unauthorized")
                fake.inboxCheckedAt[id] = NOW
            }
            SyncResult(false, 0)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            lateinit var clock: Clock
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.narrow("personal")
                val locale = it.resources.configuration.locales[0]
                clock = Clock(ZoneId.systemDefault(), locale, DateFormat.is24HourFormat(it)) { pattern ->
                    DateFormat.getBestDateTimePattern(locale, pattern)
                }
            }
            fun stamp(at: Long) = requireNotNull(clock.lastSync(null, NOW, at))
            fun calls() = listOf("sync", "backgroundSync", "status").map { fake.operations(it).size }
            rule.waitForIdle()
            val before = calls()
            rule.onNodeWithContentDescription("Switch account").performClick()
            val office = rule.onNode(hasText("Northwind") and hasText("alex@northwind.example") and hasClickAction())
            val home = rule.onNode(hasText("Harbor") and hasText("alex@harbor.example") and hasClickAction())
            office.assertIsDisplayed().assertIsNotSelected().assert(hasText(stamp(previous), substring = true))
                .assert(hasText("Sign-in expired", substring = true))
            home.assertIsSelected().assertTextEquals("Harbor", "alex@harbor.example", stamp(NOW - 600))
            assertEquals(before, calls())
            office.performClick()
            rule.waitForIdle()
            assertEquals("work", vm.filter)
            val afterSwitch = calls()
            rule.onNode(hasText("Inbox") and isHeading() and hasClickAction()).performClick()
            office.assertIsSelected().assert(hasText(stamp(previous), substring = true))
            assertEquals(afterSwitch, calls())
            expired = false
            activity.onActivity { vm.sync.refreshAccount(requireNotNull(vm.account("work"))) }
            office.assertTextEquals("Northwind", "alex@northwind.example", stamp(NOW))
            home.assertIsNotSelected().assertTextEquals("Harbor", "alex@harbor.example", stamp(NOW - 600))
        }
    }

    @Test fun leavingSearchKeepsTheLatestInboxCheckAndTheOtherAccountsRefreshVisible() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.inboxCheckedAt["personal"] = NOW - 7200
        fake.inboxCheckedAt["work"] = NOW - 3600
        val waiting = CompletableDeferred<Unit>()
        val history = CompletableDeferred<Unit>()
        var pulls = 0
        host.microsoft.beforeSilent = { if (pulls == 2) history.await() }
        fake.sync = { id ->
            if (id == "work" && ++pulls == 2) {
                fake.inboxCheckedAt[id] = NOW
                SyncResult(more = true, changed = 0, incomplete = true)
            } else SyncResult(false, 0)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            val sheet = hasAnyAncestor(isDialog())
            val office = rule.onNode(sheet and hasText("alex@northwind.example") and hasClickAction())
            val home = rule.onNode(sheet and hasText("alex@harbor.example") and hasClickAction())
            fun checked() = office.fetchSemanticsNode().config[SemanticsProperties.Text]
                .single { it.text.startsWith("Inbox checked ") }.text
            val switcher = rule.onNodeWithContentDescription("Switch account")
            switcher.performClick()
            office.performClick()
            rule.onNodeWithContentDescription("Search").performClick()
            val scope = rule.onNodeWithContentDescription("Search accounts")
            scope.performClick()
            home.performClick()
            scope.assert(hasStateDescription("alex@harbor.example")).performClick()
            val previous = checked()
            host.google.beforeSilent = { waiting.await() }
            rule.onNodeWithContentDescription("Refresh Harbor").performClick()
            rule.onNodeWithContentDescription("Refresh Northwind").performClick()
            rule.onNodeWithContentDescription("Refreshing Northwind").assertIsNotEnabled()
            home.assertIsSelected()
            val current = checked()
            assertNotEquals(previous, current)
            rule.onNode(sheet and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss))
                .performSemanticsAction(SemanticsActions.Dismiss)
            rule.onNodeWithContentDescription("Close search").performClick()
            switcher.assert(hasStateDescription("alex@northwind.example")).performClick()
            office.assertIsSelected().assert(hasText(current))
            home.assertIsNotSelected().assert(hasText("Refreshing…"))
            activity.onActivity { history.complete(Unit) }
            office.assert(hasText(current)).assert(hasText("Refreshing…").not())
            assertEquals(3, pulls)
            home.assert(hasText("Refreshing…"))
            activity.onActivity { waiting.complete(Unit) }
            home.assert(hasText("Refreshing…").not())
        }
    }

    @Test fun aStalledSignInStillShowsTheSavedCheckWithoutAnotherProviderRequest() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.inboxCheckedAt["work"] = NOW - 86400
        val opening = CompletableDeferred<Unit>()
        var attempts = 0
        host.microsoft.beforeSilent = { attempts++; opening.await() }
        fake.sync = { id ->
            if (id == "work") throw MailError("offline")
            SyncResult(false, 0)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val reads = fake.operations("status").size
            val pulls = fake.operations("sync").size
            rule.onNodeWithContentDescription("Switch account").performClick()
            val office = rule.onNode(hasText("alex@northwind.example") and hasClickAction())
            office.assert(hasText("Inbox checked ", substring = true)).assert(hasText("Offline").not())
                .assert(hasText("Refreshing…"))
            val stamp = office.fetchSemanticsNode().config[SemanticsProperties.Text]
                .single { it.text.startsWith("Inbox checked ") }.text
            assertEquals(reads + 1, fake.operations("status").size)
            assertEquals(pulls, fake.operations("sync").size)
            assertEquals(1, attempts)
            activity.onActivity { opening.complete(Unit) }
            office.assert(hasText("Offline")).assert(hasText(stamp)).assert(hasText("Refreshing…").not())
            assertEquals(1, attempts)
        }
    }

    @Test fun aMissingLocalCheckLeavesTheAccountSelectableWithoutAPhantomWarning() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.accounts.removeAll { it.id != "work" }
        val opening = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { opening.await() }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            fake.loseReply += "status"
            val reads = fake.operations("status").size
            rule.onNodeWithContentDescription("Accounts").performClick()
            val office = rule.onNode(hasAnyAncestor(isDialog()) and hasText("alex@northwind.example") and hasClickAction())
            office.assertIsSelected().assertTextEquals("Northwind", "alex@northwind.example", "Refreshing…")
            assertEquals(reads + 1, fake.operations("status").size)
            assertTrue(fake.operations("sync").isEmpty())
            fake.inboxCheckedAt["work"] = NOW
            activity.onActivity { opening.complete(Unit) }
            office.assert(hasText("Inbox checked ", substring = true)).performClick()
            office.assertDoesNotExist()
        }
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun pickerKeepsSharedAddressesAndWarningsReadableWithoutInventingATime() {
        RuntimeEnvironment.setFontScale(2f)
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val other = "personal@northwind.example"
        fake.accounts.replaceAll { if (it.id == "personal") it.copy(email = other) else it }
        fake.answers["status"] = Json.parseToJsonElement(
            """{"failed":0,"localAI":false,"lastSyncedAt":$NOW,"inboxCheckedAt":${NOW + 60},"outgoingError":"offline"}""")
        fake.sync = { if (it == "work") throw MailError("offline") else SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithContentDescription("Switch account").performClick()
            val office = "alex@northwind.example"
            val inSheet = hasAnyAncestor(isDialog())
            rule.onNode(inSheet and hasText(other) and hasClickAction()).assertTextEquals(other)
            val row = rule.onNode(inSheet and hasText(office) and hasClickAction())
            row.assertTextEquals(office, "Offline")
            rule.onNode(inSheet and hasText("Sign in again")).assertDoesNotExist()
            fake.answers.remove("status")
            fake.inboxCheckedAt["work"] = NOW - 86400
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.sync.refreshAccount(requireNotNull(vm.account("work")))
            }
            val stamp = row.fetchSemanticsNode().config[SemanticsProperties.Text]
                .single { it.text.startsWith("Inbox checked ") }.text
            for (text in listOf(other, office, "Offline", stamp)) {
                val layouts = mutableListOf<TextLayoutResult>()
                rule.onNode(inSheet and hasText(text), useUnmergedTree = true).performScrollTo().assertIsDisplayed()
                    .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
                val layout = layouts.single()
                val last = layout.lineCount - 1
                assertEquals(text.length, layout.getLineEnd(last, visibleEnd = true))
                assertTrue(layout.getLineBottom(last) <= layout.size.height + 0.5f)
                for (line in 0..last) {
                    assertFalse(layout.isLineEllipsized(line))
                    assertTrue(layout.getLineLeft(line) >= -0.5f)
                    assertTrue(layout.getLineRight(line) <= layout.size.width + 0.5f)
                }
            }
        }
    }

    @Test fun demoSwitcherKeepsJustTheSampleNamesAndAddresses() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.fake.install()
        fake.inboxCheckedAt["work"] = NOW
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Switch account").performClick()
            rule.onNode(hasText("alex@northwind.example") and hasClickAction())
                .assertTextEquals("Work", "alex@northwind.example")
            rule.onNode(hasText("alex@harbor.example") and hasClickAction())
                .assertTextEquals("Personal", "alex@harbor.example")
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
            assertTrue(fake.operations("sync").isEmpty())
        }
    }

    @Test fun accountsKeepThePreviousSyncBesideItsWarningAndRefreshOnlyThatMailbox() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.lastSyncedAt["work"] = NOW - 86400
        fake.lastSyncedAt["personal"] = NOW + 60
        val pulls = mutableListOf<String>()
        var offline = true
        fake.sync = { id ->
            pulls += id
            if (id == "work") {
                if (offline) throw MailError("offline")
                fake.lastSyncedAt[id] = NOW
            }
            SyncResult(false, 0)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.show(Place.Settings) }
            val row = rule.onNode(hasText("alex@northwind.example") and hasText("Last synced ", substring = true))
            fun time() = row.fetchSemanticsNode().config[SemanticsProperties.Text].single { it.text.startsWith("Last synced ") }.text
            val previous = time()
            rule.onAllNodesWithText("Last synced ", substring = true).assertCountEquals(1)
            val warning = rule.onNodeWithText(MailError("offline").description)
            warning.performScrollTo().assertIsDisplayed()
            val gate = CompletableDeferred<Unit>()
            host.microsoft.beforeSilent = { gate.await() }
            offline = false
            pulls.clear()
            val refresh = rule.onNodeWithContentDescription("Refresh Northwind")
            refresh.performScrollTo().assertIsEnabled().performClick()
            rule.onNodeWithText("Refreshing…").assertIsNotEnabled()
            assertEquals(previous, time())
            warning.assertExists()
            activity.onActivity { gate.complete(Unit) }
            refresh.assertIsEnabled()
            assertNotEquals(previous, time())
            warning.assertDoesNotExist()
            assertEquals(listOf("work"), pulls)
        }
    }

    @Test fun settingsShowsTheNewInboxCheckWhileTheNextHistoryPageIsStillWaiting() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.lastSyncedAt["personal"] = NOW - 86400
        fake.inboxCheckedAt["personal"] = NOW + 60
        fake.lastSyncedAt["work"] = NOW - 300
        fake.inboxCheckedAt["work"] = NOW - 86400
        val history = CompletableDeferred<Unit>()
        var pulls = 0
        host.microsoft.beforeSilent = { if (pulls == 2) history.await() }
        fake.sync = { id ->
            if (id != "work") SyncResult(false, 0) else when (++pulls) {
                1 -> throw MailError("offline")
                2 -> {
                    fake.inboxCheckedAt[id] = NOW
                    SyncResult(more = true, changed = 0, incomplete = true)
                }
                else -> SyncResult(more = false, changed = 0, incomplete = true)
            }
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.show(Place.Settings) }
            val office = rule.onNode(hasText("alex@northwind.example") and hasText("Inbox checked ", substring = true))
            val home = rule.onNode(hasText("alex@harbor.example") and hasText("Last synced ", substring = true))
            fun status(row: SemanticsNodeInteraction) = row.fetchSemanticsNode().config[SemanticsProperties.Text]
                .single { it.text.startsWith("Inbox checked ") || it.text.startsWith("Last synced ") }.text
            val previous = status(office)
            val fallback = status(home)
            val warning = rule.onNodeWithText(MailError("offline").description)
            warning.assertExists()
            rule.onNodeWithContentDescription("Refresh Northwind").performScrollTo().performClick()
            rule.onNodeWithText("Refreshing…").assertIsNotEnabled()
            assertEquals(2, pulls)
            val checked = status(office)
            assertNotEquals(previous, checked)
            assertEquals(fallback, status(home))
            warning.assertExists()
            activity.onActivity { history.complete(Unit) }
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsEnabled()
            assertEquals(3, pulls)
            assertEquals(checked, status(office))
            warning.assertDoesNotExist()
        }
    }

    @Test fun sampleAccountsHaveNoSyncHistoryOrRefreshAction() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        host.fake.install()
        host.fake.lastSyncedAt["work"] = NOW
        host.fake.inboxCheckedAt["work"] = NOW
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.show(Place.Settings) }
            rule.onNodeWithText("Accounts").assertExists()
            rule.onNodeWithText("Last synced ", substring = true).assertDoesNotExist()
            rule.onNodeWithText("Inbox checked ", substring = true).assertDoesNotExist()
            rule.onNodeWithContentDescription("Refresh Work").assertDoesNotExist()
            rule.onNodeWithContentDescription("Refresh Personal").assertDoesNotExist()
            assertTrue(host.fake.operations("sync").isEmpty())
        }
    }

    private val jump get() = rule.onNode(hasText("New mail") and hasClickAction())

    private fun FakeEngine.longInbox(lastCheck: Long = NOW): Message {
        val sample = thread(ThreadKey("work", "quote")).last().copy(folder = "inbox", unread = true)
        messages.clear()
        messages += (1..32).map { n ->
            sample.copy(id = "cached-$n", threadId = "cached-$n", subject = "Order $n", at = lastCheck - n)
        }
        return sample.copy(id = "proof", threadId = "proof", subject = "Updated print proof",
            body = "The new paper sample arrived.", at = NOW)
    }

    @Test fun pullAndToolbarRefreshCheckNewOutlookMailWhileHistoryIsImporting() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.accounts.removeAll { it.id != "work" }
        val news = fake.longInbox()
        val first = JsonPrimitive(true)
        var waiting = false
        fake.sync = {
            val arrived = waiting && fake.operations("sync").last()["inboxFirst"] == first
            if (arrived) { fake.deliver(news); waiting = false }
            SyncResult(more = true, changed = if (arrived) 1 else 0, incomplete = true)
        }
        ActivityScenario.launch(MainActivity::class.java).use {
            val row = rule.onNode(hasText(news.subject, substring = true) and hasClickAction())
            row.assertDoesNotExist()
            waiting = true
            rule.onNode(hasScrollToIndexAction()).performTouchInput { swipeDown() }
            rule.waitForIdle()
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            row.assertIsDisplayed()
            rule.onNodeWithContentDescription("More").performClick()
            rule.onNodeWithText("Refresh").performClick()
            rule.waitForIdle()
            assertEquals(List(3) { listOf(first, null, null) }.flatten(), fake.operations("sync").map { it["inboxFirst"] })
        }
    }

    @Test fun oneRefreshShowsBothOutlookArrivalsAcrossAnUnchangedPageInTheSelectedInbox() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val first = fake.longInbox(NOW - 3600).copy(at = NOW - 60)
        val last = first.copy(id = "receipt", threadId = "receipt", subject = "Print receipt", at = NOW)
        val other = first.copy(accountId = "personal", id = "trip", threadId = "trip", subject = "Trip plans")
        fake.messages += other
        fake.sync = { id -> SyncResult(false, 0, incomplete = id == "work") }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.narrow("work")
            }
            fun row(mail: Message) = rule.onNode(hasText(mail.subject, substring = true) and hasClickAction())
            fun checkInbox(head: String) {
                rule.waitForIdle()
                assertEquals(Place.Mail, vm.place)
                assertEquals(Folder.inbox, vm.folder)
                assertEquals("work", vm.filter)
                val rows = vm.page!!.rows
                assertEquals(ThreadKey("work", head), rows.first().key)
                assertTrue(rows.all { it.accountId == "work" })
                row(other).assertDoesNotExist()
            }
            checkInbox("cached-1")
            row(first).assertDoesNotExist()
            val before = fake.operations("sync").size
            val start = CompletableDeferred<Unit>()
            val finish = CompletableDeferred<Unit>()
            var pages = 0
            var waiting = false
            host.microsoft.beforeSilent = {
                when (pages) {
                    0 -> start.await() // Let the second account take its turn before the first page returns.
                    2 -> { waiting = true; finish.await() }
                }
            }
            fake.sync = { id ->
                if (id != "work") SyncResult(false, 0) else when (++pages) {
                    1 -> { fake.deliver(first); SyncResult(more = true, changed = 1, incomplete = true) }
                    2 -> SyncResult(more = true, changed = 0, incomplete = true)
                    3 -> { fake.deliver(last); SyncResult(more = false, changed = 1) }
                    else -> error("Unexpected fourth Outlook page")
                }
            }
            rule.onNodeWithContentDescription("More").performClick()
            rule.onNodeWithText("Refresh").performClick()
            activity.onActivity { start.complete(Unit) }
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            checkInbox(first.threadId)
            assertTrue(waiting && vm.sync.refreshing && vm.page!!.incomplete)
            assertEquals(2, pages)
            row(first).assertIsDisplayed()
            row(last).assertDoesNotExist()

            activity.onActivity { finish.complete(Unit) }
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            checkInbox(last.threadId)
            row(last).assertIsDisplayed()
            row(first).assertIsDisplayed()
            assertFalse(vm.sync.refreshing)
            assertFalse(vm.page!!.incomplete)
            assertNull(vm.sync.health.getValue("work").problem)
            val requests = fake.operations("sync").drop(before)
            assertEquals(1, requests.count { it["accountId"] == JsonPrimitive("personal") })
            assertEquals(listOf(JsonPrimitive(true), null, null),
                requests.filter { it["accountId"] == JsonPrimitive("work") }.map { it["inboxFirst"] })
        }
    }

    @Test fun aClearedInboxWaitsForOutlookAndCanRecoverWithoutChangingMailboxes() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val news = fake.thread(ThreadKey("work", "quote")).last().copy(id = "proof", threadId = "proof",
            folder = "inbox", subject = "Updated print proof", at = NOW)
        fake.messages.replaceAll { if (it.folder == "inbox") it.copy(folder = "archive") else it }
        val opening = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { opening.await() }
        fake.sync = { id ->
            if (id != "work") SyncResult(false, 0) else {
                if (host.microsoft.asked == null) throw MailError("offline")
                fake.deliver(news)
                SyncResult(false, 1)
            }
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            fun unconfirmed() {
                rule.onNodeWithText("Inbox clear").assertDoesNotExist()
                rule.onNodeWithText("Go to Done").assertDoesNotExist()
            }
            unconfirmed()
            rule.onNodeWithText("Checking Inbox").assertIsDisplayed()
            activity.onActivity { vm.narrow("work"); opening.complete(Unit) }
            unconfirmed()
            rule.onNodeWithText("No downloaded mail in Inbox").assertIsDisplayed()
            host.microsoft.beforeSilent = { throw MailError("unauthorized") }
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsDisplayed().performClick()
            unconfirmed()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
            rule.onNodeWithText("Open settings").assertDoesNotExist()
            host.microsoft.asking = {
                host.microsoft.beforeSilent = {}
                Grant("work", "test-work")
            }
            rule.onNodeWithContentDescription("Sign in again to Northwind").assertIsDisplayed().performClick()
            rule.onNode(hasText(news.subject, substring = true) and hasClickAction()).assertIsDisplayed()
            assertEquals("alex@northwind.example", host.microsoft.asked)
            assertEquals("work", vm.filter)
            assertEquals(Folder.inbox, vm.folder)
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
        }
    }

    @Test fun aNewEmptyMailboxCanRetryAnOfflinePageWithoutAnAccountError() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.accounts.removeAll { it.id != "work" }
        fake.messages.clear()
        fake.answers["list"] = Json.parseToJsonElement(
            """{"rows":[],"more":false,"incomplete":false,"offline":true,"version":1}""")
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithText("No downloaded mail in Inbox").assertIsDisplayed()
            rule.onNodeWithText("Inbox clear").assertDoesNotExist()
            fake.answers.remove("list")
            rule.onNodeWithText("Refresh").assertIsDisplayed().performClick()
            rule.onNodeWithText("Inbox clear").assertIsDisplayed()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
        }
    }

    @Test fun anEmptyInboxRetriesOnlyTheUnavailableMailboxAndRespectsItsProviderLimit() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.messages.clear()
        val pulls = mutableListOf<String>()
        fake.sync = { id ->
            pulls += id
            if (id != "work") SyncResult(false, 0) else {
                if (pulls.count { it == id } == 1) throw MailError("unavailable")
                fake.retryAfter = NOW + 30
                throw MailError("rateLimited")
            }
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithText("Inbox status unavailable").assertIsDisplayed()
            rule.onAllNodesWithText("Refresh").assertCountEquals(1)
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsDisplayed().performClick()
            rule.onNodeWithText(MailError("rateLimited").description, substring = true).assertIsDisplayed()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
            rule.onNodeWithText("Inbox clear").assertDoesNotExist()
            assertEquals(listOf("work"), pulls.drop(2))
            assertEquals(JsonPrimitive(true), fake.operations("sync").last()["inboxFirst"])
            activity.onActivity { assertNull(ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.filter) }
        }
    }

    @Test fun anEmptyInboxDoesNotOfferSignInOrRefreshWhenMicrosoftIsUnavailable() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        host.withOutlookSecond().messages.clear()
        host.microsoft.available = false
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithText(MailError("unregistered").description, substring = true).assertIsDisplayed()
            for (label in listOf("Refresh", "Sign in again", "Inbox clear", "Go to Done"))
                rule.onNodeWithText(label).assertDoesNotExist()
        }
    }

    @Test fun aStalledInboxCanRefreshAndSignInAgainWithoutLosingTheCachedRow() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val zone = ZoneId.systemDefault()
        val checked = Instant.ofEpochSecond(NOW).atZone(zone).minusDays(1).with(LocalTime.of(17, 0)).toEpochSecond()
        val news = fake.longInbox(checked)
        fake.inboxCheckedAt["work"] = checked
        fake.lastSyncedAt["work"] = NOW - 60 // Imported history more recently than it checked the Inbox.
        val stalled = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { stalled.await() }
        val pulls = mutableListOf<String>()
        fake.sync = { id ->
            pulls += id
            if (id != "work") SyncResult(false, 0) else {
                if (host.microsoft.asked == null) throw MailError("offline")
                fake.inboxCheckedAt[id] = NOW
                fake.deliver(news)
                SyncResult(false, 1)
            }
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            rule.onNode(hasScrollToIndexAction()).performScrollToIndex(12)
            val row = rule.onNode(hasText("Order 12", substring = true) and hasClickAction())
            val top = row.assertIsDisplayed().getUnclippedBoundsInRoot().top
            val refresh = rule.onNodeWithContentDescription("Refresh Northwind")
            refresh.assertDoesNotExist()
            lateinit var stamp: String
            activity.onActivity {
                val locale = it.resources.configuration.locales[0]
                val clock = Clock(zone, locale, DateFormat.is24HourFormat(it)) { pattern ->
                    DateFormat.getBestDateTimePattern(locale, pattern)
                }
                stamp = requireNotNull(clock.lastSync(NOW - 60, NOW, checked))
                stalled.complete(Unit)
            }
            rule.onNodeWithText(stamp).assertIsDisplayed()
            assertEquals(top, row.getUnclippedBoundsInRoot().top)
            pulls.clear()
            host.microsoft.beforeSilent = { throw MailError("unauthorized") }
            refresh.assertIsDisplayed().performClick()
            refresh.assertDoesNotExist()
            rule.onNodeWithText(stamp).assertIsDisplayed()
            rule.onNodeWithText("Sign-in expired", substring = true).assertIsDisplayed()
            val afterSignIn = CompletableDeferred<Unit>()
            host.microsoft.asking = {
                host.microsoft.beforeSilent = { afterSignIn.await() }
                Grant("work", "test-work")
            }
            rule.onNode(hasText("Sign in again") and hasClickAction()).assertIsDisplayed().performClick()
            rule.onNodeWithText("Sign-in expired", substring = true).assertDoesNotExist()
            rule.onNodeWithText("Refreshing…").assertIsDisplayed().assertIsNotEnabled()
            activity.onActivity { afterSignIn.complete(Unit) }
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            rule.waitForIdle()
            assertEquals("alex@northwind.example", host.microsoft.asked)
            assertNull(host.google.asked)
            assertEquals(listOf("work"), pulls)
            activity.onActivity { assertNull(ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.filter) }
            rule.onNodeWithText(stamp).assertDoesNotExist()
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
            rule.onNodeWithText("Refreshing…").assertDoesNotExist()
            assertEquals(top, row.assertIsDisplayed().getUnclippedBoundsInRoot().top)
            jump.assertIsDisplayed().performClick()
            rule.onNode(hasText(news.subject, substring = true) and hasClickAction()).assertIsDisplayed()
        }
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun inboxRecoveryStaysWithTheAffectedMailboxAndOnlyForFailedPulls() {
        RuntimeEnvironment.setFontScale(2f)
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        fake.inboxCheckedAt["work"] = NOW + 60
        fake.sync = { if (it == "work") throw MailError("offline") else SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            val refresh = rule.onNodeWithContentDescription("Refresh Northwind")
            refresh.assertIsDisplayed().performClick()
            rule.onNodeWithText("Northwind: Couldn’t refresh Inbox.").assertIsDisplayed()
            rule.onNodeWithText("Offline.", substring = true).assertDoesNotExist()
            rule.onNodeWithText("Inbox checked ", substring = true).assertDoesNotExist()
            rule.onNodeWithText("Last synced ", substring = true).assertDoesNotExist()
            assertTrue(rule.onNode(hasScrollToIndexAction()).getBoundsInRoot().bottom <= refresh.getBoundsInRoot().top)
            activity.onActivity { vm.narrow("personal") }
            refresh.assertDoesNotExist()
            activity.onActivity { vm.narrow("work") }
            refresh.assertIsDisplayed()
            fake.sync = { SyncResult(false, 0) }
            fake.answers["status"] = Json.parseToJsonElement("""{"failed":0,"localAI":false,"outgoingError":"offline"}""")
            refresh.performClick()
            refresh.assertDoesNotExist()
            assertEquals("offline", vm.sync.health.getValue("work").problem)
        }
    }

    @Test fun newOutlookMailIsReachableWithoutLosingMyPlaceDuringAnOlderImport() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val news = fake.longInbox()
        val firstPage = CompletableDeferred<Unit>()
        val history = CompletableDeferred<Unit>()
        val outlook = CompletableDeferred<Unit>()
        var imported = false
        var importing = false
        host.google.beforeSilent = {
            if (!imported) firstPage.await() else {
                importing = true
                try { history.await() } finally { importing = false }
            }
        }
        host.microsoft.beforeSilent = { outlook.await() }
        fake.sync = { id ->
            if (id == "personal") {
                imported = true
                fake.deliver(news.copy(id = "older", threadId = "older", accountId = id, subject = "Old order", at = NOW - 600))
                SyncResult(more = true, changed = 1, incomplete = true)
            } else {
                fake.deliver(news)
                SyncResult(false, 1)
            }
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            list.performScrollToIndex(12)
            list.performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 30f) }
            val row = rule.onNode(hasText("Order 12", substring = true) and hasClickAction())
            val top = row.assertIsDisplayed().getUnclippedBoundsInRoot().top
            assertTrue(top < list.getBoundsInRoot().top)
            activity.onActivity { firstPage.complete(Unit) }
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            rule.waitForIdle()
            assertTrue(importing)
            jump.assertDoesNotExist()
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                assertEquals(ThreadKey("personal", "older"), vm.page!!.rows.last().key)
                outlook.complete(Unit)
            }
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            rule.waitForIdle()
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                assertEquals(ThreadKey(news.accountId, news.threadId), vm.page!!.rows.first().key)
            }
            assertEquals(top, row.getUnclippedBoundsInRoot().top)
            val arrival = rule.onNode(hasText(news.subject, substring = true) and hasClickAction())
            arrival.assertDoesNotExist()
            val button = jump.assertIsDisplayed().getBoundsInRoot()
            assertTrue(rule.onNodeWithContentDescription("Search").getBoundsInRoot().right <= button.left)
            assertTrue(button.right <= rule.onNodeWithContentDescription("Switch account").getBoundsInRoot().left)
            jump.performClick()
            jump.assertDoesNotExist()
            arrival.assertIsDisplayed().performClick()
            rule.onNodeWithText(news.body, substring = true).assertIsDisplayed()
            assertTrue(importing)
        }
        assertFalse(importing)
    }

    @Test fun newMailInTheSecondAccountJumpsToItsRowWhileTheFirstAccountStaysOnTop() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.fake.install()
        val news = fake.longInbox().copy(accountId = "personal")
        fake.messages.replaceAll { it.copy(at = NOW - (NOW - it.at) * 5) }
        fake.messages += news.copy(id = "prior", threadId = "prior", subject = "Prior proof", at = NOW - 180)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            fun receive(subject: String, age: Long) {
                activity.onActivity {
                    fake.deliver(news.copy(id = subject, threadId = subject, subject = subject, at = NOW - age))
                    ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.reload()
                }
                rule.waitForIdle()
            }
            fun row(subject: String) = rule.onNode(hasText(subject, substring = true) and hasClickAction())
            list.performScrollToIndex(16)
            val reading = row("Order 16").assertIsDisplayed().getUnclippedBoundsInRoot().top
            receive("Below the reader", 91)
            jump.assertDoesNotExist()

            // The new row takes the old index of Order 16, whose key stays at the top of the viewport.
            receive("New proof", 78)
            assertEquals(reading, row("Order 16").getUnclippedBoundsInRoot().top)
            row("New proof").assertIsNotDisplayed()
            jump.assertIsDisplayed()
            list.performScrollToIndex(16)
            row("New proof").assertIsDisplayed()
            jump.assertDoesNotExist()
            list.performScrollToIndex(22)
            jump.assertDoesNotExist()
            receive("Revised proof", 48)
            jump.assertIsDisplayed().performClick()
            row("Revised proof").assertIsDisplayed()
            jump.assertDoesNotExist()
        }
    }

    @Test fun newMailOnResumeClearsOnScrollAndDoesNotFollowFolderChanges() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val reply = fake.longInbox().copy(threadId = "cached-1")
        fake.sync = { SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            val arrival = rule.onNode(hasText(reply.subject, substring = true) and hasClickAction())
            list.performScrollToIndex(12)
            jump.assertDoesNotExist()
            activity.moveToState(Lifecycle.State.CREATED)
            fake.deliver(reply)
            activity.moveToState(Lifecycle.State.RESUMED)
            jump.assertIsDisplayed()
            arrival.assertDoesNotExist()
            list.performScrollToIndex(0)
            arrival.assertIsDisplayed()
            list.performScrollToIndex(12)
            jump.assertDoesNotExist()

            activity.onActivity { fake.deliver(reply.copy(id = "later", threadId = "later", at = NOW + 1)) }
            ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
            jump.assertIsDisplayed()
            rule.onNodeWithContentDescription("Mailboxes").performClick()
            rule.onNodeWithText("Sent").performClick()
            rule.onNode(hasText("Sent") and isHeading()).assertIsDisplayed()
            val inInbox = reply.copy(id = "next", threadId = "next", subject = "Shipping update", at = NOW + 2)
            activity.onActivity { fake.deliver(inInbox) }
            ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
            jump.assertDoesNotExist()
            rule.onNodeWithText(inInbox.subject).assertDoesNotExist()
            rule.onNodeWithContentDescription("Mailboxes").performClick()
            rule.onNodeWithText("Inbox").performClick()
            rule.onNodeWithText(inInbox.subject).assertIsDisplayed()
            list.performScrollToIndex(12)
            jump.assertDoesNotExist()
        }
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun newMailIsReachableJustPastTheHeadingWithLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val news = fake.longInbox()
        fake.sync = { SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            list.performScrollToIndex(1)
            list.performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 30f) }
            val first = rule.onNode(hasText("Order 1") and hasClickAction())
            val top = first.assertIsDisplayed().getUnclippedBoundsInRoot().top
            activity.onActivity { fake.deliver(news) }
            ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
            assertEquals(top, first.getUnclippedBoundsInRoot().top)
            val arrival = rule.onNode(hasText(news.subject, substring = true) and hasClickAction())
            arrival.assertIsNotDisplayed()
            fun checkLabel() {
                val layouts = mutableListOf<TextLayoutResult>()
                rule.onNodeWithText("New mail", useUnmergedTree = true)
                    .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
                val label = layouts.single()
                assertEquals("New mail".length, label.getLineEnd(0, visibleEnd = true))
                assertFalse(label.isLineEllipsized(0))
                assertTrue(label.getLineLeft(0) >= -0.5f)
                assertTrue(label.getLineRight(0) <= label.size.width + 0.5f)
                assertTrue(label.getLineBottom(0) <= label.size.height + 0.5f)
            }
            checkLabel()
            jump.assertIsDisplayed().performClick()
            arrival.assertIsDisplayed()
            jump.assertDoesNotExist()
            rule.onNode(hasText("Unread") and hasClickAction()).performClick().assertIsSelected()
            list.performScrollToIndex(12)
            activity.onActivity { fake.deliver(news.copy(id = "next", threadId = "next", at = NOW + 1)) }
            ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
            checkLabel()
        }
    }

    @Test fun theNewOutlookRowOpensWhileTheFirstSignInIsStillPending() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.withOutlookSecond()
        val gate = CompletableDeferred<Unit>()
        var waiting = false
        host.google.beforeSilent = {
            waiting = true
            try { gate.await() } finally { waiting = false }
        }
        val news = fake.thread(ThreadKey("work", "quote")).last().copy(id = "proof", threadId = "proof",
            subject = "Updated print proof", body = "The new paper sample arrived.", at = NOW)
        fake.sync = { id ->
            assertEquals("work", id)
            assertTrue(waiting)
            fake.deliver(news)
            SyncResult(false, 1)
        }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.waitForIdle()
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            rule.onNode(hasText(news.subject, substring = true) and hasClickAction()).assertIsDisplayed().performClick()
            rule.onNodeWithText(news.body, substring = true).assertIsDisplayed()
            assertTrue(waiting)
        }
        assertFalse(waiting)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class)
class AndroidRefreshTest {
    private val app get() = RuntimeEnvironment.getApplication() as TestApp

    @Test fun launchShowsCachedMailAndRestoresDeliveryBeforeOutlookReturns() {
        val host = app.host
        host.settings = Settings(sample = false)
        val fake = host.fake.install(sample = false)
        host.ledger.microsoft.secrets["work"] = "test-work"
        host.microsoft.kept += "test-work"
        val grant = CompletableDeferred<Unit>()
        var requests = 0
        host.microsoft.beforeSilent = { requests++; grant.await() }
        fake.outbox["later"] = Outbox("work", "later", "Proof", NOW + 300, "queued", "ticket")
        val cached = ThreadKey("work", "quote")
        val incoming = ThreadKey("work", "proof")
        val news = fake.thread(cached).last().copy(id = "proof", threadId = incoming.threadId, at = NOW + 1)
        var pulls = 0
        fake.sync = { id ->
            if (id == "work") pulls++
            val received = id == "work" && pulls == 1
            if (received) fake.deliver(news)
            SyncResult(false, if (received) 1 else 0)
        }

        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            ShadowLooper.idleMainLooper()
            val vm = ViewModelProvider(activity.get(), Shell.Factory)[Shell::class.java].mailbox!!
            assertTrue(vm.page!!.rows.any { it.key == cached })
            assertFalse(vm.page!!.rows.any { it.key == incoming })
            assertTrue(NOW + 300 in host.scheduled)
            assertEquals(1, requests)
            assertEquals(0, pulls)
            grant.complete(Unit)
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            assertTrue(vm.page!!.rows.any { it.key == incoming })
            assertEquals(1, pulls)
            activity.pause().stop()
            ShadowLooper.idleMainLooper()
            assertFalse(vm.visible)
            assertEquals(0, host.engine.windows.subscriptionCount.value)
            activity.restart().start().resume()
            ShadowLooper.idleMainLooper()
            assertTrue(vm.visible)
            assertEquals(2, pulls)
        }
    }

    @Test fun networkValidationIgnoresStaleLossAndUnregistersOnStop() = runTest {
        val manager = shadowOf(requireNotNull(app.getSystemService(ConnectivityManager::class.java)))
        val before = manager.networkCallbacks.toSet()
        val states = mutableListOf<Boolean>()
        val active = launch { app.validatedNetwork().collect { states += it } }
        runCurrent()
        val callback = (manager.networkCallbacks - before).single()
        val wifi = ShadowNetwork.newInstance(41)
        val cellular = ShadowNetwork.newInstance(42)
        val valid = ShadowNetworkCapabilities.newInstance()
        shadowOf(valid).addCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        callback.onAvailable(wifi)
        callback.onCapabilitiesChanged(wifi, ShadowNetworkCapabilities.newInstance())
        runCurrent()
        assertFalse(states.last())
        states.clear()
        callback.onCapabilitiesChanged(wifi, valid)
        callback.onAvailable(cellular)
        callback.onCapabilitiesChanged(cellular, valid)
        callback.onLost(wifi)
        runCurrent()
        assertEquals(listOf(true), states)
        callback.onLost(cellular)
        runCurrent()
        assertEquals(listOf(true, false), states)
        active.cancelAndJoin()
        assertEquals(before, manager.networkCallbacks)
    }
}
