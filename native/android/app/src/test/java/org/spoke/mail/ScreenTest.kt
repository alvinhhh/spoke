package org.spoke.mail

import android.content.res.Configuration
import android.os.Bundle
import android.os.Parcel
import android.os.SystemClock
import android.text.format.DateFormat
import android.view.InputDevice
import android.view.KeyEvent
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.ResolvedTextDirection
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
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

/** Drives the real activity and checks what each touch or accessibility action asks the engine to do. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
@OptIn(ExperimentalTestApi::class)
class ScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun start(prepare: TestHost.() -> Unit = {}) { host.prepare(); activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle() }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    /** Lets time pass for work that waits, such as a search while someone types. */
    private fun idle(milliseconds: Long) { ShadowLooper.idleMainLooper(milliseconds, TimeUnit.MILLISECONDS); rule.waitForIdle() }
    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun row(subject: String) = rule.onNode(hasText(subject, substring = true) and hasClickAction())
    private val quote get() = row("Revised quote")
    private val weekend get() = row("Saturday at the ceramics studio")
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()
    private fun touch(description: String) = rule.onNode(hasContentDescription(description) and hasClickAction()).performClick()
    private fun field(name: String) = rule.onNode(hasContentDescription(name) and hasSetTextAction())
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun mutations() = fake.operations("mutate").map { request ->
        request.getValue("action").jsonObject.getValue("kind").jsonPrimitive.content to
            request.getValue("keys").jsonArray.map { it.jsonObject.getValue("threadId").jsonPrimitive.content }
    }

    // List

    @Test fun retryOpensTheSameConversationAfterLocalStorageRecovers() {
        start()
        fake.loseReply += "thread"
        quote.performClick()
        shown("Cannot open local mail")
        assertTrue(fake.operations("markViewedRead").isEmpty())
        tap("Try again")
        shown("The new quote is USD 650")
        rule.onAllNodesWithText("Cannot open local mail", substring = true).assertCountEquals(0)
        assertEquals(1, fake.operations("markViewedRead").size)
        assertTrue(fake.operations("loadMessage").isEmpty())
        back()
        quote.assertIsDisplayed()
    }

    @Test fun rowOpensItsThreadAndBackReturns() {
        start()
        quote.performClick()
        shown("The new quote is USD 650")
        rule.onAllNodesWithText("maya@paper.example to alex@northwind.example").onLast().assertIsDisplayed()
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
        back()
        quote.assertIsDisplayed()
            .assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
        assertEquals(1, fake.operations("markViewedRead").size)
        assertTrue(mutations().isEmpty())
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun mouseHoverLeavesMailUnchangedAndClickOpensItsThread() {
        start()
        fun assertMailUnchanged() {
            quote.assertIsDisplayed().assert(hasStateDescription("Unread"))
                .assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.Selected))
            rule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.ToggleableState)).assertCountEquals(0)
            rule.onNodeWithContentDescription("Compose").assertIsDisplayed()
            assertTrue(fake.operations("thread").isEmpty())
            assertTrue(fake.operations("markViewedRead").isEmpty())
            assertTrue(mutations().isEmpty())
        }
        quote.performMouseInput { enter(center) }
        assertMailUnchanged()
        quote.performMouseInput { exit() }
        assertMailUnchanged()
        quote.performMouseInput { enter(center); click() }
        shown("The new quote is USD 650")
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
    }

    @Test fun rowsAreGroupedByDayAndSayWhatIsUnread() {
        start()
        rule.onNode(hasText("Inbox") and isHeading() and hasClickAction()).assertIsDisplayed()
        rule.onNode(hasText("Today") and isHeading()).assertIsDisplayed()
        quote.assert(hasStateDescription("Unread"))
        val list = rule.onNode(hasScrollToIndexAction())
        list.performScrollToNode(hasText("Yesterday") and isHeading())
        list.performScrollToNode(hasText("Winter seed exchange"))
        row("Winter seed exchange").assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
    }

    // Unread is also a status on the expandable message header.
    private val unreadFilter get() = rule.onNode(hasText("Unread") and hasClickAction() and
        SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Checkbox))

    @Test fun oneTapShowsUnreadInboxMailAndAnotherRestoresIt() {
        start()
        unreadFilter.assertIsNotSelected().performClick().assertIsSelected()
        quote.assertIsDisplayed()
        row("Studio visit").assertDoesNotExist()
        rule.onNode(hasText("All accounts") and isHeading()).assertIsDisplayed()
        unreadFilter.performClick().assertIsNotSelected()
        row("Studio visit").assertIsDisplayed()
        tap("Inbox"); tap("Sent")
        rule.onNode(hasText("Unread") and hasClickAction()).assertDoesNotExist()
    }

    @Test fun noUnreadMailIsNotAnEmptyInbox() {
        start { fake.install().messages.replaceAll { it.copy(unread = false) } }
        tap("Inbox"); tap("alex@northwind.example")
        unreadFilter.performClick()
        shown("No unread mail in Inbox")
        rule.onNodeWithText("Inbox clear").assertDoesNotExist()
        tap("Show Inbox")
        unreadFilter.assertIsNotSelected()
        quote.assertIsDisplayed()
        weekend.assertDoesNotExist()
    }

    @Test fun unreadFilterSaysWhenMailIsMissing() {
        start { fake.install().messages.replaceAll { it.copy(unread = false) }; fake.incomplete = true }
        unreadFilter.performClick()
        shown("No downloaded unread mail in Inbox")
        shown("Some mail has not been downloaded yet.")
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun unreadFilterLeavesRoomForTheHeadingWithLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        val heading = rule.onNode(hasText("Inbox") and isHeading()).assertIsDisplayed().getBoundsInRoot()
        assertTrue(unreadFilter.assertIsDisplayed().getBoundsInRoot().top >= heading.bottom)
        unreadFilter.performClick().assertIsSelected()
        quote.assertIsDisplayed()
    }

    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun unreadFilterKeepsTheReaderOpenOnATablet() {
        start()
        rule.onNode(hasText("All unread") and hasClickAction()).assertIsDisplayed()
        quote.performClick()
        unreadFilter.performClick().assertIsSelected()
        quote.assertDoesNotExist()
        row("Studio visit").assertDoesNotExist()
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
        unreadFilter.performClick().assertIsNotSelected()
        row("Studio visit").assertIsDisplayed()
    }

    private fun stopReminder(recipient: String) = rule.onNode(hasText("Stop reminder") and
        hasContentDescription("Stop reminder, $recipient, ", substring = true) and hasClickAction())

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun stopReminderInTheListLeavesTheNextReminderAndMailInPlace() {
        val key = ThreadKey("work", "quote")
        val first = FollowUp("sent", "revision", NOW + 3600, "client@example.org")
        val next = FollowUp("other", "revision2", NOW + 7200, "other@example.org")
        start { fake.install().followUps[key] = listOf(first, next) }
        tap("Inbox")
        rule.onNode(hasText("Follow-ups") and hasClickAction()).performScrollTo().performClick()
        val date = rule.onNodeWithText("if no reply · 2 follow-ups", substring = true, useUnmergedTree = true)
        val button = stopReminder("client@example.org").assertIsDisplayed()
        val dateBounds = date.assertIsDisplayed().getUnclippedBoundsInRoot()
        val buttonBounds = button.getUnclippedBoundsInRoot()
        assertTrue(dateBounds.bottom <= buttonBounds.top || dateBounds.right <= buttonBounds.left)
        button.performClick()
        assertEquals(listOf(next), fake.followUps.getValue(key))
        stopReminder("other@example.org").assertIsDisplayed()
        assertTrue(fake.operations("thread").isEmpty())
        assertTrue(mutations().isEmpty())
    }

    @Test fun followUpActionsLeaveTheRowTapForOpeningMail() {
        val key = ThreadKey("work", "quote")
        val recipient = "client@example.org"
        start { fake.install().followUps[key] = listOf(FollowUp("sent", "revision", NOW - 10, recipient)) }
        tap("Inbox")
        rule.onNode(hasText("Follow-ups") and hasClickAction()).performScrollTo().performClick()
        rule.onNode(hasText("Overdue") and isHeading()).assertIsDisplayed()
        quote.assert(hasText(recipient) and hasContentDescription("Overdue", substring = true))
        rule.onNodeWithText("if no reply", substring = true).assertDoesNotExist()
        rule.onNode(hasContentDescription("Reschedule follow-up, $recipient", substring = true) and hasClickAction()).performClick()
        shown("Pick a date and time")
        shown("Tomorrow morning")
        tap("In an hour")
        rule.onNode(hasText("Upcoming") and isHeading()).assertIsDisplayed()
        assertTrue(fake.operations("thread").isEmpty())
        assertEquals(NOW + 3600, fake.followUps.getValue(key).single().due)
        quote.performClick()
        shown("Follow up with $recipient")
        rule.onNode(hasText("Upcoming · ", substring = true) and hasText("if no reply", substring = true)).assertIsDisplayed()
        rule.onNode(hasText("Done") and hasClickAction()).assertDoesNotExist()
        val actions = rule.onNode(hasScrollToIndexAction()).fetchSemanticsNode().config[SemanticsActions.CustomActions]
        assertTrue(actions.any { it.label == "Done" })
        stopReminder(recipient).assertIsDisplayed().performClick()
        rule.onNodeWithText("Follow up with $recipient").assertDoesNotExist()
        assertTrue(mutations().isEmpty())
        tap("Undo")
        shown("Follow up with $recipient")
    }

    @Test fun threadCountAndDraftStatusAreSeparate() {
        start {
            val row = Row("work", "quote", "Maya Patel", "Revised quote", "", NOW, true, false, 2, false,
                "important", "", "inbox", hasDraft = true)
            fake.answers["list"] = Json.encodeToJsonElement(Page(listOf(row,
                row.copy(accountId = "personal", threadId = "weekend", subject = "Personal message", count = 1, hasDraft = false)),
                false, false, false, 1))
        }
        quote.assert(hasText("(2)") and hasText("Draft"))
            .assert(hasContentDescription("Maya Patel, 2 messages, Draft, Revised quote", substring = true))
        fun bounds(text: String) = rule.onNodeWithText(text, useUnmergedTree = true).assertIsDisplayed().getBoundsInRoot()
        val count = bounds("(2)")
        val account = bounds("Work")
        val subject = bounds("Revised quote")
        val draft = bounds("Draft")
        assertTrue(account.left >= count.right && account.top < count.bottom)
        assertTrue(draft.left >= subject.right && draft.top < subject.bottom)
        assertTrue(draft.top >= account.bottom)
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun narrowMailKeepsTheDeadlineAboveTheAccount() = checkMailWrapping()

    @Test fun largeMailKeepsTheDeadlineAboveTheAccount() {
        RuntimeEnvironment.setFontScale(2f)
        checkMailWrapping()
    }

    private fun checkMailWrapping() {
        val subject = "Review the revised print estimate by Friday at noon"
        val preview = "Please confirm by Friday at noon."
        start {
            settings = settings.copy(preview = InboxPreview.Two)
            val mail = Row("work", "quote", "Maya Patel", subject, preview, NOW, true, true, 2, true,
                "important", "", "inbox", hasDraft = true)
            fake.answers["list"] = Json.encodeToJsonElement(Page(listOf(mail,
                mail.copy(accountId = "personal", threadId = "weekend", subject = "Personal message", preview = "",
                    count = 1, hasAttachments = false, starred = false, hasDraft = false)), false, false, false, 1))
        }
        row(subject).assert(hasStateDescription("Unread")).assert(hasContentDescription(
            "Maya Patel, 2 messages, Draft, $subject, Has files, Starred, Work", substring = true))
        fun part(text: String) = rule.onNodeWithText(text, useUnmergedTree = true).assertIsDisplayed()
        for (text in listOf(subject, preview, "Draft", "Work")) {
            val layouts = mutableListOf<TextLayoutResult>()
            part(text).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            val layout = layouts.single()
            // On a fractional density Compose can report didOverflowWidth
            // for a line which actually ends inside its rounded pixel box.
            val last = layout.lineCount - 1
            assertEquals(text.length, layout.getLineEnd(last, visibleEnd = true))
            assertTrue(layout.getLineBottom(last) <= layout.size.height + 0.5f)
            for (line in 0..last) {
                assertFalse("$text was ellipsized", layout.isLineEllipsized(line))
                assertTrue("$text ran off the left", layout.getLineLeft(line) >= -0.5f)
                assertTrue("$text ran off the right", layout.getLineRight(line) <= layout.size.width + 0.5f)
            }
            if (text == subject) assertTrue(layout.lineCount > 1)
        }
        val bottom = part(preview).getBoundsInRoot().bottom
        assertTrue(part("Work").getBoundsInRoot().top >= bottom)
        assertTrue(part("Draft").getBoundsInRoot().top >= bottom)
    }

    @Test fun missingMailIsMentionedAfterTheLastRow() {
        val note = "Some mail has not been downloaded yet."
        start { fake.incomplete = true }
        quote.assertIsDisplayed()
        rule.onNodeWithText(note).assertDoesNotExist()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(note))
        shown(note)
        tap("Inbox"); tap("Snoozed")
        shown("Nothing in Snoozed")
        shown(note)
    }

    @Test fun headingLeadsToEveryAccountAndMailbox() {
        start()
        tap("Inbox"); tap("alex@harbor.example")
        quote.assertDoesNotExist()
        // The heading names the account now, so the rows no longer do.
        weekend.assert(hasText("Personal").not())
            .assert(hasContentDescription("Personal, alex@harbor.example", substring = true))
        rule.onNode(hasText("alex@harbor.example") and isHeading()).assertIsDisplayed()
        rule.onNodeWithContentDescription("Switch account").assert(hasStateDescription("alex@harbor.example"))
        tap("Inbox"); tap("Done")
        shown("Nothing in Done")
        tap("Done"); tap("All accounts")
        row("Forwarding request").assertIsDisplayed()
        back()
        quote.assertIsDisplayed()
    }

    @Test fun lastConversationScrollsClearOfFloatingCompose() {
        val rows = (1..14).map { Row("work", "id$it", "Maya Patel", "Mail $it", "Preview", NOW, true, false,
            1, false, "important", "", "inbox") }
        start { fake.answers["list"] = Json.encodeToJsonElement(Page(rows, false, false, false, 1)) }
        val list = rule.onNode(hasScrollToIndexAction())
        val compose = rule.onNodeWithContentDescription("Compose").assertIsDisplayed()
            .assertWidthIsEqualTo(56.dp).assertHeightIsEqualTo(56.dp).getBoundsInRoot()
        val bounds = list.getBoundsInRoot()
        assertTrue(compose.bottom < bounds.bottom && compose.left > (bounds.left + bounds.right) / 2)
        val first = rule.onNode(hasText("Mail 1") and hasClickAction()).getBoundsInRoot()
        val height = first.bottom - first.top
        assertTrue("Unexpected inbox row height $height", height in 84.dp..88.dp)
        list.performScrollToIndex(rows.size) // One heading, then the conversations.
        assertTrue(row("Mail 14").assertIsDisplayed().getBoundsInRoot().bottom <= compose.top)
    }

    /** Enough mail from both accounts to scroll, with the largest text on a small phone. */
    private fun startSmallAndLarge() {
        RuntimeEnvironment.setFontScale(2f)
        start {
            fake.install()
            val templates = listOf("work", "personal").map { id -> fake.messages.first { it.accountId == id && it.folder == "inbox" } }
            fake.messages.clear()
            fake.messages += (10..29).map { number ->
                templates[number % 2].copy(id = "m$number", threadId = "t$number", subject = "Order $number",
                    body = "Details of order $number", at = NOW - number, folder = "inbox")
            }
        }
    }
    private fun SemanticsNodeInteraction.place() = assertIsDisplayed().getBoundsInRoot()

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun undoingFromTheReaderKeepsThePlaceInTheUnifiedInboxOnASmallPhoneWithLargeText() {
        startSmallAndLarge()
        rule.onNode(hasScrollToIndexAction()).performScrollToIndex(10) // One heading, then the mail from Order 10.
        val above = row("Order 19").assert(hasText("Personal")).place()
        val place = row("Order 20").assert(hasText("Work")).place()

        row("Order 20").performClick()
        shown("Details of order 20")
        touch("Back")
        assertEquals(above, row("Order 19").place())
        assertEquals(place, row("Order 20").place())

        row("Order 20").performClick()
        touch("Move to Trash")
        assertEquals(listOf("trash" to listOf("t20")), mutations())
        row("Order 20").assertDoesNotExist()
        assertEquals(above, row("Order 19").place())
        rule.onNode(hasText("Undo") and hasClickAction()).assertIsDisplayed().performClick()
        assertEquals(1, fake.operations("undo").size)
        assertEquals(above, row("Order 19").place())
        assertEquals(place, row("Order 20").place())
    }

    /** The list's exact position. A row that is partly scrolled away still has one. */
    private fun SemanticsNodeInteraction.top() = getUnclippedBoundsInRoot().top
    private val mailList get() = rule.onNode(hasScrollToIndexAction())
    /** Puts Order 19 first and partly above the list, so a lost offset is noticed as well as a lost row. */
    private fun scrollIntoOrder19() {
        mailList.performScrollToIndex(10) // One heading, then the mail from Order 10.
        mailList.performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 30f) }
        rule.waitForIdle()
        assertTrue(row("Order 19").top() < mailList.getBoundsInRoot().top)
    }
    private fun trashFromReader(subject: String) { row(subject).performClick(); touch("Move to Trash"); row(subject).assertDoesNotExist() }
    private fun undo() = rule.onAllNodes(hasText("Undo") and hasClickAction()).onFirst().performClick()

    private fun checkUndoOfTheFirstVisibleRow(remove: () -> Unit) {
        startSmallAndLarge()
        scrollIntoOrder19()
        val first = row("Order 19").top()
        val second = row("Order 20").top()
        remove()
        row("Order 19").assertDoesNotExist()
        undo()
        assertEquals(1, fake.operations("undo").size)
        assertEquals(first, row("Order 19").top())
        assertEquals(second, row("Order 20").top())
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun undoingTrashFromTheReaderRestoresTheFirstVisibleRowOnASmallPhoneWithLargeText() =
        checkUndoOfTheFirstVisibleRow { trashFromReader("Order 19") }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun undoingASwipeRestoresTheFirstVisibleRowOnASmallPhoneWithLargeText() =
        checkUndoOfTheFirstVisibleRow { row("Order 19").performTouchInput { swipeLeft() }; rule.waitForIdle() }

    @Test fun undoingTrashFromTheReaderRestoresTheFirstVisibleRow() =
        checkUndoOfTheFirstVisibleRow { trashFromReader("Order 19") }

    @Test fun undoingASwipeRestoresTheFirstVisibleRow() =
        checkUndoOfTheFirstVisibleRow { row("Order 19").performTouchInput { swipeLeft() }; rule.waitForIdle() }

    @Config(qualifiers = "w1000dp-h640dp-420dpi")
    @Test fun undoingBesideTheReaderRestoresTheFirstVisibleRow() =
        checkUndoOfTheFirstVisibleRow { trashFromReader("Order 19") }

    @Test fun undoingAfterReadingAnotherThreadRestoresTheFirstVisibleRow() {
        startSmallAndLarge()
        scrollIntoOrder19()
        val place = row("Order 19").top()
        trashFromReader("Order 19")
        row("Order 21").performClick()
        undo()
        touch("Back")
        assertEquals(place, row("Order 19").top())
    }

    @Test fun undoingSeveralSwipesRestoresEachFirstVisibleRow() {
        startSmallAndLarge()
        scrollIntoOrder19()
        val place = row("Order 19").top()
        row("Order 19").performTouchInput { swipeLeft() }; rule.waitForIdle()
        row("Order 20").performTouchInput { swipeLeft() }; rule.waitForIdle()
        row("Order 21").assertIsDisplayed()
        undo()
        assertEquals(place, row("Order 19").top())
        undo()
        assertEquals(2, fake.operations("undo").size)
        assertEquals(place, row("Order 19").top())
        assertTrue(row("Order 20").top() > place)
    }

    /** The shorter list moves down to fill the window, so another row than the next one takes the place. */
    @Test fun undoingAtTheEndOfTheListRestoresTheExactPlace() {
        startSmallAndLarge()
        mailList.performScrollToIndex(20)
        val first = (10..29).first { number -> rule.onAllNodes(hasText("Order $number") and hasClickAction()).fetchSemanticsNodes().isNotEmpty() &&
            row("Order $number").getUnclippedBoundsInRoot().bottom > mailList.getBoundsInRoot().top }
        val place = row("Order $first").top()
        val last = row("Order 29").top()
        trashFromReader("Order $first")
        undo()
        assertEquals(place, row("Order $first").top())
        assertEquals(last, row("Order 29").top())
    }

    @Test fun undoingTellsApartTheSameThreadInTwoAccounts() {
        startSmallAndLarge()
        rule.runOnUiThread {
            fake.messages.replaceAll { if (it.subject == "Order 20") it.copy(threadId = "t19") else it }
            fake.changed(emptyList())
        }
        idle(3000)
        scrollIntoOrder19()
        val place = row("Order 19").assert(hasText("Personal")).top()
        val next = row("Order 20").assert(hasText("Work")).top()
        trashFromReader("Order 19")
        row("Order 20").assertIsDisplayed()
        undo()
        assertEquals(place, row("Order 19").top())
        assertEquals(next, row("Order 20").top())
    }

    @Test fun undoingDoesNotMoveAListThatWasScrolledSince() {
        startSmallAndLarge()
        scrollIntoOrder19()
        trashFromReader("Order 19")
        mailList.performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 10f) }
        rule.waitForIdle()
        val place = row("Order 20").top()
        undo()
        assertEquals(1, fake.operations("undo").size)
        assertEquals(place, row("Order 20").top())
    }

    @Test fun undoingDoesNotMoveAnotherMailbox() {
        startSmallAndLarge()
        scrollIntoOrder19()
        trashFromReader("Order 19")
        tap("Inbox"); tap("alex@harbor.example")
        val place = row("Order 11").place()
        undo()
        assertEquals(1, fake.operations("undo").size)
        assertEquals(place, row("Order 11").place())
        tap("Inbox"); tap("All accounts")
        row("Order 10").assertIsDisplayed()
    }

    private fun arrive(number: Int, thread: String = "new$number") {
        rule.runOnUiThread {
            fake.messages += fake.messages.first().copy(id = "new$number", threadId = thread, subject = "Order $number", at = NOW - number)
            fake.changed(emptyList())
        }
        idle(3000)
    }

    @Test fun undoingAfterNewMailArrivedStillRestoresTheFirstVisibleRow() {
        startSmallAndLarge()
        scrollIntoOrder19()
        val place = row("Order 19").top()
        val next = row("Order 20").top()
        trashFromReader("Order 19")
        val shifted = row("Order 20").top()
        arrive(5)
        assertEquals(shifted, row("Order 20").top())
        undo()
        assertEquals(place, row("Order 19").top())
        assertEquals(next, row("Order 20").top())
    }

    /** A thread that comes back higher up because of a new message is not the row that was here. */
    @Test fun aRemovedThreadThatReturnsWithNewMailDoesNotMoveTheList() {
        startSmallAndLarge()
        scrollIntoOrder19()
        trashFromReader("Order 19")
        val place = row("Order 20").top()
        rule.runOnUiThread {
            fake.messages.replaceAll { if (it.threadId == "t19") it.copy(folder = "inbox", at = NOW - 1) else it }
            fake.changed(emptyList())
        }
        idle(3000)
        assertEquals(place, row("Order 20").top())
        mailList.performScrollToIndex(0)
        row("Order 19").assertIsDisplayed()
    }

    @Test fun searchAndSelectionReplaceTheFloatingComposeAction() {
        start()
        val compose = rule.onNodeWithContentDescription("Compose").assertIsDisplayed()
        val menu = rule.onNodeWithContentDescription("Mailboxes").getBoundsInRoot()
        val search = rule.onNode(hasText("Search mail") and hasClickAction()).getBoundsInRoot()
        val switch = rule.onNodeWithContentDescription("Switch account").assert(hasStateDescription("All accounts")).getBoundsInRoot()
        assertTrue(menu.right <= search.left && search.right <= switch.left)
        assertTrue(menu.top >= search.top && menu.bottom <= search.bottom && switch.top >= search.top && switch.bottom <= search.bottom)
        touch("Mailboxes"); tap("alex@harbor.example")
        quote.assertDoesNotExist()
        weekend.assertIsDisplayed()
        touch("Search"); compose.assertDoesNotExist()
        back()
        weekend.performTouchInput { longClick() }
        compose.assertDoesNotExist()
        back()
        compose.assertIsDisplayed()
    }

    @Config(qualifiers = "w1000dp-h700dp-land-240dpi")
    @Test fun doneActionAndDoneFolderAreDistinctOnTheIconRail() {
        start()
        quote.performTouchInput { longClick() }
        touch("Done")
        quote.assertDoesNotExist()
        touch("Done folder")
        quote.assertIsDisplayed()
        assertEquals(listOf("archive" to listOf("quote")), mutations())
    }

    @Test fun longPressSelectsAndActionsReachExactlyThatMail() {
        start()
        rule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.ToggleableState)).assertCountEquals(0)
        quote.performTouchInput { longClick() }
        shown("1 selected")
        weekend.performClick()
        shown("2 selected")
        quote.assertIsOn()
        // Screen readers announce this in place of the checkbox's own state.
        quote.assert(hasStateDescription("Selected, Unread"))
        row("Studio visit on Thursday").assert(hasStateDescription("Not selected"))
        touch("Done")
        assertEquals(listOf("archive" to listOf("quote", "weekend")), mutations())
        quote.assertDoesNotExist()
        shown("2 threads moved to Done")
        tap("Undo")
        quote.assertIsDisplayed()
    }

    @Test fun selectingDoesNotNeedALongPress() {
        start()
        touch("More"); tap("Select")
        shown("Select mail")
        rule.onNode(hasContentDescription("Done") and hasClickAction()).assertIsNotEnabled()
        weekend.performClick()
        touch("More"); tap("Star")
        assertEquals(listOf("star" to listOf("weekend")), mutations())
        rule.onNodeWithText("1 selected").assertDoesNotExist()
    }

    @Test fun clearingTheSelectionIsSeparateFromDone() {
        start()
        quote.performTouchInput { longClick() }
        tap("Select all")
        rule.onNodeWithText("Select all").assertDoesNotExist()
        rule.onNode(hasText("Done") and hasClickAction()).assertIsDisplayed().assertIsEnabled()
        tap("Clear selection")
        shown("Select mail")
        quote.assertIsOff()
        rule.onNode(hasText("Done") and hasClickAction()).assertIsNotEnabled()
        rule.onNodeWithText("Select all").assertIsDisplayed()
        assertTrue(mutations().isEmpty())
        touch("Stop selecting")
        rule.onNodeWithText("Select mail").assertDoesNotExist()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun selectionLabelsFitANarrowPhoneAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        start { fake.incomplete = true }
        quote.performTouchInput { longClick() }
        val width = rule.onRoot().getBoundsInRoot().right
        for (label in listOf("1 selected", "Select all loaded", "Done")) {
            val bounds = rule.onNodeWithText(label).assertIsDisplayed().getBoundsInRoot()
            assertTrue("$label at $bounds", bounds.right <= width)
        }
        rule.onNode(hasContentDescription("More") and hasClickAction()).assertIsDisplayed()
    }

    @Test fun backEndsTheSelectionBeforeLeavingTheApp() {
        start()
        quote.performTouchInput { longClick() }
        back()
        rule.onNodeWithText("1 selected").assertDoesNotExist()
        quote.assertIsDisplayed()
    }

    @Test fun everyRowGestureIsAlsoAnAccessibilityAction() {
        start()
        fun actions() = quote.fetchSemanticsNode().config[SemanticsActions.CustomActions]
        assertEquals(listOf("Select", "Done", "Move to Trash", "Mark read", "Remove star"), actions().map { it.label })
        rule.runOnUiThread { actions().first { it.label == "Mark read" }.action() }; rule.waitForIdle()
        assertEquals(listOf("read" to listOf("quote")), mutations())
        assertEquals("Mark unread", actions()[3].label)
        rule.runOnUiThread { actions().first().action() }; rule.waitForIdle()
        shown("1 selected")
    }

    @Test fun swipeArchivesOneRow() {
        start()
        weekend.performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertEquals(listOf("archive" to listOf("weekend")), mutations())
        weekend.assertDoesNotExist()
        shown("Done")
        val undo = rule.onNode(hasText("Undo") and hasClickAction()).assertIsDisplayed().getBoundsInRoot()
        assertTrue(undo.bottom <= rule.onNodeWithContentDescription("Compose").getBoundsInRoot().top)
        tap("Undo")
        weekend.assertIsDisplayed()
        assertEquals(1, fake.operations("undo").size)
        assertEquals(listOf("archive" to listOf("weekend")), mutations())
    }

    @Test fun dismissingOneSyncNoticePreservesTheOtherAccountButton() {
        start {
            fake.install(sample = false)
            settings = Settings(sample = false)
            fake.answers["status"] = Json.encodeToJsonElement(Status(failed = 1, localAI = false, lostEdits = 1))
            fake.answers["dismissLostEdits"] = JsonNull
        }
        val dismiss = hasText("Dismiss") and hasClickAction()
        val buttons = rule.onAllNodes(dismiss)
        buttons.assertCountEquals(2)
        val personal = buttons[1].fetchSemanticsNode().id
        // The dismissed mailbox rereads its status. The other mailbox still has a warning.
        fake.answers.remove("status")
        buttons[0].performClick()
        val remaining = rule.onNode(dismiss)
        assertEquals(personal, remaining.fetchSemanticsNode().id)
        remaining.performClick()
        rule.onNode(dismiss).assertDoesNotExist()
        assertEquals(listOf("work", "personal"), fake.operations("dismissLostEdits").map { it.getValue("accountId").jsonPrimitive.content })
    }

    @Test fun restoresPreviewPreferenceWithoutExposingHiddenSnippetsOnUpgrade() {
        assertEquals(InboxPreview.Two, InboxPreview.restored(null, null))
        assertEquals(InboxPreview.One, InboxPreview.restored(null, false))
        assertEquals(InboxPreview.None, InboxPreview.restored(null, true))
        assertEquals(InboxPreview.None, InboxPreview.restored("unknown", true))
        for (option in InboxPreview.entries) assertEquals(option, InboxPreview.restored(option.name, false))
    }

    @Config(qualifiers = "w411dp-h891dp-420dpi-nokeys")
    @Test fun touchOnlyMailAndSettingsOmitKeyboardHelp() {
        start()
        touch("More")
        rule.onNodeWithText("Keyboard shortcuts").assertDoesNotExist()
        tap("Settings")
        row("Message preview").assertExists()
        rule.onNodeWithText("Keyboard shortcuts").assertDoesNotExist()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi-keysexposed-qwerty")
    @Test fun keyboardHelpDistinguishesActionsFromDestinationsAndSupportsPaging() {
        start()
        touch("More"); tap("Keyboard shortcuts")
        fun shortcut(action: String, keys: String) =
            rule.onNode(hasText(action) and hasText(keys)).performScrollTo().assertIsDisplayed()
        shortcut("Open conversation", "Enter / Return")
        shortcut("Done", "E")
        shortcut("Star or remove star", "S")
        shortcut("Mark read or unread", "U")
        shortcut("Snooze", "H")
        shortcut("Move to", "V")
        shortcut("Labels", "L")
        shortcut("Reply", "Enter / Return / R")
        shortcut("Go to Done", "G then E")
        shortcut("Go to Starred", "G then S")
        shortcut("Go to Follow-ups", "G then H")
        shortcut("Go to Outbox", "G then L")
        tap("Close")

        touch("More"); tap("Settings")
        row("Keyboard shortcuts").performScrollTo().performClick()
        val commands = rule.onNode(hasText("Commands") and hasText("Ctrl+K / Meta+K"))
        commands.assertIsDisplayed()
        val close = row("Close").assertIsFocused()
        close.performKeyInput { pressKey(Key.PageDown) }
        commands.assertIsNotDisplayed()
        close.performKeyInput { pressKey(Key.PageUp) }
        commands.assertIsDisplayed()
        close.performKeyInput { pressKey(Key.Escape) }
        commands.assertDoesNotExist()
        rule.onNode(hasText("Settings") and isHeading()).assertIsDisplayed()
        assertTrue(mutations().isEmpty())
    }

    @Test fun recreatingSettingsKeepsTheSwipeDirectionAndCurrentChoice() {
        start()
        touch("More"); tap("Settings")
        row("Swipe left").performScrollTo().assert(hasText("Done")).performClick()
        activity.recreate(); rule.waitForIdle()
        fun option(text: String) = rule.onNode(hasText(text) and
            SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton))
        option("Done").assertIsSelected()
        option("Star").performClick()
        row("Swipe left").assert(hasText("Star"))
        row("Swipe right").assert(hasText("Mark read or unread"))
        assertEquals(Swipe.Star, host.settings.left)
        assertEquals(Swipe.Read, host.settings.right)
    }

    @Test fun undoSendPickerAnnouncesTheSelectedDurationAndUpdatesSettings() {
        start()
        touch("More"); tap("Settings")
        fun option(seconds: Int) = rule.onNode(hasText("$seconds seconds") and
            SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton))
        row("Undo send").performScrollTo().assert(hasText("10 seconds")).performClick()
        option(10).assertIsSelected()
        for (seconds in listOf(5, 20, 30)) option(seconds).assertIsNotSelected()
        option(20).performClick()
        row("Undo send").assert(hasText("20 seconds")).performClick()
        option(20).assertIsSelected()
        assertEquals(UndoSend.Twenty, host.settings.undoSend)
    }

    @Test fun sharedSenderMailboxesAreNamedAtEachPreviewLength() {
        start()
        val preview = hasText("The new quote is USD 650", substring = true)
        fun named() { quote.assert(hasText("Work")); weekend.assert(hasText("Personal")) }
        assertEquals(InboxPreview.Two, host.settings.preview)
        named(); quote.assert(preview)
        touch("More"); tap("Message preview"); tap("1 line")
        assertEquals(InboxPreview.One, host.settings.preview)
        named(); quote.assert(preview)
        touch("More"); tap("Settings"); tap("Message preview"); tap("None"); touch("Back")
        assertEquals(InboxPreview.None, host.settings.preview)
        named(); quote.assert(preview.not())
        touch("More"); tap("Message preview"); tap("2 lines")
        assertEquals(InboxPreview.Two, host.settings.preview)
        named(); quote.assert(preview)
    }

    // Compose exposes the entire string to accessibility even when it draws only the first few words.
    private fun visibleLines(text: String): List<String> {
        val results = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText(text, useUnmergedTree = true).assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(results) }
        val layout = results.single()
        return List(layout.lineCount) { line ->
            text.substring(layout.getLineStart(line), layout.getLineEnd(line, visibleEnd = true))
        }
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun defaultPreviewShowsTheCorrectedAmountOnANarrowPhone() {
        // The store already removes the standalone greeting from the sample message.
        val preview = "A correction to my earlier note. The new quote is USD 650 for all 400 copies, including delivery."
        start {
            val mail = Row("work", "quote", "Maya Patel", "Revised quote for the print run", preview, NOW,
                true, true, 2, true, "important", "", "inbox")
            fake.answers["list"] = Json.encodeToJsonElement(Page(listOf(mail), false, false, false, 1))
        }
        val lines = visibleLines(preview)
        assertEquals(2, lines.size)
        assertTrue(lines.joinToString(" ").contains("USD 650"))
        touch("More"); tap("Message preview"); tap("1 line")
        assertEquals(1, visibleLines(preview).size)
        touch("More"); tap("Message preview"); tap("None")
        quote.assert(hasText(preview).not()).assert(hasContentDescription("USD 650", substring = true).not())
    }

    @Config(qualifiers = "w360dp-h800dp-420dpi")
    @Test fun sameDomainMailboxesStayDistinctInInboxSearchDraftsAndReply() {
        val work = "alex.projects.work@northwind.example"
        val home = "alex.projects.home@northwind.example"
        fun address(id: String) = if (id == "work") work else home
        start {
            fake.install()
            fake.accounts.replaceAll { it.copy(email = address(it.id)) }
            fake.messages.removeAll { it.threadId != "quote" && it.threadId != "weekend" }
            fake.messages.replaceAll { it.copy(to = listOf(address(it.accountId))) }
            for (account in fake.accounts) fake.drafts[account.id] = Draft(account.id, account.id,
                to = "maya@paper.example", subject = "Proofs", body = "Please confirm delivery.", revision = 1)
        }
        fun bothVisible(prefix: String = "") {
            for (mailbox in listOf(work, home)) {
                val label = prefix + mailbox
                assertEquals(label, visibleLines(label).joinToString(""))
            }
        }
        bothVisible()
        touch("Search")
        rule.onNode(hasSetTextAction()).performTextInput("Maya Patel")
        idle(500)
        bothVisible()
        mailbox.narrow("work")
        searchField.assertTextEquals("Maya Patel").assert(hasStateDescription(work))
        rule.onNodeWithText(work, useUnmergedTree = true).assertIsDisplayed()
        mailbox.narrow(null)
        searchField.assertTextEquals("Maya Patel").assert(hasStateDescription("All accounts"))
        back()
        tap("Inbox"); tap("Drafts")
        bothVisible("From ")
        row("From $home, To maya@paper.example, Proofs").performClick()
        shown("From $home")
        back()
        tap("Drafts"); tap("Inbox")
        quote.performClick(); tap("Reply")
        shown("From $work")
    }

    @Test fun allAccountsKeepsMailboxLabelsBeforeDuringAndAfterSearch() {
        start()
        quote.assert(hasText("Work"))
        weekend.assert(hasText("Personal"))
        val studio = row("Studio visit on Thursday")
        studio.assert(hasText("Work"))
            .assert(hasContentDescription("Work, alex@northwind.example", substring = true))
        touch("Search")
        searchField.assert(hasStateDescription("All accounts")).performTextInput("Studio visit")
        idle(500)
        searchField.assert(hasStateDescription("All accounts")).assertTextEquals("Studio visit")
        rule.onNodeWithText("All accounts", useUnmergedTree = true).assertIsDisplayed()
        studio.assertIsDisplayed().assert(hasText("Work"))
            .assert(hasContentDescription("Work, alex@northwind.example", substring = true))
        back()
        studio.assert(hasText("Work"))
    }

    @Test fun openThreadCanBeMarkedReadAndUnread() {
        start()
        touch("More"); tap("Settings")
        rule.onNodeWithText("Mark as read when opened").performScrollTo().assertIsOn().performClick().assertIsOff()
        touch("Back")
        assertFalse(host.settings.markReadOnOpen)
        quote.performClick()
        assertTrue(fake.operations("markViewedRead").isEmpty())
        touch("More"); tap("Mark read")
        assertEquals(listOf("read" to listOf("quote")), mutations())
        shown("The new quote is USD 650")
        // Mail that is marked unread is put away for later.
        touch("More"); tap("Mark unread")
        quote.assert(hasStateDescription("Unread"))
    }

    @Test fun mailRunsInTheDirectionOfItsOwnScript() {
        val name = "מאיה פטל"
        val subject = "שיעור קרמיקה בשבת"
        val body = "היי אלכס, הזמנתי מקום לשיעור בעשר."
        start {
            fake.install()
            fake.deliver(fake.thread(ThreadKey("personal", "weekend")).single().copy(senderName = name, subject = subject, body = body))
        }
        fun part(text: String, whole: Boolean = true) =
            rule.onNode(hasText(text, substring = !whole) and hasClickAction().not(), useUnmergedTree = true).fetchSemanticsNode()
        fun SemanticsNode.layout() = mutableListOf<TextLayoutResult>().also { config[SemanticsActions.GetTextLayoutResult].action!!(it) }.single()
        fun direction(text: String) = part(text).layout().getParagraphDirection(0)
        assertEquals(ResolvedTextDirection.Rtl, direction(subject))
        // The list still begins every line at the same edge.
        assertEquals(part("Revised quote for the print run").boundsInRoot.left, part(subject).boundsInRoot.left, 1f)
        row(subject).performClick()
        assertEquals(ResolvedTextDirection.Rtl, direction(body))
        assertEquals(ResolvedTextDirection.Ltr, direction("maya@paper.example to alex@harbor.example"))
        tap("Reply")
        val heading = part("Latest from", whole = false).layout()
        val text = heading.layoutInput.text.text
        // From left to right: the name, then the whole time.
        val places = listOf(text.indexOf(name), text.lastIndexOf(", ") + 2, text.lastIndex).map { heading.getBoundingBox(it).left }
        assertEquals(places.sorted(), places)
    }

    // Search

    @Test fun searchCanBeSavedAndRunAgain() {
        start()
        touch("Search")
        rule.onNode(hasSetTextAction()).performTextInput("renewal")
        idle(500)
        row("Annual filing renewal").assertIsDisplayed()
        weekend.assertDoesNotExist()
        tap("Save search"); tap("Save")
        rule.onNodeWithText("Save search").assertDoesNotExist()
        touch("Clear search"); idle(500)
        tap("renewal"); idle(500)
        row("Annual filing renewal").assertIsDisplayed()
        back()
        quote.assertIsDisplayed()
    }

    @Test fun searchFilterChipsReflectTypedFlagsAndLetTypingContinueAtTheCaret() {
        start()
        touch("Search")
        tap("Unread")
        unreadFilter.assertIsSelected().performClick()
        val field = rule.onNode(hasSetTextAction())
        field.performTextInput("report")
        field.performTextInputSelection(androidx.compose.ui.text.TextRange(3))
        for (title in listOf("Unread", "Starred", "Has files")) {
            val chip = rule.onNode(hasText(title) and hasClickAction() and
                SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Checkbox))
            chip.assertIsNotSelected().performClick().assertIsSelected()
            assertEquals("Remove filter", chip.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
            chip.performClick().assertIsNotSelected()
        }
        field.performTextInput("X")
        field.assertTextContains("repXort")
        field.performTextReplacement("""label:"Team is:unread" HAS:attachments""")
        unreadFilter.assertIsNotSelected()
        rule.onNodeWithText("Has files").assertIsSelected().performClick()
        field.assertTextContains("label:\"Team is:unread\"")
    }

    @Test fun emptySearchClearsOnlyQuickFiltersAndKeepsTheSearchOpen() {
        start()
        unreadFilter.performClick()
        touch("Search")
        val field = rule.onNode(hasSetTextAction())
        val words = """Cc:"Lee Park" subject:"Team is:unread" before:2026-12-25"""
        field.performTextInput("is:unread $words is:starred has:attachments")
        idle(500)
        rule.onNodeWithText("Show Inbox").assertDoesNotExist()
        tap("Clear filters")
        field.assertTextEquals(words)
        unreadFilter.assertIsNotSelected()
        rule.onNodeWithText("Clear filters").assertDoesNotExist()
        touch("Close search")
        unreadFilter.assertIsSelected()
    }

    private fun chip(text: String) = rule.onNode(hasText(text) and hasClickAction() and !hasSetTextAction())
    private val searchField get() = rule.onNode(hasSetTextAction() and !hasContentDescription("From"))

    @Test fun scopedSearchShowsTheAccountAcrossFoldersAndKeepsTheQueryWhenScopeChanges() {
        start()
        tap("Inbox"); tap("alex@northwind.example")
        tap("Inbox"); tap("Sent")
        touch("Search")
        searchField.assert(hasStateDescription("alex@northwind.example")).performTextInput("quote")
        idle(500)
        quote.assertIsDisplayed().assert(hasText("Work").not())
        rule.onNodeWithText("alex@northwind.example", useUnmergedTree = true).assertIsDisplayed()
        assertEquals(JsonPrimitive("work"), fake.operations("list").last()["accountId"])

        val query = "quote is:unread"
        searchField.performTextReplacement(query)
        idle(500)
        mailbox.narrow("personal")
        rule.waitForIdle()
        searchField.assertTextEquals(query).assert(hasStateDescription("alex@harbor.example"))
        rule.onNodeWithText("alex@harbor.example", useUnmergedTree = true).assertIsDisplayed()
        chip("Unread").assertIsSelected()
        quote.assertDoesNotExist()
        val request = fake.operations("list").last()
        assertEquals(JsonPrimitive("personal"), request["accountId"])
        assertEquals(JsonPrimitive(query), request["query"])
    }

    @Test fun singleAccountSearchDoesNotAddAnAccountLabel() {
        start {
            fake.install()
            fake.accounts.removeAll { it.id != "work" }
            fake.messages.removeAll { it.accountId != "work" }
        }
        touch("Search")
        searchField.performTextInput("quote")
        idle(500)
        searchField.assertTextEquals("quote").assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
        rule.onNodeWithText("All accounts", useUnmergedTree = true).assertDoesNotExist()
        quote.assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun searchFiltersFitThePhoneWithoutScrollingSideways() {
        start()
        touch("Search")
        searchField.performTextInput("quote")
        idle(500)
        val screen = rule.onRoot().getBoundsInRoot()
        fun checkFilters() {
            for (name in listOf("From", "Related", "Unread", "Starred", "Has files")) {
                val bounds = chip(name).assertIsDisplayed().getUnclippedBoundsInRoot()
                assertTrue("$name extends off screen at $bounds", bounds.left >= screen.left && bounds.right <= screen.right)
            }
        }
        checkFilters()
        quote.assertIsDisplayed()
        chip("Has files").performClick().assertIsSelected()
        checkFilters()
        searchField.assertTextContains("has:attachment", substring = true)
    }

    @Config(qualifiers = "w320dp-h360dp-420dpi")
    @Test fun largeSearchFiltersScrollAwayToLeaveRoomForResults() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        touch("Search")
        searchField.performTextInput("quote")
        idle(500)
        chip("From").assertIsDisplayed()
        chip("Has files").performScrollTo().assertIsDisplayed()
        mailList.performScrollToNode(hasText("Revised quote for the print run"))
        quote.assertIsDisplayed()
        searchField.assertIsDisplayed().assertTextEquals("quote").assert(hasStateDescription("All accounts"))
        assertEquals(listOf("All accounts"), visibleLines("All accounts"))
        for (control in listOf("Close search", "Clear search", "Add a filter")) {
            rule.onNodeWithContentDescription(control).assertIsDisplayed().assertIsEnabled()
        }
    }

    @Test fun aSenderIsAddedEditedAndRemovedBesideTheQuickFilters() {
        start()
        touch("Search")
        searchField.performTextInput("quote is:unread")
        idle(500)
        val add = chip("From").assertIsDisplayed().assertIsNotSelected()
        // Material's chip is drawn inside a larger target. Measure the tappable bounds.
        val bounds = add.fetchSemanticsNode().touchBoundsInRoot
        val minimum = with(rule.density) { 48.dp.toPx() } - 1
        assertTrue("From chip target $bounds", bounds.width >= minimum && bounds.height >= minimum)
        assertEquals("Add sender", add.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        assertEquals(Role.Button, add.fetchSemanticsNode().config[SemanticsProperties.Role])
        add.performClick()
        field("From").assertIsDisplayed().assertIsFocused().assert(hasStateDescription("Name or email"))
        rule.onNodeWithContentDescription("Apply sender filter").assertIsNotEnabled()
        field("From").performTextInput("Maya Patel")
        searchField.assertTextEquals("quote is:unread")
        field("From").performImeAction()
        idle(500)
        field("From").assertDoesNotExist()
        searchField.assertTextEquals("from:\"Maya Patel\" quote is:unread")
        unreadFilter.assertIsSelected()

        chip("From: Maya Patel").assertIsSelected().performClick()
        field("From").assertTextContains("Maya Patel").performTextReplacement("lee")
        touch("Cancel")
        val sender = chip("From: Maya Patel").assertIsDisplayed()
        assertEquals("Edit sender", sender.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        sender.performClick()
        field("From").performTextReplacement("maya@paper.example")
        touch("Apply sender filter")
        searchField.assertTextEquals("from:maya@paper.example quote is:unread")
        chip("From: maya@paper.example").performClick()
        touch("Remove sender filter")
        searchField.assertTextEquals("quote is:unread")
        chip("From").assertIsDisplayed().assertIsNotSelected()
    }

    @Test fun eachSenderCanBeRemovedWithAnAccessibilityAction() {
        start()
        touch("Search")
        searchField.performTextInput("from:maya from:lee quote")
        idle(500)
        chip("From").assertDoesNotExist()
        val actions = chip("From: maya").fetchSemanticsNode().config[SemanticsActions.CustomActions]
        rule.runOnUiThread { assertTrue(actions.single { it.label == "Remove filter" }.action()) }
        rule.waitForIdle()
        searchField.assertTextEquals("from:lee quote")
        chip("From: lee").assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun theSenderFieldFitsASmallPhoneWithLargeText() {
        startSmallAndLarge()
        touch("Search")
        searchField.performTextInput("order")
        idle(500)
        chip("From").assertIsDisplayed().performClick()
        val input = field("From").assertIsDisplayed().assertIsFocused().assertHeightIsAtLeast(48.dp).getBoundsInRoot()
        assertTrue("Unexpected width ${input.right - input.left}", input.right - input.left >= 140.dp)
        field("From").performTextInput("someone.with.a.long.address@paper.example")
        for (name in listOf("Cancel", "Apply sender filter"))
            assertTrue(rule.onNodeWithContentDescription(name).assertIsDisplayed().getBoundsInRoot().left >= input.right)
        touch("Apply sender filter")
        idle(500)
        chip("From: someone.with.a.long.address@paper.example").assertIsDisplayed()
            .assert(SemanticsMatcher("is at most 200 dp wide") { it.boundsInRoot.width <= 200 * it.layoutInfo.density.density + 1 })
    }

    @Test fun searchOffersFiltersForPeopleWhoDoNotKnowTheWords() {
        start()
        touch("Search"); tap("Sender")
        val field = rule.onNode(hasSetTextAction())
        field.assertIsFocused().assertTextContains("from:")
        // Typing continues where the filter ends.
        field.performTextInput("maya")
        field.assertTextContains("from:maya")
        touch("Close search")
        quote.assertIsDisplayed()
    }

    // Reply and review

    private fun composerKey(code: Int, modifiers: Int = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON, flags: Int = 0) {
        activity.onActivity {
            val now = SystemClock.uptimeMillis()
            val down = KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, 0, modifiers, 3, 0, flags, InputDevice.SOURCE_KEYBOARD)
            it.dispatchKeyEvent(down)
            it.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP))
        }
        rule.waitForIdle()
    }

    @Test fun commandsFromTheReaderKeepTheReceivingAccountAndOpenTheRealEditor() {
        start()
        quote.performClick()
        touch("More")
        tap("Commands")
        val input = field("Search commands").assertIsFocused()
        input.performTextInput("reply")
        input.performImeAction()
        field("Search commands").assertDoesNotExist()
        field("Message").assertIsFocused().assertIsDisplayed().performTextInput("Please hold this quote.")
        val request = fake.operations("beginReply").single()
        assertEquals(JsonPrimitive("work"), request["accountId"])
        assertEquals(JsonPrimitive("quote"), request["threadId"])
        assertEquals(JsonPrimitive("reply"), request["mode"])
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun commandSearchCanBeClearedAndDismissedWithoutEditingMail() {
        start()
        touch("More")
        tap("Commands")
        val input = field("Search commands").assertIsFocused()
        val initial = input.getUnclippedBoundsInRoot().top
        input.performTextInput("xxxx")
        input.performImeAction()
        shown("No matching commands")
        assertEquals(initial, input.getUnclippedBoundsInRoot().top)
        touch("Clear search")
        input.assertIsFocused().performTextInput("go to")
        input.performKeyInput { pressKey(Key.DirectionDown); pressKey(Key.Escape) }
        input.assertDoesNotExist()
        quote.assertIsDisplayed()
        assertTrue(mutations().isEmpty())
    }

    @Test fun commandKeyboardSelectionMovesFromInboxToDraftsAndBack() {
        start()
        touch("More")
        tap("Commands")
        val input = field("Search commands")
        input.performTextInput("go to")
        input.performKeyInput { pressKey(Key.DirectionDown); pressKey(Key.Enter) }
        input.assertDoesNotExist()
        rule.onNodeWithText("Drafts").assertIsDisplayed()
        touch("More")
        tap("Commands")
        input.assertIsFocused().performTextInput("inbox")
        tap("Go to Inbox")
        quote.assertIsDisplayed()
        assertTrue(mutations().isEmpty())
    }

    @Test fun commandSequenceCannotFileAMessageOpenedBetweenKeys() {
        start()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_G, 0)
        quote.performClick()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_E, 0)
        assertTrue("E filed the new conversation: " + mutations(), mutations().isEmpty())
        shown("The new quote is USD 650")
        composerKey(KeyEvent.KEYCODE_E, 0)
        assertEquals(listOf("archive" to listOf("quote")), mutations())
    }

    @Test fun commandSequencesFromTheReaderMoveBetweenFoldersWithoutFilingMail() {
        start()
        quote.performClick()
        rule.waitForIdle()
        fun go(code: Int) {
            composerKey(KeyEvent.KEYCODE_G, 0)
            composerKey(code, 0)
        }
        go(KeyEvent.KEYCODE_E)
        row("Forwarding request").assertIsDisplayed()
        quote.assertDoesNotExist()
        go(KeyEvent.KEYCODE_D)
        rule.onNodeWithText("Drafts").assertIsDisplayed()
        go(KeyEvent.KEYCODE_I)
        quote.assertIsDisplayed()
        assertTrue(mutations().isEmpty())
        assertTrue(fake.operations("beginReply").isEmpty())
    }

    @Test fun doneSearchCanOpenTheFolderWithoutFilingAndRestoreOnlyTheChosenThread() {
        start()
        quote.performClick()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_K, KeyEvent.META_META_ON)
        val input = field("Search commands")
        input.assertIsFocused().performTextInput("done")
        input.assert(hasStateDescription("Done"))
        rule.onNodeWithText("Go to Done").assertIsDisplayed()
        input.performKeyInput { pressKey(Key.DirectionDown); pressKey(Key.Enter) }
        row("Forwarding request").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertTrue(mutations().isEmpty())
        val key = requireNotNull(mailbox.opened)

        touch("More")
        tap("Commands")
        input.assertIsFocused().performTextInput("done")
        input.assert(hasStateDescription("Go to Done"))
        touch("Clear search")
        input.performTextInput("inbox")
        input.assert(hasStateDescription("Go to Inbox"))
        tap("Move to Inbox")
        rule.waitForIdle()
        val request = fake.operations("mutate").single()
        assertEquals(Json.encodeToJsonElement(listOf(key)), request["keys"])
        assertEquals(JsonPrimitive("inbox"), request.getValue("action").jsonObject["folder"])
    }

    @Test fun commandDoneAndKeyboardUndoReturnTheSameMessageToTheInbox() {
        start()
        quote.performClick()
        touch("More")
        tap("Commands")
        field("Search commands").performTextInput("archive")
        field("Search commands").performImeAction()
        quote.assertDoesNotExist()
        assertEquals(listOf("archive" to listOf("quote")), mutations())
        rule.onNode(hasText("Undo") and hasClickAction()).assertIsDisplayed()
        composerKey(KeyEvent.KEYCODE_Z, 0)
        quote.assertIsDisplayed()
        composerKey(KeyEvent.KEYCODE_Z, 0)
        assertEquals(1, fake.operations("undo").size)
        assertEquals(listOf("archive" to listOf("quote")), mutations())
    }

    private fun flagged() = fake.operations("mutate").map { request ->
        val action = request.getValue("action").jsonObject
        action.getValue("kind").jsonPrimitive.content to (action["value"] == JsonPrimitive(true))
    }

    @Test fun starAndReadKeysActOnTheOpenConversationAndCommandsNameWhatTheyWillDo() {
        start { settings = settings.copy(markReadOnOpen = false) }
        quote.performClick()
        rule.waitForIdle()
        shown("The new quote is USD 650")
        // The sample quote arrives starred and unread.
        composerKey(KeyEvent.KEYCODE_S, 0)
        assertEquals(listOf("star" to false), flagged())
        touch("More")
        tap("Commands")
        field("Search commands").performTextInput("star")
        rule.onNode(hasText("Remove star") and hasClickAction()).assertDoesNotExist()
        rule.onNode(hasText("Star") and hasClickAction()).assertIsDisplayed()
        field("Search commands").performImeAction()
        field("Search commands").assertDoesNotExist()
        assertEquals(listOf("star" to false, "star" to true), flagged())
        composerKey(KeyEvent.KEYCODE_U, 0)
        assertEquals(listOf("star" to false, "star" to true, "read" to true), flagged())
        shown("The new quote is USD 650")
        composerKey(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)
        field("Search commands").assertIsFocused().performTextInput("mark")
        rule.onNode(hasText("Mark read") and hasClickAction()).assertDoesNotExist()
        rule.onNode(hasText("Mark unread") and hasClickAction()).assertIsDisplayed()
        field("Search commands").performImeAction()
        // Mail that is marked unread is put away for later.
        quote.assert(hasStateDescription("Unread"))
        assertEquals(listOf("star" to false, "star" to true, "read" to true, "read" to false), flagged())
        assertEquals(listOf("quote"), mutations().flatMap { it.second }.distinct())
    }

    @Test fun starAndReadKeysWaitForAKeyboardSelectionInTheInbox() {
        start()
        val first = mailbox.page!!.rows.first()
        composerKey(KeyEvent.KEYCODE_S, 0)
        composerKey(KeyEvent.KEYCODE_U, 0)
        assertTrue("A flag key chose a conversation: " + mutations(), mutations().isEmpty())
        composerKey(KeyEvent.KEYCODE_J, 0)
        composerKey(KeyEvent.KEYCODE_S, 0)
        assertEquals(listOf("star" to !first.starred), flagged())
        composerKey(KeyEvent.KEYCODE_U, 0)
        assertEquals(listOf("star" to !first.starred, "read" to first.unread), flagged())
        assertEquals(listOf(first.threadId), mutations().flatMap { it.second }.distinct())
        assertNull(mailbox.opened)
    }

    @Test fun moveKeyWaitsForJKAndFilesOnlyAfterChoosingADestination() {
        start()
        val first = mailbox.page!!.rows.first()
        composerKey(KeyEvent.KEYCODE_V, 0)
        rule.onNodeWithText("Move to Done").assertDoesNotExist()
        composerKey(KeyEvent.KEYCODE_J, 0)
        composerKey(KeyEvent.KEYCODE_V, 0)
        rule.onNodeWithText("Move to Inbox").assertDoesNotExist()
        assertTrue(mutations().isEmpty())
        tap("Move to Done")
        assertEquals(listOf("move" to listOf(first.threadId)), mutations())
        assertNull(mailbox.opened)
    }

    @Test fun readerCommandsOpenLabelsAndSnoozeWithoutFilingImmediately() {
        start { settings = settings.copy(markReadOnOpen = false) }
        quote.performClick()
        touch("More")
        tap("Commands")
        field("Search commands").performTextInput("label")
        field("Search commands").performImeAction()
        input("Add a label").onFirst().performTextInput("Project")
        assertTrue(mutations().isEmpty())
        tap("Cancel")
        touch("More")
        tap("Commands")
        field("Search commands").performTextInput("snooze")
        field("Search commands").performImeAction()
        shown("Snooze until")
        assertTrue(fake.operations("snooze").isEmpty())
        assertTrue(mutations().isEmpty())
    }

    @Test fun goToStarredFromTheReaderNeitherStarsNorMarksTheOpenConversation() {
        start()
        quote.performClick()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_G, 0)
        composerKey(KeyEvent.KEYCODE_S, 0)
        assertEquals(Folder.starred, mailbox.folder)
        assertNull(mailbox.opened)
        composerKey(KeyEvent.KEYCODE_G, 0)
        composerKey(KeyEvent.KEYCODE_U, 0)
        assertTrue(mutations().isEmpty())
    }

    @Test fun commandOpeningConsumesTheNextKeyEvenBeforeTheDialogTakesFocus() {
        start()
        quote.performClick()
        rule.waitForIdle()
        activity.onActivity { window ->
            assertTrue("mail activity owns focus", window.hasWindowFocus())
            val now = SystemClock.uptimeMillis()
            for ((code, modifiers) in listOf(KeyEvent.KEYCODE_K to KeyEvent.META_CTRL_ON, KeyEvent.KEYCODE_E to 0)) {
                val down = KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, 0, modifiers, 3, 0, 0, InputDevice.SOURCE_KEYBOARD)
                assertTrue("consumed key " + code, window.dispatchKeyEvent(down))
                window.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP))
            }
        }
        field("Search commands").assertIsFocused().performKeyInput { pressKey(Key.Escape) }
        assertTrue(mutations().none { it.first == "archive" })
    }

    @Test fun commandShortcutDoesNotNavigateToPreviousMailOrReachAnEditor() {
        start()
        quote.performClick()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)
        field("Search commands").assertIsFocused().performTextInput("reply")
        field("Search commands").performKeyInput { pressKey(Key.Enter) }
        field("Message").assertIsFocused().performTextInput("Keep this text.")
        composerKey(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)
        field("Search commands").assertDoesNotExist()
        field("Message").assertTextContains("Keep this text.", substring = true)
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun newMessageShortcutsKeepPartialAddressesAndOnlyMoveFocusForHardwareChords() {
        start()
        touch("Compose"); tap("alex@harbor.example")
        field("To").assertIsFocused()
        composerKey(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON)
        field("To").assertIsFocused()
        field("Cc").assertDoesNotExist()
        composerKey(KeyEvent.KEYCODE_B, flags = KeyEvent.FLAG_SOFT_KEYBOARD)
        field("To").assertIsFocused()
        field("Bcc").assertDoesNotExist()

        // The platform text field owns non-shortcut keys. Start with a known
        // partial address before switching fields with the physical keyboard.
        field("To").performTextReplacement("maya@")
        composerKey(KeyEvent.KEYCODE_B)
        field("Bcc").assertIsFocused().assertIsDisplayed().performTextInput("private@")
        composerKey(KeyEvent.KEYCODE_C)
        field("Cc").assertIsFocused().assertIsDisplayed().performTextInput("team@")
        composerKey(KeyEvent.KEYCODE_B)
        field("Bcc").assertIsFocused().assertTextContains("private@").performTextInput("paper.example")
        field("Bcc").assertTextContains("private@paper.example")
        field("Cc").assertTextContains("team@")
        field("To").assertTextContains("maya@")
        shown("From alex@harbor.example")
    }

    @Test fun returnAndImeNextFollowTheReplyFieldsWithoutEditingHeaders() {
        start()
        quote.performClick()
        rule.waitForIdle()
        composerKey(KeyEvent.KEYCODE_ENTER, 0)
        field("Message").assertIsFocused()
        val vm = mailbox
        val before = rule.runOnIdle { vm.editor!!.draft }
        assertEquals(ThreadKey("work", "quote"), before.key)

        field("To").performClick().performImeAction()
        field("Subject").assertIsFocused()
        composerKey(KeyEvent.KEYCODE_NUMPAD_ENTER, 0)
        field("Message").assertIsFocused()

        tap("Cc/Bcc")
        field("To").performClick().assertIsFocused()
        composerKey(KeyEvent.KEYCODE_ENTER, 0)
        field("Cc").assertIsFocused().performImeAction()
        field("Bcc").assertIsFocused()
        composerKey(KeyEvent.KEYCODE_ENTER, 0)
        field("Subject").assertIsFocused().performImeAction()
        field("Message").assertIsFocused()
        rule.runOnIdle { assertEquals(before, vm.editor!!.draft) }

        field("Message").performTextInput("Line one")
        composerKey(KeyEvent.KEYCODE_ENTER, 0)
        field("Message").assertIsFocused().performTextInput("Line two")
        field("Message").assertTextContains("Line one\nLine two", substring = true)
        assertEquals(1, fake.operations("beginReply").size)
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun replyShortcutsRevealCcFromTheBodyWithoutEditingTheDraftOrChangingSender() {
        start()
        quote.performClick(); tap("Reply")
        field("Message").assertIsFocused().performTextInput("Hold this quote.")
        lateinit var before: Draft
        activity.onActivity { before = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.editor!!.draft }
        field("Cc").assertDoesNotExist()
        composerKey(KeyEvent.KEYCODE_C)
        field("Cc").assertIsFocused().assertIsDisplayed()
        activity.onActivity {
            val editor = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.editor!!
            assertEquals(before, editor.draft)
            assertEquals("alex@northwind.example", editor.from)
        }
        field("Cc").performTextInput("team@paper.example")
        composerKey(KeyEvent.KEYCODE_B)
        field("Bcc").assertIsFocused().assertIsDisplayed().performTextInput("private@paper.example")
        field("Cc").assertTextContains("team@paper.example")
        field("Bcc").assertTextContains("private@paper.example")
        field("Message").assertTextContains("Hold this quote.", substring = true)
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun touchRevealsBothCopyFieldsAndKeepsThemEditable() {
        start()
        touch("Compose"); tap("alex@northwind.example")
        tap("Cc/Bcc")
        field("Cc").performClick().assertIsFocused().performTextInput("team@paper.example")
        field("Bcc").performClick().assertIsFocused().performTextInput("private@paper.example")
        field("Cc").assertTextContains("team@paper.example")
        field("Bcc").assertTextContains("private@paper.example")
    }

    @Test fun suggestionIsReviewedBeforeItIsUsedAndSent() {
        start()
        quote.performClick(); tap("Reply")
        shown("From alex@northwind.example")
        tap("Suggest reply")
        shown("Turn on suggestions?")
        assertTrue(fake.assisted.isEmpty())
        tap("Turn on")
        assertEquals(setOf("work"), fake.assisted)
        tap("Suggest")
        shown("Suggested text · Local templates")
        // The header also opens Maya's conversation. Verify the specific
        // source linked by the suggestion, including the corrected amount.
        rule.onNode(hasText("Maya Patel", substring = true) and hasContentDescription("View message") and hasClickAction())
            .assertIsDisplayed().performClick()
        rule.onNode(hasText("The new quote is USD 650", substring = true) and hasAnyAncestor(isDialog()))
            .assertIsDisplayed()
        rule.onNode(hasText("Suggested reply") and hasAnyAncestor(isDialog())).assertIsDisplayed()
        tap("Back to suggestion")
        shown("Suggested text · Local templates")
        // One filled action at a time: sending waits until the review is over.
        rule.onNodeWithText("Send").assertDoesNotExist()
        assertTrue(fake.drafts.isEmpty())
        tap("Use this text")
        assertEquals(1, fake.operations("applySuggestion").size)
        field("Message").assertTextContains("Thanks for the USD 650 quote. What time on Friday do you need a decision?", substring = true)
        tap("Send")
        assertEquals(1, fake.outbox.size)
        shown("Queued")
    }

    @Test fun comparingAndEditingASuggestionLeavesTheDraftUntouchedOnDismiss() {
        start()
        quote.performClick(); tap("Reply")
        val original = "Can you hold the USD 650 quote?"
        field("Message").performTextInput(original)
        tap("Suggest reply"); tap("Turn on"); tap("Suggest")
        tap("Show changes")
        shown("Current draft")
        shown("Changes are in bold.")
        field("Message").assertTextContains(original, substring = true)
        val suggestion = rule.onNode(hasSetTextAction() and hasText("Thanks for the USD 650 quote", substring = true))
        suggestion.performTextReplacement(original)
        shown("No changes")
        tap("Hide changes")
        rule.onNodeWithText("Current draft").assertDoesNotExist()
        tap("Dismiss")
        field("Message").assertTextContains(original, substring = true)
        assertTrue(fake.operations("applySuggestion").isEmpty())
        assertTrue(fake.outbox.isEmpty())
    }

    // The inline excerpt stays mounted behind the reader's modal window.
    private fun inReader(title: String, text: String) = rule.onNode(
        hasText(text, substring = true) and hasAnyAncestor(SemanticsMatcher.expectValue(SemanticsProperties.PaneTitle, title)),
    )

    private fun latestHeader(sender: String): SemanticsNodeInteraction {
        val header = rule.onNode(hasText("Latest from", substring = true) and hasText(sender, substring = true))
            .performScrollTo().assertIsDisplayed().assert(isHeading()).assertHasClickAction()
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
            .assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp)
        assertEquals("Show original", header.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        return header
    }

    private fun conversationLink() = rule.onNode(SemanticsMatcher("View conversation") {
        it.config.getOrNull(SemanticsActions.OnClick)?.label == "View conversation"
    }).performScrollTo().assertIsDisplayed().assertHasClickAction()
        .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
        .assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp)

    @Test fun signatureOnlyReplyHintStaysOutOfTheDraft() {
        start()
        quote.performClick(); tap("Reply")
        val body = field("Message").assert(hasStateDescription("Write a reply"))
        val send = rule.onNodeWithText("Send")
        send.assertIsNotEnabled().assert(hasStateDescription(EMPTY_REPLY))
        body.assert(hasText("Write a reply", substring = true).not())
        body.performTextInput("Hold it until noon.")
        idle(500)
        body.assert(hasStateDescription("Write a reply").not())
        send.assertIsEnabled().assert(hasStateDescription("From Work, alex@northwind.example"))
        val saved = fake.drafts.values.single()
        assertTrue(saved.body.startsWith("Hold it until noon."))
        assertFalse(saved.body.contains("Write a reply"))
        assertTrue(saved.attachments.isEmpty())
    }

    @Test fun latestMessageStaysReadableWhileReplying() {
        start()
        quote.performClick(); tap("Reply")
        shown("Work")
        shown("From alex@northwind.example")
        rule.onNodeWithText("Draft saved", substring = true).assertDoesNotExist()
        field("Message").performTextInput("Hold this quote")
        idle(500)
        shown("Work"); shown("Draft saved")
        val header = latestHeader("Maya Patel")
        val link = conversationLink()
        assertTrue(link.getUnclippedBoundsInRoot().top >= header.getUnclippedBoundsInRoot().bottom)
        val body = rule.onNode(hasText("The new quote is USD 650", substring = true)).assertHasClickAction()
        assertEquals("Show original", body.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        body.assertHeightIsAtLeast(48.dp)
        assertEquals(header.fetchSemanticsNode().id, body.fetchSemanticsNode().id)
        body.getUnclippedBoundsInRoot().left.assertIsEqualTo(link.getUnclippedBoundsInRoot().left, "latest message left edge", 1.dp)
        body.performScrollTo().assertIsDisplayed()
        field("Message").assert(hasText("The new quote is USD 650", substring = true).not())
        body.performClick()
        shown("Original message")
        inReader("Original message", "The new quote is USD 650").assertIsDisplayed()
        tap("Back to draft")
        field("Message").assertTextContains("Hold this quote", substring = true)
        assertTrue(fake.operations("attachment").isEmpty())
    }

    @Test fun latestHeaderWrapsAndHasASeparateConversationLinkAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        val sender = "Maya Patel from the ceramics studio"
        val key = ThreadKey("personal", "weekend")
        start {
            fake.install()
            fake.deliver(fake.thread(key).single().copy(senderName = sender))
        }
        fake.answers["replyConversation"] = Json.encodeToJsonElement(ReplyConversation(fake.readerThread(key), false))
        weekend.performClick(); tap("Reply")
        val header = latestHeader(sender)
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText("Latest from", substring = true, useUnmergedTree = true)
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        assertTrue(layouts.single().lineCount > 1)
        assertFalse(layouts.single().hasVisualOverflow)
        val link = conversationLink().assert(hasText("Review conversation"))
        assertTrue(link.getUnclippedBoundsInRoot().top >= header.getUnclippedBoundsInRoot().bottom)
        link.performClick()
        shown("Conversation on this device")
        assertEquals("personal", fake.operations("replyConversation").single().getValue("accountId").jsonPrimitive.content)
    }

    @Test fun reviewConversationKeepsTheOriginalDistinctAndPreservesTheDraft() {
        start()
        val thread = fake.readerThread(ThreadKey("work", "quote"))
        fake.answers["replyConversation"] = Json.encodeToJsonElement(ReplyConversation(thread.reversed(), false))
        fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(thread.first(), 1))
        quote.performClick(); tap("Reply")
        val body = field("Message")
        body.performTextReplacement("Hold the quote until Friday?")
        val selection = androidx.compose.ui.text.TextRange(5)
        body.performTextInputSelection(selection)
        val original = rule.onNode(hasText("Replying to an earlier message", substring = true) and
            hasText("Maya Patel", substring = true) and hasText("USD 800", substring = true))
        original.performScrollTo().assertIsDisplayed().assertHasClickAction()
        assertEquals("Show original", original.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        val reference = conversationLink().assert(hasText("View 1 newer message"))
        assertTrue(reference.getUnclippedBoundsInRoot().top >= original.getUnclippedBoundsInRoot().bottom)
        rule.onNodeWithText("USD 650", substring = true).assertDoesNotExist()
        val reads = fake.operations("replySource")
        assertTrue(reads.isNotEmpty())
        assertTrue(reads.all { it.getValue("accountId").jsonPrimitive.content == "work" &&
            it.getValue("threadId").jsonPrimitive.content == "quote" })
        reference.performSemanticsAction(SemanticsActions.OnClick)
        shown("Conversation on this device")
        assertEquals(reads, fake.operations("replySource"))
        assertEquals("work", fake.operations("replyConversation").single().getValue("accountId").jsonPrimitive.content)
        rule.onNode(hasText(thread.first().subject) and isHeading()).assertIsDisplayed()
        inReader("Conversation on this device", "USD 800").performScrollTo().assertIsDisplayed()
        rule.onNodeWithContentDescription("Replying to this message", substring = true).assertIsDisplayed()
        tap("Show original")
        shown("Original message")
        shown("1 newer message in this conversation")
        inReader("Original message", "USD 800").assertIsDisplayed()
        tap("Review conversation")
        shown("Conversation on this device")
        tap("Back to draft")
        rule.onNodeWithText("Conversation on this device").assertDoesNotExist()
        body.assertTextEquals("Hold the quote until Friday?")
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, selection))
    }

    @Test fun originalRemainsAvailableWhenTheCachedConversationCannotOpen() {
        start()
        val source = fake.readerThread(ThreadKey("work", "quote")).last()
        fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(source, 0))
        fake.failures["replyConversation"] = "unavailable"
        quote.performClick(); tap("Reply")
        touch("More"); tap("Review conversation")
        shown("No messages are available on this device.")
        tap("Show original")
        shown("Original message")
        tap("Back to draft")
        field("Message").assertExists()
    }

    @Test fun doubtfulMessageIsQuestionedBeforeSending() {
        start()
        touch("Compose"); tap("alex@harbor.example")
        shown("Personal")
        shown("From alex@harbor.example")
        rule.onNodeWithText("Simulate send").assertDoesNotExist()
        tap("Send")
        shown("Add a recipient in To.")
        field("To").performTextInput("maya@paper.example")
        field("Message").performTextInput("The plan is attached.")
        tap("Send")
        shown("Check before sending")
        shown("The message mentions an attachment, but no file is added.")
        assertTrue(fake.outbox.isEmpty())
        tap("Send anyway")
        assertEquals(1, fake.outbox.size)
    }

    @Test fun draftsWithMatchingRecipientsAndSubjectsHaveDistinctAccessibleRows() {
        start {
            fake.install()
            val first = Draft("one", "work", to = "maya@paper.example", subject = "Proofs", body = "Hold until Friday?", revision = 1)
            fake.drafts["one"] = first
            fake.drafts["two"] = first.copy(id = "two", body = "Please confirm delivery.", bcc = "private@paper.example")
        }
        tap("Inbox"); tap("Drafts")
        val first = row("From Work, To maya@paper.example, Proofs, Hold until Friday?").assertIsDisplayed()
        assertEquals(1, first.fetchSemanticsNode().config[SemanticsProperties.Text].size)
        rule.onNode(hasText("private@paper.example", substring = true)).assertDoesNotExist()
        assertEquals(listOf("+ Bcc"), visibleLines("+ Bcc"))
        row("From Work, To maya@paper.example, Includes Bcc, Proofs, Please confirm delivery.").assertIsDisplayed().performClick()
        field("Message").assertTextContains("Please confirm delivery.")
    }

    @Config(qualifiers = "w320dp-h700dp-mdpi")
    @Test fun draftCopyLabelsFitLargeTextWithoutExposingAddresses() {
        RuntimeEnvironment.setFontScale(2f)
        val recipient = "Jules Lee <jules@example.org>"
        start {
            fake.install()
            val first = Draft("one", "work", to = recipient, subject = "Proofs", cc = "copy@example.org",
                bcc = "hidden@example.org", revision = 1)
            fake.drafts["one"] = first
            fake.drafts["two"] = first.copy(id = "two", to = "", subject = "Estimate")
        }
        mailbox.show(Place.Drafts)
        rule.waitForIdle()
        row("From Work, To $recipient, Includes Cc and Bcc, Proofs").assertIsDisplayed()
        assertTrue(visibleLines("To $recipient").first().contains("Jules Lee"))
        row("From Work, Cc and Bcc only, Estimate").assertIsDisplayed()
        for (label in listOf("+ Cc + Bcc", "Cc and Bcc only")) {
            assertEquals(label, visibleLines(label).joinToString(" "))
        }
        for (address in listOf("copy@example.org", "hidden@example.org")) {
            rule.onNode(hasText(address, substring = true) or hasContentDescription(address, substring = true),
                useUnmergedTree = true).assertDoesNotExist()
        }
        assertTrue(fake.operations("openDraft").isEmpty())
    }

    private val mailbox: Mailbox get() {
        lateinit var current: Mailbox
        activity.onActivity { current = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
        return current
    }
    /** One account's drafts, scrolled past the first page the engine returns. Proof 1055 is the first one in view. */
    private fun startInManyDrafts() {
        start {
            fake.install()
            for (number in 1001..1260) fake.drafts["d$number"] =
                Draft("d$number", "work", to = "maya@paper.example", subject = "Proof $number", body = "Body $number", revision = 1)
            fake.drafts["private"] = Draft("private", "personal", subject = "Proof private", revision = 1)
        }
        mailbox.run { narrow("work"); show(Place.Drafts) }
        rule.waitForIdle()
        mailList.performScrollToIndex(205)
        row("Proof 1055").assertIsDisplayed()
    }
    /** What a save does to the engine's order, which is newest first. */
    private fun moveToNewest(id: String) { fake.drafts[id] = fake.drafts.remove(id)!! }
    private fun checkStillInWorkDrafts() {
        assertEquals(Place.Drafts to "work", mailbox.place to mailbox.filter)
        assertNull(mailbox.returnedDraft)
        row("Proof private").assertDoesNotExist()
    }

    @Test fun closingAnUnchangedDraftReturnsToItsExactPlaceInALongList() {
        startInManyDrafts()
        val place = row("Proof 1053").assertIsDisplayed().top()
        row("Proof 1053").performClick()
        field("Message").assertTextContains("Body 1053")
        back()
        assertEquals(place, row("Proof 1053").assertIsDisplayed().top())
        checkStillInWorkDrafts()
    }

    @Test fun failedDraftRefreshShowsRetryWithoutLosingTheRow() {
        startInManyDrafts()
        row("Proof 1053").performClick()
        field("Message").performTextInput("Edited ")
        moveToNewest("d1053")
        fake.failures["mailboxOverview"] = "storage"
        back()
        row("Proof 1053").assertIsDisplayed()
        shown("Try again")
        fake.failures.remove("mailboxOverview")
        tap("Try again")
        rule.waitForIdle()
        row("Proof 1053").assertIsDisplayed().assert(hasText("Edited", substring = true))
        row("Proof 1260").assertIsDisplayed()
        rule.onNodeWithText("Try again").assertDoesNotExist()
        checkStillInWorkDrafts()
    }

    @Test fun returningToDraftsDoesNotFollowAnOldSaveAfterScrolling() {
        startInManyDrafts()
        row("Proof 1053").performClick()
        moveToNewest("d1053")
        fake.failures["mailboxOverview"] = "storage"
        back()
        mailList.performScrollToIndex(95)
        rule.waitForIdle()
        shown("Try again")
        fake.failures.remove("mailboxOverview")
        tap("Try again")
        rule.waitForIdle()
        row("Proof 1053").assertDoesNotExist()
        checkStillInWorkDrafts()
    }

    @Test fun closingAnEditedDraftFollowsItToItsNewPlace() {
        startInManyDrafts()
        row("Proof 1053").performClick()
        field("Message").performTextInput("Edited ")
        moveToNewest("d1053")
        back()
        assertTrue("Edited" in fake.drafts.getValue("d1053").body)
        row("Proof 1053").assertIsDisplayed().assert(hasText("Edited", substring = true))
        row("Proof 1260").assertIsDisplayed()
        checkStillInWorkDrafts()
    }

    @Test fun closingADraftKeepsItInViewWhenTheRowsAroundItMoved() {
        startInManyDrafts()
        row("Proof 1053").performClick()
        // The list would otherwise follow its first visible row to the top.
        moveToNewest("d1055")
        back()
        row("Proof 1053").assertIsDisplayed()
        row("Proof 1055").assertDoesNotExist()
        checkStillInWorkDrafts()
    }

    @Test fun pendingFileBlocksCloseAndBackUntilImportIsCancelled() {
        start()
        touch("Compose"); tap("alex@northwind.example")
        field("Subject").performTextInput("Proofs")
        val read = CompletableDeferred<Attachment>()
        activity.onActivity {
            val shell = ViewModelProvider(it, Shell.Factory)[Shell::class.java]
            shell.mailbox!!.editor!!.add(listOf({ read.await() }))
        }
        rule.onNodeWithText("Send").assertIsNotEnabled()
        touch("Save and close")
        shown("Files are loading. Wait or cancel the import.")
        assertEquals("Proofs", fake.drafts.values.single().subject)
        back()
        field("Subject").assertTextContains("Proofs")
        rule.onNodeWithText("Cancel import").performScrollTo().performClick()
        rule.onNodeWithText("Cancel import").assertDoesNotExist()
        rule.onNodeWithText("Send").assertIsEnabled()
        touch("Save and close")
        field("Subject").assertDoesNotExist()
        read.complete(Attachment("late.txt", "text/plain", "MQ=="))
        rule.waitForIdle()
        assertTrue(fake.drafts.values.single().attachments.isEmpty())
    }

    @Test fun draftSurvivesRotationAndClosing() {
        start()
        touch("Compose"); tap("alex@northwind.example")
        field("Subject").performTextInput("Proofs")
        activity.recreate(); rule.waitForIdle()
        field("Subject").assertTextContains("Proofs")
        back()
        tap("Inbox"); tap("Drafts")
        row("Proofs").performClick()
        field("Subject").assertTextContains("Proofs")
    }

    @Test fun missingAtQueueRequiresANewConfirmationEvenWhenTheOverviewFails() {
        start {
            fake.install()
            fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example, ", subject = "Proofs", body = "See attached.", revision = 2)
        }
        tap("Inbox"); tap("Drafts"); row("Proofs").performClick()
        tap("Send")
        shown("The message mentions an attachment")
        assertTrue(fake.operations("queue").isEmpty())
        fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("d", "missing")), emptyList(), emptyList())
        fake.failures["mailboxOverview"] = "storage"
        tap("Send anyway")
        shown("may already have been sent from another device")
        assertNull(fake.operations("queue").single()["acknowledgeMissing"])
        activity.recreate(); rule.waitForIdle()
        shown("may already have been sent from another device")
        assertEquals(1, fake.operations("queue").size)
        assertTrue(fake.outbox.isEmpty())
        fake.failures.remove("mailboxOverview")
        tap("Send anyway")
        assertEquals(2, fake.operations("queue").size)
        assertEquals(JsonPrimitive(true), fake.operations("queue").last()["acknowledgeMissing"])
        assertEquals(setOf("d"), fake.outbox.keys)
    }

    @Test fun draftMissingAtTheProviderCanBeUploadedAgain() {
        start {
            fake.install()
            fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", revision = 2)
            fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("d", "missing")), emptyList(), emptyList())
        }
        tap("Inbox"); tap("Drafts")
        val problem = "The provider’s draft is missing. This copy is saved on this device."
        rule.onNode(hasText(problem)).assertIsDisplayed().assertHasNoClickAction()
        row("From Work, To maya@paper.example, Proofs").assertIsDisplayed().performClick()
        shown(problem)
        // It can have gone out from another device, so sending asks first and Sent is one step away.
        field("Message").performTextInput("Ready")
        tap("Send")
        shown("may already have been sent from another device")
        tap("Keep editing")
        assertTrue(fake.outbox.isEmpty())
        tap("Open Sent")
        assertEquals("Ready", fake.drafts.getValue("d").body)
        tap("Sent"); tap("Drafts"); row("Proofs").performClick()
        tap("Upload again")
        assertEquals("d", fake.operations("retryDraft").single().getValue("draftId").jsonPrimitive.content)
        rule.onNodeWithText(problem).assertDoesNotExist()
        field("Subject").assertTextContains("Proofs")
    }

    @Test fun unconfirmedMessageWarnsBeforeItIsEditedAgain() {
        start {
            fake.install()
            fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", revision = 2)
            fake.outbox["d"] = Outbox("work", "d", "Proofs", NOW, "uncertain", "send-1")
            fake.issues["work"] = DeliveryIssues(emptyList(), listOf(UncertainSend("work", "d", "id-1", replied = false)), emptyList())
        }
        shown("1 message in the outbox needs attention.")
        tap("Open outbox")
        shown("Delivery not confirmed")
        shown("It may have been sent. Check Sent first.")
        tap("Edit it again")
        shown("people could receive it twice")
        assertTrue(fake.operations("abandon").isEmpty())
        tap("Edit again")
        assertEquals(1, fake.operations("abandon").size)
        field("Subject").assertTextContains("Proofs")
    }

    @Test fun unconfirmedMessageAtMailServersDoesNotRelyOnSent() {
        start {
            val id = atServers().id
            settings = Settings(sample = false)
            fake.drafts["d"] = Draft("d", id, to = "maya@paper.example", subject = "Proofs", revision = 2)
            fake.outbox["d"] = Outbox(id, "d", "Proofs", NOW, "uncertain", "send-1")
            fake.issues[id] = DeliveryIssues(emptyList(), listOf(UncertainSend(id, "d", "id-1", replied = false)), emptyList())
            fake.failures["syncStandard"] = "uncertain"
        }
        // The inbox says it once.
        shown("1 message in the outbox needs attention.")
        rule.onNodeWithText("Delivery unconfirmed", substring = true).assertDoesNotExist()
        tap("Open outbox")
        shown("Sent might not show it, so ask the recipient first.")
        rule.onNodeWithText("Open Sent").assertDoesNotExist()
        tap("Edit it again")
        shown("people could receive it twice")
    }

    @Test fun outboxTellsWaitingMailFromScheduledMail() {
        start {
            fake.install()
            for ((id, due) in listOf("late" to NOW - 3600, "waiting" to NOW, "planned" to NOW + 7200)) {
                fake.drafts[id] = Draft(id, "work", to = "maya@paper.example", subject = id, revision = 1)
                fake.outbox[id] = Outbox("work", id, id, due, "queued", "send-1")
            }
        }
        tap("Inbox"); rule.onNode(hasText("Outbox") and hasClickAction()).assert(hasText("3")).performClick()
        shown("Overdue · ")
        shown("Waiting to send")
        rule.onAllNodesWithText("Sends ", substring = true).assertCountEquals(1)
        touch("Cancel and edit, planned")
        assertEquals("planned", fake.operations("cancelSend").single().getValue("draftId").jsonPrimitive.content)
        assertEquals(setOf("late", "waiting"), fake.outbox.keys)
        field("Subject").assertTextContains("planned")
    }

    @Test fun outboxDistinguishesScheduledMessagesWithTheSameSubjectByRecipient() {
        start {
            fake.install()
            for (id in listOf("maya", "lee")) {
                val to = "$id@paper.example"
                fake.drafts[id] = Draft(id, "work", to = to, subject = "Proofs", revision = 1)
                fake.outbox[id] = Outbox("work", id, "Proofs", NOW + 7200, "queued", "send-$id", toPreview = to)
            }
        }
        tap("Inbox"); tap("Outbox")
        for (id in listOf("maya", "lee")) {
            rule.onNodeWithText("To: $id@paper.example").assertIsDisplayed()
            rule.onNodeWithContentDescription("Change time, Proofs, To: $id@paper.example").assertIsDisplayed()
        }
        touch("Cancel and edit, Proofs, To: lee@paper.example")
        val request = fake.operations("cancelSend").single()
        assertEquals("lee", request.getValue("draftId").jsonPrimitive.content)
        assertEquals("send-lee", request.getValue("ticket").jsonPrimitive.content)
        assertFalse("toPreview" in request)
        assertEquals(setOf("maya"), fake.outbox.keys)
    }

    private fun openOutboxWith(due: Long, toPreview: String? = null, fromPreview: String? = null) {
        start {
            fake.install()
            fake.drafts["planned"] = Draft("planned", "work", to = "maya@paper.example", subject = "Proofs", revision = 1)
            fake.outbox["planned"] = Outbox("work", "planned", "Proofs", due, "queued", "send-1",
                toPreview = toPreview, fromPreview = fromPreview)
        }
        activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.show(Place.Outbox) }
        rule.waitForIdle()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun outboxShowsTheWholeSenderAliasAtLargeType() {
        RuntimeEnvironment.setFontScale(2f)
        val alias = "editorial.proofs+weekend@publishing.paper.example"
        openOutboxWith(NOW + 7200, toPreview = "maya@paper.example", fromPreview = alias)
        rule.onNodeWithText("To: maya@paper.example").assertIsDisplayed()
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText("From: $alias").assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        assertFalse(layout.hasVisualOverflow)
        assertEquals(layout.layoutInput.text.length, layout.getLineEnd(layout.lineCount - 1, visibleEnd = true))
        rule.onNodeWithContentDescription("Cancel and edit, Proofs, To: maya@paper.example, From: $alias").assertExists()
    }

    @Test fun changingAQueuedTimeKeepsTheMessageInTheOutbox() {
        openOutboxWith(NOW + 7200, toPreview = "   ", fromPreview = " \t ")
        rule.onNodeWithText("To:", substring = true).assertDoesNotExist()
        rule.onNodeWithText("From:", substring = true).assertDoesNotExist()
        touch("Change time, Proofs")
        rule.onNode(hasText("Change send time") and isHeading()).assertIsDisplayed()
        shown("Pick a date and time")
        tap("Tomorrow morning")
        val morning = laterTimes(java.time.Instant.ofEpochSecond(NOW).atZone(java.time.ZoneId.systemDefault()))
            .single { it.title == "Tomorrow morning" }.at
        val request = fake.operations("rescheduleSend").single()
        assertEquals("send-1", request.getValue("ticket").jsonPrimitive.content)
        assertEquals(morning, request.getValue("until").jsonPrimitive.long)
        assertEquals(morning, fake.outbox.getValue("planned").due)
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        rule.onNodeWithContentDescription("Change time, Proofs").assertIsDisplayed().assertIsEnabled()
        rule.onNodeWithContentDescription("Cancel and edit, Proofs").assertIsDisplayed().assertIsEnabled()
        assertTrue(fake.operations("cancelSend").isEmpty() && fake.operations("queue").isEmpty())
    }

    @Test fun plusOneHourUsesTheOriginalSendTimeAfterCancel() {
        val due = NOW + 2 * 3600 + 37
        openOutboxWith(due)
        lateinit var clock: Clock
        activity.onActivity { context ->
            val locale = context.resources.configuration.locales[0]
            clock = Clock(java.time.ZoneId.systemDefault(), locale, DateFormat.is24HourFormat(context)) {
                DateFormat.getBestDateTimePattern(locale, it)
            }
        }
        touch("Change time, Proofs")
        rule.onNodeWithText("Scheduled for ${clock.full(due)}").assertIsDisplayed()
        tap("Pick a date and time")
        tap("Choose time")
        tap("Cancel")
        rule.onNodeWithText("Choose a time").assertDoesNotExist()
        assertTrue(fake.operations("rescheduleSend").isEmpty())
        assertTrue(fake.operations("cancelSend").isEmpty())
        assertEquals(due, fake.outbox.getValue("planned").due)

        touch("Change time, Proofs")
        rule.onNodeWithText("Scheduled for ${clock.full(due)}").assertIsDisplayed()
        val later = due + 3600
        rule.onNode(hasText("+1 hour") and hasText(clock.full(later)) and hasClickAction())
            .assertIsDisplayed().performClick()
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        val request = fake.operations("rescheduleSend").single()
        assertEquals("send-1", request.getValue("ticket").jsonPrimitive.content)
        assertEquals(later, request.getValue("until").jsonPrimitive.long)
        assertEquals(later, fake.outbox.getValue("planned").due)
    }

    @Test fun pickingAnotherTimeStartsFromTheOneThatIsSet() {
        val due = NOW + 3 * 86_400 + 17 * 60
        openOutboxWith(due)
        touch("Change time, Proofs")
        tap("Pick a date and time")
        tap("Choose time")
        tap("Set time")
        // Accepting the same day and time is no change.
        assertTrue(fake.operations("rescheduleSend").isEmpty())
        assertEquals("send-1", fake.outbox.getValue("planned").ticket)
        rule.onNodeWithText("Choose a time").assertDoesNotExist()
        rule.onAllNodesWithText("Choose a future time.").assertCountEquals(0)
    }

    @Test fun aTimeBeyondTheCalendarStartsWithNoDaySelected() {
        openOutboxWith(java.time.Instant.parse("2150-06-15T12:00:00Z").epochSecond)
        touch("Change time, Proofs")
        tap("Pick a date and time")
        rule.onNodeWithText("Choose time").assertIsNotEnabled()
        tap("Cancel")
        assertTrue(fake.operations("rescheduleSend").isEmpty())
    }

    @Test fun timeChoicesCloseWhenTheMessageStartsSending() {
        openOutboxWith(NOW + 7200)
        touch("Change time, Proofs")
        shown("Change send time")
        fake.outbox["planned"] = fake.outbox.getValue("planned").copy(state = "sending")
        activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.loadBoxes() }
        rule.waitForIdle()
        rule.onNodeWithText("Change send time").assertDoesNotExist()
        shown("Sending now")
        rule.onNodeWithContentDescription("Change time, Proofs").assertDoesNotExist()
    }

    @Test fun aConversationLinksToItsQueuedReplies() {
        start {
            fake.install()
            fake.outbox["planned"] = Outbox("work", "planned", "Planned", NOW + 7200, "queued", "send-1", "quote", doneAfterSend = true)
            fake.outbox["late"] = Outbox("work", "late", "Late", NOW - 3600, "queued", "send-2", "quote",
                toPreview = "review@paper.example")
            fake.outbox["other"] = Outbox("personal", "other", "Other", NOW + 7200, "queued", "send-3", "quote")
        }
        fun reads() = fake.operations("outbox").size + fake.operations("mailboxOverview").size
        val before = reads()
        quote.performClick()
        shown("The new quote is USD 650")
        rule.onNode(hasText("2 replies in Outbox") and hasClickAction()).assertIsDisplayed().assertIsNotFocused()
            .assert(hasText("To: review@paper.example") and hasText("Overdue · ", substring = true))
            .assert(hasText("Sends ", substring = true) and hasText(" · Done after sending", substring = true))
        assertEquals(before, reads())
        tap("2 replies in Outbox")
        rule.onNodeWithText("To: review@paper.example").assertIsDisplayed()
        rule.onNodeWithContentDescription("Cancel and edit, Planned").assertIsDisplayed()
        rule.onAllNodesWithText("Done after sending", substring = true).assertCountEquals(1)
        shown("Overdue · ")
        assertTrue(fake.operations("cancelSend").isEmpty())
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun scheduledTimeStaysWholeInANarrowOutbox() = checkScheduledTime()

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun scheduledTimeStaysWholeInANarrowOutboxWithLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        checkScheduledTime()
    }

    private fun checkScheduledTime() {
        openOutboxWith(NOW + 20 * 86_400, toPreview = "maya@paper.example")
        rule.onNodeWithText("To: maya@paper.example").assertIsDisplayed()
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText("Sends ", substring = true).assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        val last = layout.lineCount - 1
        assertFalse(layout.isLineEllipsized(last))
        assertEquals(layout.layoutInput.text.length, layout.getLineEnd(last, visibleEnd = true))
        for (action in listOf("Change time", "Cancel and edit")) {
            val bounds = rule.onNode(hasText(action) and hasClickAction()).assertIsDisplayed().getBoundsInRoot()
            assertTrue(bounds.left >= 0.dp && bounds.right <= 320.dp && bounds.bottom <= 640.dp)
        }
    }

    // Accounts and layout

    /** What Spoke does with the mail stands above the first way to sign in. */
    private fun explainedBefore(action: String) {
        val text = rule.onNodeWithText("Spoke reads, organizes and sends mail. A copy stays on this device.")
        assertTrue(text.assertIsDisplayed().getBoundsInRoot().bottom <= rule.onNode(hasText(action) and hasClickAction()).getBoundsInRoot().top)
    }

    private fun enterAddress(address: String) {
        input("Email address").onFirst().performTextReplacement(address)
        tap("Continue")
    }
    private fun chooseServers() =
        rule.onNode(hasText("Use IMAP or POP3") and hasClickAction()).performScrollTo().performClick()

    @Test fun finishingTheScreenDuringConsentReleasesTheNextSignIn() {
        val abandoned = kotlinx.coroutines.CompletableDeferred<Grant>()
        var started = false
        start {
            settings = Settings(sample = false)
            google.asking = { started = true; abandoned.await() }
        }
        enterAddress("sam@studio.example")
        assertFalse(started)
        tap("Sign in with Google")
        assertTrue(started)
        rule.onNodeWithText("Use IMAP or POP3").assertDoesNotExist()
        rule.onNodeWithText("Open sample mail").assertDoesNotExist()
        activity.recreate()
        rule.waitForIdle()
        shown("Waiting for Google…")
        activity.close()
        idle(100)
        start { google.asking = { Grant("home") } }
        enterAddress("sam@gmail.com")
        tap("Sign in with Google")
        assertEquals("home", fake.accounts.single().id)
        abandoned.complete(Grant("old"))
        idle(100)
        assertEquals(1, fake.operations("connect").size)
        assertEquals("home", fake.accounts.single().id)
    }

    @Test fun firstScreenOffersOnlyTheSignInsThisBuildHas() {
        start { settings = Settings(sample = false); google.available = false }
        enterAddress("sam@studio.example")
        rule.onNodeWithText("Sign in with Google").assertDoesNotExist()
        shown("Sign in with Microsoft")
        shown("Use IMAP or POP3")
        tap("Sign in with Microsoft")
        shown("Sign-in canceled.")
        rule.onNodeWithText("Open sample mail").assertDoesNotExist()
        chooseServers()
        rule.onNode(hasText("Mail servers") and isHeading()).assertIsDisplayed()
    }

    @Test fun buildWithoutSignInsOnlyOffersServerSetup() {
        start { settings = Settings(sample = false); google.available = false; microsoft.available = false }
        rule.onNodeWithText("in this build", substring = true).assertDoesNotExist()
        rule.onNodeWithText("Sign in with Google").assertDoesNotExist()
        rule.onNodeWithText("Sign in with Microsoft").assertDoesNotExist()
        rule.onNodeWithText("Open sample mail").assertDoesNotExist()
        input("Email address").onFirst().assertIsFocused()
        enterAddress("sam@studio.example")
        rule.onNode(hasText("Mail servers") and isHeading()).assertIsDisplayed()
    }

    @Test fun addFromOneMailboxAndReturnWithoutChangingTheInbox() {
        start { atServers(); settings = Settings(sample = false); google.available = false; microsoft.available = false }
        val inbox = rule.onNode(hasText("Inbox") and isHeading())
        inbox.assertIsDisplayed().assert(hasText(FASTMAIL.email))
        rule.onNodeWithContentDescription("Accounts").assert(hasStateDescription(FASTMAIL.email)).performClick()
        rule.onNode(hasAnyAncestor(isDialog()) and hasText(FASTMAIL.email) and hasClickAction()).assertIsSelected()
        tap("Add account")
        rule.onNode(hasText("Add account") and isHeading()).assertIsDisplayed()
        input("Email address").onFirst().assertIsFocused()
        back()
        inbox.assertIsDisplayed().assert(hasText(FASTMAIL.email))
        input("Email address").assertCountEquals(0)
        assertEquals(1, fake.accounts.size)
        assertTrue(fake.operations("connect").isEmpty())
    }

    @Test fun aBrokenBackgroundSchedulerDoesNotBlockOpeningMail() {
        start {
            fake.install(sample = false)
            settings = Settings(sample = false)
            backgroundUnavailable = true
        }
        quote.assertIsDisplayed()
        shown("Keep Spoke open")
        quote.performClick()
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
    }

    @Test fun switcherOffersRegistrationWithoutMixingSampleAndRealMail() {
        start { fake.install(sample = false); settings = Settings(sample = false) }
        rule.onNodeWithContentDescription("Switch account").assert(hasStateDescription("All accounts")).performClick()
        tap("Add account")
        enterAddress("sam@studio.example")
        for (choice in listOf("Sign in with Google", "Sign in with Microsoft", "Use IMAP or POP3")) explainedBefore(choice)
        rule.onNodeWithText("Open sample mail").assertDoesNotExist()
        back()
        input("Email address").onFirst().assertTextContains("sam@studio.example")
        back()
        quote.assertIsDisplayed()
    }

    @Test fun sampleSwitcherCannotConnectToAnotherMailbox() {
        start()
        rule.onNode(hasText("All accounts") and isHeading()).assertIsDisplayed()
        touch("Switch account")
        shown("alex@harbor.example")
        rule.onNodeWithText("Add account").assertDoesNotExist()
    }

    @Test fun cancelingAnotherSignInFromSettingsKeepsTheAddressAndReturnsThere() {
        start {
            fake.install(sample = false); settings = Settings(sample = false)
            google.asking = { kotlinx.coroutines.awaitCancellation() }
        }
        touch("More"); tap("Settings")
        rule.onNode(hasText("Add account") and hasClickAction()).performScrollTo().performClick()
        enterAddress("sam@gmail.com")
        explainedBefore("Sign in with Google")
        assertNull(host.google.asked)
        for (leave in listOf<() -> Unit>({ tap("Cancel") }, { back() }, { touch("Back") })) {
            tap("Sign in with Google")
            assertEquals("sam@gmail.com", host.google.asked)
            shown("Waiting for Google…"); shown("sam@gmail.com")
            leave()
            input("Email address").onFirst().assertTextContains("sam@gmail.com")
            explainedBefore("Sign in with Google")
        }
        back(); back()
        rule.onNode(hasText("Settings") and isHeading()).assertIsDisplayed()
        assertTrue(fake.operations("connect").isEmpty())
        assertEquals(2, fake.accounts.size)
    }

    @Test fun failedReloadAfterAddingAMailboxRetriesOpeningWithoutAnotherGrant() {
        start {
            fake.install(sample = false)
            settings = Settings(sample = false)
            google.asking = {
                // The store changes while consent is open. The next read must refuse a mixed list.
                fake.accounts[0] = fake.accounts[0].copy(sample = true)
                Grant("home")
            }
        }
        touch("Switch account"); tap("Add account")
        enterAddress("sam@gmail.com")
        tap("Sign in with Google")
        shown(MailError("wrongAccount").description)
        input("Email address").assertCountEquals(0)
        fake.accounts[0] = fake.accounts[0].copy(sample = false)
        tap("Try again")
        rule.onNode(hasText("Inbox") and isHeading()).assertIsDisplayed()
        assertEquals(1, fake.operations("connect").size)
        assertEquals(1, fake.accounts.count { it.id == "home" })
    }

    @Test fun anotherMailboxAddedByItsAddressClosesThePage() {
        start { fake.install(sample = false); settings = Settings(sample = false); google.asking = { Grant("home") } }
        touch("Switch account"); tap("Add account")
        enterAddress("sam@gmail.com")
        tap("Sign in with Google")
        input("Email address").assertCountEquals(0)
        assertEquals(1, fake.operations("connect").size)
        assertTrue(fake.accounts.any { it.id == "home" })
    }

    private fun input(label: String) = rule.onAllNodes(hasText(label) and hasSetTextAction())

    @Test fun bothMailServersAreShownBeforeTheAppPasswordIsSent() {
        start { settings = Settings(sample = false) }
        input("Email address").onFirst().assertIsFocused().performTextInput("sam@icloud.com")
        tap("Continue")
        for (text in listOf("imap.mail.me.com", "IMAP, port 993, TLS", "User name sam", "smtp.mail.me.com", "SMTP, port 587, STARTTLS")) shown(text)
        rule.onNode(hasText("Connect") and hasClickAction()).assertIsNotEnabled()
        input("App password").onFirst().performTextInput("abcd-efgh")
        assertTrue(fake.operations("prepareStandard").isEmpty())
        tap("Connect")
        assertEquals("smtp.mail.me.com", fake.operations("prepareStandard").single().getValue("settings").jsonObject.getValue("smtpHost").jsonPrimitive.content)
        rule.onNode(hasText("Inbox") and isHeading()).assertIsDisplayed()
        assertEquals("sam@icloud.com", fake.accounts.single().email)
        assertEquals(listOf("abcd-efgh"), host.ledger.passwords.secrets.values.toList())
    }

    @Test fun incomingEncryptionIsNamedSeparatelyAndShownWithItsProtocolOnReview() {
        fun pane(title: String) = rule.onNode(SemanticsMatcher.expectValue(SemanticsProperties.PaneTitle, title)).assertExists()
        start { settings = Settings(sample = false) }
        input("Email address").onFirst().performTextInput("sam@fastmail.com")
        tap("Continue"); tap("Edit servers")
        pane("Mail servers")
        rule.onNode(hasText("Incoming encryption") and hasText("TLS") and hasClickAction()).performScrollTo().performClick()
        tap("STARTTLS")
        rule.onNode(hasText("Outgoing encryption") and hasText("TLS") and hasClickAction()).performScrollTo().assertIsDisplayed()
        tap("Continue")
        rule.onNode(hasText("Incoming mail") and hasText("IMAP, port 143, STARTTLS")).assertIsDisplayed()
        rule.onNode(hasText("Outgoing mail") and hasText("SMTP, port 465, TLS")).assertIsDisplayed()
        tap("Edit servers"); tap("Incoming protocol"); tap("POP3")
        rule.onNode(hasText("Continue") and hasClickAction()).assertIsNotEnabled()
        val hint = rule.onNodeWithText("Enter your provider’s POP3 server.", useUnmergedTree = true)
        hint.assertIsDisplayed().assert(SemanticsMatcher.expectValue(SemanticsProperties.LiveRegion, LiveRegionMode.Polite))
        input("Incoming server").onFirst().performTextInput("download.example")
        hint.assertDoesNotExist()
        rule.onNode(hasText("Incoming encryption") and hasText("TLS") and hasClickAction()).performScrollTo().performClick()
        tap("STARTTLS (STLS)")
        rule.onNode(hasText("Ports and security") and hasClickAction()).performScrollTo().performClick()
        rule.onNode(hasText("POP3 110 · STARTTLS (STLS)\nSMTP 465 · TLS") and hasClickAction()).assertIsDisplayed()
        tap("Continue")
        pane("Confirm mail servers")
        shown("download.example")
        rule.onNode(hasText("Incoming mail") and hasText("POP3, port 110, STARTTLS (STLS)")).assertIsDisplayed()
        back()
        pane("Mail servers")
        input("Incoming server").onFirst().assertTextContains("download.example")
        tap("Continue")
        rule.onNode(hasText("Incoming mail") and hasText("POP3, port 110, STARTTLS (STLS)")).assertIsDisplayed()
        assertTrue(fake.operations("prepareStandard").isEmpty())
    }

    @Test fun serverHintsDistinguishMissingHostsAndInvalidPorts() {
        start { settings = Settings(sample = false) }
        enterAddress("sam@studio.example")
        chooseServers()
        rule.onNodeWithText("Enter your provider’s", substring = true, useUnmergedTree = true).assertDoesNotExist()
        input("Incoming server").onFirst().performTextInput("imap.studio.example")
        rule.onNodeWithText("Enter your provider’s SMTP server.", useUnmergedTree = true).performScrollTo().assertIsDisplayed()
        input("Outgoing server").onFirst().performTextInput("smtp.studio.example")
        rule.onNode(hasText("Ports and security") and hasClickAction()).performScrollTo().performClick()
        val issue = rule.onNodeWithText("Enter a port from 1 to 65535.", useUnmergedTree = true)
        for ((label, invalid, valid) in listOf(Triple("Incoming port", "0", "993"), Triple("Outgoing port", "65536", "465"))) {
            val field = input(label).onFirst()
            field.performScrollTo().performTextReplacement(invalid)
            issue.performScrollTo().assertIsDisplayed()
            rule.onNode(hasText("Continue") and hasClickAction()).assertIsNotEnabled()
            field.performTextReplacement(valid)
            issue.assertDoesNotExist()
            rule.onNode(hasText("Continue") and hasClickAction()).assertIsEnabled()
        }
    }

    @Test fun editingServersOrChangingAddressRequiresANewPassword() {
        start { settings = Settings(sample = false) }
        input("Email address").onFirst().performTextInput("sam@fastmail.com")
        tap("Continue")
        input("App password").onFirst().performTextInput("first")
        touch("Show app password")
        rule.onNode(hasContentDescription("Hide app password") and hasClickAction()).assertExists()
        tap("Edit servers")
        for (direction in listOf("Incoming", "Outgoing")) {
            for (name in listOf("server", "port", "user name")) {
                input("$direction $name").assertCountEquals(1)
            }
        }
        tap("Continue")
        rule.onNode(hasContentDescription("Show app password") and hasClickAction()).assertExists()
        rule.onNode(hasText("Connect") and hasClickAction()).assertIsNotEnabled()
        input("App password").onFirst().performTextInput("second")
        back()
        input("Incoming server").assertCountEquals(1)
        back()
        input("Email address").onFirst().performTextReplacement("other@icloud.com")
        tap("Continue")
        shown("imap.mail.me.com")
        rule.onNode(hasText("Connect") and hasClickAction()).assertIsNotEnabled()
        assertTrue(fake.operations("prepareStandard").isEmpty())
    }

    @Test fun unknownMailServersAreTypedInAndConfirmed() {
        start { settings = Settings(sample = false) }
        enterAddress("sam@studio.example")
        chooseServers()
        shown("sam@studio.example")
        tap("Incoming protocol"); tap("POP3")
        input("Incoming server").onFirst().performTextInput("pop.studio.example")
        input("Outgoing server").onFirst().performScrollTo().performTextInput("smtp.studio.example")
        tap("Continue")
        for (text in listOf("pop.studio.example", "POP3, port 995, TLS", "smtp.studio.example", "SMTP, port 465, TLS")) shown(text)
        rule.onNodeWithText("POP3 leaves mail on the server. Drafts, labels and Done stay on this device.").performScrollTo().assertIsDisplayed()
        input("App password").onFirst().performScrollTo().performTextInput("wrong")
        tap("Connect")
        shown("did not accept the user name or app password")
        back(); back()
        input("Email address").onFirst().assertTextContains("sam@studio.example")
        rule.onNode(hasText("Use IMAP or POP3") and hasClickAction()).assertIsDisplayed()
        back()
        input("Email address").onFirst().assertTextContains("sam@studio.example")
        rule.onNode(hasText("Continue") and hasClickAction()).assertIsDisplayed().assertIsEnabled()
    }

    @Test fun addressesOfGoogleLeadToItsOwnSignIn() {
        start { settings = Settings(sample = false); google.asking = { Grant("home") } }
        input("Email address").onFirst().performTextInput("sam@gmail.com")
        tap("Continue")
        rule.onNodeWithText("Continue").assertDoesNotExist()
        assertNull(host.google.asked)
        explainedBefore("Sign in with Google")
        tap("Sign in with Google")
        assertEquals("sam@gmail.com", host.google.asked)
        assertEquals("home", fake.accounts.single().id)
        assertTrue(fake.operations("prepareStandard").isEmpty())
    }

    @Test fun reconnectKeepsTheProblemOnTheRightAccountUntilRetry() {
        start {
            fake.install(sample = false)
            settings = Settings(sample = false)
            google.asking = { throw MailError("playServicesOutdated") }
        }
        touch("More"); tap("Settings")
        val retry = rule.onAllNodes(hasText("Sign in again") and hasClickAction())[1]
        retry.performScrollTo().performClick()
        assertEquals("alex@harbor.example", host.google.asked)
        rule.mainClock.advanceTimeBy(12_000)
        val issue = rule.onNodeWithText(MailError("playServicesOutdated").description)
        issue.performScrollTo().assertIsDisplayed()
        host.google.asking = { throw MailError("offline") }
        retry.performScrollTo().performClick()
        issue.assertDoesNotExist()
        rule.onNodeWithText(MailError("signinOffline").description).performScrollTo().assertIsDisplayed()
        assertEquals(2, fake.accounts.size)
        assertTrue(fake.operations("connect").isEmpty())
    }

    @Test fun failedServerSettingsLoadOffersARetryBeforeAskingForAPassword() {
        start { atServers(); settings = Settings(sample = false); fake.accepted = "new one" }
        fake.failures["serverSettings"] = "unauthorized"
        tap("Sign in again")
        shown("Couldn’t load saved server settings.")
        rule.onNode(hasText("Connect") and hasClickAction()).assertDoesNotExist()
        input("App password").assertCountEquals(0)
        fake.failures.remove("serverSettings")
        tap("Try again")
        shown("imap.fastmail.com"); shown("smtp.fastmail.com")
        rule.onNodeWithText("Try again").assertDoesNotExist()
        input("App password").assertCountEquals(1)
        rule.onNode(hasText("Connect") and hasClickAction()).assertIsEnabled()
    }

    @Test fun refusedAppPasswordLeadsStraightToTheFieldForANewOne() {
        start { atServers(); settings = Settings(sample = false); fake.accepted = "new one" }
        shown("Fastmail: The mail server did not accept the saved app password.")
        tap("Sign in again")
        shown("imap.fastmail.com"); shown("smtp.fastmail.com")
        rule.onNodeWithText("Edit servers").assertDoesNotExist()
        input("App password").onFirst().performTextInput("new one")
        tap("Connect")
        rule.onNodeWithText("did not accept", substring = true).assertDoesNotExist()
        assertEquals(listOf("new one"), host.ledger.passwords.secrets.values.toList())
    }

    @Test fun appPasswordSurvivesRotationButNeverEntersSavedState() {
        start { settings = Settings(sample = false) }
        input("Email address").onFirst().performTextInput("sam@fastmail.com")
        tap("Continue")
        input("App password").onFirst().performTextInput("abcdefgh")
        activity.onActivity {
            val state = Bundle().also { bundle -> InstrumentationRegistry.getInstrumentation().callActivityOnSaveInstanceState(it, bundle) }
            val bytes = Parcel.obtain().run { writeBundle(state); marshall().also { recycle() } }
            assertTrue(bytes.isNotEmpty())
            for (charset in listOf(Charsets.UTF_8, Charsets.UTF_16LE)) assertFalse("abcdefgh" in bytes.toString(charset))
            // Parcels align text to two bytes, so look at the other half as well.
            assertFalse("abcdefgh" in bytes.drop(1).toByteArray().toString(Charsets.UTF_16LE))
        }
        activity.recreate(); rule.waitForIdle()
        tap("Connect")
        assertEquals("abcdefgh", fake.operations("prepareStandard").single().getValue("appPassword").jsonPrimitive.content)
    }

    @Test fun onlineSearchNeedsATapForEachPageAndFinishesEvenWithoutNewMail() {
        start {
            settings = Settings(sample = false)
            fake.accounts += Account("work", Provider.gmail, "alex@example.org", "Alex", emptyList(), "", false)
            fake.incomplete = true
            fake.answers["remoteSearch"] = Json.parseToJsonElement("""{"more":true,"changed":0,"incomplete":true}""")
        }
        touch("Search")
        rule.onNode(hasSetTextAction()).performTextInput("invoice"); idle(500)
        shown("No matches on this device")
        assertTrue(fake.operations("remoteSearch").isEmpty())
        tap("Search mail not on this device")
        rule.onNode(hasText("Find more online") and hasClickAction()).assertIsDisplayed()
        rule.onNodeWithText("Some mail has not been downloaded yet.").assertDoesNotExist()
        assertEquals(1, fake.operations("remoteSearch").size)
        fake.incomplete = false
        fake.answers["remoteSearch"] = Json.parseToJsonElement("""{"more":false,"changed":0,"incomplete":false}""")
        tap("Find more online")
        shown("No matches for “invoice”")
        rule.onNodeWithText("Find more online").assertDoesNotExist()
        assertEquals(2, fake.operations("remoteSearch").size)
    }

    @Test fun mailServersAreOnlySearchedOnThisDevice() {
        start { atServers(); fake.install(sample = false); settings = Settings(sample = false); google.available = false; microsoft.available = false }
        tap("Inbox"); rule.onNode(hasText("sam@fastmail.com") and hasClickAction()).performClick()
        touch("Search")
        rule.onNode(hasSetTextAction()).performTextInput("invoice"); idle(500)
        rule.onNodeWithText("Search mail not on this device").assertDoesNotExist()
        shown("No matches for “invoice”")
    }

    @Test fun imapAccountsOnlyGetLabelsTheirServerAccepts() {
        start {
            settings = Settings(sample = false); google.available = false; microsoft.available = false
            fake.accounts += Account("work", Provider.graph, "alex@northwind.example", "alex@northwind.example", emptyList(), "", false)
            for ((account, subject, labels) in listOf(Triple(atServers().id, "Paper samples", emptyList()), Triple("work", "Seating plan", listOf("Red category"))))
                fake.messages += Message(account, subject, subject, from = "maya@paper.example", senderName = "Maya Patel", to = listOf("sam@fastmail.com"),
                    cc = emptyList(), subject = subject, body = "See you on Friday.", at = NOW - 60, unread = false, starred = false,
                    folder = "inbox", labels = labels, attachments = emptyList(), revision = "1")
        }
        row("Paper samples").performClick()
        touch("More"); tap("Labels")
        input("Add a label").onFirst().performTextInput("Follow up")
        shown("On IMAP accounts, use only letters")
        rule.onNode(hasText("Add") and hasClickAction()).assertIsNotEnabled()
        input("Add a label").onFirst().performTextReplacement("Follow-up")
        rule.onNodeWithText("On IMAP accounts", substring = true).assertDoesNotExist()
        tap("Add")
        assertEquals(listOf("label" to listOf("Paper samples")), mutations())
        back()

        // A label from another account is offered only where every chosen account accepts it.
        row("Seating plan").performClick(); shown("Labels: Red category"); back()
        row("Seating plan").performTouchInput { longClick() }
        touch("More"); tap("Labels"); shown("Red category"); tap("Cancel")
        row("Paper samples").performClick()
        touch("More"); tap("Labels"); rule.onNodeWithText("Follow-up").assertIsDisplayed()
        rule.onNodeWithText("Red category").assertDoesNotExist()
    }

    @Test fun licensesOpenFromSettings() {
        start()
        touch("More"); tap("Settings")
        rule.onNode(hasText("Open-source licenses") and hasClickAction()).performScrollTo().performClick()
        rule.waitUntil(10_000) { rule.onAllNodesWithText("Third-party notices for Spoke on Android", substring = true).fetchSemanticsNodes().isNotEmpty() }
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Apache License", substring = true) and hasText("Version 2.0", substring = true))
        back()
        rule.onNode(hasText("Settings") and isHeading()).assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun setupStaysUsableAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        start { settings = Settings(sample = false) }
        check("address")
        input("Email address").onFirst().performTextInput("sam@studio.example")
        input("Email address").onFirst().performImeAction(); check("choices")
        chooseServers(); check("servers")
        fun fits(detail: String) {
            val layouts = mutableListOf<TextLayoutResult>()
            rule.onNodeWithText(detail, useUnmergedTree = true).performScrollTo().assertIsDisplayed()
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            val layout = layouts.single()
            assertFalse("$detail overflowed ${layout.size} on ${layout.lineCount} lines " +
                "(width=${layout.didOverflowWidth}, height=${layout.didOverflowHeight})", layout.hasVisualOverflow)
        }
        fits("Ports and security")
        fits("IMAP 993 · TLS\nSMTP 465 · TLS")
        input("Incoming server").onFirst().performScrollTo().performTextInput("imap.studio.example")
        input("Outgoing server").onFirst().performScrollTo().performTextInput("smtp.studio.example")
        tap("Continue"); check("connect")
        for (detail in listOf("imap.studio.example", "IMAP, port 993, TLS", "smtp.studio.example", "SMTP, port 465, TLS")) fits(detail)
        fits("Edit servers")
        input("App password").onFirst().performScrollTo().assertIsDisplayed()
        rule.onNode(hasText("Edit servers") and hasClickAction()).performScrollTo().assertIsDisplayed().assertIsEnabled()
        rule.onNode(hasText("Connect") and hasClickAction()).assertIsDisplayed()
    }

    @Test fun failedSignInDoesNotClaimThatItExpired() {
        start { settings = Settings(sample = false); google.asking = { Grant("home") }; fake.failures["connect"] = "unauthorized" }
        enterAddress("sam@gmail.com")
        tap("Sign in with Google")
        shown("Sign-in failed. Try again.")
        input("Email address").onFirst().assertTextContains("sam@gmail.com")
        assertTrue(fake.accounts.isEmpty())
    }

    @Test fun mailboxThatNowBelongsToSomeoneElseLeadsToItsSettings() {
        start { fake.install(sample = false); ledger.microsoft.secrets["work"] = "w"; settings = Settings(sample = false); fake.failures["sync"] = "wrongAccount" }
        shown("Northwind: This sign-in belongs to a different account than the mailbox.")
        rule.onAllNodes(hasText("Open settings") and hasClickAction()).onFirst().performClick()
        rule.onAllNodesWithText("Sign in again").onFirst().assertIsDisplayed()
    }

    @Test fun removingAnAccountSaysWhatIsDeleted() {
        start { fake.install(sample = false); settings = Settings(sample = false); fake.drafts["d"] = Draft("d", "work", revision = 1) }
        touch("More"); tap("Settings")
        rule.onAllNodesWithText("Remove account")[0].performScrollTo().performClick()
        shown("Remove alex@northwind.example?")
        tap("Remove")
        shown("have not reached the provider")
        assertEquals(2, fake.accounts.size)
        tap("Delete and remove")
        assertEquals(listOf("personal"), fake.accounts.map { it.id })
        shown("alex@northwind.example removed")
    }

    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun tabletComposeStaysClearOfMessagesAndKeepsTheSenderPicker() {
        start()
        val compose = rule.onNodeWithContentDescription("Compose").assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp)
        assertTrue(compose.getBoundsInRoot().bottom <= quote.getBoundsInRoot().top)
        compose.performClick()
        shown("Send from")
        tap("alex@harbor.example")
        shown("alex@harbor.example")
        back()
        quote.assertIsDisplayed()
        touch("Search")
        compose.assertDoesNotExist()
        back()
        quote.performTouchInput { longClick() }
        compose.assertDoesNotExist()
    }

    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun wideWindowKeepsTheListBesideTheThread() {
        start { settings = settings.copy(markReadOnOpen = false) }
        val messageList = SemanticsMatcher.expectValue(SemanticsProperties.PaneTitle, "Message list")
        fun checkMessageList() {
            rule.onAllNodes(messageList).assertCountEquals(1)
            rule.onNode(messageList).assertIsDisplayed()
            quote.assert(hasAnyAncestor(messageList))
            weekend.assert(hasAnyAncestor(messageList))
        }
        shown("No message selected")
        checkMessageList()
        quote.performClick()
        rule.onNode(hasContentDescription("Back")).assertDoesNotExist()
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed()
        quote.assertIsSelected().assert(hasStateDescription("Open, Unread"))
        checkMessageList()
        weekend.assertIsDisplayed().performClick()
        // The list shows the start of the message too, but only the thread is not a button.
        rule.onNode(hasText("I booked the 10 am wheel class", substring = true) and hasClickAction().not()).assertIsDisplayed()
        rule.onNode(hasContentDescription("Compose") and hasClickAction()).assertIsDisplayed()
        checkMessageList()
        back()
        shown("No message selected")
        checkMessageList()
    }

    @Test fun controlsAreLargeEnoughToTouch() {
        start()
        check("list")
        tap("Inbox"); check("mailboxes"); tap("Drafts"); check("drafts")
        tap("Drafts"); tap("Outbox"); check("outbox"); back()
        touch("Search"); check("search"); back()
        quote.performTouchInput { longClick() }; check("selection"); back()
        quote.performClick(); check("thread")
        tap("Reply"); check("composer"); back(); back()
        touch("More"); tap("Settings"); check("settings")
    }

    @Test fun everythingStaysReachableAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        check("list")
        tap("Inbox"); check("mailboxes")
        rule.onNode(hasText("Follow-ups") and hasClickAction()).performScrollTo().assertIsDisplayed().performClick()
        shown("Nothing in Follow-ups")
        back()
        quote.performClick(); check("thread")
        rule.onNode(hasText("Reply") and hasClickAction()).assertIsDisplayed().performClick()
        check("composer")
        shown("From alex@northwind.example")
        val suggest = rule.onNode(hasText("Suggest reply") and hasClickAction()).assertIsDisplayed().getUnclippedBoundsInRoot()
        val send = rule.onNode(hasText("Send") and hasClickAction()).assertIsDisplayed().getUnclippedBoundsInRoot()
        val page = rule.onAllNodes(isRoot()).onFirst().getUnclippedBoundsInRoot()
        val later = rule.onNodeWithText("Send later").assertIsDisplayed().getUnclippedBoundsInRoot()
        val done = rule.onNodeWithText("Send & Done").assertIsDisplayed().getUnclippedBoundsInRoot()
        assertTrue(suggest.right <= done.left && done.bottom <= later.top)
        assertTrue(later.right <= send.left && later.bottom > send.top && later.top < send.bottom)
        send.right.assertIsEqualTo(page.right - Edge, "send right edge", 1.dp)
        field("Subject").getUnclippedBoundsInRoot().right.assertIsEqualTo(page.right - Edge, "right edge", 1.dp)
    }

    @Config(qualifiers = "w411dp-h891dp-night-420dpi")
    @Test fun darkThemeFollowsTheSystem() {
        start()
        activity.onActivity {
            assertEquals(Configuration.UI_MODE_NIGHT_YES, it.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK)
        }
        quote.assertIsDisplayed()
    }

    /** Every control is at least 48dp in both directions, unless something cuts it off. */
    private fun check(screen: String) {
        val nodes = rule.onAllNodes(hasClickAction() or hasSetTextAction()).fetchSemanticsNodes()
        assertTrue(nodes.isNotEmpty())
        for (node in nodes) {
            val least = with(rule.density) { 48.dp.toPx() } - 1
            val area = node.touchBoundsInRoot
            val window = node.root()!!.boundsInRoot
            // A page that scrolls can also cut it off at its own edge.
            val cut = area.left <= window.left || area.right >= window.right || area.top <= window.top || area.bottom >= window.bottom ||
                area.height < node.size.height - 1 || area.width < node.size.width - 1
            if (!cut) assertTrue("$screen: ${node.name()} is ${area.width} x ${area.height}", area.width >= least && area.height >= least)
        }
    }
    private fun SemanticsNode.root(): SemanticsNode? = generateSequence(this) { it.parent }.lastOrNull()
    private fun SemanticsNode.name() = config.getOrNull(SemanticsProperties.Text)?.joinToString() ?: config.getOrNull(SemanticsProperties.ContentDescription)
}
