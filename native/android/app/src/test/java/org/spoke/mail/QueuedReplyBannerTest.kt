package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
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

/** The banner in an open conversation that names who each reply waiting in Outbox goes to. */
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
    private fun open(vararg waiting: Outbox, preview: InboxPreview = InboxPreview.One, prepare: () -> Unit = {}) {
        fake.install()
        host.settings = Settings(sample = true, preview = preview)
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

    @Test fun eachReplyNamesItsOwnRecipientAboveItsTime() {
        open(
            reply("late", NOW - 3600, "review@paper.example"),
            reply("blank", NOW + 3600, "   "),
            reply("planned", NOW + 7200, "Maya Patel <maya@paper.example>", done = true),
            reply("account", NOW + 60, "elsewhere@harbor.example", account = "personal"),
            reply("thread", NOW + 60, "courier@port.example", thread = "delivery"),
        )
        val banner = banner("3 replies in Outbox").assertIsDisplayed()
        val lines = banner.lines()
        assertEquals(6, lines.size)
        assertEquals("To: review@paper.example", lines[1])
        assertTrue(lines[2].startsWith("Waiting to send · Due "))
        // A reply without a To line shows its time alone and takes no neighbor's address.
        assertTrue(lines[3].startsWith("Sends "))
        assertEquals("To: Maya Patel <maya@paper.example>", lines[4])
        assertTrue(lines[5].startsWith("Sends ") && lines[5].endsWith(" · Done after sending"))
        assertEquals(lines.joinToString(", "), banner.name())
        val mailbox = fake.accounts.first { it.id == "work" }.email
        assertTrue(lines.none { mailbox in it || "harbor.example" in it || "courier@" in it })
    }

    @Test fun aReplyWithoutToShowsNoCcOrBcc() {
        open(reply("blind", NOW + 7200, null)) {
            fake.drafts["blind"] = Draft("blind", "work", "quote", cc = "copy@paper.example", bcc = "hidden@paper.example",
                subject = "Proofs", revision = 1)
        }
        val lines = banner().assertIsDisplayed().lines()
        assertEquals(2, lines.size)
        assertTrue(lines[1].startsWith("Sends "))
        assertEquals(lines.joinToString(", "), banner().name())
        assertTrue(lines.none { "To:" in it || "@" in it })
    }

    @Test fun hiddenPreviewsKeepTheAddressOutUntilTheyAreShownAgain() {
        open(reply("planned", NOW + 7200, "maya@paper.example"), preview = InboxPreview.None)
        assertEquals(2, banner().assertIsDisplayed().lines().size)
        assertFalse("maya@paper.example" in banner().name())
        rule.runOnIdle { vm.change(vm.settings.copy(preview = InboxPreview.One)) }
        rule.waitForIdle()
        assertEquals("To: maya@paper.example", banner().lines()[1])
        assertTrue(banner().name().startsWith("Reply in Outbox, To: maya@paper.example, Sends "))
        banner().performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertEquals(Place.Outbox, vm.place) }
        assertTrue(fake.operations("cancelSend").isEmpty())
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
}
