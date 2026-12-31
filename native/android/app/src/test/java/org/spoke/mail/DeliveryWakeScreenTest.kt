package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.work.Configuration
import androidx.work.NetworkType
import androidx.work.WorkInfo
import androidx.work.WorkManager
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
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
    private val lateReply = Outbox("work", "proof", "Print proof", NOW - 15 * 60, "queued", "send-1", "quote")
    private val retryNote get() = rule.onNodeWithText("Spoke retries automatically. Don’t resend.")

    private fun connected() = (RuntimeEnvironment.getApplication() as TestApp).host.apply {
        settings = Settings(sample = false)
        fake.install(sample = false)
        ledger.microsoft.secrets["work"] = "test-work"
        microsoft.kept += "test-work"
    }

    @Test fun anOverdueReplyExplainsRetryBeforeOpeningChangeTime() {
        val host = connected()
        val reply = lateReply.copy(doneAfterSend = true, toPreview = "maya@paper.example")
        host.fake.outbox[reply.draftId] = reply
        host.fake.sync = { throw MailError("offline") }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.moveToState(Lifecycle.State.CREATED)
            activity.moveToState(Lifecycle.State.RESUMED)
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                assertEquals("offline", vm.sync.health[reply.accountId]?.problem)
            }
            rule.onNodeWithContentDescription("Mailboxes").performClick()
            rule.onNode(hasText("Outbox") and hasClickAction()).performClick()
            rule.onNodeWithText("To: maya@paper.example").assertIsDisplayed()
            rule.onNodeWithText("Done after sending", substring = true).assertIsDisplayed()
            rule.onNodeWithText("Change time").assertIsDisplayed().assertIsEnabled()
            rule.onNodeWithText("Cancel and edit").assertIsDisplayed().assertIsEnabled()
            rule.onNodeWithText("Change send time").assertDoesNotExist()
            assertEquals(reply, host.fake.outbox.values.single())
            rule.onNodeWithText("Overdue", substring = true).assertIsDisplayed()
            retryNote.assertIsDisplayed()
            assertTrue(host.fake.operations("queue").isEmpty())
            assertTrue(host.fake.operations("rescheduleSend").isEmpty())
            assertTrue(host.fake.operations("cancelSend").isEmpty())
        }
    }

    @Test fun offlineMailDoesNotPromiseRetryWithoutAClearOutgoingSchedule() {
        val host = connected()
        host.fake.outbox[lateReply.draftId] = lateReply
        host.fake.sync = { throw MailError("offline") }
        host.fake.answers["status"] = Json.parseToJsonElement("""{"failed":0,"localAI":false}""")
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.show(Place.Outbox)
            }
            rule.onNodeWithText("Overdue", substring = true).assertIsDisplayed()
            retryNote.assertDoesNotExist()
            host.fake.answers["status"] = Json.parseToJsonElement(
                """{"failed":0,"localAI":false,"nextSendAt":$NOW,"outgoingError":"smtpLogin"}""")
            activity.onActivity { vm.sync.refresh() }
            rule.waitForIdle()
            assertEquals("smtpLogin", vm.sync.health.getValue("work").status?.outgoingError)
            retryNote.assertDoesNotExist()
        }
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun theBackgroundWarningLeavesRetrySchedulingTouchableAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        val host = connected()
        host.fake.outbox[lateReply.draftId] = lateReply
        host.backgroundUnavailable = true
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            val fullBottom = list.getBoundsInRoot().bottom
            activity.onActivity {
                ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.show(Place.Outbox)
            }
            rule.onNodeWithText("Keep Spoke open to send.").assertIsDisplayed()
            retryNote.assertDoesNotExist()
            activity.onActivity { host.backgroundUnavailable = false }
            val retry = rule.onNodeWithText("Retry scheduling").performScrollTo().assertIsDisplayed()
            val warning = rule.onNodeWithText("Keep Spoke open. Background updates are unavailable.")
            val top = warning.assertIsDisplayed().getBoundsInRoot().top
            val button = retry.getUnclippedBoundsInRoot()
            retry.performTouchInput { click() }
            rule.onNodeWithText("Retry scheduling").assertDoesNotExist()
            assertTrue(button.bottom <= top)
            assertTrue(list.getBoundsInRoot().bottom <= top)
            assertEquals(listOf(lateReply.due), host.scheduled.filterNotNull())
            assertEquals(lateReply, host.fake.outbox.values.single())
            assertTrue(host.fake.operations("queue").isEmpty())
            rule.mainClock.advanceTimeBy(6_000)
            warning.assertDoesNotExist()
            assertEquals(fullBottom, list.getBoundsInRoot().bottom)
            retryNote.assertIsDisplayed()
        }
    }

    @Test fun aLateReplyOnlyShowsAutomaticRetryWhileEligible() {
        val host = connected()
        val reply = lateReply
        host.fake.outbox[reply.draftId] = reply
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.show(Place.Outbox)
            }
            retryNote.assertIsDisplayed()

            // Even if the mailbox still has a send scheduled, this reply may no longer be eligible.
            fun replace(row: Outbox, status: String) {
                activity.onActivity {
                    host.fake.outbox[reply.draftId] = row
                    vm.loadBoxes()
                }
                rule.onNodeWithText(status, substring = true).assertIsDisplayed()
                retryNote.assertDoesNotExist()
            }
            replace(reply.copy(due = NOW + 60), "Sends ")
            replace(reply.copy(needsSignIn = true), "Sign in again to send")
            replace(reply.copy(ticket = ""), "Refresh Outbox")
            replace(reply.copy(state = "sending"), "Sending now")
            replace(reply.copy(state = "failed"), "Not sent")
            val uncertain = UncertainSend("work", reply.draftId, "id", false)
            host.fake.issues["work"] = DeliveryIssues(emptyList(), listOf(uncertain), emptyList())
            replace(reply, "Delivery not confirmed")
            rule.onNodeWithText("It may have been sent. Check Sent first.").assertIsDisplayed()
            rule.onNodeWithText("Overdue", substring = true).assertDoesNotExist()
            assertTrue(host.fake.operations("queue").isEmpty())
        }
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
