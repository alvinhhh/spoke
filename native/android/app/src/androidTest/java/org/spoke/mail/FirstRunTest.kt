package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.AnnotatedString
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test

/** Exercise the real Activity and the local address lookup without starting authorization. */
class FirstRunTest {
    @get:Rule val screen = createEmptyComposeRule()

    private fun field(label: String) = hasText(label) and hasSetTextAction()
    private fun button(label: String) = screen.onNode(hasText(label) and hasClickAction())

    private fun SemanticsNodeInteraction.submit(value: String) {
        performTextReplacement(value)
        performImeAction()
    }

    private fun awaitNode(step: String, matcher: SemanticsMatcher): SemanticsNodeInteraction {
        screen.waitUntil(step, 20_000) { screen.onAllNodes(matcher).fetchSemanticsNodes().size == 1 }
        return screen.onNode(matcher)
    }

    @Test fun manualSetupSurvivesRecreationAndResetsForAnotherAddress() {
        val target = InstrumentationRegistry.getInstrumentation().targetContext
        assumeTrue(target.packageName == "org.spoke.mail.devicecheck")
        check(!BuildConfig.GOOGLE_REGISTERED && BuildConfig.MS_CLIENT.isEmpty())

        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            val address = field("Email address")
            val incoming = field("Incoming server")
            val outgoing = field("Outgoing server")
            awaitNode("first email field", address and isFocused()).assertIsDisplayed()
            button("Continue").assertIsNotEnabled()
            screen.onNodeWithText("Try sample inbox").assertDoesNotExist()

            screen.onNode(address).submit("lee@studio")
            awaitNode("incomplete address", address and SemanticsMatcher.keyIsDefined(SemanticsProperties.Error)).assertIsFocused()
            screen.onNode(address).submit("lee@studio.example")
            awaitNode("first incoming server", incoming and isFocused()).submit("imap.studio.example")
            awaitNode("first outgoing server", outgoing and isFocused()).performTextReplacement("smtp.studio.example")

            activity.recreate()
            awaitNode("servers after recreation", incoming).assertTextContains("imap.studio.example")
            screen.onNode(outgoing).assertTextContains("smtp.studio.example")
            button("Continue").assertIsEnabled().performClick()
            awaitNode("password review", field("App password"))
            screen.onNodeWithText("imap.studio.example").assertExists()
            screen.onNodeWithText("smtp.studio.example").assertExists()
            button("Connect").assertIsNotEnabled()

            screen.onNode(hasText("Use a different password for sending") and isToggleable())
                .performScrollTo().performClick()
            val receive = field("Incoming app password")
            val send = field("Outgoing app password")
            val masked = SemanticsMatcher.expectValue(SemanticsProperties.EditableText, AnnotatedString("••••••"))
            awaitNode("separate passwords", receive).performScrollTo().performTextInput("test-a")
            screen.onNode(receive).assert(masked)
            button("Connect").assertIsNotEnabled()
            screen.onNode(send).performScrollTo().performTextInput("test-b")
            screen.onNode(send).assert(masked)
            button("Connect").assertIsEnabled()

            // Finish typing before scrolling back up. Otherwise the keyboard
            // can resize the form between locating Edit servers and tapping it.
            screen.onNode(send).performImeAction()
            screen.waitUntil("outgoing keyboard dismissed", 5_000) {
                var hidden = false
                activity.onActivity {
                    val insets = ViewCompat.getRootWindowInsets(it.window.decorView)
                    hidden = insets?.isVisible(WindowInsetsCompat.Type.ime()) == false
                }
                hidden
            }
            button("Edit servers").performScrollTo().assertIsDisplayed().assertIsEnabled().performClick()
            awaitNode("edit servers with split passwords", incoming).assertTextContains("imap.studio.example")
            button("Continue").performClick()
            val empty = SemanticsMatcher.expectValue(SemanticsProperties.EditableText, AnnotatedString(""))
            awaitNode("passwords after editing servers", receive).assert(empty)
            screen.onNode(send).assert(empty)
            button("Connect").assertIsNotEnabled()

            button("Edit servers").performScrollTo().performClick()
            awaitNode("second server edit", incoming).assertTextContains("imap.studio.example")
            button("Edit").performScrollTo().performClick()
            awaitNode("change address", address and isFocused()).submit("jo@other.example")
            awaitNode("new mailbox servers", incoming and isFocused()).assert(empty)
            screen.onNode(outgoing).assert(empty)
            screen.onNodeWithText("imap.studio.example").assertDoesNotExist()
            screen.onNodeWithText("smtp.studio.example").assertDoesNotExist()
            button("Continue").assertIsNotEnabled()
        }
    }
}
