package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import org.junit.After
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w1440dp-h900dp-land-mdpi")
class MailSidebarsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private lateinit var activity: ActivityScenario<MainActivity>
    private val width = mutableStateOf(1440.dp)
    private fun start() {
        activity = ActivityScenario.launch(MainActivity::class.java)
        activity.onActivity {
            val shell = ViewModelProvider(it, Shell.Factory)[Shell::class.java]
            it.setContent {
                SpokeTheme {
                    Box(Modifier.fillMaxSize()) { Box(Modifier.width(width.value)) { Home(shell) } }
                }
            }
        }
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun resize(dp: Int) { rule.runOnIdle { width.value = dp.dp }; rule.waitForIdle() }
    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun button(label: String) = rule.onNode(hasText(label) and hasClickAction() and isHeading().not())
    private val contact get() = rule.onNode(hasText("Contact") and isHeading())

    @Test fun foldersAndRailChangeTheListWithoutReplacingTheReaderSpace() {
        start()
        contact.assertIsDisplayed()
        button("Inbox").assertIsSelected()
        button("Drafts").performClick()
        button("Drafts").assertIsSelected()
        rule.onNodeWithText("No message selected").assertIsDisplayed()
        resize(960)
        contact.assertDoesNotExist()
        rule.onNodeWithContentDescription("Inbox").assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp).performClick()
        rule.onNodeWithContentDescription("Inbox").assertIsSelected()
        rule.onNodeWithContentDescription("Mailboxes").performClick()
        button("Reminders").performScrollTo().performClick()
        rule.onNodeWithText("Nothing in Reminders").assertIsDisplayed()
        back()
        rule.onNodeWithContentDescription("Inbox").assertIsSelected()
    }

    @Test fun expandedMessagesSurviveResizingFromDesktopToPhoneAndBack() {
        val fake = (RuntimeEnvironment.getApplication() as TestApp).host.fake.install()
        val latest = fake.thread(ThreadKey("personal", "weekend")).single()
        for (i in 1..3) fake.messages += latest.copy(id = "earlier-$i", at = latest.at - i, body = "Earlier note $i")
        start()
        val row = rule.onNode(hasText(latest.subject) and hasClickAction())
        row.performClick()
        button("Show 3 earlier messages").performClick()
        for (size in listOf(1184, 840, 411, 1440)) {
            resize(size)
            button("Hide 3 earlier messages").assertIsDisplayed()
            if (size >= 1184) contact.assertIsDisplayed() else contact.assertDoesNotExist()
            if (size >= 840) row.assertIsSelected() else rule.onNodeWithContentDescription("Back").assertIsDisplayed()
        }
        back()
        rule.onNodeWithText("No message selected").assertIsDisplayed()
        row.assertIsDisplayed()
    }
}
