package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The reader shows each pending reply's addresses and lets a single queued reply be changed. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class QueuedReplyBannerTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox

    /** Opens the work conversation about the quote with these messages waiting. */
    private fun open(vararg waiting: Outbox, preview: InboxPreview = InboxPreview.One, sample: Boolean = true, prepare: () -> Unit = {}) {
        fake.install(sample)
        host.settings = Settings(sample = sample, preview = preview)
        waiting.forEach { fake.outbox[it.draftId] = it }
        prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity { vm = ViewModelProvider(it)[Shell::class.java].mailbox!! }
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.waitForIdle()
    }

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun reply(id: String, due: Long, to: String?, account: String = "work", thread: String = "quote", done: Boolean = false) =
        Outbox(account, id, "Proofs", due, "queued", "send-$id", thread, done, to)
    private fun banner(title: String = "Reply in Outbox") = rule.onNode(hasText(title) and hasClickAction())
    private fun SemanticsNodeInteraction.lines() = fetchSemanticsNode().config[SemanticsProperties.Text].map { it.text }
    private fun SemanticsNodeInteraction.name() = fetchSemanticsNode().config[SemanticsProperties.ContentDescription].single()

    private fun action(name: String) = rule.onNode(hasText(name) and hasClickAction())
    private fun assertNoActions() {
        action("Change time").assertDoesNotExist()
        action("Cancel and edit").assertDoesNotExist()
    }
    /** The engine's copy changes, and the window hears about it. */
    private fun replace(vararg waiting: Outbox) {
        fake.outbox.clear()
        waiting.forEach { fake.outbox[it.draftId] = it }
        rule.runOnIdle { vm.loadBoxes() }
        rule.waitForIdle()
    }
    private fun saveDraft(id: String = "planned", account: String = "work", thread: String = "quote") {
        fake.drafts[id] = Draft(id, account, thread, to = "maya@paper.example", subject = "Proofs", body = "See you then.", revision = 1)
    }
    private fun ticket(operation: String) = fake.operations(operation).last().getValue("ticket").jsonPrimitive.content

    @Test fun aSingleReplyMovesToAnotherTimeWithoutLeavingTheConversation() {
        val alias = "proofs+review@paper.example"
        open(reply("planned", NOW + 7200, "maya@paper.example").copy(fromPreview = alias)) { saveDraft() }
        val before = banner().lines()
        action("Change time").assertIsDisplayed().assertIsNotFocused()
            .assertContentDescriptionEquals("Change time, Reply, To: maya@paper.example, From: $alias").performClick()
        rule.onNode(hasText("Change send time") and isHeading()).assertIsDisplayed()
        action("Tomorrow morning").performClick()
        rule.waitForIdle()
        val morning = laterTimes(Instant.ofEpochSecond(NOW).atZone(ZoneId.systemDefault())).single { it.title == "Tomorrow morning" }.at
        assertEquals("send-planned", ticket("rescheduleSend"))
        assertEquals(morning, fake.operations("rescheduleSend").single().getValue("until").jsonPrimitive.long)
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        rule.runOnIdle { assertEquals(Place.Mail to ThreadKey("work", "quote"), vm.place to vm.opened) }
        assertNotEquals(before, banner().assertIsDisplayed().lines())
        // The next change carries the ticket that came with the new time.
        val moved = fake.outbox.getValue("planned").ticket
        assertNotEquals("send-planned", moved)
        action("Cancel and edit").assertIsEnabled()
            .assertContentDescriptionEquals("Cancel and edit, Reply, To: maya@paper.example, From: $alias").performClick()
        rule.waitForIdle()
        assertEquals(moved, ticket("cancelSend"))
    }

    @Test fun cancelingASingleReplyReturnsItToTheComposer() {
        open(reply("planned", NOW + 7200, "maya@paper.example")) { saveDraft() }
        action("Cancel and edit").assertIsDisplayed().assertIsNotFocused()
            .assertContentDescriptionEquals("Cancel and edit, Reply, To: maya@paper.example").performClick()
        rule.waitForIdle()
        assertEquals("send-planned", ticket("cancelSend"))
        assertTrue(fake.outbox.isEmpty())
        rule.runOnIdle {
            assertEquals("planned" to "work", vm.editor!!.draft.id to vm.editor!!.draft.accountId)
            assertEquals("See you then.", vm.editor!!.draft.body)
        }
        assertEquals(1, fake.operations("cancelSend").size)
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun signInReplacesOnlyTheSendPromiseAndKeepsTheTimeAndControls() {
        val planned = reply("planned", NOW + 7200, "maya@paper.example", done = true)
        open(planned)
        val original = banner().lines().last()
        assertTrue(original.startsWith("Sends "))
        val blocked = planned.copy(needsSignIn = true)
        replace(blocked)
        val status = "Sign in again to send · Due " + original.removePrefix("Sends ")
        assertEquals(status, banner().lines().last())
        assertTrue(banner().name().endsWith(status))
        action("Change time").assertIsEnabled()
        action("Cancel and edit").assertIsEnabled()
        replace(planned, blocked.copy(accountId = "personal", draftId = "personal"))
        assertEquals(original, banner().lines().last())
        replace(blocked)
        banner().performClick()
        rule.onNodeWithText(status).assertIsDisplayed()
        action("Change time").assertIsEnabled()
        action("Cancel and edit").assertIsEnabled()
    }

    @Test fun connectedSignInBlockedReplyCanBeRecoveredWithoutSigningInOrSending() {
        val planned = reply("planned", NOW + 7200, "maya@paper.example").copy(needsSignIn = true)
        open(planned, sample = false) { saveDraft() }
        assertTrue(banner().lines().last().startsWith("Sign in again to send · Due "))
        rule.runOnIdle { assertEquals(1, vm.stuck) }
        banner().performClick()
        rule.onNodeWithText("Sign in again to send · Due ", substring = true).assertIsDisplayed()
        action("Cancel and edit").assertIsEnabled().performClick()
        rule.waitForIdle()

        assertTrue(fake.outbox.isEmpty())
        assertEquals("send-planned", ticket("cancelSend"))
        rule.runOnIdle {
            assertEquals("work" to "planned", vm.editor!!.draft.accountId to vm.editor!!.draft.id)
            assertEquals("See you then.", vm.editor!!.draft.body)
            assertEquals(0, vm.stuck)
        }
        assertNull(host.google.asked)
        assertNull(host.microsoft.asked)
        assertTrue(fake.operations("queue").isEmpty())
        assertTrue(fake.operations("connect").isEmpty())
    }

    @Test fun onlyASingleReplyThatIsStillQueuedCanBeChangedHere() {
        val planned = reply("planned", NOW + 7200, "maya@paper.example")
        open(planned)
        action("Cancel and edit").assertIsDisplayed()
        for ((state, text) in listOf("sending" to "Sending now", "failed" to "Not sent", "uncertain" to "Delivery not confirmed")) {
            replace(planned.copy(state = state, needsSignIn = true))
            assertEquals(listOf("Reply in Outbox", "To: maya@paper.example", text), banner().assertIsDisplayed().lines())
            assertNoActions()
        }
        replace(planned.copy(ticket = ""))
        banner().assertIsDisplayed()
        assertNoActions()
        fake.issues["work"] = DeliveryIssues(emptyList(), listOf(UncertainSend("work", "planned", "id", false)), emptyList())
        replace(planned)
        banner().assertIsDisplayed()
        assertNoActions()
        fake.issues.clear()
        replace(planned, reply("unsure", NOW, "review@paper.example").copy(state = "uncertain"))
        assertNoActions()
        banner("2 replies in Outbox").assertIsDisplayed().performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertEquals(Place.Outbox, vm.place) }
        assertTrue(fake.operations("cancelSend").isEmpty() && fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun outboxAlsoWarnsWhenTheQueueAndTheDeliveryReportDisagree() {
        val item = reply("planned", NOW + 7200, "maya@paper.example").copy(needsSignIn = true)
        open(item) {
            saveDraft()
            fake.issues["work"] = DeliveryIssues(emptyList(), listOf(UncertainSend("work", "planned", "id", false)), emptyList())
        }
        assertNoActions()
        assertTrue("Delivery not confirmed" in banner().lines())
        banner().performClick()
        rule.onNodeWithText("It may have been sent. Check Sent first.").assertIsDisplayed()
        action("Change time").assertDoesNotExist()
        action("Cancel and edit").assertDoesNotExist()
        rule.runOnIdle {
            vm.recover(item)
            vm.reschedule(item, NOW + 9000)
        }
        rule.waitForIdle()
        assertTrue(fake.operations("cancelSend").isEmpty() && fake.operations("rescheduleSend").isEmpty())
        assertEquals(item, fake.outbox["planned"])
    }

    @Test fun missingTicketOffersRefreshInsteadOfDeadButtonsInOutbox() {
        open(reply("planned", NOW + 7200, "maya@paper.example").copy(ticket = ""))
        banner().performClick()
        action("Change time").assertDoesNotExist()
        action("Cancel and edit").assertDoesNotExist()
        fake.outbox["planned"] = reply("planned", NOW + 7200, "maya@paper.example")
        action("Refresh Outbox").performClick()
        rule.waitForIdle()
        action("Change time").assertIsEnabled()
        assertTrue(fake.operations("cancelSend").isEmpty() && fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun sameSubjectAndRecipientHaveDistinctSpokenDeliveryTimesInOutbox() {
        val address = "maya@paper.example"
        open(reply("one", NOW + 7200, address), reply("two", NOW + 21600, address))
        val banner = banner("2 replies in Outbox")
        val times = banner.lines().filter { it.startsWith("Sends ") }
        assertEquals(2, times.distinct().size)
        banner.performClick()
        rule.waitForIdle()
        for (label in listOf("Change time", "Cancel and edit")) {
            val buttons = rule.onAllNodes(hasText(label) and hasClickAction()).fetchSemanticsNodes()
            assertEquals(2, buttons.size)
            for ((index, button) in buttons.withIndex()) {
                val description = button.config[SemanticsProperties.ContentDescription].single()
                assertTrue(description, description.contains("Work") && description.contains(times[index]))
            }
        }
    }

    @Test fun identicalRepliesAtTheSameTimeStillHaveDistinctActions() {
        open(reply("one", NOW + 7200, "maya@paper.example"), reply("two", NOW + 7200, "maya@paper.example"))
        banner("2 replies in Outbox").performClick()
        rule.waitForIdle()
        for (label in listOf("Change time", "Cancel and edit")) {
            val names = rule.onAllNodes(hasText(label) and hasClickAction()).fetchSemanticsNodes()
                .map { it.config[SemanticsProperties.ContentDescription].single() }
            assertEquals(listOf("1 of 2", "2 of 2"), names.map { it.substringAfterLast(", ") })
        }
    }

    @Test fun aReplyThatWentOutLeavesNoBanner() {
        open(reply("planned", NOW + 7200, "maya@paper.example").copy(state = "submitted"))
        banner().assertDoesNotExist()
        assertNoActions()
    }

    @Test fun aStaleTicketChangesNothingAndTheNewOneWorks() {
        val planned = reply("planned", NOW + 7200, "maya@paper.example").copy(fromPreview = "old@paper.example")
        open(planned) { saveDraft() }
        banner().assert(hasText("From: old@paper.example"))
        // Another window sent it again. This one has not heard yet.
        val newer = planned.copy(ticket = "send-again", due = NOW + 9000, fromPreview = "new@paper.example")
        fake.outbox["planned"] = newer
        action("Cancel and edit").performClick()
        rule.waitForIdle()
        assertEquals("send-planned", ticket("cancelSend"))
        assertEquals(newer, fake.outbox["planned"])
        rule.onNodeWithText("Send changed elsewhere. Check Drafts and Outbox.").assertIsDisplayed()
        rule.runOnIdle {
            assertNull(vm.editor)
            assertEquals(listOf(newer), vm.outbox)
        }
        banner().assert(hasText("From: new@paper.example"))
        assertFalse("old@paper.example" in banner().name())
        action("Cancel and edit").assertIsEnabled()
            .assertContentDescriptionEquals("Cancel and edit, Reply, To: maya@paper.example, From: new@paper.example").performClick()
        rule.waitForIdle()
        assertEquals("send-again", ticket("cancelSend"))
        rule.runOnIdle { assertEquals("planned", vm.editor?.draft?.id) }
    }

    @Test fun timeChoicesCloseWhenTheReplyCanNoLongerBeChanged() {
        val planned = reply("planned", NOW + 7200, "maya@paper.example")
        open(planned)
        for (next in listOf(listOf(planned.copy(state = "sending")), listOf(planned.copy(ticket = "send-again")),
            listOf(planned, reply("second", NOW + 9000, "review@paper.example")))) {
            replace(planned)
            action("Change time").performClick()
            rule.onNodeWithText("Change send time").assertIsDisplayed()
            replace(*next.toTypedArray())
            rule.onNodeWithText("Change send time").assertDoesNotExist()
        }
        assertTrue(fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun returningToTheSameConversationDoesNotResumeOldTimeChoices() {
        open(reply("planned", NOW + 7200, "maya@paper.example"))
        action("Change time").performClick()
        rule.onNodeWithText("Change send time").assertIsDisplayed()
        rule.runOnIdle { vm.open(ThreadKey("work", "quote")) }
        rule.waitForIdle()
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        action("Change time").assertIsEnabled()
        assertTrue(fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun anotherConversationOrAccountNeverKeepsTheseActions() {
        // Both sends share a ticket, so only the account and draft tell them apart.
        open(reply("planned", NOW + 7200, "maya@paper.example").copy(ticket = "same"),
            reply("visit", NOW + 7200, "lee@harbor.example", account = "personal", thread = "weekend").copy(ticket = "same")) {
            saveDraft(); saveDraft("visit", "personal", "weekend")
        }
        action("Change time").performClick()
        rule.onNodeWithText("Change send time").assertIsDisplayed()
        rule.runOnIdle { vm.open(ThreadKey("personal", "weekend")) }
        rule.waitForIdle()
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        action("Cancel and edit").assertContentDescriptionEquals("Cancel and edit, Reply, To: lee@harbor.example")
        action("Change time").performClick()
        rule.onNodeWithText("Change send time").assertIsDisplayed()
        rule.runOnIdle { vm.narrow("work") }
        rule.waitForIdle()
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        assertNoActions()
        rule.runOnIdle { vm.open(ThreadKey("work", "quote")) }
        rule.waitForIdle()
        action("Cancel and edit").performClick()
        rule.waitForIdle()
        assertEquals("planned", fake.operations("cancelSend").single().getValue("draftId").jsonPrimitive.content)
        assertEquals(setOf("visit"), fake.outbox.keys)
        assertTrue(fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun eachReplyNamesOnlyItsOwnAddressesAboveItsTime() {
        open(
            reply("late", NOW - 3600, "review@paper.example").copy(fromPreview = "reviewer@paper.example"),
            reply("blank", NOW + 3600, "   ").copy(fromPreview = " \t "),
            reply("planned", NOW + 7200, "Maya Patel <maya@paper.example>", done = true)
                .copy(fromPreview = "  Proofs\n\t<proofs@paper.example>  "),
            reply("account", NOW + 60, "elsewhere@harbor.example", account = "personal"),
            reply("thread", NOW + 60, "courier@port.example", thread = "delivery"),
        )
        val banner = banner("3 replies in Outbox").assertIsDisplayed()
        val lines = banner.lines()
        assertEquals(8, lines.size)
        assertEquals("To: review@paper.example", lines[1])
        assertEquals("From: reviewer@paper.example", lines[2])
        assertTrue(lines[3].startsWith("Waiting to send · Due "))
        assertTrue(lines[4].startsWith("Sends "))
        assertEquals("To: Maya Patel <maya@paper.example>", lines[5])
        assertEquals("From: Proofs <proofs@paper.example>", lines[6])
        assertTrue(lines[7].startsWith("Sends ") && lines[7].endsWith(" · Done after sending"))
        assertEquals(lines.joinToString(", "), banner.name())
        assertNoActions()
        val mailbox = fake.accounts.first { it.id == "work" }.email
        assertTrue(lines.none { mailbox in it || "harbor.example" in it || "courier@" in it })
    }

    @Test fun aReplyWithoutToShowsNoCcOrBcc() {
        open(reply("blind", NOW + 7200, null).copy(fromPreview = "proofs@paper.example")) {
            fake.drafts["blind"] = Draft("blind", "work", "quote", cc = "copy@paper.example", bcc = "hidden@paper.example",
                subject = "Proofs", revision = 1)
        }
        val lines = banner().assertIsDisplayed().lines()
        assertEquals(3, lines.size)
        assertEquals("From: proofs@paper.example", lines[1])
        assertTrue(lines[2].startsWith("Sends "))
        assertTrue(lines.none { "copy@paper.example" in it || "hidden@paper.example" in it })
        assertEquals(lines.joinToString(", "), banner().name())
        action("Cancel and edit").assertContentDescriptionEquals("Cancel and edit, Reply, From: proofs@paper.example")
    }

    @Test fun hiddenPreviewsKeepBothAddressesOutUntilTheyAreShownAgain() {
        open(reply("planned", NOW + 7200, "maya@paper.example").copy(fromPreview = "proofs@paper.example"),
            preview = InboxPreview.None)
        assertEquals(2, banner().assertIsDisplayed().lines().size)
        assertFalse("@" in banner().name())
        action("Change time").assertContentDescriptionEquals("Change time, Reply")
        action("Cancel and edit").assertContentDescriptionEquals("Cancel and edit, Reply")
        rule.runOnIdle { vm.change(vm.settings.copy(preview = InboxPreview.One)) }
        rule.waitForIdle()
        assertEquals("To: maya@paper.example", banner().lines()[1])
        assertEquals("From: proofs@paper.example", banner().lines()[2])
        assertTrue(banner().name().startsWith("Reply in Outbox, To: maya@paper.example, From: proofs@paper.example, Sends "))
        banner().performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertEquals(Place.Outbox, vm.place) }
        assertTrue(fake.operations("cancelSend").isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun theWholeQueuedSenderIsReadableAtLargeType() {
        RuntimeEnvironment.setFontScale(2f)
        val alias = "editorial.proofs+weekend@publishing.paper.example"
        open(reply("long", NOW + 7200, "maya@paper.example").copy(fromPreview = alias))
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText("From: $alias", useUnmergedTree = true).performScrollTo().assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        assertFalse(layout.hasVisualOverflow)
        assertEquals(layout.layoutInput.text.length, layout.getLineEnd(layout.lineCount - 1, visibleEnd = true))
        assertEquals(banner().lines().joinToString(", "), banner().name())
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun aLongRecipientIsCutOnScreenAndSpokenWhole() {
        val address = "prepress.${"desk.".repeat(20)}team@paper.example"
        open(reply("long", NOW + 7200, "Maya Patel\n\t<$address>"))
        val to = "To: Maya Patel <$address>"
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNode(hasText(to), useUnmergedTree = true).assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        assertEquals(1, layouts.single().lineCount)
        assertTrue(layouts.single().isLineEllipsized(0))
        val bounds = banner().assertIsDisplayed().getBoundsInRoot()
        assertTrue(bounds.left >= 0.dp && bounds.right <= 320.dp)
        assertTrue(banner().lines().last().startsWith("Sends "))
        assertTrue(banner().name().startsWith("Reply in Outbox, $to, Sends "))
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun actionsFitASmallScreen() = checkActionsFit()

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun actionsFitASmallScreenWithLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        checkActionsFit()
    }

    private fun checkActionsFit() {
        open(reply("planned", NOW + 20 * 86_400, "maya@paper.example", done = true))
        for (name in listOf("Change time", "Cancel and edit")) {
            val bounds = action(name).performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(40.dp).getBoundsInRoot()
            assertTrue(bounds.left >= 0.dp && bounds.right <= 320.dp && bounds.bottom <= 640.dp)
            val layouts = mutableListOf<TextLayoutResult>()
            rule.onNodeWithText(name, useUnmergedTree = true).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            assertEquals(1, layouts.single().lineCount)
        }
        // The mailbox that sends the reply stays named above the actions.
        val sender = rule.runOnIdle { vm.listAccountName("work") }
        rule.onAllNodesWithText(sender).onFirst().assertIsDisplayed()
    }
}
