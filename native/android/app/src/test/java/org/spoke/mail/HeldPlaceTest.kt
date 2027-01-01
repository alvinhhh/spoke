package org.spoke.mail

import androidx.compose.foundation.lazy.LazyListState
import org.junit.Assert.*
import org.junit.Test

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

    @Test fun switchingAccountsDropsTheOldShortcutAndDoesNotCompareAcrossListings() {
        display(older)
        display(older, mail(35))
        assertNotNull(held.jumpToNewMail)
        held.update("personal", MailItems(mapOf("Today" to listOf(older)), true), 0)
        assertNull(held.jumpToNewMail)
        display(older, mail(35))
        assertNull(held.jumpToNewMail)
    }
}
