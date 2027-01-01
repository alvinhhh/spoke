package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class MailCommandContextTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private val work = ThreadKey("work", "quote")
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox
    private lateinit var menu: MailCommandMenu

    private fun start(prepare: FakeEngine.() -> Unit) {
        fake.install().prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity {
            vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            val host = SnackbarHostState()
            it.setContent {
                SpokeTheme {
                    val current = mailCommandMenu(vm, host)
                    SideEffect { menu = current }
                }
            }
        }
        rule.waitForIdle()
    }

    @After fun stop() {
        if (::activity.isInitialized) activity.close()
        RuntimeEnvironment.setFontScale(1f)
    }

    private val input get() = rule.onNode(hasContentDescription("Search commands") and hasSetTextAction())
    private val selection get() = rule.onNode(hasContentDescription("Selected: ", substring = true))
    private fun commands(key: ThreadKey? = null) {
        if (key != null) rule.runOnIdle { vm.open(key) }
        rule.runOnIdle { menu() }
        input.assertIsFocused()
    }

    @Test fun contextFollowsTheReceivingAccountAndIgnoresLaterDraftsAndFolderSearches() {
        val other = ThreadKey("personal", work.threadId)
        start {
            val mail = thread(work).last().copy(senderName = "Sam\nLee", subject = "Print proof")
            deliver(mail)
            deliver(mail.copy(id = "unsent", at = NOW + 1, folder = "drafts",
                senderName = "Private sender", subject = "Private subject", body = "Private body"))
            deliver(mail.copy(id = "other", accountId = other.accountId, senderName = "", from = "",
                subject = "Saturday", to = listOf("alias@sample.example")))
        }
        commands(work)
        val label = "Selected: alex@northwind.example · Sam Lee · Print proof"
        selection.assertIsDisplayed().assertContentDescriptionEquals(label)
        rule.onNodeWithText("Private", substring = true, useUnmergedTree = true).assertDoesNotExist()
        input.performTextInput("go to")
        selection.assertDoesNotExist()
        rule.onNodeWithContentDescription("Clear search").performClick()
        selection.assertContentDescriptionEquals(label)

        rule.runOnIdle { vm.open(other) }
        input.assertDoesNotExist()
        commands()
        selection.assertContentDescriptionEquals("Selected: alex@harbor.example · Saturday")
        assertTrue(fake.operations("mutate").isEmpty())
    }

    @Test fun noContextOnTheListOrAnUnsentConversation() {
        val draft = ThreadKey(work.accountId, "draft-only")
        start {
            deliver(thread(work).last().copy(id = "draft", threadId = draft.threadId,
                folder = "drafts", senderName = "Private sender", subject = "Private subject"))
        }
        commands()
        selection.assertDoesNotExist()
        rule.onNodeWithContentDescription("Close commands").performClick()
        commands(draft)
        selection.assertDoesNotExist()
        rule.onNodeWithText("Private", substring = true, useUnmergedTree = true).assertDoesNotExist()
    }

    @Test fun anOpenMenuNeverLabelsAnOldReplyWithNewMail() {
        start { deliver(thread(work).last().copy(senderName = "Sam", subject = "Proof")) }
        commands(work)
        input.performTextInput("reply")
        selection.assertContentDescriptionEquals("Selected: alex@northwind.example · Sam · Proof")
        rule.runOnIdle {
            fake.deliver(fake.thread(work).last().copy(id = "arrival", at = NOW + 1,
                senderName = "Lea", subject = "Correction"))
        }
        ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
        rule.runOnIdle {
            assertEquals("arrival", vm.messages.last().id)
            vm.visit!!.acknowledgeMessages(setOf("arrival"))
        }
        input.assertIsFocused()
        selection.assertDoesNotExist()
        rule.onNodeWithContentDescription("Clear search").performClick()
        rule.onNodeWithContentDescription("Close commands").performClick()
        commands()
        selection.assertContentDescriptionEquals("Selected: alex@northwind.example · Lea · Correction")
        assertTrue(fake.operations("beginReply").isEmpty())
    }

    @Config(qualifiers = "w360dp-h160dp-land-mdpi")
    @Test fun largeTextInAShortWindowKeepsBothPartsOnOneLineAndCommandsReachable() {
        RuntimeEnvironment.setFontScale(2f)
        val address = "very.long.receiving.address@northwind.example"
        val subject = "Revised quote for the December print run"
        start {
            accounts.replaceAll { if (it.id == work.accountId) it.copy(email = address) else it }
            deliver(thread(work).last().copy(senderName = "Sam", subject = subject))
        }
        commands(work)
        selection.performScrollTo().assertIsDisplayed()
            .assertContentDescriptionEquals("Selected: $address · Sam · $subject")
        for (part in listOf(address, "Sam · $subject")) {
            val layouts = mutableListOf<TextLayoutResult>()
            rule.onNodeWithText(part, useUnmergedTree = true).assertIsDisplayed()
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            assertEquals(1, layouts.single().lineCount)
            assertTrue(layouts.single().isLineEllipsized(0))
        }
        rule.onNodeWithText("Reply").performScrollTo().assertIsDisplayed().assertHasClickAction()
        rule.onNodeWithContentDescription("Close commands").performScrollTo().assertIsDisplayed().performClick()
        input.assertDoesNotExist()
    }
}
