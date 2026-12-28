package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.*
import org.junit.After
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
class ComposerSendAndDoneScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun start() {
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()
    private fun more() = rule.onNodeWithContentDescription("More").performClick()
    private fun message() = rule.onNode(hasContentDescription("Message") and hasSetTextAction())
    private fun reply(body: String) {
        start()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        tap("Reply")
        message().performTextReplacement(body)
    }

    @Test fun overflowActionKeepsItsIntentThroughReviewMissingRetryAndRotation() {
        reply("See attached.")
        more()
        rule.onNodeWithText("Send & Done").assertHasClickAction().performClick()
        rule.onNodeWithText("Check before sending").assertIsDisplayed()
        assertTrue(fake.operations("queueAndDone").isEmpty())
        fake.failures["queueAndDone"] = "draftMissing"
        tap("Send & Done anyway")
        rule.onNodeWithText("may already have been sent from another device", substring = true).assertIsDisplayed()
        val first = fake.operations("queueAndDone").single()
        assertNull(first["acknowledgeMissing"])
        assertTrue(fake.outbox.isEmpty())
        activity.recreate(); rule.waitForIdle()
        rule.onNodeWithText("Send & Done anyway").assertIsDisplayed()
        assertEquals(1, fake.operations("queueAndDone").size)
        fake.failures.remove("queueAndDone")
        tap("Send & Done anyway")
        val requests = fake.operations("queueAndDone")
        assertEquals(2, requests.size)
        assertEquals(first.getValue("draft"), requests.last()["draft"])
        assertEquals(first.getValue("sender"), requests.last()["sender"])
        assertEquals(first.getValue("expectedRevision"), requests.last()["expectedRevision"])
        assertEquals(JsonPrimitive(true), requests.last()["acknowledgeMissing"])
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun schedulingTheReplyChangesBothActionsAndTheConfirmation() {
        reply("See attached.")
        val due = host.now() + 3600
        activity.onActivity {
            val editor = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.editor!!
            editor.edit { copy(sendAt = due) }
        }
        rule.onNodeWithText("Schedule").assertHasClickAction()
        more()
        rule.onNodeWithText("Send & Done").assertDoesNotExist()
        tap("Schedule & Done")
        rule.onNodeWithText("Send & Done anyway").assertDoesNotExist()
        tap("Schedule & Done anyway")
        val request = fake.operations("queueAndDone").single()
        assertEquals(due, Json.decodeFromJsonElement<Draft>(request.getValue("draft")).sendAt)
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun keepingEditingThenNormalSendDoesNotReuseDone() {
        reply("See attached.")
        more(); tap("Send & Done")
        tap("Keep editing")
        rule.onNodeWithText("Check before sending").assertDoesNotExist()
        activity.onActivity {
            assertNull(ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.editor!!.pendingSendReview)
        }
        tap("Send")
        rule.onNodeWithText("Send & Done anyway").assertDoesNotExist()
        tap("Send anyway")
        assertEquals(1, fake.operations("queue").size)
        assertTrue(fake.operations("queueAndDone").isEmpty())
    }

    @Test fun editingWhileReviewIsPendingRetiresItsActionAndConsent() {
        reply("See attached.")
        more(); tap("Send & Done")
        activity.onActivity {
            val editor = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.editor!!
            editor.edit { copy(body = "Please confirm the corrected price.") }
            assertNull(editor.pendingSendReview)
        }
        rule.waitForIdle()
        rule.onNodeWithText("Check before sending").assertDoesNotExist()
        tap("Send")
        assertEquals(1, fake.operations("queue").size)
        assertTrue(fake.operations("queueAndDone").isEmpty())
    }

    @Test fun newMessageHasNoSendAndDoneAlternative() {
        start()
        rule.onNodeWithContentDescription("Compose").performClick()
        tap("alex@northwind.example")
        more()
        rule.onNodeWithText("Send & Done").assertDoesNotExist()
    }
}
