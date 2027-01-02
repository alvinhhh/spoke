package org.spoke.mail

import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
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
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ConversationActionsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private val key = ThreadKey("work", "quote")
    private val subject = "Revised quote for the print run"
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox

    @After fun stop() {
        if (::activity.isInitialized) activity.close()
        RuntimeEnvironment.setFontScale(1f)
    }

    private fun start(prepare: FakeEngine.() -> Unit = {}) {
        fake.install().prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity { vm = ViewModelProvider(it)[Shell::class.java].mailbox!! }
    }

    private fun open(prepare: FakeEngine.() -> Unit = {}) {
        start(prepare)
        row().performClick()
        rule.waitForIdle()
    }

    private fun row() = rule.onNode(hasText(subject) and hasClickAction())
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun done() = rule.onNode(hasContentDescription("Done") and hasClickAction())
    private fun reader() = rule.onNode(hasScrollToIndexAction())
    private fun readerDone() = reader().fetchSemanticsNode().config.getOrNull(SemanticsActions.CustomActions)
        .orEmpty().singleOrNull { it.label == "Done" }?.action
    private fun swipeReader(toRight: Boolean = false) {
        reader().performTouchInput {
            val start = Offset(width * (if (toRight) 0.2f else 0.8f), center.y)
            swipe(start, Offset(width - start.x, center.y))
        }
        rule.waitForIdle()
    }
    private fun rowDone() = rule.onNode(hasContentDescription("Done: $subject") and hasClickAction())
    private fun archiveRequests() = fake.operations("mutate").filter {
        it.getValue("action").jsonObject["kind"] == JsonPrimitive("archive")
    }

    private fun assertRequest(op: String, mode: String) {
        val request = fake.operations(op).single()
        assertEquals(JsonPrimitive(key.accountId), request["accountId"])
        assertEquals(JsonPrimitive(key.threadId), request["threadId"])
        assertEquals(JsonPrimitive(mode), request["mode"])
        assertNull(request["sender"])
        assertTrue(fake.operations("queue").isEmpty())
    }

    private fun assertArchivedOnlyThisThread() {
        val request = archiveRequests().single()
        assertEquals(Json.encodeToJsonElement(listOf(key)), request["keys"])
        assertTrue(fake.thread(key).all { it.folder == "archive" })
        assertTrue(fake.thread(ThreadKey("personal", "weekend")).all { it.folder == "inbox" })
    }

    private fun assertLabelFits(label: String) {
        val layouts = mutableListOf<TextLayoutResult>()
        rule.onNodeWithText(label, useUnmergedTree = true).assertIsDisplayed()
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        val last = layout.lineCount - 1
        assertEquals(label.length, layout.getLineEnd(last, visibleEnd = true))
        assertTrue(layout.getLineBottom(last) <= layout.size.height + 0.5f)
        for (line in 0..last) {
            assertFalse(layout.isLineEllipsized(line))
            assertTrue(layout.getLineLeft(line) >= -0.5f)
            assertTrue(layout.getLineRight(line) <= layout.size.width + 0.5f)
        }
    }

    @Test fun ordinaryReplyAndForwardAreVisibleAndReplyNeedsOneTouch() {
        open()
        button("Reply").assertIsDisplayed().assertIsEnabled()
        button("Forward").assertIsDisplayed().assertIsEnabled()
        rule.onNodeWithText("Reply all").assertDoesNotExist()
        button("Reply").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("beginReply", "reply")
    }

    @Test fun eligibleReplyAllUsesTheReceivingAccountAndChosenIdentity() {
        val alias = "studio@northwind.example"
        open {
            accounts.replaceAll { if (it.id == key.accountId) it.copy(aliases = listOf(alias)) else it }
            deliver(thread(key).last().copy(to = listOf(alias), cc = listOf("copy@example.org"), canReplyAll = true))
            answers["identity"] = JsonPrimitive(alias)
        }
        button("Reply").assertIsDisplayed()
        button("Reply all").assertIsDisplayed().performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("beginReply", "replyAll")
        rule.runOnIdle {
            assertEquals(alias, vm.editor!!.from)
            assertEquals("copy@example.org", vm.editor!!.draft.cc)
        }
    }

    @Test fun authoritativeIneligibilityHidesReplyAllWithoutHidingOtherActions() {
        open { deliver(thread(key).last().copy(cc = listOf("copy@example.org"), canReplyAll = false)) }
        rule.onNodeWithText("Reply all").assertDoesNotExist()
        button("Reply").assertIsDisplayed().assertIsEnabled()
        button("Forward").assertIsDisplayed().assertIsEnabled()
    }

    @Test fun forwardingKeepsTheLatestMessageAndItsFiles() {
        open()
        val latest = fake.thread(key).last()
        assertTrue(latest.attachments.isNotEmpty())
        button("Forward").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("compose", "forward")
        rule.runOnIdle {
            val editor = vm.editor!!
            assertEquals(key.accountId, editor.draft.accountId)
            assertEquals(latest.attachments, editor.draft.attachments)
            assertTrue(editor.draft.body.contains(latest.body))
        }
    }

    @Test fun readerDoneArchivesOneThreadAndKeepsUndo() {
        open()
        done().assertDoesNotExist()
        rule.onNodeWithText("Done").assertDoesNotExist()
        reader().performTouchInput {
            down(center)
            moveBy(Offset(-width * 0.4f, 0f), 200)
        }
        rule.onNodeWithText("Done").assertIsDisplayed().assertHasNoClickAction()
        assertLabelFits("Done")
        assertTrue(archiveRequests().isEmpty())
        reader().performTouchInput { cancel() }
        rule.waitForIdle()
        rule.onNodeWithText("Done").assertDoesNotExist()
        reader().performTouchInput {
            down(center)
            moveBy(Offset(-width * 0.25f, 0f), 40)
            up()
        }
        rule.waitForIdle()
        reader().performTouchInput {
            down(center)
            moveBy(Offset(-width * 0.4f, 0f), 160)
            moveBy(Offset(width * 0.25f, 0f), 100)
            up()
        }
        rule.waitForIdle()
        assertTrue(archiveRequests().isEmpty())
        swipeReader()
        assertArchivedOnlyThisThread()
        rule.runOnIdle { assertNull(vm.opened) }
        button("Undo").assertIsDisplayed().performTouchInput { click() }
        rule.waitForIdle()
        assertEquals(1, fake.operations("undo").size)
        assertTrue(fake.thread(key).all { it.folder == "inbox" })
        row().assertIsDisplayed()
    }

    @Test fun readerHonorsDoneDirectionAndLeavesBackEdgesAndLongPressAlone() {
        host.settings = host.settings.copy(left = Swipe.Trash, right = Swipe.Archive)
        open()
        swipeReader()
        reader().performTouchInput {
            swipe(Offset(1f, center.y), Offset(width * 0.8f, center.y))
            // Start in the top padding so text selection doesn't consume this
            // gesture before the reader can enforce its long-press timeout.
            down(Offset(width * 0.3f, 2f))
            advanceEventTime(650)
            moveBy(Offset(width * 0.4f, 0f))
            up()
        }
        rule.waitForIdle()
        assertTrue(fake.operations("mutate").isEmpty())
        rule.runOnIdle { assertEquals(key, vm.opened) }
        swipeReader(toRight = true)
        assertArchivedOnlyThisThread()
    }

    @Test fun disabledReaderSwipesKeepDoneAccessibleAndInMore() {
        host.settings = host.settings.copy(left = Swipe.Off, right = Swipe.Off)
        open()
        swipeReader()
        swipeReader(toRight = true)
        assertTrue(archiveRequests().isEmpty())
        assertNotNull(readerDone())
        rule.onNodeWithContentDescription("More").performClick()
        button("Move to Done").assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertNull(vm.opened)
        assertTrue(fake.thread(key).all { it.folder == "archive" })
    }

    private fun wideSplitReader(): SemanticsNodeInteraction {
        open()
        val body = rule.onNode(hasScrollToIndexAction() and hasAnyDescendant(hasText(subject) and isHeading()))
        val width = body.getBoundsInRoot().width
        assertTrue("Reader is only $width wide", width > 500.dp)
        return body
    }

    private fun doneReveal() = rule.onNode(hasText("Done") and !hasClickAction())

    private fun assertReaderSwipeDidNotFile() {
        rule.runOnIdle {
            assertEquals(key, vm.opened)
            assertTrue(fake.operations("mutate").isEmpty())
            assertTrue(fake.thread(key).all { it.folder == "inbox" })
            assertTrue(fake.thread(ThreadKey("personal", "weekend")).all { it.folder == "inbox" })
        }
        doneReveal().assertDoesNotExist()
    }

    @Config(qualifiers = "w1000dp-h700dp-land-240dpi")
    @Test fun wideSplitReaderCommitsAt150dpButNotAfterRetreat() {
        val body = wideSplitReader()
        val before = row().getBoundsInRoot()
        body.performTouchInput {
            down(Offset(width * 0.75f, center.y))
            moveBy(Offset(-150.dp.toPx(), 0f), 180)
            moveBy(Offset(10.dp.toPx(), 0f), 60)
            up()
        }
        assertReaderSwipeDidNotFile()
        body.performTouchInput {
            down(Offset(width * 0.75f, center.y))
            moveBy(Offset(-150.dp.toPx(), 0f), 180)
        }
        doneReveal().assertIsDisplayed()
        assertTrue(archiveRequests().isEmpty())
        assertEquals(before, row().getBoundsInRoot())
        body.performTouchInput { up() }
        rule.waitForIdle()
        assertArchivedOnlyThisThread()
        row().assertDoesNotExist()
        button("Undo").assertIsDisplayed()
    }

    @Config(qualifiers = "w1000dp-h700dp-land-240dpi")
    @Test fun wideSplitReaderAcceptsAnEarlyArcThatStraightens() {
        val body = wideSplitReader()
        body.performTouchInput {
            val start = Offset(width * 0.75f, center.y)
            down(start)
            moveTo(start - Offset(7.5.dp.toPx(), 4.dp.toPx()), 16)
            moveTo(start - Offset(20.dp.toPx(), 10.5.dp.toPx()), 16)
            moveBy(Offset(-130.dp.toPx(), 0f), 140)
            up()
        }
        rule.waitForIdle()
        assertArchivedOnlyThisThread()
    }

    @Config(qualifiers = "w1000dp-h700dp-land-240dpi")
    @Test fun wideSplitReaderCancelsAnArcThatContinuesPast24dp() {
        val body = wideSplitReader()
        body.performTouchInput {
            val start = Offset(width * 0.75f, center.y)
            down(start)
            moveTo(start - Offset(7.5.dp.toPx(), 4.dp.toPx()), 16)
            moveTo(start - Offset(26.dp.toPx(), 14.dp.toPx()), 24)
            moveBy(Offset(-124.dp.toPx(), 0f), 140)
            up()
        }
        assertReaderSwipeDidNotFile()
    }

    @Config(qualifiers = "w1600dp-h960dp-land-240dpi")
    @Test fun wideSplitReaderCancelsOnLateDriftOrDiagonalTurn() {
        val body = wideSplitReader()
        val before = row().getBoundsInRoot()
        body.performTouchInput {
            down(Offset(width * 0.75f, center.y))
            moveBy(Offset(-width * 0.4f, 0f), 180)
        }
        doneReveal().assertIsDisplayed()
        body.performTouchInput {
            // Still more than twice as far horizontally, but drift reaches half the cap.
            moveBy(Offset(0f, 72.dp.toPx()), 80)
            up()
        }
        assertReaderSwipeDidNotFile()
        body.performTouchInput {
            down(Offset(width * 0.75f, center.y))
            moveBy(Offset(-96.dp.toPx(), 0f), 100)
            // Turning diagonal cancels even if the finger straightens before release.
            moveBy(Offset(0f, -48.dp.toPx()), 60)
            moveBy(Offset(-width * 0.25f, 0f), 80)
            up()
        }
        assertReaderSwipeDidNotFile()
        assertEquals(before, row().getBoundsInRoot())
    }

    @Test fun verticalReaderScrollCannotTurnIntoDone() {
        open { deliver(thread(key).last().copy(body = (1..90).joinToString("\n") { "Reading line $it" })) }
        reader().performTouchInput {
            down(Offset(width * 0.8f, height * 0.8f))
            moveBy(Offset(0f, -height * 0.4f), 100)
            moveBy(Offset(-width * 0.55f, -height * 0.25f), 100)
            up()
        }
        rule.waitForIdle()
        rule.onNode(hasText(subject) and isHeading()).assertIsNotDisplayed()
        assertTrue(archiveRequests().isEmpty())
        rule.runOnIdle { assertEquals(key, vm.opened) }
    }

    @Test fun swipeRevealsDoneWithoutAButtonAndArchivesOnlyOnCommit() {
        start()
        rowDone().assertDoesNotExist()
        button("Done").assertDoesNotExist()
        row().performTouchInput {
            down(center)
            moveBy(Offset(-width * 0.28f, 0f), 200)
        }
        rule.onNodeWithText("Done").assertIsDisplayed().assertHasNoClickAction()
        row().performTouchInput { cancel() }
        rule.waitForIdle()
        rule.onNodeWithText("Done").assertDoesNotExist()
        assertTrue(fake.operations("mutate").isEmpty())
        row().performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertArchivedOnlyThisThread()
        assertTrue(fake.operations("thread").isEmpty())
        rule.runOnIdle { assertNull(vm.opened) }
        row().assertDoesNotExist()
        button("Undo").assertIsDisplayed().performTouchInput { click() }
        rule.waitForIdle()
        assertTrue(fake.thread(key).all { it.folder == "inbox" })
        row().assertIsDisplayed()
        rowDone().assertDoesNotExist()
        // A tap at the trailing edge opens the conversation just like a tap on its subject.
        row().performTouchInput { click(Offset(width * 0.92f, center.y)) }
        rule.runOnIdle { assertEquals(key, vm.opened) }
        assertEquals(1, archiveRequests().size)
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun doneFollowsTheChosenSwipeDirection() {
        RuntimeEnvironment.setFontScale(2f)
        host.settings = host.settings.copy(left = Swipe.Off, right = Swipe.Archive)
        start()
        row().performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertTrue(fake.operations("mutate").isEmpty())
        row().performTouchInput {
            down(center)
            moveBy(Offset(width * 0.34f, 0f), 250)
        }
        val hint = rule.onNodeWithText("Done").assertIsDisplayed().assertHasNoClickAction().getBoundsInRoot()
        assertTrue("Done must be clear of the moving row", hint.right <= row().getBoundsInRoot().left)
        row().performTouchInput { cancel() }
        rule.waitForIdle()
        assertTrue(fake.operations("mutate").isEmpty())
        row().performTouchInput { swipeRight() }
        rule.waitForIdle()
        assertArchivedOnlyThisThread()
        assertTrue(fake.operations("thread").isEmpty())
    }

    @Test fun sentLatestInboxConversationKeepsRowAccessibilityAndReaderDone() {
        start {
            deliver(thread(key).last().copy(id = "latest-sent", at = NOW + 1, folder = "sent"))
        }
        rowDone().assertDoesNotExist()
        assertTrue(row().fetchSemanticsNode().config[SemanticsActions.CustomActions].any { it.label == "Done" })
        row().performClick()
        rule.waitForIdle()
        val performDone = requireNotNull(readerDone())
        rule.runOnIdle { assertTrue(performDone()) }
        rule.waitForIdle()
        assertEquals("sent", fake.thread(key).last().folder)
        assertTrue(fake.thread(key).dropLast(1).all { it.folder == "archive" })
        assertEquals(Json.encodeToJsonElement(listOf(key)), archiveRequests().single()["keys"])
    }

    private fun doneFolder() {
        start { thread(key).forEach { deliver(it.copy(folder = "archive")) } }
        rule.runOnIdle { vm.choose(key.accountId, Folder.archive) }
        rule.waitForIdle()
    }

    private fun assertRestoredOnlyThisThread() {
        val request = fake.operations("mutate").single()
        assertEquals(Json.encodeToJsonElement(listOf(key)), request["keys"])
        assertEquals(JsonPrimitive("move"), request.getValue("action").jsonObject["kind"])
        assertEquals(JsonPrimitive("inbox"), request.getValue("action").jsonObject["folder"])
        assertTrue(fake.thread(key).all { it.folder == "inbox" })
        assertTrue(fake.thread(ThreadKey("personal", "weekend")).all { it.folder == "inbox" })
    }

    @Test fun doneRowOffersAccessibleMoveToInboxAndNoDoneOrDoneSelection() {
        doneFolder()
        rowDone().assertDoesNotExist()
        val actions = row().fetchSemanticsNode().config[SemanticsActions.CustomActions]
        assertFalse(actions.any { it.label == "Done" })
        assertTrue(actions.any { it.label == "Move to Inbox" })
        val restore = rule.onNode(hasContentDescription("Move to Inbox: $subject") and hasClickAction())
        restore.assertIsDisplayed()
        row().performTouchInput { longClick() }
        rule.waitForIdle()
        done().assertDoesNotExist()
        rule.runOnIdle { vm.stopSelecting() }
        rule.waitForIdle()
        restore.performClick()
        rule.waitForIdle()
        assertRestoredOnlyThisThread()
        assertTrue(fake.operations("thread").isEmpty())
    }

    @Test fun doneReaderOffersAccessibleMoveToInboxWithoutADeadDone() {
        doneFolder()
        row().performClick()
        rule.waitForIdle()
        done().assertDoesNotExist()
        assertNull(readerDone())
        rule.onNode(hasContentDescription("Move to Inbox") and hasClickAction()).assertIsDisplayed().performClick()
        rule.waitForIdle()
        assertRestoredOnlyThisThread()
    }

    @Test fun nonInboxSentRowAndReaderNeverOfferDoneAndConfiguredDoneSwipeIsDisabled() {
        start { thread(key).forEach { deliver(it.copy(folder = "sent")) } }
        rule.runOnIdle { vm.choose(key.accountId, Folder.sent) }
        rule.waitForIdle()
        rowDone().assertDoesNotExist()
        assertFalse(row().fetchSemanticsNode().config[SemanticsActions.CustomActions].any { it.label == "Done" })
        row().performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertTrue(archiveRequests().isEmpty())
        row().performClick()
        rule.waitForIdle()
        done().assertDoesNotExist()
        assertNull(readerDone())
        swipeReader()
        assertTrue(archiveRequests().isEmpty())
    }

    @Test fun capturedReaderDoneCannotArchiveAfterANewerMessageIsLoadedUntilItIsVisible() {
        checkDoneAfterArrival(headerFirst = false)
    }

    @Test fun capturedReaderDoneWaitsForRecoveredTextOffScreenWithTheSameId() {
        checkDoneAfterArrival(headerFirst = true)
    }

    private fun checkDoneAfterArrival(headerFirst: Boolean) {
        open {
            val latest = thread(key).last()
            deliver(latest.copy(body = (1..70).joinToString("\n") { "Existing message line $it" }))
            if (headerFirst) deliver(latest.copy(
                id = "unseen-arrival", at = NOW + 1, body = "", labels = listOf("spoke:body-unavailable")
            ))
        }
        if (headerFirst) {
            // The latest message starts expanded. Read the previous one while the download finishes.
            rule.onAllNodes(hasStateDescription("Collapsed")).onLast().performClick()
            rule.waitForIdle()
        }
        val stale = requireNotNull(readerDone())
        rule.runOnIdle {
            if (headerFirst) {
                assertTrue("spoke:body-unavailable" in vm.messages.last().labels)
            }
            fake.deliver(fake.thread(key).last().copy(
                id = "unseen-arrival", at = NOW + 1, body = "New arrival body", labels = emptyList()
            ))
        }
        ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
        rule.waitForIdle()
        rule.runOnIdle {
            assertEquals("New arrival body", vm.messages.last().body)
            assertTrue(vm.visit!!.hasNewMessage)
            assertFalse(stale())
        }
        rule.waitForIdle()
        assertTrue(archiveRequests().isEmpty())
        done().assertDoesNotExist()
        assertNull(readerDone())
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("New arrival body"))
        rule.waitForIdle()
        rule.runOnIdle { assertFalse(vm.visit!!.hasNewMessage) }
        val performDone = requireNotNull(readerDone())
        rule.runOnIdle { assertTrue(performDone()) }
        rule.waitForIdle()
        assertEquals(Json.encodeToJsonElement(listOf(key)), archiveRequests().single()["keys"])
    }

    @Test fun aHeldReplyLeadsToUnseenMailBeforeReplying() {
        lateinit var held: () -> Boolean
        checkReplyAfterArrival({ held = button("Reply").fetchSemanticsNode().config[SemanticsActions.OnClick].action!! }) {
            rule.runOnIdle { held() }
        }
    }

    @Test fun forwardOverUnseenMailLeadsThereInsteadOfDoingNothing() {
        checkReplyAfterArrival { button("Forward").assertIsEnabled().performTouchInput { click() } }
    }

    @Test fun theReplyKeyLeadsToUnseenMailBeforeReplying() {
        checkReplyAfterArrival {
            activity.onActivity {
                val now = SystemClock.uptimeMillis()
                it.dispatchKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, 0, 0, 3, 0, 0, InputDevice.SOURCE_KEYBOARD))
            }
        }
    }

    private fun checkReplyAfterArrival(hold: () -> Unit = {}, act: () -> Unit) {
        open { deliver(thread(key).last().copy(body = (1..70).joinToString("\n") { "Existing message line $it" })) }
        hold()
        rule.runOnIdle {
            fake.deliver(fake.thread(key).last().copy(id = "unseen-arrival", at = NOW + 1, body = "New arrival body"))
        }
        ShadowLooper.idleMainLooper(3000, TimeUnit.MILLISECONDS)
        rule.waitForIdle()
        rule.runOnIdle { assertTrue(vm.visit!!.hasNewMessage) }
        act()
        rule.waitForIdle()
        assertTrue(fake.operations("beginReply").isEmpty() && fake.operations("compose").isEmpty())
        rule.onNodeWithText("New arrival body").assertIsDisplayed()
        rule.onNodeWithText("This conversation changed. Check the latest message.").assertIsDisplayed()
        rule.runOnIdle {
            assertNull(vm.editor)
            assertFalse(vm.visit!!.hasNewMessage)
            assertFalse(vm.visit!!.showLatest)
        }
        button("Reply").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("beginReply", "reply")
        assertEquals(Json.encodeToJsonElement(fake.composeSource(key)), fake.operations("beginReply").single()["expectedSource"])
        rule.runOnIdle { assertNotNull(vm.editor) }
    }

    @Test fun summaryConsentDoesNotFollowTheSameThreadIntoANewVisit() {
        open()
        fun ask() {
            rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
            button("Summarize").performScrollTo().performClick()
            rule.waitForIdle()
        }
        ask()
        rule.runOnIdle { vm.open(key) }
        rule.waitForIdle()
        rule.onNodeWithText("Turn on suggestions?").assertDoesNotExist()

        ask()
        val held = button("Turn on").fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        rule.runOnIdle { vm.open(key); held() }
        rule.waitForIdle()
        assertTrue(fake.operations("setLocalAI").isEmpty())
        assertTrue(fake.operations("summary").isEmpty())

        ask()
        button("Turn on").performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertNotNull(vm.summary) }
    }

    @Test fun capturedToolbarMenuAndSnoozeTapsCannotOutliveTheirVisit() {
        val twin = ThreadKey("personal", key.threadId)
        start {
            for (mail in thread(key)) {
                deliver(mail.copy(unread = false, starred = false))
                deliver(mail.copy(id = "twin-${mail.id}", accountId = twin.accountId, unread = false, starred = false))
            }
        }
        val more = rule.onNode(hasContentDescription("More") and hasClickAction())
        fun SemanticsNodeInteraction.tap() = fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        val departures = listOf<Mailbox.() -> Unit>(
            { closeThread() }, { closeThread(); open(key) }, { open(twin) }, { show(Place.Settings) },
        )
        for (leave in departures) {
            rule.runOnIdle { vm.choose(null, Folder.inbox); vm.open(key) }
            rule.waitForIdle()
            val held = mutableListOf(requireNotNull(readerDone()), button("Reply").tap(), button("Forward").tap(),
                rule.onNode(hasContentDescription("Move to Trash") and hasClickAction()).tap())
            more.performClick()
            rule.waitForIdle()
            for (label in listOf("Mark unread", "Star", "Move to Spam")) held += button(label).tap()
            button("Snooze").performClick()
            rule.waitForIdle()
            held += button("Tomorrow morning").tap()
            // Once before the next frame, and again after the old reader has gone.
            rule.runOnIdle { vm.leave(); held.forEach { it() } }
            rule.waitForIdle()
            rule.runOnIdle { held.forEach { it() } }
            rule.waitForIdle()
            assertTrue(fake.operations("mutate").isEmpty())
            assertTrue(fake.operations("snooze").isEmpty())
            assertTrue(fake.operations("beginReply").isEmpty())
            rule.runOnIdle { assertNull(vm.editor) }
        }
        rule.runOnIdle { vm.choose(null, Folder.inbox); vm.open(key) }
        rule.waitForIdle()
        more.performClick()
        button("Star").performClick()
        rule.waitForIdle()
        assertEquals(Json.encodeToJsonElement(listOf(key)), fake.operations("mutate").single()["keys"])
        assertTrue(fake.thread(key).any { it.starred })
        assertTrue(fake.thread(twin).none { it.starred })
    }

    @Test fun explicitNonInboxMembershipBlocksCapturedDoneActionAndSwipe() {
        start()
        val accessibility = row().fetchSemanticsNode().config[SemanticsActions.CustomActions].single { it.label == "Done" }.action
        rule.runOnIdle {
            val page = vm.page!!
            fake.answers["list"] = Json.encodeToJsonElement(page.copy(rows = page.rows.map {
                if (it.key == key) it.copy(inInbox = false) else it
            }))
            vm.reload()
        }
        rule.waitForIdle()
        rowDone().assertDoesNotExist()
        rule.runOnIdle { assertFalse(accessibility()) }
        row().performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertTrue(archiveRequests().isEmpty())
        row().performClick()
        rule.waitForIdle()
        done().assertDoesNotExist()
        assertNull(readerDone())
        swipeReader()
        assertTrue(archiveRequests().isEmpty())
    }

    @Test fun selectingKeepsTheTextColumnSteadyAndBlocksDoneGestures() {
        start()
        val stale = row().fetchSemanticsNode().config[SemanticsActions.CustomActions].single { it.label == "Done" }.action
        val title = rule.onNodeWithText(subject, useUnmergedTree = true)
        val before = title.getBoundsInRoot()
        row().performTouchInput { longClick() }
        rule.waitForIdle()
        rowDone().assertDoesNotExist()
        val after = title.getBoundsInRoot()
        assertEquals(before.left, after.left)
        assertEquals(before.right, after.right)
        rule.runOnIdle { assertFalse(stale()) }
        row().performTouchInput { swipeLeft() }
        rule.waitForIdle()
        assertTrue(archiveRequests().isEmpty())
        rule.runOnIdle { assertEquals(setOf(key), vm.selected) }
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun largeTypeActionsWrapWithinThePhoneAndKeepTouchTargets() {
        RuntimeEnvironment.setFontScale(2f)
        start { deliver(thread(key).last().copy(cc = listOf("copy@example.org"), canReplyAll = true)) }
        rowDone().assertDoesNotExist()
        row().assertHeightIsAtLeast(48.dp)
        row().performClick()
        rule.waitForIdle()
        val root = rule.onRoot().getBoundsInRoot()
        val labels = listOf("Reply", "Reply all", "Forward")
        done().assertDoesNotExist()
        assertNotNull(readerDone())
        val controls = labels.map { it to button(it) }
        val bounds = controls.map { (label, control) ->
            control.assertIsDisplayed().assertIsEnabled().getBoundsInRoot().also {
                assertTrue("$label needs a 48 dp target, got $it", it.width >= 48.dp && it.height >= 48.dp)
                assertTrue("$label outside $root at $it", it.left >= root.left && it.right <= root.right)
                assertTrue("$label outside $root at $it", it.top >= root.top && it.bottom <= root.bottom)
            }
        }
        for (i in bounds.indices) for (j in 0 until i) {
            val a = bounds[i]; val b = bounds[j]
            assertTrue(a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top)
        }
        for (label in labels) assertLabelFits(label)
    }

    private fun openEarlierMatch(prepare: FakeEngine.() -> Unit = {}) {
        start {
            prepare()
            val earlier = thread(key).first()
            val latest = thread(key).last().copy(cc = listOf("copy@example.org"), canReplyAll = true)
            deliver(latest)
            val hit = SearchMatch(earlier.id, earlier.at, earlier.folder, true, "body", "USD 800")
            val result = Row(key.accountId, key.threadId, latest.sender, latest.subject, latest.body,
                latest.at, false, false, 2, true, "other", "", latest.folder, hasDraft = drafts.isNotEmpty(), searchMatch = hit)
            answers["list"] = Json.encodeToJsonElement(Page(listOf(result), false, false, false, 1))
        }
        rule.onNodeWithContentDescription("Search").performClick()
        rule.onNode(hasSetTextAction()).performTextInput("800")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        rule.waitForIdle()
        row().performClick()
        rule.waitForIdle()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun earlierSearchMatchKeepsAllActionsTargetedAtLatest() {
        RuntimeEnvironment.setFontScale(2f)
        openEarlierMatch()
        button("Reply to latest").assertIsDisplayed()
        button("Reply all to latest").assertIsDisplayed()
        val root = rule.onRoot().getBoundsInRoot()
        for (label in listOf("Reply to latest", "Reply all to latest", "Forward latest")) {
            val bounds = button(label).assertIsDisplayed().getBoundsInRoot()
            assertTrue(bounds.left >= root.left && bounds.right <= root.right)
            assertTrue(bounds.height >= 48.dp)
            assertLabelFits(label)
        }
        button("Forward latest").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("compose", "forward")
        rule.runOnIdle { assertTrue(vm.editor!!.draft.body.contains("USD 650")) }
    }

    @Config(qualifiers = "w320dp-h480dp-mdpi")
    @Test fun tallReplyBarLeavesTheMatchVisibleAndEveryActionReachable() {
        RuntimeEnvironment.setFontScale(2f)
        val address = "a.very.long.receiving.mailbox.for.client.projects@shared.example"
        val held = Draft("held", key.accountId, key.threadId, to = "saved@example.org", body = "Unsent draft", revision = 3)
        openEarlierMatch {
            accounts.replaceAll { it.copy(email = if (it.id == key.accountId) address else "me@shared.example") }
            drafts[held.id] = held
        }
        val match = rule.onNodeWithText("Earlier match", useUnmergedTree = true)
        match.assertIsDisplayed()
        val body = rule.onNode(hasScrollToIndexAction() and hasAnyDescendant(hasText("Earlier match")))
        body.assertHeightIsAtLeast(220.dp)
        rule.onNodeWithText("maya@paper.example", useUnmergedTree = true).assertIsDisplayed()
        val text = rule.onNodeWithText("USD 800", substring = true, useUnmergedTree = true)
        text.assertIsDisplayed()
        val route = rule.onNodeWithText("maya@paper.example to alex@northwind.example", useUnmergedTree = true)
        route.assertDoesNotExist()
        rule.onNodeWithContentDescription("Show recipients").performTouchInput { click() }
        route.assertIsDisplayed()
        rule.onNodeWithContentDescription("Hide recipients").performTouchInput { click() }
        route.assertDoesNotExist()
        text.assertIsDisplayed()
        button("Continue draft").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        assertLabelFits("Continue draft")
        for (label in listOf("Reply to latest", "Reply all to latest", "Forward latest")) {
            rule.onNodeWithContentDescription(label).assertIsDisplayed().assertHasClickAction()
                .assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
        }
        body.performScrollToIndex(0)
        rule.onNodeWithText("Account: $address").performScrollTo().assertIsDisplayed()
        rule.onNodeWithContentDescription("Forward latest").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("compose", "forward")
        rule.runOnIdle { assertTrue(vm.editor!!.draft.body.contains("USD 650")) }
        assertEquals(held, fake.drafts[held.id])
    }

    @Config(qualifiers = "w320dp-h480dp-mdpi")
    @Test fun largeTextKeepsRecipientsVisibleWhenReadingMailFromAnAlias() {
        RuntimeEnvironment.setFontScale(2f)
        val alias = "studio@northwind.example"
        open {
            accounts.replaceAll { if (it.id == key.accountId) it.copy(aliases = listOf(alias)) else it }
            deliver(thread(key).last().copy(from = alias, senderName = "Alex", to = listOf("maya@paper.example")))
        }
        rule.onNodeWithText("$alias to maya@paper.example", substring = true, useUnmergedTree = true)
            .performScrollTo().assertIsDisplayed()
        rule.onNodeWithContentDescription("Show recipients").assertDoesNotExist()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun groupReplyActionsFitOneLineBeneathContinueDraftAtLargeType() {
        RuntimeEnvironment.setFontScale(1.4f)
        val held = Draft("held", key.accountId, key.threadId, to = "maya@paper.example", body = "Unsent draft", revision = 1)
        open {
            deliver(thread(key).last().copy(cc = listOf("copy@example.org"), canReplyAll = true))
            drafts[held.id] = held
        }
        val primary = button("Continue draft").assertIsDisplayed().getBoundsInRoot()
        val buttons = listOf("Reply", "Reply all", "Forward").map { label ->
            rule.onNodeWithContentDescription(label).assertIsDisplayed().assertIsEnabled().assertHasClickAction()
                .assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp).getBoundsInRoot()
        }
        assertTrue(buttons.all { it.top >= primary.bottom && it.top == buttons.first().top })
        assertTrue(buttons.zipWithNext().all { (a, b) -> a.right <= b.left })
        rule.onNodeWithContentDescription("Reply all").performTouchInput { click() }
        rule.waitForIdle()
        assertRequest("beginReply", "replyAll")
        assertEquals(held, fake.drafts[held.id])
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun enterOnContinueDraftOpensOnlyTheSavedReplyWithoutPreviewingIt() {
        val held = Draft("held", key.accountId, key.threadId, to = "maya@paper.example", subject = "Unsent subject",
            body = "Unsent draft", revision = 3)
        open {
            deliver(thread(key).last().copy(cc = listOf("copy@example.org"), canReplyAll = true))
            drafts[held.id] = held
        }
        val resume = button("Continue draft").assertIsDisplayed().assertIsEnabled().assertHeightIsAtLeast(48.dp)
        val primary = resume.getBoundsInRoot()
        for (label in listOf("Reply", "Reply all", "Forward")) {
            val other = button(label).assertIsDisplayed().assertIsEnabled().getBoundsInRoot()
            assertTrue("Continue draft should precede $label", primary.bottom <= other.top || primary.right <= other.left)
        }
        for (privateText in listOf(held.subject, held.body)) {
            rule.onNode(hasText(privateText, substring = true) or hasContentDescription(privateText, substring = true))
                .assertDoesNotExist()
        }
        assertTrue(fake.operations("threadDraftRows").isEmpty())
        activity.onActivity { it.window.decorView.requestFocusFromTouch() }
        resume.performSemanticsAction(SemanticsActions.RequestFocus) { assertTrue(it()) }
        resume.assertIsFocused().performKeyInput { pressKey(Key.Enter) }
        rule.runOnIdle { assertEquals(held, vm.editor!!.draft) }
        assertEquals(JsonPrimitive(false), fake.operations("threadDraftRows").single()["includePreview"])
        assertEquals(JsonPrimitive(held.id), fake.operations("openThreadDraft").single()["draftId"])
        for (op in listOf("beginReply", "compose", "save", "queue")) assertTrue(fake.operations(op).isEmpty())
    }

    @Test fun continuingADraftReviewsChangedRecipientsBeforeEditing() {
        val held = Draft("held", key.accountId, key.threadId, to = "saved@example.org", body = "Unsent draft", revision = 3)
        open {
            drafts[held.id] = held
            changedRecipients += held.id
        }
        button("Reply").assertIsDisplayed()
        button("Forward").assertIsDisplayed()
        button("Continue draft").assertIsDisplayed().assertIsEnabled().performTouchInput { click() }
        rule.waitForIdle()
        rule.onNodeWithText("Check saved recipients").assertIsDisplayed()
        rule.onNodeWithText("The saved recipients differ from a new reply.").assertIsDisplayed()
        rule.onNodeWithText("To: ${held.to}").assertIsDisplayed()
        rule.onNodeWithText(held.body).assertIsDisplayed()
        assertEquals(held, fake.drafts[held.id])
        assertTrue(fake.operations("compose").isEmpty())
        assertTrue(fake.operations("beginReply").isEmpty())
    }
}
