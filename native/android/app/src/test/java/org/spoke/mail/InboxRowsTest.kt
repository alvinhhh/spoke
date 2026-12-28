package org.spoke.mail

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class InboxRowsTest {
    private fun row(account: String, sender: String, thread: String = account) =
        Row(account, thread, sender, "Subject", "Preview", 0, false, false, 1, false, "", "", "inbox")

    @Test fun inboxMembershipDecodesIndependentlyOfTheLatestFolderAndFallsBackOnlyWhenAbsentOrNull() {
        val wire = Json.encodeToJsonElement(row("work", "Maya")).jsonObject - "inInbox"
        fun decode(folder: String, membership: JsonElement? = null): Row {
            val fields = wire + ("folder" to JsonPrimitive(folder))
            return Json.decodeFromJsonElement(JsonObject(if (membership == null) fields else fields + ("inInbox" to membership)))
        }
        assertTrue(decode("inbox").isInInbox)
        assertFalse(decode("sent").isInInbox)
        assertTrue(decode("inbox", JsonNull).isInInbox)
        assertFalse(decode("archive", JsonNull).isInInbox)
        assertTrue(decode("sent", JsonPrimitive(true)).isInInbox)
        assertFalse(decode("inbox", JsonPrimitive(false)).isInInbox)
    }

    @Test fun followUpsShowTheRecipientWhenAvailable() {
        val work = row("work", "Maya Patel").copy(followUp = FollowUp("sent", "revision", 0, "client@example.org"))
        assertEquals("client@example.org", work.listSender)
        assertEquals("Maya Patel", work.copy(followUp = work.followUp!!.copy(recipient = " ")).listSender)
    }

    private fun queued(id: String, account: String = "work", thread: String? = "quote", state: String = "queued", due: Long = 0) =
        Outbox(account, id, "Proofs", due, state, "send-$id", thread)

    @Test fun queuedRepliesMarkOnlyTheRowWithTheSameAccountAndThread() {
        val keys = listOf(queued("now"), queued("later", thread = "renewal", due = 7200)).queuedReplyKeys()
        assertEquals(setOf(ThreadKey("work", "quote"), ThreadKey("work", "renewal")), keys)
        assertTrue(row("work", "Maya", "quote").key in keys)
        assertFalse(row("personal", "Maya", "quote").key in keys)
        assertFalse(row("work", "Maya", "other").key in keys)
    }

    @Test fun queuedMailWithoutAnAccountOrThreadMarksNoRow() {
        val items = listOf(queued("new", thread = null), queued("empty", thread = ""), queued("blank", thread = " "),
            queued("unowned", account = ""))
        assertTrue(items.queuedReplyKeys().isEmpty())
        assertTrue(emptyList<Outbox>().queuedReplyKeys().isEmpty())
    }

    @Test fun onlyQueuedRepliesMarkARow() {
        val states = listOf("sending", "submitted", "failed", "uncertain", "")
        assertTrue(states.map { queued(it, state = it) }.queuedReplyKeys().isEmpty())
        assertEquals(setOf(ThreadKey("work", "quote")), (states.map { queued(it, state = it) } + queued("next")).queuedReplyKeys())
    }

    @Test fun aRowStaysMarkedUntilItsLastQueuedReplyIsGone() {
        val quote = ThreadKey("work", "quote")
        val first = queued("first")
        val second = queued("second", due = 7200)
        val both = listOf(first, second)
        assertEquals(setOf(quote), both.queuedReplyKeys())
        // A reload can bring the same queue in another order, or with a new time and ticket.
        assertEquals(both.queuedReplyKeys(), listOf(second.copy(due = 9000, ticket = "send-3"), first.copy()).queuedReplyKeys())
        val afterCancel = both.filterNot { it.draftId == first.draftId }
        assertEquals(setOf(quote), afterCancel.queuedReplyKeys())
        assertTrue(afterCancel.map { it.copy(state = "submitted") }.queuedReplyKeys().isEmpty())
        assertTrue(afterCancel.filterNot { it.draftId == second.draftId }.queuedReplyKeys().isEmpty())
    }

    @Test fun mutedTintsVaryAcrossTheFirstVisibleSendersAndStayStable() {
        val names = listOf("Maya Patel", "Maya Patel", "Theo Grant", "Registry Bulletin", "Lena Ortiz")
        for (palette in listOf(LightPalette, DarkPalette, LightContrastPalette, DarkContrastPalette)) {
            val tints = names.map(palette::senderTint)
            assertEquals(tints[0], tints[1])
            assertTrue(tints.distinct().size >= 3)
            assertEquals(tints, names.map(palette::senderTint))
        }
    }
}
