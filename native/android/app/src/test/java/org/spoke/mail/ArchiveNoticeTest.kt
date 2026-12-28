package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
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
@Config(application = TestApp::class, qualifiers = "w320dp-h640dp-mdpi")
class ArchiveNoticeTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox
    private val quote = ThreadKey("work", "quote")
    private val weekend = ThreadKey("personal", "weekend")

    private fun start(sample: Boolean = true, preview: InboxPreview = InboxPreview.One, prepare: () -> Unit = {}) {
        fake.install(sample)
        host.settings = Settings(sample = sample, preview = preview)
        prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity { vm = ViewModelProvider(it)[Shell::class.java].mailbox!! }
    }

    @After fun stop() {
        if (::activity.isInitialized) activity.close()
        RuntimeEnvironment.setFontScale(1f)
    }

    private fun archive(key: ThreadKey) {
        rule.runOnIdle { vm.act(Target.One(key), Mutation.archive) }
        rule.waitForIdle()
    }
    private fun undo(text: String) = rule.onNode(hasText("Undo") and hasContentDescription("Undo: $text") and hasClickAction())
    private fun notice(): String = rule.runOnIdle { vm.notice!!.text }

    @Test fun shortReceiptAndUndoShareOneLineOnANarrowPhone() {
        start(preview = InboxPreview.None)
        archive(quote)
        val text = notice()
        val label = rule.onNodeWithText(text).assertIsDisplayed().getBoundsInRoot()
        val action = undo(text).assertIsDisplayed().getBoundsInRoot()
        assertTrue(label.top >= action.top && label.bottom <= action.bottom && label.right <= action.left)
        undo(text).performTouchInput { click() }
        rule.onNodeWithText(text).assertDoesNotExist()
    }

    @Test fun confirmedClearInboxOpensDoneInTheSameAccount() {
        start()
        rule.runOnIdle { vm.narrow("personal") }
        rule.waitForIdle()
        rule.runOnIdle { vm.selectAll(); vm.act(Target.Selection, Mutation.archive) }
        rule.waitForIdle()
        rule.onNode(hasText("Inbox clear") and isHeading()).assertIsDisplayed()
        rule.onNodeWithText("Go to Done").assertIsDisplayed().performClick()
        rule.waitForIdle()
        rule.runOnIdle {
            assertEquals("personal", vm.filter)
            assertEquals(Folder.archive, vm.folder)
        }
        rule.onNode(hasText("Done") and isHeading()).assertIsDisplayed()
    }

    @Test fun hiddenMailOpensSnoozedForTheSameAccountAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start {
            for (mail in fake.messages.filter { it.folder == "inbox" }) {
                fake.snoozed[ThreadKey(mail.accountId, mail.threadId)] = fake.now() + 3600
            }
        }
        rule.runOnIdle { vm.narrow("personal") }
        rule.waitForIdle()
        rule.onNodeWithText("Inbox clear").assertDoesNotExist()
        rule.onNodeWithText("Go to Done").assertDoesNotExist()
        for (text in listOf("No visible mail in Inbox", "View Snoozed")) {
            val layouts = mutableListOf<TextLayoutResult>()
            rule.onNodeWithText(text, useUnmergedTree = true)
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            val layout = layouts.single()
            assertFalse("$text overflowed ${layout.size} (${layout.lineCount} lines, width=${layout.didOverflowWidth}, height=${layout.didOverflowHeight})",
                layout.hasVisualOverflow)
        }
        val action = rule.onNodeWithText("View Snoozed").performScrollTo().assertIsDisplayed()
        val bounds = action.getBoundsInRoot()
        val root = rule.onRoot().getBoundsInRoot()
        assertTrue(bounds.left >= root.left && bounds.right <= root.right && bounds.bottom - bounds.top >= 48.dp)
        action.performClick()
        rule.waitForIdle()
        rule.runOnIdle {
            assertEquals("personal", vm.filter)
            assertEquals(Folder.snoozed, vm.folder)
            assertTrue(vm.page!!.rows.any { it.key == weekend })
        }
    }

    @Test fun unavailableInboxCanRefreshWithoutOfferingDoneOrSnoozed() {
        start {
            fake.messages.removeAll { it.folder == "inbox" }
            fake.failures["achievements"] = "unavailable"
        }
        rule.onNodeWithText("Inbox status unavailable").assertIsDisplayed()
        rule.onNodeWithText("Go to Done").assertDoesNotExist()
        rule.onNodeWithText("View Snoozed").assertDoesNotExist()
        fake.failures.remove("achievements")
        rule.onNodeWithText("Refresh").performClick()
        rule.onNodeWithText("Inbox clear").assertIsDisplayed()
        rule.onNodeWithText("Refresh").assertDoesNotExist()
    }

    @Test fun incompleteInboxShowsDownloadedScopeWithoutClearOrDoneNavigation() {
        start(prepare = {
            fake.answers["list"] = Json.encodeToJsonElement(Page(emptyList(), more = false,
                incomplete = true, offline = false, version = 1))
        })
        rule.onNodeWithText("No downloaded mail in Inbox").assertIsDisplayed()
        rule.onNodeWithText("Some mail has not been downloaded yet.").assertIsDisplayed()
        rule.onNodeWithText("Inbox clear").assertDoesNotExist()
        rule.onNodeWithText("Go to Done").assertDoesNotExist()
    }

    @Test fun adjacentArchivesKeepBothNamedUndoActionsReachableAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start(prepare = {
            fake.messages.replaceAll { message ->
                if (message.threadId == weekend.threadId) message.copy(subject = "Studio arrangements ".repeat(20)) else message
            }
        })
        archive(quote)
        val first = notice()
        assertEquals("Moved to Done: Revised quote for the print run", first)
        rule.onNodeWithText(first).assertIsDisplayed()
        val staleClick = undo(first).fetchSemanticsNode().config[SemanticsActions.OnClick].action!!

        archive(weekend)
        assertEquals(first, notice())
        undo(first).performTouchInput { click() }
        rule.waitForIdle()
        assertEquals(1, fake.operations("undo").size)
        assertTrue(fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(fake.thread(weekend).all { it.folder == "archive" })
        val latest = notice()
        assertNotEquals(first, latest)
        assertTrue(latest.startsWith("Moved to Done · Action 2: Studio arrangements"))
        assertTrue(latest.length <= "Moved to Done · Action 2: ".length + 40)
        rule.onNodeWithText(latest).assertIsDisplayed()
        val button = undo(latest).assertIsDisplayed()
        val bounds = button.getBoundsInRoot()
        val root = rule.onRoot().getBoundsInRoot()
        assertTrue(bounds.left >= root.left && bounds.right <= root.right)
        assertTrue(bounds.top >= root.top && bounds.bottom <= root.bottom)
        assertTrue(bounds.right - bounds.left >= 48.dp && bounds.bottom - bounds.top >= 48.dp)

        // An outgoing snackbar's captured action cannot restore the newly offered receipt.
        rule.runOnIdle { staleClick() }
        rule.waitForIdle()
        assertEquals(1, fake.operations("undo").size)
        button.performTouchInput { click() }
        rule.waitForIdle()
        assertEquals(2, fake.operations("undo").size)
        assertTrue(fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(fake.thread(weekend).all { it.folder == "inbox" })
    }

    @Test fun repeatedSendersUseTheSubjectAndNeverIncludeMessageBody() {
        start(prepare = {
            fake.messages.replaceAll { it.copy(senderName = "Same sender", body = "Private body marker") }
        })
        archive(quote)
        val text = notice()
        assertEquals("Moved to Done: Revised quote for the print run", text)
        assertFalse(text.contains("Private body marker"))
        undo(text).assertIsDisplayed()
    }

    @Test fun connectedMailKeepsItsNoticeAndAccessibleActionGeneric() {
        start(sample = false)
        checkPrivateOffers()
    }

    @Test fun disabledPreviewsKeepSampleConversationDetailsOutOfTheNoticeAndAction() {
        start(preview = InboxPreview.None)
        checkPrivateOffers()
    }

    private fun checkPrivateOffers() {
        archive(quote)
        archive(weekend)
        assertEquals("Moved to Done", notice())
        undo("Moved to Done").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertTrue(fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(fake.thread(weekend).all { it.folder == "archive" })
        assertEquals("Moved to Done · Action 2", notice())
        undo("Moved to Done · Action 2").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertEquals(2, fake.operations("undo").size)
        assertTrue(fake.thread(weekend).all { it.folder == "inbox" })
    }

    @Test fun disablingPreviewsRedactsTheCurrentAndQueuedOffersWithoutChangingTheirReceipts() {
        start()
        archive(quote)
        val named = notice()
        val staleClick = undo(named).fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        archive(weekend)
        rule.runOnIdle { vm.change(vm.settings.copy(preview = InboxPreview.None)) }
        rule.waitForIdle()
        assertEquals("Moved to Done", notice())
        rule.onNodeWithText(named).assertDoesNotExist()
        rule.runOnIdle { staleClick() }
        rule.waitForIdle()
        assertTrue(fake.operations("undo").isEmpty())
        undo("Moved to Done").performClick()
        rule.waitForIdle()
        assertEquals("Moved to Done · Action 2", notice())
        undo("Moved to Done · Action 2").assertIsDisplayed()
        assertTrue(fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(fake.thread(weekend).all { it.folder == "archive" })
    }

    @Test fun groupedArchivesHaveDistinctOffersAndRestoreOnlyTheirOwnKeys() {
        start()
        fun archivePair(): Set<ThreadKey> {
            val keys = rule.runOnIdle { vm.page!!.rows.take(2).map { it.key }.toSet() }
            assertEquals(2, keys.size)
            rule.runOnIdle {
                keys.forEach(vm::toggle)
                vm.act(Target.Selection, Mutation.archive)
            }
            rule.waitForIdle()
            return keys
        }
        val firstKeys = archivePair()
        val first = notice()
        assertEquals("2 threads moved to Done", first)
        val latestKeys = archivePair()
        assertEquals(first, notice())
        undo(first).performClick()
        rule.waitForIdle()
        assertTrue(firstKeys.all { key -> fake.thread(key).all { it.folder == "inbox" } })
        assertTrue(latestKeys.all { key -> fake.thread(key).all { it.folder == "archive" } })
        val latest = notice()
        assertEquals("2 threads moved to Done · Action 2", latest)
        undo(latest).performClick()
        rule.waitForIdle()
        assertTrue(firstKeys.all { key -> fake.thread(key).all { it.folder == "inbox" } })
        assertTrue(latestKeys.all { key -> fake.thread(key).all { it.folder == "inbox" } })
        assertEquals(2, fake.operations("undo").size)
    }

    @Test fun nextActionReachesTheSecondUndoBeforeTheFirstExpires() {
        start(preview = InboxPreview.None)
        archive(quote)
        archive(weekend)
        rule.onNodeWithContentDescription("Next action, 1 of 2").assertIsDisplayed().performClick()
        rule.waitForIdle()
        rule.onNodeWithContentDescription("Next action, 2 of 2").assertIsDisplayed()
        undo("Moved to Done · Action 2").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertTrue(fake.thread(weekend).all { it.folder == "inbox" })
        assertTrue(fake.thread(quote).all { it.folder == "archive" })
        undo("Moved to Done").assertIsDisplayed()
    }
}
