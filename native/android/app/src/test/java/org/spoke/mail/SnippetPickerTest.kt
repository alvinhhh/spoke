package org.spoke.mail

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextRange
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

@OptIn(ExperimentalTestApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class SnippetPickerTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private val named = Snippet("named", "personal", 1, "Balance note", "  <b>Paid</b>\n{name}  ")
    private val bodyMatch = Snippet("body", "personal", 1, "Settlement", "Wire transfer balance received.")
    private val rows = (1..10).map {
        Snippet("s$it", "personal", 1, "Snippet $it", "Standard reply $it.")
    } + listOf(named, bodyMatch)
    private val followUp = Snippet("follow", "personal", 1, "Follow up", "Checking in.")
    private val findTime = Snippet("time", "personal", 1, "Find a time", "Are you available for a call?")
    private val thankYou = Snippet("thanks", "personal", 1, "Thank you", "Thank you for your help.")
    private val keyboardRows = listOf(followUp, findTime) + (1..16).map {
        Snippet("follow$it", "personal", 1, "Follow note $it", "Saved reply $it.")
    } + thankYou

    private fun reply(rows: List<Snippet>) {
        fake.answers["snippets"] = Json.encodeToJsonElement(rows)
    }
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()
    private fun touch(label: String) = rule.onNode(hasContentDescription(label) and hasClickAction()).performClick()
    private fun draft(label: String) = rule.onNode(hasContentDescription(label) and hasSetTextAction())
    private fun search() = rule.onNode(hasText("Find a snippet") and hasSetTextAction())
    private fun assertMessage(text: String) {
        assertEquals(text, draft("Message").fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
    }
    private fun open() { touch("More"); tap("Insert snippet") }
    private fun start() {
        fake.install()
        reply(rows)
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        touch("Compose"); tap("alex@harbor.example")
        draft("Subject").performTextInput("Invoice")
        draft("Message").performTextReplacement("Before after")
    }
    private fun assertOnlyLists() {
        val calls = fake.operations("snippets")
        assertTrue(calls.isNotEmpty())
        assertTrue(calls.all { it["action"] == JsonPrimitive("list") && it["accountId"] == JsonPrimitive("personal") })
        assertTrue(fake.operations("queue").isEmpty())
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    @Test fun findsNamesAndBodiesIgnoringCaseAndSurroundingWhitespace() {
        start(); open()
        search().performTextInput("  bALaNcE nOtE  ")
        rule.onNodeWithText(named.name).assertIsDisplayed()
        rule.onNodeWithText(rows.first().name).assertDoesNotExist()
        rule.onNodeWithText(bodyMatch.name).assertDoesNotExist()

        search().performTextReplacement("  wIrE tRaNsFeR  ")
        rule.onNodeWithText(bodyMatch.name).assertIsDisplayed()
        rule.onNodeWithText(named.name).assertDoesNotExist()
        rule.onNodeWithText("No matches.").assertDoesNotExist()
        tap("Close")
        draft("Message").assertTextContains("Before after")
        draft("Subject").assertTextContains("Invoice")
        assertEquals(1, fake.operations("snippets").size)
        assertOnlyLists()
    }

    @Test fun clearsNoMatchesAndInsertsAFilteredRowAtTheDraftCursor() {
        start()
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("missing snippet")
        rule.onNodeWithText("No matches.").assertIsDisplayed()
        rule.onNodeWithText(rows.first().name).assertDoesNotExist()
        search().performImeAction()
        rule.onNodeWithText("No matches.").assertIsDisplayed()

        touch("Clear search")
        search().assertTextContains("")
        rule.onNodeWithText("No matches.").assertDoesNotExist()
        rule.onNodeWithText(rows.first().name).assertIsDisplayed()
        rule.onNodeWithContentDescription("Clear search").assertDoesNotExist()

        search().performTextInput("wire transfer")
        tap(bodyMatch.name)
        draft("Message").assertTextContains("Before ${bodyMatch.text}after")
        draft("Subject").assertTextContains("Invoice")
        search().assertDoesNotExist()
        assertEquals(1, fake.operations("snippets").size)
        assertOnlyLists()
    }

    @Test fun imeCanCommitDifferentTextAndSubmitOnlyOnceInOneFrame() {
        start()
        reply(listOf(bodyMatch, named))
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("balance")
        rule.onNodeWithText(named.name).assertIsSelected()
        val config = search().fetchSemanticsNode().config
        val set = config[SemanticsActions.SetText].action!!
        val submit = config[SemanticsActions.OnImeAction].action!!
        rule.runOnIdle {
            assertTrue(set(AnnotatedString("wire")))
            assertTrue(submit())
            assertTrue(set(AnnotatedString("balance")))
            assertTrue(submit())
        }
        assertMessage("Before " + bodyMatch.text + "after")
        search().assertDoesNotExist()
        assertOnlyLists()
    }

    @Test fun arrowsKeepTheExplicitSelectionWhenBackspaceBroadensTheQuery() {
        start()
        reply(keyboardRows)
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("fo")
        rule.onNodeWithText(followUp.name).assertIsSelected()
        search().performTextInput("r")
        rule.onNodeWithText(findTime.name).assertIsSelected()
        search().performKeyInput { keyDown(Key.DirectionDown); keyUp(Key.DirectionDown) }
        rule.onNodeWithText(thankYou.name).assertIsSelected()
        search().performKeyInput { keyDown(Key.Backspace); keyUp(Key.Backspace) }
        search().assertTextContains("fo")
        rule.onNodeWithText(thankYou.name).assertIsSelected().assertIsDisplayed()

        search().performKeyInput { keyDown(Key.DirectionUp); keyUp(Key.DirectionUp) }
        rule.onNodeWithText(findTime.name).assertIsSelected().assertIsDisplayed()
        search().performKeyInput { keyDown(Key.DirectionDown); keyUp(Key.DirectionDown) }
        rule.onNodeWithText(thankYou.name).assertIsSelected().assertIsDisplayed()
        val submit = search().fetchSemanticsNode().config[SemanticsActions.OnImeAction].action!!
        search().performKeyInput { keyDown(Key.Enter); keyUp(Key.Enter) }
        rule.runOnIdle { assertTrue(submit()) }
        assertMessage("Before ${thankYou.text}after")
        search().assertDoesNotExist()
        assertOnlyLists()
    }

    @Test fun searchRevealsAnOffscreenSelectionBeforeInserting() {
        start()
        reply(keyboardRows)
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("fo")
        rule.onNodeWithText(followUp.name).assertIsSelected()
        search().performKeyInput { keyDown(Key.DirectionDown); keyUp(Key.DirectionDown) }
        rule.onNodeWithText(followUp.name).assertIsDisplayed()
        val choice = keyboardRows[2]
        rule.onNodeWithText(choice.name).assertIsSelected()
        rule.onNode(hasScrollToIndexAction()).performScrollToIndex(14)
        rule.onNodeWithText(choice.name).assertIsNotDisplayed()
        search().performImeAction()
        rule.onNodeWithText(choice.name).assertIsSelected().assertIsDisplayed()
        search().performImeAction()
        search().assertDoesNotExist()
        assertMessage("Before ${choice.text}after")
        assertOnlyLists()
    }

    @Test fun clearingAnUnmatchedQueryCannotRestoreAnExplicitSelectionEvenInOneFrame() {
        start()
        reply(keyboardRows)
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("for")
        search().performKeyInput { keyDown(Key.DirectionDown); keyUp(Key.DirectionDown) }
        rule.onNodeWithText(thankYou.name).assertIsSelected()
        val config = search().fetchSemanticsNode().config
        val set = config[SemanticsActions.SetText].action!!
        val submit = config[SemanticsActions.OnImeAction].action!!
        rule.runOnIdle {
            assertTrue(set(AnnotatedString("unmatched")))
            assertTrue(set(AnnotatedString("")))
            assertTrue(submit())
        }
        search().assertExists()
        rule.onAllNodes(isSelected()).assertCountEquals(0)
        search().performTextInput("for")
        rule.onNodeWithText(findTime.name).assertIsSelected()
        search().performKeyInput { keyDown(Key.DirectionDown); keyUp(Key.DirectionDown) }
        rule.onNodeWithText(thankYou.name).assertIsSelected()
        search().performTextReplacement("unmatched")
        touch("Clear search")
        search().performImeAction()
        search().assertExists()
        rule.onAllNodes(isSelected()).assertCountEquals(0)
        search().performTextInput("for")
        rule.onNodeWithText(findTime.name).assertIsSelected()
        search().performImeAction()
        assertMessage("Before ${findTime.text}after")
        search().assertDoesNotExist()
        assertOnlyLists()
    }

    @Test fun imeAndEnterEachInsertTheFirstMatchOnce() {
        start()
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().performTextInput("  bAlAnCe  ")
        rule.onNodeWithText(named.name).assertIsDisplayed()
        rule.onNodeWithText(bodyMatch.name).assertIsDisplayed()
        search().performImeAction()
        draft("Message").assertTextContains("Before ${named.text}after")
        search().assertDoesNotExist()

        draft("Message").performTextReplacement("Before after")
        draft("Message").performTextInputSelection(TextRange(7))
        open()
        search().assertTextContains("")
        search().performTextInput("  bAlAnCe  ")
        search().performKeyInput { keyDown(Key.Enter); keyUp(Key.Enter) }
        draft("Message").assertTextContains("Before ${named.text}after")
        draft("Subject").assertTextContains("Invoice")
        search().assertDoesNotExist()
        assertEquals(2, fake.operations("snippets").size)
        assertOnlyLists()
    }

    @Test fun foreignAccountRowsCannotBecomeSearchResultsOrInsertions() {
        start()
        val foreign = named.copy(id = "foreign", accountId = "work", name = "Work only", text = "Private work reply")
        reply(rows + foreign)
        open()
        rule.onNodeWithText("Snippets are unavailable for this mailbox.").assertIsDisplayed()
        rule.onNodeWithText(foreign.name).assertDoesNotExist()

        reply(rows)
        tap("Try again")
        search().performTextInput(foreign.text)
        rule.onNodeWithText("No matches.").assertIsDisplayed()
        search().performKeyInput { keyDown(Key.Enter); keyUp(Key.Enter) }
        rule.onNodeWithText("No matches.").assertIsDisplayed()
        rule.onNodeWithText(foreign.name).assertDoesNotExist()
        tap("Close")
        draft("Message").assertTextContains("Before after")
        assertEquals(2, fake.operations("snippets").size)
        assertOnlyLists()
    }
}
