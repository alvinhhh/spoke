package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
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
    private fun message() = rule.onNode(hasContentDescription("Message") and hasSetTextAction())
    private fun reply(body: String) {
        start()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        tap("Reply")
        message().performTextReplacement(body)
    }

    @Test fun undoSendKeepsTheQueuedRecipientAfterOpeningAnotherThreadAndHonorsPreviewChanges() {
        fake.includeToPreview = true
        reply("Please confirm the price.")
        lateinit var vm: Mailbox
        activity.onActivity {
            vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            vm.editor!!.edit { copy(to = "proof@example.org, print@example.org") }
        }
        rule.waitForIdle()
        val draft = rule.runOnIdle { vm.editor!!.draft }
        tap("Send & Done")
        rule.waitForIdle()
        val queued = fake.outbox.getValue(draft.id)
        val other = fake.thread(draft.key!!).last().copy(id = "other", threadId = "other",
            from = "elsewhere@example.org", senderName = "Other recipient", subject = draft.subject)
        fake.deliver(other)
        val otherKey = ThreadKey(other.accountId, other.threadId)
        val shown = rule.runOnIdle { requireNotNull(vm.sendUndo).also { vm.open(otherKey) } }
        rule.waitForIdle()
        val status = "Queued · Done after sending · Work"
        val undo = rule.onNode(hasText("Undo send") and hasClickAction())
        val description = "Undo send: $status, To proof@example.org and 1 more"
        rule.onNodeWithText(status).assertIsDisplayed()
        rule.onNodeWithText("To proof@example.org").assertIsDisplayed()
        rule.onNodeWithText("+1").assertIsDisplayed()
        undo.assertContentDescriptionEquals(description).assertIsDisplayed()
        rule.runOnIdle {
            assertEquals(otherKey, vm.opened)
            vm.change(vm.settings.copy(preview = InboxPreview.None))
        }
        undo.assertContentDescriptionEquals("Undo send: $status")
        rule.onNode(hasText("proof@example.org", substring = true) or hasContentDescription("proof@example.org", substring = true),
            useUnmergedTree = true).assertDoesNotExist()
        rule.onNodeWithText("+1").assertDoesNotExist()
        rule.runOnIdle {
            assertSame(shown, vm.sendUndo)
            vm.change(vm.settings.copy(preview = InboxPreview.One))
        }
        undo.assertContentDescriptionEquals(description).performClick()
        rule.waitForIdle()
        assertEquals(1, fake.operations("queueAndDone").size)
        assertEquals(JsonPrimitive(queued.ticket), fake.operations("cancelSend").single()["ticket"])
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun cancelingSendReviewPreservesTheExactReplyWhenReopened() {
        val body = "See attached.\nPlease confirm the corrected price."
        val corrected = "\"Lee, Jules\" <jules@example.org>; proofs@example.org"
        val cc = "team@example.org,   print@example.org"
        val bcc = "copy@example.org; owner@example.org"
        val addresses = listOf("To" to corrected, "Cc" to cc, "Bcc" to bcc)
        val sender = "alex@northwind.example"
        fun field(label: String) = rule.onNode(hasContentDescription(label) and hasSetTextAction())
        reply(body)
        lateinit var vm: Mailbox
        activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
        assertEquals(2, vm.accounts.size)
        field("To").assertTextContains("maya@paper.example").performTextReplacement(corrected)
        tap("Cc/Bcc")
        field("Cc").performTextReplacement(cc)
        field("Bcc").performTextReplacement(bcc)
        val original = rule.runOnIdle { vm.editor!! }
        val edited = original.draft
        val visit = requireNotNull(vm.visit)
        assertEquals(ThreadKey("work", "quote"), edited.key)
        assertEquals(sender, original.from)
        assertEquals(listOf(corrected, cc, bcc, body), listOf(edited.to, edited.cc, edited.bcc, edited.body))

        tap("Send")
        rule.onNodeWithText("Check before sending").assertIsDisplayed()
        tap("Keep editing")
        rule.onNodeWithContentDescription("Save and close").performClick()
        rule.waitForIdle()
        assertEquals(edited, fake.drafts[edited.id])
        assertSame(visit, vm.visit)
        // The saved reply must be reachable before the next inbox poll.
        rule.onNodeWithText("Continue draft").assertIsDisplayed().assertIsEnabled().performClick()
        rule.onNodeWithText("Check saved recipients").assertIsDisplayed()
        rule.onNodeWithText("From: $sender").assertExists()
        for ((label, value) in addresses) rule.onNodeWithText("$label: $value").assertExists()
        tap("Edit draft")
        rule.waitForIdle()
        val reopened = rule.runOnIdle { vm.editor!! }
        assertNotSame(original, reopened)
        assertEquals(edited, reopened.draft)
        assertEquals(sender, reopened.from)
        for ((label, value) in addresses + ("Message" to body)) {
            field(label).assertIsEnabled().assert(hasText(value))
        }
        assertEquals(1, fake.operations("beginReply").size)
        assertTrue(fake.operations("queue").isEmpty() && fake.operations("queueAndDone").isEmpty())

        // A warning for the previous recipients cannot authorize the edited reply.
        fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble(edited.id, "missing")), emptyList(), emptyList())
        rule.runOnIdle { vm.loadBoxes() }
        tap("Send")
        val missing = rule.onNode(hasText("may already have been sent from another device", substring = true) and
            hasAnyAncestor(isDialog()))
        missing.assertIsDisplayed()
        val warning = rule.runOnIdle { requireNotNull(reopened.pendingSendReview) }
        tap("Keep editing")
        field("To").performTextReplacement("final@example.org; proofs@example.org")
        val retry = rule.runOnIdle { reopened.draft }
        assertFalse(warning.acknowledgesMissing(reopened))
        tap("Send")
        missing.assertIsDisplayed()
        assertTrue(fake.operations("queue").isEmpty())
        tap("Send anyway")
        rule.waitForIdle()
        val request = fake.operations("queue").single()
        assertEquals(JsonPrimitive(true), request["acknowledgeMissing"])
        assertEquals(JsonPrimitive(sender), request["sender"])
        val expected = edited.copy(to = "final@example.org, proofs@example.org", cc = "team@example.org, print@example.org",
            bcc = "copy@example.org, owner@example.org", revision = retry.revision + 1)
        assertEquals(expected, Json.decodeFromJsonElement<Draft>(request.getValue("draft")))
        assertNull(visit.savedDraftId)
        rule.onNodeWithText("Continue draft").assertDoesNotExist()
    }

    @Test fun toolbarActionKeepsItsIntentThroughReviewMissingRetryAndRotation() {
        reply("See attached.")
        rule.onNodeWithText("Send & Done").assertIsDisplayed().assertHasClickAction().performClick()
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

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun sendLaterShowsTheDeviceAndDelayBeforeChoosingATimeAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        rule.onNodeWithContentDescription("Compose").performClick()
        tap("alex@northwind.example")
        rule.onNodeWithText("Send later").assertIsDisplayed().performClick()
        rule.onNode(hasText("Send later") and isHeading()).assertIsDisplayed()
        val options = laterTimes(java.time.Instant.ofEpochSecond(host.now()).atZone(java.time.ZoneId.systemDefault()))
        val first = rule.onNode(hasText(options.first().title) and hasClickAction()).assertIsDisplayed()
        val choice = first.getUnclippedBoundsInRoot()
        val note = rule.onNode(hasText("this device", substring = true) and hasText("Android", substring = true))
            .assert(hasText("offline", substring = true) and hasText("delay", substring = true))
        val full = note.getUnclippedBoundsInRoot()
        assertEquals("The full delivery warning must be visible before choosing a time", full, note.getBoundsInRoot())
        assertTrue(full.bottom <= choice.top)
        assertEquals(choice, first.getBoundsInRoot())
        rule.onNode(hasText("Pick a date and time") and hasClickAction()).performScrollTo().assertIsDisplayed()
        first.performScrollTo().performClick()
        rule.onNodeWithText("Schedule").assertIsDisplayed()
        assertTrue(fake.operations("queue").isEmpty() && fake.operations("queueAndDone").isEmpty())
    }

    @Test fun schedulingTheReplyChangesBothActionsAndTheConfirmation() {
        reply("See attached.")
        val due = laterTimes(java.time.Instant.ofEpochSecond(host.now()).atZone(java.time.ZoneId.systemDefault()))
            .single { it.title == "Tomorrow morning" }.at
        rule.onNodeWithText("Send later").assertIsDisplayed().performClick()
        rule.onNode(hasText("Send later") and isHeading()).assertIsDisplayed()
        tap("Tomorrow morning")
        rule.onNodeWithText("Schedule").assertIsDisplayed().assertHasClickAction()
        val change = rule.onNodeWithContentDescription("Change send time").assertIsDisplayed().assertHasClickAction()
        val displayedTime = change.fetchSemanticsNode().config[SemanticsProperties.Text].single().text
        assertTrue(displayedTime.isNotBlank())
        change.assert(hasStateDescription(displayedTime))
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
        tap("Send & Done")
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
        tap("Send & Done")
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

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun narrowComposerKeepsTheTimeBesideSendAndCanClearItWithoutSending() {
        start()
        rule.onNodeWithContentDescription("Compose").performClick()
        tap("alex@northwind.example")
        rule.onNodeWithText("Send & Done").assertDoesNotExist()
        val later = rule.onNodeWithText("Send later").assertIsDisplayed()
        val send = rule.onNodeWithText("Send").assertIsDisplayed().getUnclippedBoundsInRoot()
        val time = later.getUnclippedBoundsInRoot()
        assertTrue(time.right <= send.left && time.bottom > send.top && time.top < send.bottom)
        val target = later.fetchSemanticsNode().touchBoundsInRoot
        val minimum = with(rule.density) { 48.dp.toPx() } - 1
        assertTrue(target.width >= minimum && target.height >= minimum)
        later.performClick()
        tap("Tomorrow morning")
        rule.onNodeWithText("Schedule").assertIsDisplayed()
        rule.onNodeWithContentDescription("Change send time").assertIsDisplayed().performClick()
        rule.onNode(hasText("Change send time") and isHeading()).assertIsDisplayed()
        rule.onNode(hasText("Remove send time") and hasClickAction()).performScrollTo().performClick()
        rule.onNodeWithText("Send later").assertIsDisplayed()
        rule.onNodeWithText("Send").assertIsDisplayed()
        assertTrue(fake.operations("queue").isEmpty() && fake.operations("queueAndDone").isEmpty())
    }
}
