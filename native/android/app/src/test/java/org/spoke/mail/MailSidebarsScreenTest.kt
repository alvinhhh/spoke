package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.Json
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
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

    @Test fun contactNamesTheMailboxForTheSamePersonInPaneAndSheet() {
        val fake = (RuntimeEnvironment.getApplication() as TestApp).host.fake.install()
        val work = fake.thread(ThreadKey("work", "quote")).last()
        val personal = fake.thread(ThreadKey("personal", "weekend")).single()
        assertEquals(work.from, personal.from)
        fake.answers["contactContext"] = Json.parseToJsonElement("""
            {"name":"Maya Patel","email":"${work.from}","recent":[
              {"threadId":"older","subject":"Proof","at":1700000000,"unread":true},
              {"threadId":"oldest","subject":"Swatches","at":1699000000,"unread":false}],"followUps":[]}
        """)
        fun checkContact(account: String) {
            val compose = "Compose from $account"
            rule.waitUntil(10_000) { rule.onAllNodesWithText(compose).fetchSemanticsNodes().isNotEmpty() }
            button(compose).assertIsDisplayed()
            val heading = rule.onNode(hasText("Recent conversations in $account") and isHeading()).assertIsDisplayed()
            val row = rule.onNode(hasContentDescription("Proof, ", substring = true) and hasClickAction())
            row.assert(hasStateDescription("Unread")).assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.Text))
            val next = rule.onNode(hasContentDescription("Swatches, ", substring = true) and hasClickAction())
            val firstBounds = row.assertIsDisplayed().fetchSemanticsNode().boundsInRoot
            assertTrue("History must start below its heading", firstBounds.top >= heading.fetchSemanticsNode().boundsInRoot.bottom)
            assertTrue("Each conversation needs its own target", next.assertIsDisplayed().fetchSemanticsNode().boundsInRoot.top >= firstBounds.bottom)
            val config = row.fetchSemanticsNode().config
            assertEquals(1, config[SemanticsProperties.ContentDescription].size)
            assertEquals("Open conversation in $account", config[SemanticsActions.OnClick].label)
        }
        start()
        button(work.subject).performClick()
        checkContact("Work")
        button(personal.subject).performClick()
        checkContact("Personal")
        resize(411)
        rule.onNodeWithContentDescription("More").performClick()
        button("Contact").performClick()
        checkContact("Personal")
        val name = rule.onNode(hasText("Maya Patel") and isHeading()).assertIsDisplayed()
        val close = rule.onNodeWithContentDescription("Close contact").assertHeightIsAtLeast(48.dp)
        assertTrue("Close covers the name", close.fetchSemanticsNode().boundsInRoot.left >= name.fetchSemanticsNode().boundsInRoot.right)
        close.performClick()
        button("Compose from Personal").assertDoesNotExist()
        rule.onNodeWithContentDescription("Back").assertIsDisplayed()
    }

    @Test fun foldersAndRailChangeTheListWithoutReplacingTheReaderSpace() {
        start()
        contact.assertDoesNotExist()
        button("Inbox").assertIsSelected()
        button("Drafts").performClick()
        button("Drafts").assertIsSelected()
        rule.onNodeWithText("No message selected").assertIsDisplayed()
        resize(960)
        contact.assertDoesNotExist()
        rule.onNodeWithContentDescription("Inbox").assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp).performClick()
        rule.onNodeWithContentDescription("Inbox").assertIsSelected()
        rule.onNodeWithContentDescription("Mailboxes").performClick()
        rule.onNode(hasText("Folders") and isHeading()).assertExists()
        rule.onNode(hasText("Views") and isHeading()).assertExists()
        button("Follow-ups").performScrollTo().performClick()
        rule.onNodeWithText("Nothing in Follow-ups").assertIsDisplayed()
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
        contact.assertDoesNotExist()
        row.assertIsDisplayed()
    }
}
