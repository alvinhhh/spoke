package org.spoke.mail

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

class HeldPlaceTest {
    private fun mail(age: Int, account: String = "personal", thread: String = "m$age") =
        Row(account, thread, "Sam", "Order $age", "Print proof", NOW - age,
            unread = true, starred = false, count = 1, hasAttachments = false,
            category = "other", reason = "", folder = "inbox")

    private val work = (1..12).map { mail(10 * it, "work") }
    private val older = mail(150)
    private val list = LazyListState(8, 19)
    private val held = HeldPlace(list)

    private fun display(vararg extra: Row, returning: MailPosition? = null) {
        val rows = (work + extra).sortedByDescending { it.at }
        held.update("all", MailItems(mapOf("Today" to rows), inbox = true), 0, returning)
    }

    @Test fun olderPagesDelayedMailAndTiesDoNotAnnounce() {
        display()
        display(older)
        display(older, mail(180))
        assertNull(held.jumpToNewMail)
        display(older, mail(15, "work"), mail(10, "work", thread = "tie"))
        assertNull(held.jumpToNewMail)
        display(older, mail(85)) // A newer personal row, but below the reader.
        assertNull(held.jumpToNewMail)
        display(older, mail(85), mail(35))
        assertNotNull(held.jumpToNewMail)
    }

    @Test fun anUnknownAccountCanStillBringANewOverallFirstRow() {
        display()
        display(mail(5))
        held.jumpToNewMail!!.invoke()
        assertEquals(0, list.firstVisibleItemIndex)
    }

    @Test fun firstArrivalFromAnotherMailboxCanLandBelowTheFirstRow() {
        checkArrival(back = false)
    }

    @Test fun searchBackUsesTheOriginalPageForTheFirstArrivalFromAnotherMailbox() {
        checkArrival(back = true)
    }

    @Test fun aSentReplyDoesNotHideDelayedIncomingMailFromTheSameAccount() {
        val original = mail(80).copy(at = 80)
        held.update("all", timeline(original), 0)
        checkArrival(back = false, original.copy(at = 130, folder = "sent", inInbox = true))
    }

    @Test fun searchBackFindsTheFirstIncomingMailAfterASentRow() {
        checkArrival(back = true, mail(130).copy(at = 130, folder = "sent", inInbox = true))
    }

    @Test fun aSentReplyDoesNotResetTheIncomingCutoffForOlderHistory() {
        val original = mail(35)
        display(original)
        val reply = original.copy(at = NOW, folder = "sent", inInbox = true)
        display(reply)
        assertNull(held.jumpToNewMail)
        display(reply, mail(45))
        assertNull(held.jumpToNewMail)
    }

    private val office = listOf(120, 100, 80).map { mail(it, "work").copy(at = it.toLong()) }
    private fun timeline(vararg extra: Row) =
        MailItems(mapOf("Today" to (office + extra).sortedByDescending { it.at }), inbox = true)

    private fun checkArrival(back: Boolean, vararg existing: Row) {
        val home = mail(110).copy(at = 110)
        val initial = timeline(*existing)
        val anchor = initial.keys.lastIndex // Work 80
        list.requestScrollToItem(anchor, 19)
        held.update("all", initial, 0)
        assertNull(held.jumpToNewMail)
        val position = if (back) {
            val saved = held.position().copy(key = initial.keys[anchor])
            held.update("search", MailItems(mapOf("Results" to listOf(mail(1))), inbox = false), 1)
            list.requestScrollToItem(0)
            saved
        } else null
        val updated = timeline(*existing, home)
        held.update("all", updated, 0, position)
        if (back) {
            assertEquals(anchor + 1, list.firstVisibleItemIndex)
            assertEquals(19, list.firstVisibleItemScrollOffset)
        }
        assertNotNull(held.jumpToNewMail)
        held.jumpToNewMail!!.invoke()
        assertEquals(2 + existing.size, list.firstVisibleItemIndex)
        assertEquals(0, list.firstVisibleItemScrollOffset)
        held.scrolled(list.firstVisibleItemIndex)
        assertNull(held.jumpToNewMail)
        list.requestScrollToItem(anchor)
        held.update("all", initial, 0)
        held.update("all", updated, 0) // Undo restores the same Home row.
        assertNull(held.jumpToNewMail)
    }

