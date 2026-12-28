package org.spoke.mail

import android.app.Application
import android.content.Intent
import android.os.Bundle
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.ViewModelProvider
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class)
class ReminderTapTest {
    private val app get() = RuntimeEnvironment.getApplication() as TestApp
    private val fake get() = app.host.fake
    private val id = "a".repeat(32)
    private val tag = "spoke.follow-up.sample.$id"
    private val due = AlertMailbox("work", true, id, "b".repeat(32), notify = false)

    private fun alerts(vararg rows: AlertMailbox) {
        fake.answers["reminderAlerts"] = Json.encodeToJsonElement(AlertList(rows.toList()))
    }

    private fun tap(value: String = tag) = Intent(shadowOf(ReminderTap.pending(app, value)).savedIntent)
    private fun MainActivity.shell() = ViewModelProvider(this, Shell.Factory)[Shell::class.java]

    @Test fun separateImmutableIntentsUseOnlyThePrivateAliasAndOpaqueTag() {
        val first = ReminderTap.pending(app, tag)
        val second = ReminderTap.pending(app, "spoke.follow-up.sample." + "c".repeat(32))
        assertTrue(first.isImmutable)
        assertNotEquals(first, second)
        val intent = shadowOf(first).savedIntent
        assertEquals(tag, intent.action)
        assertNull(intent.extras)
        assertNull(intent.data)
        assertTrue(intent.flags and Intent.FLAG_ACTIVITY_SINGLE_TOP != 0)
        assertEquals(0, intent.flags and Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val info = app.packageManager.getActivityInfo(requireNotNull(intent.component), 0)
        assertFalse(info.exported)
        assertEquals(MainActivity::class.java.name, info.targetActivity)
        assertNull(ReminderTap.read(app, Intent(intent).setAction("spoke.follow-up.sample.work")))
        assertNull(ReminderTap.read(app, Intent(intent).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)))
    }

    @Test fun coldStartScopesTheFirstListToTheAcknowledgedAlert() {
        fake.install(sample = false)
        app.host.settings = Settings(sample = false)
        alerts(due)
        fake.followUps[ThreadKey("work", "quote")] = listOf(FollowUp("one", "1", NOW))
        fake.followUps[ThreadKey("personal", "weekend")] = listOf(FollowUp("two", "1", NOW))
        Robolectric.buildActivity(MainActivity::class.java, tap("spoke.follow-up.live.$id")).setup().use {
            ShadowLooper.idleMainLooper()
            val vm = it.get().shell().mailbox!!
            assertEquals(Folder.reminders, vm.folder)
            assertEquals("work", vm.filter)
            assertEquals(listOf(ThreadKey("work", "quote")), vm.page!!.rows.map { row -> row.key })
            val first = fake.operations("list").first()
            assertEquals(JsonPrimitive("work"), first["accountId"])
            assertEquals(JsonPrimitive("followUps"), first["view"])
            vm.back()
            it.recreate()
            assertEquals(Folder.inbox, it.get().shell().mailbox!!.folder)
        }
    }

