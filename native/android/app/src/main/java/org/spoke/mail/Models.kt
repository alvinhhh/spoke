package org.spoke.mail

import kotlinx.serialization.Serializable

@Serializable enum class Provider { gmail, graph }
@Serializable data class Account(
    val id: String, val provider: Provider, val email: String, val name: String,
    val aliases: List<String>, val signature: String, val sample: Boolean,
) { val addresses get() = listOf(email) + aliases }
@Serializable data class ThreadKey(val accountId: String, val threadId: String)
@Serializable data class Row(
    val accountId: String, val threadId: String, val sender: String, val subject: String,
    val preview: String, val at: Long, val unread: Boolean, val starred: Boolean,
    val count: Int, val hasAttachments: Boolean, val category: String, val reason: String,
    val folder: String,
) { val key get() = ThreadKey(accountId, threadId) }
@Serializable data class Page(
    val rows: List<Row>, val more: Boolean, val incomplete: Boolean,
    val offline: Boolean, val version: Long,
)
@Serializable data class Attachment(val name: String, val mime: String, val data: String = "")
@Serializable data class Message(
    val accountId: String, val id: String, val threadId: String, val internetId: String = "",
    val inReplyTo: String = "", val references: List<String> = emptyList(),
    val from: String, val senderName: String, val to: List<String>, val cc: List<String>,
    val bcc: List<String> = emptyList(),
    val replyTo: String = "", val subject: String, val body: String, val at: Long,
    val unread: Boolean, val starred: Boolean, val folder: String,
    val labels: List<String>, val attachments: List<Attachment>, val revision: String,
) { val sender get() = senderName.ifBlank { from } }
@Serializable data class Draft(
    val id: String, val accountId: String, val threadId: String? = null,
    val to: String = "", val cc: String = "", val bcc: String = "",
    val subject: String = "", val body: String = "",
    val attachments: List<Attachment> = emptyList(),
    val sendAt: Long? = null, val remindAt: Long? = null, val revision: Long = 0,
) { val key get() = threadId?.let { ThreadKey(accountId, it) } }
@Serializable class Mutation private constructor(
    val kind: String, val value: Boolean? = null, val folder: String? = null, val label: String? = null,
) {
    companion object {
        val archive = Mutation("archive")
        val trash = Mutation("trash")
        fun move(folder: String) = Mutation("move", folder = folder)
        fun read(value: Boolean) = Mutation("read", value)
        fun star(value: Boolean) = Mutation("star", value)
        fun label(name: String, value: Boolean) = Mutation("label", value, label = name)
    }
}
enum class Mode { new, reply, replyAll, forward }
enum class Folder(val title: String) {
    inbox("Inbox"), all("All mail"), unread("Unread"), starred("Starred"), snoozed("Snoozed"), sent("Sent"),
    archive("Archive"), spam("Spam"), trash("Trash"),
    important("Important"), needsReply("Needs reply"), waiting("Waiting"), newsletters("Newsletters"),
    reminders("Reminders"),
}
/** Groups a person can choose for a thread. Null on the wire returns to the automatic choice. */
enum class Group(val title: String) {
    important("Important"), needsReply("Needs reply"), waiting("Waiting"), newsletters("Newsletters"), other("Other")
}
@Serializable data class Receipt(val receipt: String, val changed: Int)
@Serializable data class Outbox(
    val accountId: String, val draftId: String, val subject: String, val due: Long, val state: String,
)
@Serializable data class Changes(val version: Long, val keys: List<ThreadKey>, val reset: Boolean)
@Serializable data class SyncResult(val more: Boolean, val changed: Int)
@Serializable data class Status(
    val incomplete: Boolean, val offline: Boolean, val pending: Int = 0, val failed: Int = 0,
    val conflicts: List<String> = emptyList(), val localAI: Boolean = false, val retryAfter: Long? = null,
)
@Serializable data class Reminder(val draftId: String, val threadId: String, val due: Long, val state: String)
/** [proposalId] binds a reply suggestion to one account, thread and draft revision. Summaries have none. */
@Serializable data class Suggestion(
    val text: String, val sourceIds: List<String>, val revision: Long,
    val proposalId: String? = null, val expiresAt: Long? = null,
)
/** One name and query, stored with every account it covers. */
data class SavedSearch(val name: String, val query: String, val accounts: Set<String>)

class MailError(val code: String) : Exception() {
    val description get() = when (code) {
        "invalid" -> "Check the addresses, dates and attachments."
        "search" -> "Search not understood. Write dates as 2026-12-31."
        "conflict" -> "Mail changed. Reopen the thread or draft."
        "draftConflict" -> "The provider has a different version of this draft, so this one cannot be sent or deleted. Copy it to a new draft."
        "uncertain", "ambiguous" -> "Delivery unconfirmed. Check Sent before trying again."
        "sending" -> "Too late to undo. This message is already being sent."
        "cancelled" -> "Canceled."
        "wrongAccount" -> "Account mismatch. Choose the receiving account."
        "chooseSender" -> "Choose the address to reply from."
        "offline" -> "Offline. Showing cached mail."
        "unauthorized" -> "Sign-in expired. Reconnect the account."
        "denied" -> "Access denied. Allow mail access when you reconnect, or ask your administrator."
        "rateLimited" -> "Provider limit reached. Spoke will try again later."
        "signin" -> "Sign-in failed. Try again."
        "unregistered" -> "Sign-in is not set up in this build."
        "unsent" -> "This account has unsent mail."
        "storage" -> "Cannot open local mail. Check device storage and unlock the device."
        "credentials" -> "Mailbox removed. Its saved sign-in is not cleared yet. Spoke will try again."
        "attachment" -> "Cannot open file. Choose a readable file."
        "attachmentLimit" -> "Files can total 24 MB per message. Remove one or choose a smaller file."
        "graphLimit" -> "Files can total 2 MB per message from a Microsoft account. Remove one or choose a smaller file."
        "memory" -> "Not enough memory for these files. Remove one and try again."
        "native" -> "Mail engine missing for this device."
        "unavailable" -> "Unavailable for this account."
        else -> "Operation failed. Try again."
    }
}
internal val Throwable.code get() = (this as? MailError)?.code ?: "internal"
internal fun Throwable.description() = (this as? MailError ?: MailError("internal")).description