    @Test fun anUnseenMailboxDoesNotAnnounceHistoryTiesOrSentMail() {
        display() // The last loaded work row is 120 seconds old.
        // Removal of newer work rows places the history rows above the old scroll index.
        val additions = listOf(mail(15, "sent").copy(folder = "sent"), mail(120, "tie"), mail(125, "history"))
        val rows = (work.take(3) + additions + (13..16).map { mail(10 * it, "work") }).sortedByDescending { it.at }
        held.update("all", MailItems(mapOf("Today" to rows), inbox = true), 0)
        assertNull(held.jumpToNewMail)
    }

    @Test fun undoDoesNotAnnounceARemovedArrivalEvenIfTheAccountWasTemporarilyAbsent() {
        display(older)
        display(older, mail(35))
        assertNotNull(held.jumpToNewMail)
        display()
        assertNull(held.jumpToNewMail)
        display(older, mail(35))
        assertNull(held.jumpToNewMail)
        display(older, mail(35, thread = "another"))
        assertNull(held.jumpToNewMail)
    }

    @Test fun aPendingArrivalSurvivesSearchHistoryAndRemovalOfANewerOne() {
        val first = mail(35)
        val second = mail(25)
        display(older)
        display(older, first)
        assertNotNull(held.jumpToNewMail)
        val position = held.position()
        held.update("search", MailItems(mapOf("Results" to listOf(mail(1))), inbox = false), 1)
        assertNull(held.jumpToNewMail)
        list.requestScrollToItem(0)
        display(older, first, returning = position)
        assertNotNull(held.jumpToNewMail)
        display(older, first, second)
        display(older, first, second, mail(180))
        assertNotNull(held.jumpToNewMail)
        display(older, first, mail(180))
        held.jumpToNewMail!!.invoke()
        assertEquals(4, list.firstVisibleItemIndex)
        held.scrolled(list.firstVisibleItemIndex)
        assertNull(held.jumpToNewMail)
        list.requestScrollToItem(8)
        display(older, first, second)
        assertNull(held.jumpToNewMail)
    }

    @Test fun aPendingThreadStaysReachableIfItAdvancesWhileANewerArrivalIsRemoved() {
        display(older)
        display(older, mail(35, thread = "proof"), mail(25))
        display(older, mail(32, thread = "proof"))
        assertNotNull(held.jumpToNewMail)
    }

    @Test fun recompositionAndScrollingLeaveTheUnchangedPageAlone() {
        var reads = 0
        val rows = object : AbstractList<Row>() {
            override val size = work.size
            override fun get(index: Int): Row { reads++; return work[index] }
        }
        val items = MailItems(mapOf("Today" to rows), inbox = true)
        held.update("all", items, 0)
        val initial = reads
        assertTrue(initial > 0)
        for (index in 8 downTo 0) {
            held.scrolled(index)
            held.update("all", items, 0)
        }
        assertEquals(initial, reads)
    }

    @Test fun reachingTheLowerArrivalKeepsTheEarlierRowReachableAcrossSections() {
        display(older)
        val today = work.take(2) + mail(25)
        val earlier = listOf(work[2], mail(35)) + work.drop(3) + older
        val items = MailItems(mapOf("Today" to today, "Earlier" to earlier), inbox = true)
        held.update("all", items, 1)
        held.scrolled(7) // The lower arrival is now on screen.
        held.jumpToNewMail!!.invoke()
        assertEquals(4, list.firstVisibleItemIndex)
        held.scrolled(4)
        assertNull(held.jumpToNewMail)
    }

