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

    @Test fun onlyExactVisibleNamesAcrossAccountsNeedLabels() {
        val work = row("work", "Maya Patel")
        val rows = listOf(work, work.copy(threadId = "second"), row("personal", "Maya Patel"),
            row("personal", "maya patel"), row("work", "Maya Patel "),
            row("work", "Lena Ortiz"), row("work", "Lena Ortiz", "older"))
        assertEquals(setOf("Maya Patel"), crossAccountSenders(rows))
        assertTrue(crossAccountSenders(listOf(work, work.copy(threadId = "second"))).isEmpty())
        assertTrue(crossAccountSenders(rows.filter { it.accountId == "work" }).isEmpty())
    }

    @Test fun followUpsCompareTheRecipientActuallyShown() {
        val work = row("work", "Maya Patel").copy(followUp = FollowUp("sent", "revision", 0, "client@example.org"))
        val personal = row("personal", "Another sender").copy(followUp = FollowUp("sent", "revision", 0, "client@example.org"))
        assertEquals("client@example.org", work.listSender)
        assertEquals(setOf("client@example.org"), crossAccountSenders(listOf(work, personal)))
        assertTrue(crossAccountSenders(listOf(work, row("personal", "Maya Patel"))).isEmpty())
        assertEquals("Maya Patel", work.copy(followUp = work.followUp!!.copy(recipient = " ")).listSender)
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
