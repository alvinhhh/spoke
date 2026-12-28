package org.spoke.mail

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.*
import org.junit.Test

class ConversationActionRecipientsTest {
    private val account = Account("work", Provider.imap, "alex@example.org", "Work",
        listOf("studio@example.org"), "", true)
    private val message = Message("work", "m", "thread", from = "maya@example.org", senderName = "Maya",
        to = listOf(account.email), cc = emptyList(), subject = "Proofs", body = "Ready to print",
        at = 1, unread = false, starred = false, folder = "inbox", labels = emptyList(),
        attachments = emptyList(), revision = "v1")

    @Test fun coreEligibilityOverridesTheFallbackInBothDirections() {
        assertTrue(message.copy(canReplyAll = true).hasAdditionalReplyRecipients(account))
        assertFalse(message.copy(cc = listOf("extra@example.org"), canReplyAll = false)
            .hasAdditionalReplyRecipients(account))
    }

    @Test fun olderMessagesWithoutTheFieldStillDecodeAndUseVisibleRecipients() {
        val encoded = Json.encodeToJsonElement(message).jsonObject
        val old = Json.decodeFromJsonElement<Message>(JsonObject(encoded - "canReplyAll"))
        assertNull(old.canReplyAll)
        assertFalse(old.hasAdditionalReplyRecipients(account))
        for (eligible in listOf(true, false)) {
            val current = Json.decodeFromJsonElement<Message>(JsonObject(encoded + ("canReplyAll" to JsonPrimitive(eligible))))
            assertEquals(eligible, current.canReplyAll)
            assertEquals(eligible, current.hasAdditionalReplyRecipients(account))
        }
    }

    @Test fun aliasesAndDuplicatesDoNotAddRecipients() {
        assertFalse(message.copy(to = listOf("ALEX@example.org", "studio@example.org"),
            cc = listOf("MAYA@example.org", "STUDIO@example.org", " "))
            .hasAdditionalReplyRecipients(account))
        assertFalse(message.copy(to = listOf("maya@example.org", account.email)).hasAdditionalReplyRecipients(account))
    }

    @Test fun anAdditionalToOrCcAddressMakesReplyAllUseful() {
        assertTrue(message.copy(to = listOf(account.email, "extra@example.org")).hasAdditionalReplyRecipients(account))
        assertTrue(message.copy(cc = listOf("extra@example.org")).hasAdditionalReplyRecipients(account))
        assertTrue(message.copy(cc = listOf("other-" + account.email)).hasAdditionalReplyRecipients(account))
    }

    @Test fun replyToIsTheOrdinaryReplyTarget() {
        val routed = message.copy(replyTo = "replies@example.org", cc = listOf("REPLIES@example.org"))
        assertFalse(routed.hasAdditionalReplyRecipients(account))
        assertTrue(routed.copy(cc = listOf(message.from)).hasAdditionalReplyRecipients(account))
        assertFalse(routed.copy(replyTo = "replies@example.org, second@example.org",
            cc = listOf("SECOND@example.org")).hasAdditionalReplyRecipients(account))
    }

    @Test fun replyingToAuthoredMailAlreadyIncludesItsToRecipients() {
        val sent = message.copy(from = account.aliases.single(), folder = "sent",
            to = listOf("maya@example.org", "extra@example.org"))
        assertFalse(sent.hasAdditionalReplyRecipients(account))
        assertFalse(sent.copy(folder = "archive").hasAdditionalReplyRecipients(account))
        assertTrue(sent.copy(cc = listOf("copy@example.org")).hasAdditionalReplyRecipients(account))
        assertFalse(sent.copy(cc = listOf(account.email, "EXTRA@example.org")).hasAdditionalReplyRecipients(account))
    }

    @Test fun bccNeverMakesReplyAllEligible() {
        assertFalse(message.copy(bcc = listOf("private@example.org")).hasAdditionalReplyRecipients(account))
        assertFalse(message.copy(from = account.email, folder = "sent", to = emptyList(),
            bcc = listOf("private@example.org")).hasAdditionalReplyRecipients(account))
    }
}