    @Test fun withoutMeasurementsEachTapVisitsOneArrivalAndKeepsTheLeadingNotice() {
        val rows = (1..70).map { mail(10 * it, "work") }
        fun show(vararg arrivals: Row) {
            val page = (rows + arrivals).sortedByDescending { it.at }
            held.update("all", MailItems(mapOf("Today" to page), true), lead = 1)
        }
        list.requestScrollToItem(61, 19)
        show()
        val home = mail(385)
        show(home)
        show(home, mail(5, "work"))
        assertEquals(61, list.firstVisibleItemIndex)
        assertEquals(19, list.firstVisibleItemScrollOffset)
        val jump = checkNotNull(held.jumpToNewMail)
        jump()
        assertEquals(41, list.firstVisibleItemIndex) // Notice, heading, then Home at row 40.
        held.scrolled(list.firstVisibleItemIndex)
        assertNotNull(held.jumpToNewMail)
        jump()
        assertEquals(1, list.firstVisibleItemIndex) // Heading above the new Work row.
        held.scrolled(list.firstVisibleItemIndex)
        assertNull(held.jumpToNewMail)
    }

    @Test fun switchingAccountsDropsTheOldShortcutAndDoesNotCompareAcrossListings() {
        display(older)
        display(older, mail(35))
        assertNotNull(held.jumpToNewMail)
        held.update("personal", MailItems(mapOf("Today" to listOf(older)), true), 0)
        assertNull(held.jumpToNewMail)
        display(older, mail(35))
        assertNull(held.jumpToNewMail)
    }

    private fun marked(thread: String, arrival: Long?, age: Int = 35, account: String = "personal") =
        mail(age, account, thread).copy(inboxArrival = arrival)

    /** Visits the only waiting row, then scrolls back down. */
    private fun visit(index: Int) {
        checkNotNull(held.jumpToNewMail).invoke()
        assertEquals(index, list.firstVisibleItemIndex)
        held.scrolled(index)
        assertNull(held.jumpToNewMail)
        list.requestScrollToItem(8, 19)
    }

    @Test fun confirmationAfterScrollingPastAHitWithoutAnyNoticeStaysQuiet() {
        display(older, mail(35))
        display(older, mail(35), mail(35, thread = "second").copy(inboxCandidate = 7))
        assertNull(held.jumpToNewMail)
        val below = held.position()
        held.scrolled(5)
        held.scrolled(8)
        display(older, mail(35), marked("second", 7))
        assertNull(held.jumpToNewMail)
        display(older, mail(35), marked("second", 7), returning = below)
        assertNotNull(held.jumpToNewMail)
    }

    @Test fun scrollingToOneSearchHitDoesNotDismissAnotherFromTheSameBatch() {
        val near = mail(35, thread = "near").copy(inboxCandidate = 7)
        val far = mail(35, thread = "far").copy(inboxCandidate = 7)
        display(older, mail(35))
        display(older, mail(35), far, near)
        held.scrolled(6)
        held.scrolled(8)
        display(older, mail(35), far, near)
        assertNull(held.jumpToNewMail)
        display(older, mail(35), far, marked("near", 7))
        assertNull(held.jumpToNewMail)
        display(older, mail(35), marked("far", 7), marked("near", 7))
        visit(5)
    }

    @Test fun confirmationAfterSeeingTheSearchHitAtTheTopStaysQuiet() {
        list.requestScrollToItem(0)
        display(older, mail(35).copy(inboxCandidate = 7))
        list.requestScrollToItem(8, 19)
        display(older, mail(35).copy(inboxArrival = 7))
        assertNull(held.jumpToNewMail)
    }

    @Test fun confirmationFindsAnUnseenTieWithoutRepeatingNewerMail() {
        display(older, mail(35))
        display(older, mail(35), mail(35, thread = "second").copy(inboxCandidate = 7))
        assertNull(held.jumpToNewMail)
        display(older, mail(35), marked("second", 7))
        visit(5)
        display(older, mail(25).copy(inboxCandidate = 8))
        visit(3)
        display(older, mail(25).copy(inboxArrival = 8))
        assertNull(held.jumpToNewMail)
    }

