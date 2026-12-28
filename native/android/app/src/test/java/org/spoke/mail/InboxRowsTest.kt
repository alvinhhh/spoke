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
