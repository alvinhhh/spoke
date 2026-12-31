package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.JsonPrimitive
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
@Config(application = TestApp::class, qualifiers = "w320dp-h480dp-mdpi")
class DraftCcScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var mailbox: Mailbox
    private val draft = Draft("one", "work", to = "Pat", subject = "Proofs", cc = "copy@example.org",
        bcc = "hidden@example.org", revision = 7)

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun start(first: Draft = draft) {
        fake.install()
        fake.drafts[first.id] = first
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity {
            mailbox = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            mailbox.show(Place.Drafts)
        }
        rule.waitForIdle()
    }

    private fun absent(address: String) {
        rule.onNode(hasText(address, substring = true) or hasContentDescription(address, substring = true),
            useUnmergedTree = true).assertDoesNotExist()
    }

    private fun reveal() {
        rule.onAllNodes(hasText("Show Cc") and hasClickAction()).onFirst()
            .performScrollTo().assertIsDisplayed().performClick()
    }

    @Test fun onlyShowsTheChosenRowsCcAndKeepsCloseReachableAtLargeType() {
        RuntimeEnvironment.setFontScale(2f)
        val cc = "longaddress@example.org, ".repeat(19) + "end@example.org"
        fake.drafts["two"] = draft.copy(id = "two")
        start(draft.copy(cc = cc))
        absent(draft.cc)
        absent("longaddress@example.org")
        absent(draft.bcc)
        assertTrue(fake.operations("draftCc").isEmpty())
        rule.onAllNodes(hasContentDescription("Show Cc, From Work, To Pat, Proofs", substring = true))
            .onFirst().assertHasClickAction()
        reveal()
        rule.onNodeWithText(cc).assertIsDisplayed()
        absent(draft.cc)
        absent(draft.bcc)
        assertEquals(JsonPrimitive("one"), fake.operations("draftCc").single()["draftId"])
        rule.onNodeWithText("Close").assertIsDisplayed().performClick()
        absent("longaddress@example.org")
        assertTrue(fake.operations("openDraft").isEmpty())
    }

    @Test fun bccAloneHasNoRevealButton() {
        start(draft.copy(cc = ""))
        rule.onNodeWithText("Show Cc").assertDoesNotExist()
        absent(draft.bcc)
        assertTrue(fake.operations("draftCc").isEmpty())
    }

    @Test fun changingFilterRevisionOrLeavingTheActivityClosesCcWithoutReadingAgain() {
        start()
        reveal()
        rule.onNodeWithText(draft.cc).assertIsDisplayed()
        rule.runOnIdle { mailbox.narrow("work") }
        absent(draft.cc)
        reveal()
        rule.onNodeWithText(draft.cc).assertIsDisplayed()
        val next = draft.copy(cc = "new@example.org", revision = 8)
        rule.runOnIdle { fake.drafts[next.id] = next; mailbox.loadBoxes() }
        absent(draft.cc)
        absent(next.cc)
        reveal()
        rule.onNodeWithText(next.cc).assertIsDisplayed()
        activity.moveToState(Lifecycle.State.CREATED)
        activity.moveToState(Lifecycle.State.RESUMED)
        absent(next.cc)
        assertEquals(3, fake.operations("draftCc").size)
        assertTrue(fake.operations("openDraft").isEmpty())
    }
}