    @Test fun aNewerArrivalRemovedBeforeHistoryConfirmsTheSearchHitDoesNotHideIt() {
        val hit = mail(35, thread = "hit").copy(inboxCandidate = 7)
        val recent = marked("recent", 8, age = 32)
        display(older, mail(35))
        display(older, mail(35), hit)
        display(older, recent, mail(35), hit)
        assertNotNull(held.jumpToNewMail)
        display(older, mail(35), hit)
        assertNull(held.jumpToNewMail)
        display(older, mail(35), marked("hit", 7))
        visit(5)
        display(older, mail(35), marked("hit", 7))
        assertNull(held.jumpToNewMail)
    }

    @Test fun aLaterPageWithTiedMailOnlyAnnouncesSubsequentDeliveries() {
        val front = mail(35).copy(inboxThrough = 8)
        display(older, front)
        display(older, front, marked("second", 8))
        assertNull(held.jumpToNewMail)
        display(older, front.copy(inboxThrough = 9), marked("second", 9))
        visit(5)
    }

    @Test fun aSecondDeliveryInTheSameSecondIsAnnouncedInEitherOrder() {
        display(older)
        val early = marked("early", 1, age = 45)
        display(older, early)
        visit(5)
        display(older, marked("late", 2, age = 45), early)
        visit(5)
        val first = marked("first", 3)
        display(older, first)
        visit(4)
        display(older, first, marked("second", 4))
        visit(5)
        display(older, marked("second", 4), first)
        assertNull(held.jumpToNewMail)
    }

    @Test fun aDeliveryTiedWithMailFromBeforeTheSessionIsAnnounced() {
        display(older, mail(35))
        display(older, mail(35), marked("new", 1))
        visit(5)
    }

    @Test fun anotherMessageInTheSameConversationAndSecondIsAnnounced() {
        display(older)
        display(older, marked("proof", 1))
        visit(4)
        display(older, marked("proof", 2))
        visit(4)
        display(older, marked("proof", 2).copy(unread = false))
        assertNull(held.jumpToNewMail)
    }

    @Test fun tiesWithoutANewerArrivalMarkerStayQuiet() {
        val known = marked("known", 5)
        display(older, known)
        for (arrival in listOf(null, 0L, 4L, 5L)) {
            display(older, known, marked("tie", arrival))
            assertNull(held.jumpToNewMail)
        }
        display(older, known, marked("sent", 9).copy(folder = "sent"))
        assertNull(held.jumpToNewMail)
        display(older, known, marked("new", 6)) // The sent row did not raise the mark.
        visit(5)
    }

    @Test fun aMarkerDoesNotBreakATieForAMailboxNotSeenBefore() {
        display() // The last loaded work row is 120 seconds old.
        val rows = (work.take(3) + marked("tie", 9, age = 120) + (13..19).map { mail(10 * it, "work") })
        held.update("all", MailItems(mapOf("Today" to rows), inbox = true), 0)
        assertNull(held.jumpToNewMail)
    }

    @Test fun undoAndPagingKeepTheGreatestMarkerAfterRemoval() {
        val first = marked("first", 1)
        val second = marked("second", 2)
        display(older, first)
        display(older, first, second)
        visit(5)
        display(older)
        display() // The mailbox can leave the list entirely.
        display(older, first, second)
        assertNull(held.jumpToNewMail)
        display(older, first, second, marked("history", null), mail(180))
        assertNull(held.jumpToNewMail)
        display(older, first)
        display(older, first, marked("third", 3))
        visit(5)
    }

    @Test fun mailSeenAtTheTopIsNotAnnouncedAfterScrollingDown() {
        list.requestScrollToItem(0)
        val first = marked("first", 1)
        val second = marked("second", 2)
        display(older, first)
        display(older, first, second)
        assertNull(held.jumpToNewMail)
        list.requestScrollToItem(8, 19)
        display(older, second, first)
        assertNull(held.jumpToNewMail)
        display(older, second, first, marked("third", 3))
        visit(6)
    }

    @Test fun markersAreComparedOnlyWithinTheirMailboxAndSecond() {
        val office = marked("office", 9, age = 10, account = "work")
        display(older, office, marked("home", 1))
        display(older, office, marked("office tie", 2, age = 10, account = "work"), marked("home", 1))
        assertNull(held.jumpToNewMail)
        display(older, office, marked("home", 1), marked("home tie", 2))
        visit(6)

        display(older, mail(25)) // A newer second starts without a marker.
        visit(3)
        display(older, marked("late", 10), mail(25))
        assertNull(held.jumpToNewMail)
        display(older, mail(25), marked("next", 1, age = 25))
        visit(4)
    }

