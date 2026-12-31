package org.spoke.mail

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

class ComposerRecipientsTest {
    private val message = Draft("held", "work", "quote", to = "maya@paper.example")

    @Test fun countsAddressesAcrossToAndCcWithoutSplittingQuotedNames() {
        assertEquals("1 recipient", message.recipientLabel())
        val group = message.copy(to = "\"Patel, Maya\" <maya@paper.example>; alex@example.org", cc = "orders@example.org")
        assertEquals("3 recipients", group.recipientLabel())
    }

    @Test fun blindCopiesMissingAddressesAndDuplicatesShowNoCountOrAddress() {
        for (draft in listOf(
            message.copy(bcc = "private@example.org"),
            message.copy(to = "", cc = "orders@example.org"),
            message.copy(cc = "orders@"),
            message.copy(to = "maya@paper.example, "),
            message.copy(cc = "orders@example.org;"),
            message.copy(cc = "Maya <MAYA@paper.example>"),
        )) assertEquals("Check recipients", draft.recipientLabel())
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ComposerRecipientsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private val held = Draft("held", "work", "quote", to = "maya@paper.example",
        subject = "Print order", body = "Please confirm delivery.\n".repeat(60), revision = 3)

    @After fun stop() {
        if (::activity.isInitialized) activity.close()
        RuntimeEnvironment.setFontScale(1f)
    }

    private fun field(name: String) = rule.onNode(hasContentDescription(name) and hasSetTextAction())
    private fun action(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun sheet() = rule.onNode(hasScrollAction() and hasAnyDescendant(hasContentDescription("To")) and
        hasAnyDescendant(hasContentDescription("Message")))
    private fun scroll(by: Float) {
        sheet().performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, by) }
        rule.waitForIdle()
    }

    private fun resume(draft: Draft) {
        fake.install()
        fake.deliver(fake.thread(draft.key!!).last().copy(cc = listOf("incoming@example.org"), canReplyAll = true))
        fake.drafts[draft.id] = draft
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.onNode((hasText("Reply all") or hasContentDescription("Reply all")) and hasClickAction()).assertExists()
        action("Continue draft").performClick()
        if (draft.cc.isNotBlank() || draft.bcc.isNotBlank()) {
            if (rule.onAllNodesWithText("Edit draft").fetchSemanticsNodes().isEmpty())
                rule.onNode(hasScrollToIndexAction() and hasAnyAncestor(isDialog())).performScrollToNode(hasText("Edit draft"))
            action("Edit draft").assertIsDisplayed().performClick()
        }
        rule.waitForIdle()
    }