    @Test fun warmTapReusesTheWindowAndRejectsForgedLauncherIntents() {
        fake.install()
        alerts(due)
        val forged = tap().setClass(app, MainActivity::class.java).putExtra("reminder", tag).putExtra("accountId", "personal")
        Robolectric.buildActivity(MainActivity::class.java, forged).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            assertEquals(Folder.inbox, vm.folder)
            vm.open(ThreadKey("personal", "weekend"))
            activity.newIntent(forged)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            assertNotNull(vm.opened)
            activity.newIntent(tap())
            ShadowLooper.idleMainLooper()
            assertSame(vm, activity.get().shell().mailbox)
            assertEquals(Folder.reminders, vm.folder)
            assertEquals("work", vm.filter)
            assertNull(vm.opened)
        }
    }

    @Test fun replacedColdAlertRequiresAnExplicitChoiceToOpenMail() {
        fake.install()
        alerts(due.copy(id = "c".repeat(32)))
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup().use {
            val shell = it.get().shell()
            assertTrue(shell.reminderUnavailable)
            assertNull(shell.mailbox)
            assertTrue(fake.operations("list").isEmpty())
            shell.open()
            assertFalse(shell.reminderUnavailable)
            assertEquals(Folder.inbox, shell.mailbox!!.folder)
        }
    }

    @Test fun freshShellRestoresTheUnavailableScreenWithoutReplayingTheLaunchTap() {
        fake.install()
        alerts()
        val state = Bundle()
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup().use {
            assertTrue(it.get().shell().reminderUnavailable)
            it.pause().stop().saveInstanceState(state)
        }
        alerts(due)
        val opened = Bundle()
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup(state).use {
            val shell = it.get().shell()
            assertTrue(shell.reminderUnavailable)
            assertNull(shell.mailbox)
            assertTrue(fake.operations("list").isEmpty())
            shell.open()
            assertEquals(Folder.inbox, shell.mailbox!!.folder)
            it.pause().stop().saveInstanceState(opened)
        }
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup(opened).use {
            assertEquals(Folder.inbox, it.get().shell().mailbox!!.folder)
            assertEquals(1, fake.operations("reminderAlerts").size)
        }
    }

    // Scheduling follows account discovery. Hold the ensuing alert lookup across state saving.
    internal class LookupApp private constructor(
        private val gate: Gate,
        private val host: TestHost = TestHost(CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate), gate) { 0 },
    ) : Application(), Host by host {
        constructor() : this(Gate())
        internal val fake get() = host.fake
        override fun schedule(sample: Boolean, due: Long?) { gate.holdNext = true }
        fun release() = gate.release()
    }

    @Config(application = LookupApp::class)
    @Test fun freshShellRequiresAChoiceWhenTheColdLookupWasSuspendedAtSave() {
        val application = RuntimeEnvironment.getApplication() as LookupApp
        val engine = application.fake
        engine.install()
        engine.answers["reminderAlerts"] = Json.encodeToJsonElement(AlertList(listOf(due)))
        val intent = shadowOf(ReminderTap.pending(application, tag)).savedIntent
        val state = Bundle()
        Robolectric.buildActivity(MainActivity::class.java, Intent(intent)).setup().use {
            val shell = it.get().shell()
            assertNull(shell.mailbox)
            assertFalse(shell.reminderUnavailable)
            it.pause().stop().saveInstanceState(state)
        }
        application.release()
        Robolectric.buildActivity(MainActivity::class.java, Intent(intent)).setup(state).use {
            val shell = it.get().shell()
            assertTrue(shell.reminderUnavailable)
            assertNull(shell.mailbox)
            assertEquals(1, engine.operations("accounts").size)
            assertTrue(engine.operations("reminderAlerts").isEmpty())
            assertTrue(engine.operations("list").isEmpty())
        }
    }

    @Test fun oldSampleNotificationCannotSelectAConnectedMailbox() {
        fake.install(sample = false)
        app.host.settings = Settings()
        alerts(due)
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup().use {
            val shell = it.get().shell()
            assertTrue(shell.reminderUnavailable)
            assertNull(shell.mailbox)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            assertTrue(fake.operations("list").isEmpty())
            shell.open()
            assertFalse(shell.mailbox!!.sample)
            assertEquals(Folder.inbox, shell.mailbox!!.folder)
            assertTrue(fake.operations("sample").isEmpty())
        }
    }

    @Test fun liveTapInSampleModeDoesNotExposeTheCombinedInboxOrSwitchStores() {
        fake.install()
        alerts(due)
        Robolectric.buildActivity(MainActivity::class.java, tap("spoke.follow-up.live.$id")).setup().use {
            val shell = it.get().shell()
            assertTrue(app.host.settings.sample)
            assertTrue(shell.reminderUnavailable)
            assertNull(shell.mailbox)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            assertTrue(fake.operations("list").isEmpty())
            it.newIntent(tap())
            assertEquals("work", shell.mailbox!!.filter)
            assertTrue(shell.mailbox!!.sample)
        }
    }

    @Test fun staleRemovedAndAmbiguousGroupsLeaveWarmNavigationAlone() {
        fake.install()
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            vm.choose("personal", Folder.starred)
            for (rows in listOf(emptyList(), listOf(due.copy(id = "c".repeat(32))),
                listOf(due.copy(accountId = "removed")), listOf(due, due.copy(accountId = "personal")))) {
                alerts(*rows.toTypedArray())
                activity.newIntent(tap())
                ShadowLooper.idleMainLooper()
                assertEquals("personal", vm.filter)
                assertEquals(Folder.starred, vm.folder)
            }
        }
    }

    private fun settleScreen() {
        Snapshot.sendApplyNotifications()
        ShadowLooper.idleMainLooper()
    }

    @Test fun setupKeepsEnteredTextAndOnlyTheLatestTapResumes() {
        fake.install(sample = false)
        app.host.settings = Settings(sample = false)
        val other = due.copy(accountId = "personal", id = "c".repeat(32), revision = "d".repeat(32))
        alerts(due, other)
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            vm.connectServers()
            val setup = vm.setup!!
            setup.address.edit { append("me@example.org") }
            activity.newIntent(tap("spoke.follow-up.live.$id"))
            activity.newIntent(tap("spoke.follow-up.live.${other.id}"))
            settleScreen()
            assertSame(setup, vm.setup)
            assertEquals("me@example.org", setup.address.text.toString())
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            vm.back()
            settleScreen()
            assertEquals(1, fake.operations("reminderAlerts").size)
            assertEquals("personal", vm.filter)
            assertEquals(Folder.reminders, vm.folder)
        }
    }

    @Test fun expiredTapLeavesSettingsOpenAfterRemovalIsCanceled() {
        fake.install(sample = false)
        app.host.settings = Settings(sample = false)
        alerts(due)
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            val owner = vm.account("work")!!
            vm.show(Place.Settings)
            vm.removal = Removal(owner, unsent = true)
            activity.newIntent(tap("spoke.follow-up.live.$id"))
            settleScreen()
            assertNotNull(vm.removal)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            alerts()
            vm.removal = null
            settleScreen()
            assertEquals(1, fake.operations("reminderAlerts").size)
            assertEquals(Place.Settings, vm.place)
            assertNotNull(vm.account("work"))
        }
    }

    @Test fun writingWaitsForBackAndRejectsATapFromAnotherStore() {
        fake.install()
        alerts(due)
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            vm.show(Place.Settings)
            vm.writing.show(vm.account("work")!!)
            activity.newIntent(tap("spoke.follow-up.live.$id"))
            vm.writing.back()
            settleScreen()
            assertEquals(Place.Settings, vm.place)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            vm.writing.show(vm.account("work")!!)
            activity.newIntent(tap())
            settleScreen()
            assertNotNull(vm.writing.page)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            vm.writing.back()
            settleScreen()
            assertEquals("work", vm.filter)
            assertEquals(Folder.reminders, vm.folder)
        }
    }

    @Test fun successfulSignInRechecksTheTapAgainstTheNewAccounts() {
        fake.install(sample = false)
        app.host.settings = Settings(sample = false)
        val grant = CompletableDeferred<Grant>()
        app.host.google.asking = { grant.await() }
        alerts(due.copy(accountId = "added"))
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            vm.signIn(activity.get(), Provider.gmail)
            activity.newIntent(tap("spoke.follow-up.live.$id"))
            settleScreen()
            assertEquals(Provider.gmail, vm.signingIn)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
            grant.complete(Grant("added", "added"))
            settleScreen()
            assertNull(vm.signingIn)
            assertEquals("added", vm.filter)
            assertEquals(Folder.reminders, vm.folder)
        }
    }

    @Test fun tapWaitsForTheEditorAndRechecksTheAlertAfterSaving() {
        fake.install()
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            for (expired in listOf(true, false)) {
                alerts(due)
                vm.compose("work", Mode.new)
                val editor = vm.editor!!
                editor.edit { copy(body = "Keep this draft") }
                activity.newIntent(tap())
                assertSame(editor, vm.editor)
                assertEquals(Folder.inbox, vm.folder)
                fake.failures["save"] = "storage"
                vm.closeEditor()
                ShadowLooper.idleMainLooper()
                assertSame(editor, vm.editor)
                assertTrue(editor.unsaved)
                assertEquals(Folder.inbox, vm.folder)
                fake.failures.remove("save")
                if (expired) alerts()
                vm.closeEditor()
                ShadowLooper.idleMainLooper()
                assertNull(vm.editor)
                assertEquals("Keep this draft", fake.drafts.getValue(editor.draft.id).body)
                assertEquals(if (expired) Folder.inbox else Folder.reminders, vm.folder)
            }
        }
    }

    // Hold one engine call while allowing a competing read or edit to finish first.
    private class Gate : CoroutineDispatcher() {
        var holdNext = false
        private var held: Runnable? = null
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holdNext) {
                holdNext = false
                held = block
            } else block.run()
        }
        fun release() = checkNotNull(held).also { held = null }.run()
    }

    private fun TestScope.mailbox(io: Gate): Mailbox {
        val host = TestHost(backgroundScope, io) { 0 }
        host.fake.install()
        host.fake.answers["reminderAlerts"] = Json.encodeToJsonElement(AlertList(listOf(due)))
        host.fake.drafts["saved"] = Draft("saved", "personal", body = "Keep me", revision = 1)
        return Mailbox(host, host.engine, backgroundScope, host.settings, host.fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    @Test fun labelingOpenedDuringLookupDefersNavigationUntilBack() = runTest {
        val io = Gate()
        val vm = mailbox(io)
        io.holdNext = true
        vm.openReminder(checkNotNull(ReminderTap.read(app, tap())))
        runCurrent()
        vm.organize("personal")
        io.release()
        runCurrent()
        assertNotNull(vm.labeling)
        assertEquals(Folder.inbox, vm.folder)
        vm.back()
        Snapshot.sendApplyNotifications()
        runCurrent()
        assertNull(vm.labeling)
        assertEquals("work", vm.filter)
        assertEquals(Folder.reminders, vm.folder)
    }

    @Test fun tapDuringOpenDraftWaitsUntilThatDraftCloses() = runTest {
        val io = Gate()
        val vm = mailbox(io)
        io.holdNext = true
        vm.edit(vm.drafts.single())
        runCurrent()
        vm.openReminder(checkNotNull(ReminderTap.read(app, tap())))
        runCurrent()
        assertNull(vm.editor)
        assertEquals(Folder.inbox, vm.folder)
        io.release()
        runCurrent()
        assertEquals("Keep me", vm.editor!!.draft.body)
        assertEquals(Folder.inbox, vm.folder)
        vm.closeEditor()
        runCurrent()
        assertEquals(Folder.reminders, vm.folder)
        assertEquals("work", vm.filter)
    }

    @Test fun composeKeepsTheEditorWhetherTheLookupOrComposeWasSuspendedFirst() = runTest {
        for (tapFirst in listOf(false, true)) {
            val io = Gate()
            val vm = mailbox(io)
            val reminder = checkNotNull(ReminderTap.read(app, tap()))
            fun compose() = vm.compose("personal", Mode.new, vm.account("personal")!!.email)
            io.holdNext = true
            if (tapFirst) vm.openReminder(reminder) else compose()
            runCurrent()
            if (tapFirst) compose() else vm.openReminder(reminder)
            runCurrent()
            assertEquals(Folder.inbox, vm.folder)
            if (tapFirst) assertNotNull(vm.editor) else assertNull(vm.editor)
            io.release()
            runCurrent()
            assertEquals("personal", vm.editor!!.draft.accountId)
            assertEquals(Folder.inbox, vm.folder)
            vm.closeEditor(save = false)
            runCurrent()
            assertEquals(Folder.reminders, vm.folder)
            assertEquals("work", vm.filter)
        }
    }

    @Test fun senderChoiceKeepsTheTapUntilDismissalOrEditorClose() {
        fake.install()
        val key = ThreadKey("work", "quote")
        fake.deliver(fake.thread(key).last().copy(to = listOf("alex@northwind.example", "studio@northwind.example")))
        Robolectric.buildActivity(MainActivity::class.java).setup().use { activity ->
            val vm = activity.get().shell().mailbox!!
            vm.open(key)
            ShadowLooper.idleMainLooper()
            for (dismiss in listOf(true, false)) {
                alerts(due)
                vm.compose("work", Mode.reply)
                ShadowLooper.idleMainLooper()
                val choice = vm.senderChoice!!
                activity.newIntent(tap())
                assertSame(choice, vm.senderChoice)
                if (dismiss) {
                    alerts()
                    vm.dismissSender(choice)
                    ShadowLooper.idleMainLooper()
                    assertEquals(Folder.inbox, vm.folder)
                    assertEquals(1, fake.operations("reminderAlerts").size)
                } else {
                    vm.dismissSender(choice)
                    choice.choose(choice.options.last())
                    ShadowLooper.idleMainLooper()
                    assertNotNull(vm.editor)
                    assertEquals(Folder.inbox, vm.folder)
                    vm.closeEditor(save = false)
                    assertEquals(Folder.reminders, vm.folder)
                }
            }
        }
    }

    @Test fun invalidStartupAccountsBlockResolution() {
        fake.install(sample = false)
        alerts(due)
        Robolectric.buildActivity(MainActivity::class.java, tap()).setup().use {
            val shell = it.get().shell()
            assertNotNull(shell.problem)
            assertNull(shell.mailbox)
            assertTrue(fake.operations("reminderAlerts").isEmpty())
        }
    }
}