    @Test fun searchBackKeepsTheGreatestMarker() {
        val first = marked("first", 1)
        val second = marked("second", 2)
        display(older, first)
        display(older, first, second)
        visit(5)
        fun search(): MailPosition {
            val position = held.position()
            held.update("search", MailItems(mapOf("Results" to listOf(marked("result", 9, age = 1))), inbox = false), 1)
            list.requestScrollToItem(0)
            return position
        }
        display(older, first, second, returning = search())
        assertNull(held.jumpToNewMail)
        display(older, first, second, marked("third", 3), returning = search())
        visit(6)
    }

    @Test fun theArrivalMarkerIsOptionalOnTheWire() {
        val wire = Json.encodeToJsonElement(marked("m", 7)).jsonObject
        assertEquals(7L, Json.decodeFromJsonElement<Row>(wire).inboxArrival)
        assertNull(Json.decodeFromJsonElement<Row>(JsonObject(wire - "inboxArrival")).inboxArrival)
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class NewMailJumpScreenTest {
    @get:Rule val rule = createEmptyComposeRule()

    @Test fun separatedArrivalsAreReachableAcrossASavedSearch() = checkJumps(nearby = false, search = true)

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun theSecondTapStillWorksOnASmallScreenWithLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        checkJumps(nearby = false)
    }

    @Test fun nearbyArrivalsShareOneJumpToTheTop() = checkJumps(nearby = true)

    private fun checkJumps(nearby: Boolean, search: Boolean = false) {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = host.fake.install()
        val work = fake.messages.first().copy(accountId = "work", folder = "inbox", unread = true)
        fake.messages.clear()
        for (n in 1..42) fake.messages += work.copy(id = "w$n", threadId = "w$n", subject = "Order $n", at = NOW - 10 * n)
        val home = work.copy(accountId = "personal", id = "home", threadId = "home", subject = "Home delivery",
            at = NOW - if (nearby) 5 else 185)
        val latest = work.copy(id = "latest", threadId = "latest", subject = "Office delivery", at = NOW)
        fake.messages += home.copy(id = "saved", threadId = "saved", subject = "MapleBookmark", folder = "archive")
        runBlocking { host.engine.saveSearch("personal", "Maple", "maplebookmark") }

        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            fun act(block: (Mailbox) -> Unit) {
                activity.onActivity { block(ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!) }
                rule.waitForIdle()
            }
            fun row(subject: String) = rule.onNode(hasText(subject, substring = true) and hasClickAction())
            val jump = rule.onNode(hasText("New mail") and hasClickAction())
            rule.onNode(hasScrollToIndexAction()).performScrollToIndex(30)
            val anchor = row("Order 30").assertIsDisplayed().getUnclippedBoundsInRoot().top
            act { fake.deliver(home); it.reload() }
            act { fake.deliver(latest); it.reload() }
            assertEquals(anchor, row("Order 30").assertIsDisplayed().getUnclippedBoundsInRoot().top)
            jump.assertIsDisplayed().performClick()
            val reached = row(home.subject).assertIsDisplayed().getUnclippedBoundsInRoot().top
            act { assertNull(it.opened); assertNull(it.selected) }
            if (search) {
                row(latest.subject).assertIsNotDisplayed()
                jump.assertIsDisplayed()
                rule.onNodeWithContentDescription("Search").performClick()
                act { it.run(it.searches.single()) }
                row("MapleBookmark").assertIsDisplayed()
                jump.assertDoesNotExist()
                act { it.back() }
                assertEquals(reached, row(home.subject).assertIsDisplayed().getUnclippedBoundsInRoot().top)
            }
            if (!nearby) jump.assertIsDisplayed().performClick()
            row(latest.subject).assertIsDisplayed()
            jump.assertDoesNotExist()
            act { assertFalse(it.searching); assertNull(it.opened); assertNull(it.selected) }
        }
    }
}