    @Config(qualifiers = "w320dp-h480dp-mdpi")
    @Test fun shortReviewedReplyStartsAtToAndKeepsTheUsersEditsWhenReturningFromTheBody() {
        RuntimeEnvironment.setFontScale(2f)
        val draft = held.copy(to = "a@paper.org", cc = "b@paper.org", bcc = "private@example.org", body = "See the proof.")
        resume(draft)
        rule.onNodeWithText("Check recipients").assertIsDisplayed()
        field("To").assertIsDisplayed().assertIsFocused().assert(hasText(draft.to))
        field("Cc").assertIsDisplayed().assert(hasText(draft.cc))
        field("Message").assert(hasText(draft.body))
        assertEquals(draft, fake.drafts[draft.id])
        assertTrue(fake.operations("save").isEmpty())

        field("To").performImeAction()
        val edited = "orders@example.org; print@example.org"
        field("Cc").assertIsFocused().performTextReplacement(edited)
        field("Cc").assertIsFocused().performImeAction()
        field("Bcc").assertIsFocused().assert(hasText(draft.bcc)).performImeAction()
        field("Subject").assertIsFocused().performImeAction()
        field("Message").assertIsFocused().performTextReplacement("New unsent text.")
        scroll(3000f)
        rule.onNodeWithContentDescription("More").performClick()
        action("Check recipients").assertIsDisplayed().performClick()
        field("To").assertIsDisplayed().assert(hasText(draft.to))
        field("Cc").assert(hasText(edited))
        field("Bcc").assert(hasText(draft.bcc))
        field("Message").assert(hasText("New unsent text."))
        assertTrue(fake.operations("queue").isEmpty() && fake.operations("queueAndDone").isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun longReviewedAddressesOpenAtTheFirstRecipientWithoutExposingBlindCopiesInTheHint() {
        RuntimeEnvironment.setFontScale(2f)
        val draft = held.copy(to = "\"Lee, Jules\" <jules@example.org>; proofs@example.org",
            cc = "team@example.org,   print@example.org", bcc = "copy@example.org; owner@example.org")
        resume(draft)
        rule.onNodeWithText("Check recipients").assertIsDisplayed()
            .assert(hasContentDescription("owner@example.org", substring = true).not())
        field("To").assertIsFocused().assertIsDisplayed().assert(hasText(draft.to))
        field("Cc").assertIsDisplayed().assert(hasText(draft.cc))
        field("Bcc").assert(hasText(draft.bcc))
        assertEquals(draft, fake.drafts[draft.id])
        assertTrue(fake.operations("save").isEmpty())
    }

    @Test fun acceptingTheDifferentRecipientsWarningFocusesToEvenWithoutCopies() {
        fake.install()
        val draft = held.copy(to = "orders@example.org")
        fake.drafts[draft.id] = draft
        fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(draft, resumed = true, recipientsChanged = true))
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        action("Reply").performClick()
        rule.onNodeWithText("Continue saved reply?").assertIsDisplayed()
        rule.onNode(hasText("Continue draft") and hasAnyAncestor(isDialog())).performClick()
        field("To").assertIsDisplayed().assertIsFocused().assert(hasText(draft.to))
        field("Cc").assertDoesNotExist()
        field("Bcc").assertDoesNotExist()
        field("Message").assert(hasText(draft.body))
        assertEquals(2, fake.operations("beginReply").size)
        assertTrue(fake.operations("save").isEmpty() && fake.operations("queue").isEmpty())
    }

    @Test fun scrollingADirectDraftInAGroupShowsOnlyItsOwnRecipientAndKeepsBodyFocus() {
        resume(held)
        field("Message").assertIsFocused()
        field("Bcc").assertDoesNotExist()
        scroll(-10000f)
        field("To").assertIsDisplayed()
        action("1 recipient").assertDoesNotExist()
        scroll(3000f)
        field("To").assertIsNotDisplayed()
        field("Message").assertIsFocused()
        val back = action("1 recipient").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
        assertEquals("Show recipients", back.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        action("Send").assertIsDisplayed().assert(hasStateDescription("From Work, alex@northwind.example"))
        back.performTouchInput { click() }
        field("To").assertIsDisplayed().assert(hasText(held.to))
        action("1 recipient").assertDoesNotExist()
        assertEquals(held, fake.drafts[held.id])
        assertEquals(1, fake.operations("openThreadDraft").size)
        for (op in listOf("save", "queue", "queueAndDone", "beginReply", "compose")) assertTrue(fake.operations(op).isEmpty())
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun enterReturnsToTheSavedCopiesAndEditingUpdatesTheCount() {
        val group = held.copy(cc = "orders@example.org")
        resume(group)
        scroll(-10000f)
        scroll(field("Cc").fetchSemanticsNode().boundsInRoot.top - sheet().fetchSemanticsNode().boundsInRoot.top)
        field("To").assertIsNotDisplayed()
        field("Cc").assertIsDisplayed()
        action("2 recipients").assertDoesNotExist()
        scroll(3000f)
        val back = action("2 recipients").assertIsDisplayed()
        activity.onActivity { it.window.decorView.requestFocusFromTouch() }
        back.performSemanticsAction(SemanticsActions.RequestFocus) { assertTrue(it()) }
        back.assertIsFocused().performKeyInput { pressKey(Key.Enter) }
        field("To").assertIsDisplayed().assert(hasText(group.to))
        field("Cc").assertIsDisplayed().assert(hasText(group.cc))
            .performTextReplacement("orders@example.org, proof@example.org")
        scroll(3000f)
        action("3 recipients").assertIsDisplayed()
        action("2 recipients").assertDoesNotExist()
        assertTrue(fake.outbox.isEmpty())
    }

    @Config(qualifiers = "w320dp-h700dp-mdpi")
    @Test fun largeTextKeepsSendAndMoreReachableWithoutAnnouncingBlindCopies() {
        RuntimeEnvironment.setFontScale(2f)
        val privateCopy = held.copy(bcc = "private@example.org")
        resume(privateCopy)
        scroll(3000f)
        field("To").assertIsNotDisplayed()
        action("Send").assertIsDisplayed()
        rule.onNodeWithContentDescription("More").assertIsDisplayed().performClick()
        val item = action("Check recipients").assertIsDisplayed()
        item.assert(hasText(privateCopy.bcc, substring = true).not())
            .assert(hasContentDescription(privateCopy.bcc, substring = true).not())
        item.performClick()
        field("To").assertIsDisplayed().assert(hasText(held.to))
        assertTrue(fake.outbox.isEmpty())
    }
}
