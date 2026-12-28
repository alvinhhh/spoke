package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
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
import org.robolectric.shadows.ShadowLooper

/** Rules, cleanup, label search and inbox history through the real activity. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class OrganizationScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun start(prepare: TestHost.() -> Unit = {}) {
        fake.install(); host.prepare()
        activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun named(description: String) = rule.onNode(hasContentDescription(description) and hasClickAction())
    private fun tap(text: String) = button(text).performClick()
    private fun touch(description: String) = named(description).performClick()
    private fun field(label: String) = rule.onNode(hasText(label) and hasSetTextAction())
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun gone(text: String) = rule.onNodeWithText(text, substring = true).assertDoesNotExist()
    private fun titled(text: String) = rule.onNode(hasText(text) and isHeading()).assertIsDisplayed()
    /** The line of one account in a section of Settings, told apart by what it says. */
    private fun line(account: String, detail: String) = rule.onNode(hasText(account) and hasText(detail) and hasClickAction()).performScrollTo()
    private fun settings() { touch("More"); tap("Settings") }
    private fun FakeEngine.actions(action: String) = operations("rules").filter { it["action"] == JsonPrimitive(action) }

    @Test fun ruleFromAConversationIsPreviewedAppliedAndTurnedOn() {
        start()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        touch("More"); tap("Auto-labels and cleanup")
        titled("Auto-labels and cleanup"); titled("This conversation"); shown("alex@northwind.example")
        tap("Label mail from maya@paper.example")
        field("From").assertTextContains("maya@paper.example")
        // The label is what is missing.
        tap("Preview matches")
        shown("Enter a label.")
        field("Label").assertIsFocused().performTextInput("Paper")
        gone("Enter a label.")
        tap("Preview matches")
        titled("Matching mail"); shown("From maya@paper.example"); shown("0 of 2 selected")
        button("Add label").assertIsNotEnabled()
        val matches = rule.onAllNodes(hasText("Revised quote for the print run") and isToggleable())
        matches.assertCountEquals(2)[0].assertIsOff().performClick()
        shown("1 of 2 selected")
        tap("Select all"); shown("2 of 2 selected"); button("Select none").assertIsDisplayed()
        assertTrue(fake.actions("apply").isEmpty())
        tap("Add label")
        shown("2 messages labeled “Paper”")
        titled("New rule")
        tap("Save")
        shown("Rule saved. It is off."); tap("Turn on")
        named("Label new mail “Paper”").assertIsOn()
        assertEquals(listOf("Paper" to true), fake.organization.rules.getValue("work").map { it.label to it.enabled })
        back()
        shown("Auto-labels: Paper")
    }

    @Test fun labelComesOffOneConversationAndGoesBackOn() {
        start { runBlocking { engine.organizer.apply("work", LabelRule(label = "Paper", sender = "maya@paper.example"), listOf("q1")) } }
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        shown("Auto-labels: Paper")
        touch("More"); tap("Auto-labels and cleanup")
        shown("On 1 of 2 messages.")
        touch("Remove “Paper”")
        shown("Removed from 1 of 2 messages. Rules do not add it again.")
        touch("Restore “Paper”")
        shown("On 1 of 2 messages.")
        touch("Remove “Paper”"); back()
        gone("Auto-labels: Paper")
    }

    @Test fun labelsAddedInOneGoCanBeUndoneLater() {
        start { runBlocking { engine.organizer.apply("personal", LabelRule(label = "Studio", sender = "maya@paper.example"), listOf("p1")) } }
        settings(); rule.onAllNodes(hasText("No rules on") and hasClickAction())[1].performScrollTo().performClick()
        shown("alex@harbor.example")
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasContentDescription("Undo “Studio” on 1 message"))
        touch("Undo “Studio” on 1 message")
        shown("“Studio” removed from 1 message")
        rule.onNodeWithText("Labels added to existing mail").assertDoesNotExist()
        back()
        // Settings is still where it was.
        line("Personal", "No rules on").assertIsDisplayed()
    }

    @Test fun cleanupShowsTheMailAndAsksBeforeItArchives() {
        start { fake.messages += listOf(oldMail(1, 30), oldMail(2, 20)) }
        settings(); line("Personal", "No rules on").performClick()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Move older mail from one sender to Done"))
        rule.onNode(hasText("Move older mail from one sender to Done") and hasClickAction()).performClick()
        field("Sender’s address").performTextInput("news")
        tap("Show mail")
        shown("Enter a complete address.")
        // What was typed is still there.
        field("Sender’s address").assertTextContains("news").performTextInput("@studio.example")
        tap("Show mail")
        shown("news@studio.example"); shown("at least 7 days old")
        rule.onNode(hasText("Studio news 1") and isToggleable()).performClick()
        tap("Done")
        shown("Mark 1 thread done?"); shown("on this device only")
        assertTrue(fake.operations("cleanupArchive").isEmpty())
        tap("Cancel")
        assertTrue(fake.operations("cleanupArchive").isEmpty())
        tap("Done"); rule.onAllNodes(hasText("Done") and hasClickAction()).onLast().performClick()
        assertEquals("archive", fake.messages.first { it.id == "old1" }.folder)
        assertEquals("inbox", fake.messages.first { it.id == "old2" }.folder)
        shown("Moved to Done · #1"); tap("Undo")
        assertEquals("inbox", fake.messages.first { it.id == "old1" }.folder)
    }

    @Test fun senderWithNothingToArchiveIsAnsweredPlainly() {
        start()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        touch("More"); tap("Auto-labels and cleanup")
        tap("Move older mail from maya@paper.example to Done")
        shown("No older mail to move to Done")
        rule.onNodeWithText("Select all").assertDoesNotExist()
        rule.onNode(hasText("Done") and hasClickAction()).assertDoesNotExist()
    }

    @Test fun unsavedRuleIsNotLostWithoutAsking() {
        start()
        settings(); line("Work", "No rules on").performClick()
        rule.onNode(hasText("Newsletters") and hasClickAction()).performClick()
        field("Label").performTextReplacement("Letters")
        touch("Back")
        shown("Discard changes?"); tap("Keep editing")
        field("Label").assertTextContains("Letters")
        back(); tap("Discard")
        titled("Auto-labels and cleanup")
        assertTrue(fake.actions("save").isEmpty())
    }

    @Test fun rulesAndReviewsSurviveRotation() {
        start()
        settings(); line("Work", "No rules on").performClick()
        tap("New rule")
        field("Label").performTextInput("Paper"); field("From").performTextInput("paper.example")
        activity.recreate(); rule.waitForIdle()
        field("Label").assertTextContains("Paper")
        tap("Preview matches"); tap("Select all")
        activity.recreate(); rule.waitForIdle()
        shown("2 of 2 selected")
    }

    @Test fun searchOffersLabelsFromRules() {
        start { runBlocking { engine.organizer.apply("work", LabelRule(label = "Print shop", sender = "maya@paper.example"), listOf("q1")) } }
        touch("Search"); tap("Label")
        shown("Search by label"); tap("Print shop")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS); rule.waitForIdle()
        rule.onNode(hasSetTextAction()).assertTextContains("label:\"Print shop\" ")
        rule.onNode(hasText("Revised quote for the print run") and hasClickAction()).assertIsDisplayed()
        gone("Saturday at the ceramics studio")
        touch("Clear search"); tap("Label")
        field("Label").performTextInput("nowhere"); tap("Search")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS); rule.waitForIdle()
        shown("No matches for “label:nowhere”")
    }

    // Inbox history

    private fun clearInbox() {
        rule.onNode(hasText("Tide tables", substring = true) and hasClickAction()).performTouchInput { longClick() }
        tap("Select all"); touch("Done")
    }

    @Test fun emptyInboxSaysWhatWasClearedUntilItIsUndone() {
        start {
            fake.messages.removeAll { it.accountId == "personal" && it.folder == "inbox" && it.id != "p5" }
            fake.organization.remember("personal", streak = 2)
        }
        tap("Inbox"); tap("alex@harbor.example")
        clearInbox()
        shown("Inbox clear"); shown("Cleared 3 days in a row")
        tap("Undo")
        gone("Cleared")
        shown("Tide tables")
    }

    @Test fun historyCanBePausedAndErased() {
        start { fake.organization.remember("personal", streak = 3, days = 12) }
        settings(); line("Personal", "Cleared 3 days in a row").performClick()
        titled("Inbox Zero"); shown("alex@harbor.example")
        shown("5 threads in the inbox")
        rule.onNode(hasText("Days cleared") and hasText("12")).assertIsDisplayed()
        rule.onNode(hasText("3 days in a row") and hasText("Reached")).assertIsDisplayed()
        rule.onNode(hasText("7 days in a row")).assert(hasStateDescription("Not reached"))
        button("Count cleared days").assertIsOn().performClick()
        shown("Paused. The history is kept.")
        rule.onNode(hasText("Days cleared") and hasText("12")).assertIsDisplayed()
        button("Erase history").performScrollTo().performClick()
        shown("Erase this history?")
        assertTrue(fake.operations("achievements").none { it["action"] == JsonPrimitive("reset") })
        tap("Erase")
        rule.onNodeWithText("Milestones").assertDoesNotExist()
        button("Count cleared days").assertIsOff()
        back()
        line("Personal", "Off").assertIsDisplayed()
        // The other account is untouched.
        line("Work", "4 threads in the inbox").assertIsDisplayed()
    }

    @Test fun connectedMailCountsNothingUntilSomeoneTurnsItOn() {
        start { fake.accounts.replaceAll { it.copy(sample = false) }; settings = Settings(sample = false) }
        settings(); line("Northwind", "Off").performClick()
        button("Count cleared days").assertIsOff()
        rule.onNodeWithText("Milestones").assertDoesNotExist()
        tap("Count cleared days")
        titled("Milestones")
        assertEquals(listOf("work"), fake.operations("achievements").filter { it["action"] == JsonPrimitive("enable") }.map { it.getValue("accountId").jsonPrimitive.content })
    }

    // Size and theme

    private fun everyScreen() {
        fun look(screen: String) = check(screen)
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Revised quote", substring = true))
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        touch("More"); rule.onNode(hasText("Auto-labels and cleanup") and hasClickAction()).performScrollTo().performClick(); look("overview")
        val list = rule.onNode(hasScrollToIndexAction())
        list.performScrollToNode(hasText("Label mail from maya@paper.example"))
        tap("Label mail from maya@paper.example"); look("rule")
        field("Label").performScrollTo().performTextInput("Paper")
        button("Files").performScrollTo().performClick(); look("files"); tap("Close")
        button("Label new mail").performScrollTo().assertIsDisplayed()
        button("Save").assertIsDisplayed()
        tap("Preview matches"); look("review")
        tap("Select all"); button("Add label").assertIsDisplayed().performClick(); tap("Save")
        list.performScrollToNode(hasContentDescription("Label new mail “Paper”")); look("rules")
        list.performScrollToNode(hasContentDescription("Undo “Paper” on 2 messages")); look("changes")
        back(); back()
        settings(); line("Work", "4 threads in the inbox"); look("settings"); line("Work", "4 threads in the inbox").performClick(); look("history")
        titled("Inbox Zero")
        shown("alex@northwind.example")
        rule.onNodeWithText("100 days in a row").performScrollTo().assertIsDisplayed(); look("milestones")
        back(); back()
        touch("Search"); look("search"); button("Label").performScrollTo().performClick(); look("label search")
    }

    @Test fun controlsAreLargeEnoughToTouch() { start(); everyScreen() }
    @Test fun everythingStaysReachableAtTheLargestTextSize() { RuntimeEnvironment.setFontScale(2f); start(); everyScreen() }
    @Config(qualifiers = "w411dp-h891dp-night-420dpi")
    @Test fun screensWorkInTheDarkTheme() { start(); everyScreen() }
    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun wideWindowGivesThePagesTheReadingColumn() {
        start()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.onAllNodes(hasContentDescription("More") and hasClickAction()).onLast().performClick(); tap("Auto-labels and cleanup")
        shown("This conversation")
        val width = rule.onNode(hasScrollToIndexAction()).getUnclippedBoundsInRoot().run { right - left }
        width.assertIsEqualTo(ReadingWidth, "page width", 1.dp)
        back()
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
    }

    /** Every control is at least 48dp in both directions, unless something cuts it off. */
    private fun check(screen: String) {
        val nodes = rule.onAllNodes(hasClickAction() or hasSetTextAction()).fetchSemanticsNodes()
        assertTrue(nodes.isNotEmpty())
        val least = with(rule.density) { 48.dp.toPx() } - 1
        for (node in nodes) {
            val area = node.touchBoundsInRoot
            val window = generateSequence(node) { it.parent }.last().boundsInRoot
            val cut = area.left <= window.left || area.right >= window.right || area.top <= window.top || area.bottom >= window.bottom ||
                area.height < node.size.height - 1 || area.width < node.size.width - 1
            if (!cut) assertTrue("$screen: ${node.name()} is ${area.width} x ${area.height}", area.width >= least && area.height >= least)
        }
    }
    private fun SemanticsNode.name() = config.getOrNull(SemanticsProperties.Text)?.joinToString() ?: config.getOrNull(SemanticsProperties.ContentDescription)
}
