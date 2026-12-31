package org.spoke.mail

import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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

    @Test fun outlookAppearsWhileTheFirstMailboxWaitsForSignIn() = runTest {
        checkOutlookRefresh(duringImport = false)
    }

    @Test fun outlookKeepsReceivingWhileAnotherMailboxImportsHistory() = runTest {
        checkOutlookRefresh(duringImport = true)
    }

    @Test fun openingDuringABackgroundSignInStillShowsOutlookMail() = runTest {
        checkOutlookRefresh(duringImport = false, workerFirst = true)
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
