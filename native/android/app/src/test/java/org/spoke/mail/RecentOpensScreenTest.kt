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
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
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

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w1440dp-h900dp-land-mdpi")
class RecentOpensScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private val width = mutableStateOf(1440.dp)
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun start(enabled: Boolean = true, thread: String? = null, recipientCount: Int = 3, prepare: () -> Unit = {}) {
        fake.install()
        if (enabled) fake.tracking.connect("work")
        fake.openActivity.rows += OpenActivityRow("work", "event", "hidden@example.org", recipientCount, "Group proof", NOW - 100, NOW, true, thread)
        prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        activity.onActivity {
            val shell = ViewModelProvider(it, Shell.Factory)[Shell::class.java]
            it.setContent {
                SpokeTheme { Box(Modifier.fillMaxSize()) { Box(Modifier.width(width.value)) { Home(shell) } } }
            }
        }
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }
    private fun resize(dp: Int) { rule.runOnIdle { width.value = dp.dp }; rule.waitForIdle() }
    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun refreshed() = fake.operations("openActivity").filter { it["refresh"] == JsonPrimitive(true) }

    @Test fun opensIsHiddenWithoutTrackingInBothWideAndPhoneLayouts() {
        start(enabled = false)
        rule.onNode(hasText("Contact") and isHeading()).assertDoesNotExist()
        rule.onNodeWithText("No contact selected").assertDoesNotExist()
        button("Opens").assertDoesNotExist()
        assertTrue(refreshed().isEmpty())
        resize(411)
        rule.onNodeWithContentDescription("More").performClick()
        button("Recent opens").assertDoesNotExist()
        assertTrue(refreshed().isEmpty())
    }

    @Test fun unknownRecipientsShowSentMessageWithoutAnIdentity() {
        start(recipientCount = 0)
        button("Opens").performClick()
        rule.onNodeWithText("Sent message", useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("To 0 recipients", useUnmergedTree = true).assertDoesNotExist()
        rule.onNodeWithText("hidden@example.org", substring = true).assertDoesNotExist()
    }

    @Test fun wideTabShowsMailboxGroupCountSampleAndExpandableFirstLoadWithoutAddresses() {
        start()
        assertTrue(refreshed().isEmpty())
        button("Opens").assertIsDisplayed().performClick().assertIsSelected()
        assertEquals(1, refreshed().size)
        assertEquals(JsonNull, refreshed().single()["accountId"])
        rule.onNodeWithText("Image loads can come from proxies or scanners and do not prove a message was read.").assertIsDisplayed()
        rule.onNodeWithText("From alex@northwind.example").assertIsDisplayed()
        button("Group proof").assertHasClickAction().assertIsDisplayed()
        rule.onNodeWithText("To 3 recipients", useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("Sample", useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("hidden@example.org", substring = true).assertDoesNotExist()
        rule.onNodeWithText("Latest image load", substring = true, useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithContentDescription("Latest image load", substring = true).assertExists()
        rule.onNodeWithText("First image load", substring = true).assertDoesNotExist()
        rule.onNodeWithContentDescription("Show image load details").assertHeightIsAtLeast(48.dp).performClick()
        rule.onNodeWithText("First image load", substring = true, useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("Simulated image loads", useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("To 3 recipients", useUnmergedTree = true).assertIsDisplayed()
        rule.onNodeWithText("hidden@example.org", substring = true, useUnmergedTree = true).assertDoesNotExist()
        assertEquals(1, refreshed().size)
        rule.onNodeWithContentDescription("Refresh recent opens").performClick()
        assertEquals(2, refreshed().size)
        button("Contact").performClick()
        button("Opens").performClick()
        assertEquals(3, refreshed().size)
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun expandingOnlyOneCopyShowsItsCompleteAddressesAtDoubleTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        val owners = listOf("work", "personal")
        val stem = "north-america-quarterly-reports-and-invoicing-team"
        val senders = listOf("a", "b").map { "alex+$stem-$it@northwind.example" }
        val recipients = listOf("a", "b").map { "maya+$stem-$it@paper.example" }
        start {
            fake.tracking.connect("personal")
            val addresses = owners.zip(senders).toMap()
            fake.accounts.replaceAll { it.copy(email = addresses[it.id] ?: it.email) }
            fake.openActivity.rows.clear()
            owners.forEachIndexed { index, id ->
                fake.openActivity.rows += OpenActivityRow(id, "event", recipients[index], 1, "Proofs", NOW - 100,
                    NOW - index, true, threadId = if (index == 0) "quote" else null)
            }
        }
        rule.onNodeWithContentDescription("More").performClick()
        button("Recent opens").performClick()
        fun checkAddresses(index: Int, expanded: Boolean) {
            for (label in listOf("From ${senders[index]}", "To ${recipients[index]}")) {
                val results = mutableListOf<TextLayoutResult>()
                rule.onNodeWithText(label, useUnmergedTree = true).performScrollTo().assertIsDisplayed()
                    .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(results) }
                val layout = results.single()
                val last = layout.lineCount - 1
                if (expanded) {
                    assertTrue("$label still limited to ${layout.lineCount} lines", layout.lineCount > 2)
                    assertEquals(label.length, layout.getLineEnd(last, visibleEnd = true))
                    assertFalse(layout.hasVisualOverflow)
                    for (line in 0..last) assertFalse(layout.isLineEllipsized(line))
                } else {
                    assertEquals(2, layout.lineCount)
                    assertTrue(layout.isLineEllipsized(last))
                }
            }
        }
        for (index in owners.indices) {
            checkAddresses(index, expanded = false)
            rule.onAllNodesWithContentDescription("Show image load details")[index].performScrollTo().performClick()
            checkAddresses(index, expanded = true)
            checkAddresses(1 - index, expanded = false)
            rule.onNodeWithContentDescription("Hide image load details").performScrollTo().performClick()
            checkAddresses(index, expanded = false)
        }
        rule.onAllNodesWithContentDescription("Show image load details").onFirst().performScrollTo().performClick()
        button("To ${recipients.first()}").performScrollTo().performClick()
        rule.onNodeWithContentDescription("Close recent opens").assertDoesNotExist()
        activity.onActivity {
            val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            assertEquals(ThreadKey("work", "quote"), vm.opened)
            assertNull(vm.filter)
        }
        assertEquals(1, refreshed().size)
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun latestSourceFollowsRefreshAndKeepsTheFullSpokenTimeAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        rule.onNodeWithContentDescription("More").performClick()
        button("Recent opens").performClick()
        val latest = rule.onNodeWithText("Latest image load", substring = true, useUnmergedTree = true)
        val time = latest.fetchSemanticsNode().config[SemanticsProperties.ContentDescription].single()
        fun refresh(source: ImageLoadSource) {
            fake.openActivity.rows[0] = fake.openActivity.rows.single().copy(lastLoadSource = source)
            rule.onNodeWithContentDescription("Refresh recent opens").performScrollTo().performClick()
        }
        refresh(ImageLoadSource.agent)
        latest.performScrollTo().assertIsDisplayed().assert(hasText("Possibly an AI agent", substring = true))
            .assertContentDescriptionEquals("$time. Possibly an AI agent")
        rule.onNodeWithContentDescription("Show image load details").performScrollTo().performClick()
        rule.onNodeWithText("First image load", substring = true, useUnmergedTree = true)
            .performScrollTo().assertIsDisplayed().assert(!hasText("Possibly", substring = true))
        refresh(ImageLoadSource.unknown)
        latest.assertContentDescriptionEquals(time).assert(!hasText("Possibly", substring = true))
    }

    @Test fun phoneMenuOpensTheSameHistoryAndDismissesWithoutChangingTheMailbox() {
        start()
        resize(411)
        rule.onNodeWithContentDescription("More").performClick()
        button("Recent opens").performClick()
        button("Group proof").assertIsDisplayed()
        rule.onNode(hasText("All accounts") and hasAnySibling(hasText("Recent opens"))).assertIsDisplayed()
        assertEquals(1, refreshed().size)
        rule.onNodeWithContentDescription("Close recent opens").assertHeightIsAtLeast(48.dp).performClick()
        button("Group proof").assertDoesNotExist()
        assertEquals(1, refreshed().size)
    }

    @Test fun thePhoneContactSheetIncludesTheSameConditionalOpensTab() {
        start()
        resize(411)
        button(fake.thread(ThreadKey("work", "quote")).last().subject).performClick()
        rule.onNodeWithContentDescription("More").performClick()
        button("Contact").performClick()
        button("Opens").performClick().assertIsSelected()
        button("Group proof").assertIsDisplayed()
        assertEquals(1, refreshed().size)
        rule.onNodeWithContentDescription("Close contact").performClick()
        button("Group proof").assertDoesNotExist()
        rule.onNodeWithContentDescription("Back").assertIsDisplayed()
    }

    @Test fun trackingSettingsOfferTheirOwnScopedHistoryAndDisableItWhenTrackingIsOff() {
        start()
        resize(411)
        rule.onNodeWithContentDescription("More").performClick()
        button("Settings").performClick()
        rule.onNode(hasText("Work") and hasText("Image loads") and hasClickAction()).performScrollTo().performClick()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Recent opens"))
        button("Recent opens").performClick()
        button("Group proof").assertIsDisplayed()
        assertEquals(JsonPrimitive("work"), refreshed().single()["accountId"])
        rule.onNodeWithText("From alex@northwind.example", useUnmergedTree = true).assertDoesNotExist()
        rule.onNodeWithContentDescription("Close recent opens").performClick()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Show sample opens"))
        rule.onNode(hasText("Show sample opens") and isToggleable()).performClick().assertIsOff()
        button("Recent opens").assertDoesNotExist()
        back(); back()
        resize(1440)
        button("Opens").assertDoesNotExist()
        assertEquals(1, refreshed().size)
    }

    @Test fun linkedPhoneRowsJumpToTheCachedConversationAndCloseTheHistory() {
        start(thread = "quote")
        resize(411)
        rule.onNodeWithContentDescription("More").performClick()
        button("Recent opens").performClick()
        button("Group proof").performClick()
        rule.onNodeWithContentDescription("Close recent opens").assertDoesNotExist()
        rule.onNodeWithContentDescription("Back").assertIsDisplayed()
        activity.onActivity {
            val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            assertEquals(ThreadKey("work", "quote"), vm.opened)
            assertNull(vm.filter)
        }
    }
}
