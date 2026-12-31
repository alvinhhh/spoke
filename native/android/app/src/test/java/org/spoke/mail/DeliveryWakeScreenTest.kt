package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.work.Configuration
import androidx.work.NetworkType
import androidx.work.WorkInfo
import androidx.work.WorkManager
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class DeliveryWakeScreenTest {
    @get:Rule val rule = createEmptyComposeRule()

    private fun connected() = (RuntimeEnvironment.getApplication() as TestApp).host.apply {
        settings = Settings(sample = false)
        fake.install(sample = false)
        ledger.microsoft.secrets["work"] = "test-work"
        microsoft.kept += "test-work"
    }

    @Test fun anUnscheduledWakeLeavesCancelAvailableAndCanBeFixedFromOutbox() {
        val host = connected()
        val due = NOW + 7200
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.compose("work", Mode.new, vm.account("work")!!.email)
            }
            rule.waitForIdle()
            activity.onActivity {
                host.backgroundUnavailable = true
                vm.editor!!.edit { copy(to = "maya@paper.example", subject = "Print proof", body = "Paper sample", sendAt = due) }
                vm.send()
            }
            rule.onNodeWithText("Keep Spoke open", substring = true).assertIsDisplayed()
            rule.onNodeWithText("Cancel and edit").assertIsDisplayed().assertIsEnabled()
            val queued = host.fake.outbox.values.single()
            activity.onActivity {
                host.backgroundUnavailable = false
                vm.show(Place.Outbox)
            }
            rule.onNodeWithText("Keep Spoke open to send.").assertIsDisplayed()
            rule.onNodeWithText("Retry scheduling").assertIsDisplayed()
                .assert(hasContentDescription("Retry scheduling, Print proof", substring = true)).performClick()
            rule.onNodeWithText("Retry scheduling").assertDoesNotExist()
            rule.onNodeWithText("Keep Spoke open", substring = true).assertDoesNotExist()
            rule.onNode(hasContentDescription("Change time, Print proof", substring = true)).assertIsEnabled()
            rule.onNode(hasContentDescription("Cancel and edit, Print proof", substring = true)).assertIsEnabled()
            assertEquals(listOf(due), host.scheduled.filterNotNull())
            assertEquals(queued, host.fake.outbox.values.single())
            assertEquals(1, host.fake.operations("queue").size)
            assertTrue(host.fake.operations("cancelSend").isEmpty())
        }
    }

    @Test fun aQueuedReplyCanRestoreItsJobFromTheConversation() {
        val host = connected()
        val item = Outbox("work", "planned", "Proof", NOW + 3600, "queued", "send-1", "quote",
            toPreview = "maya@paper.example")
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                host.fake.outbox[item.draftId] = item
                host.backgroundUnavailable = true
                vm.loadBoxes()
                vm.restoreDeliveryWakes()
            }
            rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
            rule.onNodeWithText("Keep Spoke open to send.").assertIsDisplayed()
            activity.onActivity { host.backgroundUnavailable = false }
            rule.onNodeWithContentDescription("Retry scheduling, Reply, To: maya@paper.example")
                .assertIsDisplayed().performClick()
            rule.onNodeWithText("Retry scheduling").assertDoesNotExist()
            rule.onNodeWithText("Reply in Outbox").assertIsDisplayed()
            assertEquals(listOf(item.due), host.scheduled.filterNotNull())
            assertEquals(item, host.fake.outbox.values.single())
            assertTrue(host.fake.operations("queue").isEmpty())
        }
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = Spoke::class)
class DeliveryWorkManagerTest {
    @Test fun theConfirmedWakeIsOneNetworkConstrainedJobAtTheRequestedTime() = runBlocking {
        val app = RuntimeEnvironment.getApplication() as Spoke
        if (!WorkManager.isInitialized()) WorkManager.initialize(app, Configuration.Builder().build())
        val work = WorkManager.getInstance(app)
        // Use only a future job in Robolectric's local database. No mailbox is opened.
        val due = app.now() + 86400
        val name = "mail-false-$due"
        try {
            withTimeout(15_000) {
                app.keepDeliveryWake(due)
                app.keepDeliveryWake(due)
            }
            val job = work.getWorkInfosForUniqueWork(name).get(10, TimeUnit.SECONDS).single()
            assertEquals(WorkInfo.State.ENQUEUED, job.state)
            assertEquals(NetworkType.CONNECTED, job.constraints.requiredNetworkType)
            assertTrue(job.initialDelayMillis in 86_380_000L..86_400_000L)
            assertTrue(MailWorker::class.java.name in job.tags)
        } finally {
            work.cancelUniqueWork(name).result.get(10, TimeUnit.SECONDS)
        }
    }
}
