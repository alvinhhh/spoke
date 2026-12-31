package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

class ComposerSourceTest {
    @Test fun onlyTheCurrentCitedMessageCanShowTheEditedReply() {
        val source = FakeEngine().install().thread(ThreadKey("work", "quote")).last()
        val draft = Draft("reply", source.accountId, source.threadId)
        val review = Review(Proposal("id", "Thanks.", listOf(source.id), 0, NOW + 900), draft, listOf(source))
        review.changed("Can you confirm USD 650?")
        assertEquals("Can you confirm USD 650?", review.suggestionFor(draft, source))
        assertNull(review.suggestionFor(draft.copy(accountId = "personal"), source))
        assertNull(review.suggestionFor(draft.copy(threadId = "other"), source))
        assertNull(review.suggestionFor(draft.copy(threadId = null), source))
        assertNull(review.suggestionFor(draft, source.copy(id = "uncited")))
        assertNull(review.suggestionFor(draft, source.copy(revision = "updated")))
        review.changed(" ")
        assertNull(review.suggestionFor(draft, source))
        review.changed("Thanks.")
        review.stale = "The thread changed."
        assertNull(review.suggestionFor(draft, source))
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ComposerSourceScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()
    private fun inDialog(text: String) = rule.onNode(hasText(text, substring = true) and hasAnyAncestor(isDialog()))

    @Test fun editedPriceScrollsBesideItsSourceAndStaysOutOfTheReader() {
        val fake = (RuntimeEnvironment.getApplication() as TestApp).host.fake
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.waitForIdle()
            rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
            tap("Reply")
            tap("Suggest reply")
            tap("Turn on")
            tap("Suggest")
            val edited = "Please confirm USD 650.\n" + "Is delivery included?\n".repeat(15)
            rule.onNode(hasSetTextAction() and hasText("Thanks for the USD 650 quote", substring = true))
                .performTextReplacement(edited)
            rule.onNode(hasContentDescription("View message") and hasClickAction()).performScrollTo().performClick()
            inDialog("Suggested reply").assertIsDisplayed()
            tap("Back to suggestion")
            rule.onNode(hasSetTextAction() and hasText(edited)).assertExists()
            assertTrue(fake.operations("applySuggestion").isEmpty())
            rule.onNode(hasContentDescription("View message") and hasClickAction()).performScrollTo().performClick()
            inDialog("From: alex@northwind.example").assertIsDisplayed()
            inDialog("alex@harbor.example").assertDoesNotExist()
            inDialog(edited).assertIsDisplayed()
            val source = inDialog("The new quote is USD 650").assertIsDisplayed()
            val position = source.getUnclippedBoundsInRoot()
            rule.onNode(hasScrollAction() and hasAnyDescendant(hasText("Suggested reply")) and hasAnyAncestor(isDialog()))
                .performSemanticsAction(SemanticsActions.ScrollBy) { scroll -> scroll(0f, 500f) }
            inDialog("Suggested reply").assertIsNotDisplayed()
            assertEquals(position, source.assertIsDisplayed().getUnclippedBoundsInRoot())
            tap("Conversation")
            rule.onNodeWithText("Conversation on this device").assertIsDisplayed()
            rule.onNodeWithText("Suggested reply").assertDoesNotExist()
            tap("Show original")
            rule.onNodeWithText("Original message").assertIsDisplayed()
            rule.onNodeWithText("Suggested reply").assertDoesNotExist()
            tap("Back to draft")
            rule.onNode(hasSetTextAction() and hasText(edited)).assertExists()
            assertTrue(fake.operations("applySuggestion").isEmpty())
            assertTrue(fake.outbox.isEmpty())
        }
    }
}
