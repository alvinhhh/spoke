package org.spoke.mail

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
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
@Config(application = TestApp::class, qualifiers = "w360dp-h800dp-mdpi")
class SeparateSendScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var mailbox: Mailbox
    private val to = "\"Lee, Jo\" <jo@paper.example>; proofs@example.org"
    private val separate get() = button("Send separately (2)")
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun field(name: String) = rule.onNode(hasContentDescription(name) and hasSetTextAction())
    private fun replace(name: String, text: String) = field(name).performScrollTo().performTextReplacement(text)
    private val sheet = hasAnyAncestor(isDialog())
    private fun show(label: String) = rule.onNode(sheet and hasText(label, substring = true)).performScrollTo().assertIsDisplayed()
    private fun launch() {
        host.settings = Settings(sample = false)
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity { mailbox = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
    }
    private fun compose(tracked: Boolean = false) {
        fake.install(false)
        if (tracked) fake.tracking.connect("work", receipt = true)
        launch()
        rule.onNodeWithContentDescription("Compose").performClick()
        button("alex@northwind.example").performClick()
        replace("To", to)
        replace("Subject", "Estimate")
        replace("Message", "Could you check the total?")
    }

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    @Test fun theOrdinaryActionStillSendsOneGroupEmail() {
        compose()
        separate.assertIsDisplayed()
        button("Send").performClick()
        rule.waitForIdle()
        val group = fake.operations("queue").single()
        assertEquals(JsonPrimitive(to.replace("; ", ", ")), group["draft"]!!.jsonObject["to"])
        assertTrue(fake.operations("queueSeparately").isEmpty())
        assertNull(fake.outbox.values.single().separateCount)
        assertFalse("acknowledgeGroup" in group)
        button("Undo send").assertIsDisplayed()
    }

    @Test fun confirmIncludesWarningsAndCancelKeepsTypedAddressesExactlyAsEntered() {
        compose()
        replace("Subject", "")
        replace("Message", "See attached.")
        val before = rule.runOnIdle { mailbox.editor!!.draft }
        separate.performClick()
        show("Send 2 separate emails?")
        show("From alex@northwind.example")
        show("only their own address in To")
        show("No subject.")
        show("mentions an attachment")
        show("Image tracking off")
        show("Read receipts off")
        show("“Sent with Spoke” footer on")
        rule.onNode(sheet and hasText("tracking image", substring = true)).assertDoesNotExist()
        show("\"Lee, Jo\" <jo@paper.example>")
        show("proofs@example.org")
        button("Keep editing").performScrollTo().performClick()
        field("To").assertTextEquals(to)
        assertEquals(before, rule.runOnIdle { mailbox.editor!!.draft })
        assertTrue(fake.operations("queueSeparately").isEmpty() && fake.operations("queue").isEmpty())
        separate.performClick()
        button("Send 2 emails").performScrollTo().performClick()
        rule.waitForIdle()
        assertEquals(1, fake.operations("queueSeparately").size)
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun anyCcOrBccOrDuplicateHidesTheSeparateAction() {
        compose()
        separate.assertIsDisplayed()
        replace("To", "jo@paper.example, JO@paper.example")
        separate.assertDoesNotExist()
        rule.onNodeWithText("Remove duplicate To addresses to send separately.").performScrollTo().assertIsDisplayed()
        replace("To", "jo@paper.example, unfinished")
        separate.assertDoesNotExist()
        rule.onNodeWithText("Complete each To address to send separately.").performScrollTo().assertIsDisplayed()
        replace("To", to)
        separate.assertIsDisplayed()
        button("Cc/Bcc").performScrollTo().performClick()
        replace("Cc", "cc@example.org")
        separate.assertDoesNotExist()
        rule.onNodeWithText("Send separately is unavailable with Cc or Bcc.").performScrollTo().assertIsDisplayed()
        replace("Cc", "")
        separate.assertIsDisplayed()
        replace("Bcc", "hidden@example.org")
        separate.assertDoesNotExist()
        rule.onNodeWithText("Send separately is unavailable with Cc or Bcc.").performScrollTo().assertIsDisplayed()
        button("Send").assertIsEnabled()
        assertTrue(fake.outbox.isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun trackedCopiesStayReviewableAtDoubleTextSizeAndUndoTogether() {
        RuntimeEnvironment.setFontScale(2f)
        compose(tracked = true)
        val secondary = separate.assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        assertEquals(secondary.getUnclippedBoundsInRoot(), secondary.getBoundsInRoot())
        button("Send").assertIsDisplayed()
        secondary.performTouchInput { click() }
        show("Each copy has its own tracking image from images.example.org.")
        show("Read receipts on")
        show("“Sent with Spoke” footer on")
        show("only their own address in To")
        button("Send 2 emails").performScrollTo().assertIsDisplayed().performClick()
        rule.waitForIdle()
        val request = fake.operations("queueSeparately").single()
        assertEquals(JsonPrimitive(true), request.getValue("delivery").jsonObject["pixel"])
        assertEquals(JsonPrimitive(2), request["recipientCount"])
        button("Undo all").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertEquals(1, fake.operations("cancelSend").size)
        assertTrue(fake.outbox.isEmpty())
        field("To").assertTextEquals(to.replace("; ", ", "))
        button("Send").assertIsDisplayed()
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun separateReviewShowsOneImagePerCopyAndTheDisabledFooterOnce() {
        RuntimeEnvironment.setFontScale(2f)
        compose(tracked = true)
        val footer = "“Sent with Spoke” footer"
        rule.onNode(hasText(footer) and isToggleable()).performScrollTo().assertIsOn().performClick().assertIsOff()
        separate.performClick()
        show("Each copy has its own tracking image from images.example.org.")
        show("Read receipts on")
        show("$footer off")
        rule.onAllNodes(sheet and hasText(footer, substring = true)).assertCountEquals(1)
        rule.onAllNodes(sheet and hasText("images.example.org", substring = true)).assertCountEquals(1)
        button("Keep editing").performScrollTo().performClick()
        assertTrue(fake.operations("queueSeparately").isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun scheduleReviewsAllTwentyFiveCopiesBeforeCreatingOneTicket() {
        RuntimeEnvironment.setFontScale(2f)
        compose()
        val addresses = (1..25).joinToString(", ") { "reader$it@example.org" }
        replace("To", addresses)
        button("Send later").performClick()
        button("Tomorrow morning").performScrollTo().performClick()
        button("Schedule").assertIsDisplayed()
        button("Schedule separately (25)").assertIsDisplayed().performTouchInput { click() }
        show("Schedule 25 separate emails?")
        show("Scheduled for")
        show("reader1@example.org")
        show("reader25@example.org")
        assertTrue(fake.outbox.isEmpty())
        button("Schedule 25 emails").performScrollTo().assertIsDisplayed().performClick()
        rule.waitForIdle()
        val scheduled = fake.outbox.values.single()
        assertEquals(25, scheduled.separateCount)
        assertTrue(fake.operations("queue").isEmpty())
        button("Cancel all and edit").assertIsDisplayed().performClick()
        button("Schedule").assertIsDisplayed()
        button("Schedule separately (25)").assertIsDisplayed()
        field("To").assertTextEquals(addresses)
        assertTrue(fake.outbox.isEmpty())
        rule.onNodeWithContentDescription("Save and close").performClick()
        rule.runOnIdle { mailbox.show(Place.Drafts) }
        rule.runOnIdle { mailbox.edit(mailbox.drafts.single { it.id == scheduled.draftId }, fromList = true) }
        button("Schedule").performClick()
        show("Schedule one group email?")
        show("Everyone can see the To addresses.")
        show("For individual copies, choose Schedule separately.")
        button("Schedule as group").performScrollTo().assertIsDisplayed()
        button("Keep editing").performScrollTo().performClick()
        button("Schedule separately (25)").assertIsDisplayed().performClick()
        show("Schedule 25 separate emails?")
        show("Scheduled for")
        assertTrue(fake.outbox.isEmpty())
        assertEquals(1, fake.operations("queueSeparately").size)
        assertTrue(fake.operations("queue").isEmpty())
        button("Schedule 25 emails").performScrollTo().performClick()
        rule.waitForIdle()
        val next = fake.outbox.values.single()
        assertEquals(25, next.separateCount)
        assertEquals(scheduled.due, next.due)
        assertNotEquals(scheduled.ticket, next.ticket)
        assertTrue(fake.operations("queue").isEmpty())
        assertEquals(2, fake.operations("queueSeparately").size)
        assertTrue(fake.operations("queueSeparately").all { "acknowledgeGroup" !in it })
    }

    private fun held(state: String) {
        compose()
        separate.performClick()
        button("Send 2 emails").performScrollTo().performClick()
        rule.waitForIdle()
        rule.runOnIdle {
            val held = fake.outbox.values.single().copy(state = state)
            fake.outbox[held.draftId] = held
            if (state == "uncertain") fake.issues["work"] = DeliveryIssues(emptyList(),
                listOf(UncertainSend("work", held.draftId, "original", replied = false)), emptyList())
            mailbox.show(Place.Outbox)
            mailbox.loadBoxes()
        }
        button("Change time for all").assertDoesNotExist()
        button("Cancel all and edit").assertDoesNotExist()
        button("Undo all").assertDoesNotExist()
    }

    @Test fun failedParentReturnsToOneDraftWithoutAGroupRetry() {
        held("failed")
        rule.onNodeWithText("2 separate emails · On hold").assertIsDisplayed()
        rule.onNodeWithText("Check your provider’s Drafts and Sent.", substring = true).assertIsDisplayed()
        button("Edit draft").performClick()
        separate.assertIsDisplayed()
        button("Send").assertIsDisplayed()
        assertEquals(1, fake.operations("cancelSend").size)
        assertTrue(fake.outbox.isEmpty())
        assertTrue(fake.operations("queue").isEmpty())
        assertEquals(1, fake.operations("queueSeparately").size)
        button("Send").performClick()
        show("Send one group email?")
        button("Keep editing").performScrollTo().performClick()
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun uncertainParentNeedsExplicitConfirmationAndNeverSendsOnRecovery() {
        held("uncertain")
        rule.onNodeWithText("Spoke hasn’t sent any of these copies.", substring = true).assertIsDisplayed()
        button("Edit draft").performClick()
        rule.onNodeWithText("Stop this send and edit the draft?").assertIsDisplayed()
        button("Cancel").performClick()
        assertTrue(fake.operations("abandon").isEmpty())
        button("Edit draft").performClick()
        button("Stop and edit").performClick()
        separate.assertIsDisplayed()
        val request = fake.operations("abandon").single()
        assertEquals(JsonPrimitive("original"), request["internetId"])
        assertEquals(JsonPrimitive(true), request["confirmed"])
        assertTrue(fake.operations("cancelSend").isEmpty())
        assertTrue(fake.operations("queue").isEmpty())
        assertEquals(1, fake.operations("queueSeparately").size)
        button("Send").performClick()
        show("Send one group email?")
        button("Keep editing").performScrollTo().performClick()
        assertTrue(fake.operations("queue").isEmpty())
    }

    @OptIn(ExperimentalTestApi::class)
    private fun keyboardSend() {
        val send = button("Send").assertIsDisplayed()
        activity.onActivity { it.window.decorView.requestFocusFromTouch() }
        send.performSemanticsAction(SemanticsActions.RequestFocus) { assertTrue(it()) }
        send.assertIsFocused().performKeyInput { pressKey(Key.Enter) }
    }

    private fun checkDetachedReview() {
        separate.assertDoesNotExist()
        keyboardSend()
        show("Send one group email?")
        rule.onNode(sheet and hasText("choose Send separately", substring = true)).assertDoesNotExist()
        assertTrue(fake.operations("queue").isEmpty())
        button("Keep editing").performScrollTo().performClick()
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun keyboardSendFromPrimaryCopyReviewsBeforeAnyQueueAttempt() {
        fake.install(false)
        val index = fake.accounts.indexOfFirst { it.id == "work" }
        val owner = fake.accounts[index].copy(provider = Provider.gmail)
        fake.accounts[index] = owner
        val old = Draft("older", owner.id, to = to.replace("; ", ", "), subject = "Estimate", body = "Check it.", revision = 3)
        fake.drafts[old.id] = old
        fake.draftSenders[old.id] = "former@paper.example"
        fake.previouslySeparate += owner.id to old.id
        launch()
        rule.runOnIdle { mailbox.edit(DraftRow(old.id, owner.id, NOW, old.subject, old.to, false)) }
        button("Copy using ${owner.email}").performScrollTo().performClick()
        checkDetachedReview()
        assertEquals(1, fake.operations("copyFromPrimary").size)
    }

    @Test fun keyboardSendAfterDiscardUndoReviewsTheRecoveredCopyBeforeQueue() {
        compose()
        separate.performClick()
        button("Send 2 emails").performScrollTo().performClick()
        button("Undo all").performClick()
        rule.runOnIdle { mailbox.discardDraft() }
        button("Undo").performClick()
        checkDetachedReview()
        assertEquals(JsonPrimitive(true), fake.operations("recoverDraft").single()["undoDiscard"])
    }

    @Test fun keyboardSendAfterKeepBothReviewsNewlyReportedHistoryBeforeQueue() {
        compose()
        replace("To", to.replace("; ", ", "))
        rule.runOnIdle { mailbox.editor!!.flush() }
        rule.runOnIdle {
            fake.previouslySeparate += "work" to mailbox.editor!!.draft.id
            mailbox.keepBoth()
        }
        keyboardSend()
        show("Send one group email?")
        show("For individual copies, choose Send separately.")
        assertTrue(fake.operations("queue").isEmpty())
        button("Send as group").performScrollTo().performClick()
        rule.waitForIdle()
        val request = fake.operations("queue").single()
        assertEquals(JsonPrimitive(true), request["acknowledgeGroup"])
        assertEquals(request["expectedRevision"], request.getValue("draft").jsonObject["revision"])
    }

    @Test fun keyboardSendAfterUndoNeedsExplicitGroupConsentAndKeepsBccHidden() {
        compose()
        separate.performClick()
        button("Send 2 emails").performScrollTo().performClick()
        button("Undo all").performClick()
        button("Cc/Bcc").performScrollTo().performClick()
        replace("Cc", "copy@example.org")
        replace("Bcc", "hidden@example.org")
        replace("Subject", "")
        keyboardSend()
        show("Send one group email?")
        show("Everyone can see the To and Cc addresses. Bcc addresses stay hidden.")
        show("Cc copy@example.org")
        show("No subject.")
        rule.onNode(sheet and hasText("hidden@example.org", substring = true)).assertDoesNotExist()
        rule.onNode(sheet and hasText("choose Send separately", substring = true)).assertDoesNotExist()
        assertTrue(fake.outbox.isEmpty())
        assertTrue(fake.operations("queue").isEmpty())
        button("Send as group").performScrollTo().performClick()
        rule.waitForIdle()
        val request = fake.operations("queue").single()
        assertEquals(JsonPrimitive(true), request["acknowledgeGroup"])
        assertEquals(request["expectedRevision"], request.getValue("draft").jsonObject["revision"])
        assertEquals(JsonPrimitive("hidden@example.org"), request.getValue("draft").jsonObject["bcc"])
        assertNull(fake.outbox.values.single().separateCount)
    }

    @Test fun staleEditorOpensAGroupReviewAfterAnAuthoritativeRejection() {
        compose()
        fake.failures["queue"] = "groupConfirmationRequired"
        button("Send").performClick()
        show("Send one group email?")
        show("For individual copies, choose Send separately.")
        assertFalse("acknowledgeGroup" in fake.operations("queue").single())
        fake.failures.clear()
        button("Keep editing").performScrollTo().performClick()
        button("Send").performClick()
        show("Send one group email?")
        assertTrue(fake.outbox.isEmpty())
        button("Send as group").performScrollTo().performClick()
        rule.waitForIdle()
        val attempts = fake.operations("queue")
        assertEquals(2, attempts.size)
        assertEquals(JsonPrimitive(true), attempts.last()["acknowledgeGroup"])
        assertTrue(fake.operations("queueSeparately").isEmpty())
    }

    @Test fun parentBeingProcessedOnlyOffersRefresh() {
        held("sending")
        button("Edit draft").assertDoesNotExist()
        button("Refresh Outbox").assertIsDisplayed().performClick()
        assertTrue(fake.operations("cancelSend").isEmpty() && fake.operations("abandon").isEmpty())
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun oneOutboxRowTurnsIntoIndependentCopies() {
        compose()
        separate.performClick()
        button("Send 2 emails").performScrollTo().performClick()
        rule.waitForIdle()
        rule.runOnIdle { mailbox.show(Place.Outbox) }
        rule.onNodeWithText("2 separate emails ·", substring = true).assertIsDisplayed()
        button("Change time for all").assertIsDisplayed()
        button("Cancel all and edit").assertIsDisplayed()
        rule.runOnIdle {
            val copies = fake.split(fake.outbox.values.single())
            fake.outbox[copies.first().draftId] = copies.first().copy(state = "sending")
            mailbox.loadBoxes()
        }
        button("Undo all").assertDoesNotExist()
        button("Cancel all and edit").assertDoesNotExist()
        button("Change time for all").assertDoesNotExist()
        rule.onNodeWithText("To: proofs@example.org").assertIsDisplayed()
        button("Cancel and edit").performClick()
        field("To").assertTextEquals("proofs@example.org")
        assertEquals(1, fake.outbox.size)
        assertTrue(fake.operations("queue").isEmpty())
    }
}
