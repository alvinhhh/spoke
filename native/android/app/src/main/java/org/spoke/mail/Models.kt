package org.spoke.mail

import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient

@Serializable enum class Provider {
    gmail, graph, imap, pop3;
    /** Read at its own mail servers with an app password, not through a provider's sign-in. */
    val standard get() = this == imap || this == pop3
}
@Serializable data class Account(
    val id: String, val provider: Provider, val email: String, val name: String,
    val aliases: List<String>, val signature: String, val sample: Boolean,
) { val addresses get() = listOf(email) + aliases }
internal val Account.usesGmailSenders get() = !sample && provider == Provider.gmail

/** Sending permission is separate from the addresses used to recognize a person's own mail. */
@Serializable internal class SenderOptions(
    val accountId: String, val email: String, val addresses: List<String>, val previousSender: String? = null,
)
/** Where a mailbox is read and where its mail is sent. Both servers get the app password, and only over TLS. */
@Serializable data class MailServerSettings(
    val provider: Provider, val email: String,
    val username: String, val incomingHost: String, val incomingPort: Int,
    val smtpUsername: String, val smtpHost: String, val smtpPort: Int,
    /** Require SMTP STARTTLS before authentication. */
    val startTls: Boolean,
    /** Require IMAP STARTTLS or POP3 STLS before authentication. Older accounts start in TLS. */
    @OptIn(ExperimentalSerializationApi::class)
    @EncodeDefault(EncodeDefault.Mode.NEVER)
    val incomingStartTls: Boolean = false,
)
/** What an address leads to. Mail servers that are not known have blank names. [restriction] is oauth, bridge or closed. */
@Serializable data class MailSettings(
    val provider: Provider? = null, val settings: MailServerSettings? = null, val restriction: String? = null,
    val pop3Settings: MailServerSettings? = null,
)
@Serializable data class ThreadKey(val accountId: String, val threadId: String)
@Serializable data class SearchHighlight(val start: Int, val length: Int) {
    internal fun fits(text: String): Boolean {
        fun boundary(index: Int) = index == text.length || !text[index].isLowSurrogate()
        return start in text.indices && length in 1..(text.length - start) && boundary(start) && boundary(start + length)
    }
}
@Serializable data class SearchMatch(
    val messageId: String, val at: Long, val folder: String, val earlier: Boolean,
    val field: String, val text: String, val highlights: List<SearchHighlight> = emptyList(),
    val bodyRange: SearchHighlight? = null, val quoted: Boolean = false,
) {
    internal fun identifies(key: ThreadKey, message: Message) =
        folder != "drafts" && message.folder != "drafts" && key.accountId == message.accountId &&
            key.threadId == message.threadId && messageId == message.id && at == message.at

    internal fun bodyHit(key: ThreadKey, message: Message): SearchHighlight? {
        val range = bodyRange ?: return null
        val first = highlights.firstOrNull() ?: return null
        if (field != "body" || !identifies(key, message) || !range.fits(message.body) || !first.fits(text) ||
            range.length != first.length || !message.body.regionMatches(range.start, text, first.start, range.length)) return null
        return range
    }

    override fun toString() = "SearchMatch(<redacted>)"
}
@Serializable data class Row(
    val accountId: String, val threadId: String, val sender: String, val subject: String,
    val preview: String, val at: Long, val unread: Boolean, val starred: Boolean,
    val count: Int, val hasAttachments: Boolean, val category: String, val reason: String,
    val folder: String, val hasDraft: Boolean = false, val searchMatch: SearchMatch? = null,
    val followUp: FollowUp? = null, val inInbox: Boolean? = null, val related: Boolean = false,
    /** Order of confirmed new mail within its mailbox while the engine runs. Missing or 0 proves nothing. */
    val inboxArrival: Long? = null,
    val inboxThrough: Long? = null,
    val inboxCandidate: Long? = null,
) {
    val key get() = ThreadKey(accountId, threadId)
    // Older responses omit membership; folder only describes the newest message.
    val isInInbox get() = inInbox ?: (folder == "inbox")
    internal fun matchFor(terms: String) = searchMatch?.takeIf {
        terms.isNotBlank() && it.messageId.isNotBlank() && it.text.isNotBlank()
    }

    internal fun labelsLatest(match: SearchMatch?) = folder != "drafts" && match != null &&
        (match.earlier || match.quoted || match.folder == "drafts")

    internal fun previewFor(match: SearchMatch?): String? {
        if (match == null) return preview
        if (!labelsLatest(match) || preview.isBlank()) return null
        return preview.takeUnless { match.field == "provider" && it.trim() == match.text.trim() }
    }
}
@Serializable data class Page(
    val rows: List<Row>, val more: Boolean, val incomplete: Boolean,
    val offline: Boolean, val version: Long, val canTryRelated: Boolean = false,
    val shorterQuery: String? = null,
    val offlineAccounts: Set<String> = emptySet(),
)
@Serializable data class Attachment(val name: String, val mime: String, val data: String = "")
@Serializable data class AttachmentInfo(val bytes: Long, val version: String, val canPreviewText: Boolean = false) {
    override fun toString() = "AttachmentInfo(<redacted>)"
}
@Serializable internal class AttachmentPreview(val text: String)
@Serializable data class BodyRun(val start: Int, val length: Int, val style: Int)
@Serializable data class Message(
    val accountId: String, val id: String, val threadId: String, val internetId: String = "",
    val inReplyTo: String = "", val references: List<String> = emptyList(),
    val from: String, val senderName: String, val to: List<String>, val cc: List<String>,
    val bcc: List<String> = emptyList(),
    val replyTo: String = "", val subject: String, val body: String, val at: Long,
    val unread: Boolean, val starred: Boolean, val folder: String,
    val labels: List<String>, val attachments: List<Attachment>, val revision: String,
    val bodyRuns: List<BodyRun> = emptyList(), val remoteImages: Int = 0,
    val suspectedTrackers: Int = 0, val receiptRequested: Boolean = false,
    val attachmentInfo: List<AttachmentInfo?> = emptyList(),
    val webLinks: List<WebLink> = emptyList(),
    val canReplyAll: Boolean? = null,
    val pictures: ReaderPictures? = null, val imagesScanned: Boolean = false,
    /** What a reply or forward would copy. Only the newest message has it, and its flags never change it. */
    val composeVersion: String? = null,
    val contentVersion: String? = null,
    private val sentWith: String? = null, val autoSubmitted: Boolean? = null,
    val readerHtml: String? = null, val needsHtmlRefresh: Boolean = false,
    val formattedLinks: List<FormattedLink> = emptyList(),
    val htmlRefreshIssue: String? = null, val formatSender: String? = null,
    val canRequestHtml: Boolean = false, val htmlVersion: Int? = null,
) {
    override fun toString() = "Message(<redacted>)"
    /** Only the app reported by this message's own headers. Unknown values have no display name. */
    internal val reportedMailApp get() = when (sentWith) {
        "claude" -> "Claude"
        "chatGpt" -> "ChatGPT"
        "codex" -> "Codex"
        "appleMail" -> "Apple Mail"
        "outlook" -> "Outlook"
        "thunderbird" -> "Thunderbird"
        else -> null
    }
    internal val composeSource get() = ComposeSource(id, composeVersion)
    val isUnsent: Boolean get() = folder.equals("drafts", true) || folder.equals("outbox", true)
    val sender get() = senderName.ifBlank { from }
    val reviewable get() = id.isNotBlank() && folder != "drafts" && bcc.isEmpty() && attachments.all { it.data.isEmpty() }
    fun fileAt(index: Int): AttachmentInfo? = attachmentInfo.getOrNull(index)?.takeIf {
        attachmentInfo.size == attachments.size && it.bytes >= 0 && it.version.isNotBlank()
    }
}

/** Flags and provider revisions can change without replacing the text, image layout or sender. */
internal data class ReaderContent(
    val accountId: String, val threadId: String, val id: String, val at: Long, val folder: String,
    val internetId: String, val from: String, val version: String?, val body: String, val html: String?,
    val pictures: ReaderPictures?, val partial: Boolean,
) {
    override fun toString() = "ReaderContent(<redacted>)"
}

internal fun Message.readerContent() = ReaderContent(accountId, threadId, id, at, folder, internetId, from,
    contentVersion, body, readerHtml, pictures, "spoke:body-unavailable" in labels)

/** The message a reply or forward was written for. The engine refuses it once another is the newest. */
@Serializable internal data class ComposeSource(val id: String, val version: String? = null)
@Serializable data class Draft(
    val id: String, val accountId: String, val threadId: String? = null,
    val to: String = "", val cc: String = "", val bcc: String = "",
    val subject: String = "", val body: String = "",
    val attachments: List<Attachment> = emptyList(),
    val sendAt: Long? = null, val remindAt: Long? = null, val revision: Long = 0,
) {
    val key get() = threadId?.let { ThreadKey(accountId, it) }

    /** Engine provenance for this exact draft. Excluded from edits, equality, copies and outgoing requests. */
    @Transient internal var newComposition = false
    @Transient internal var wasSeparate = false
}
@Serializable internal enum class OtherReply { drafts, outbox, uncertain, withdrawn }
@Serializable internal data class ReplyContext(val sender: String, val parentVerified: Boolean, val preview: String) {
    override fun toString() = "ReplyContext(<redacted>)"
}
@Serializable internal class ReplyStart(
    val draft: Draft, val resumed: Boolean, val recipientsChanged: Boolean, val otherReply: OtherReply? = null,
    val replyContext: ReplyContext? = null,
)
@Serializable internal data class ReplySource(val message: Message, val newer: Int, val earlier: Int = 0) {
    val notice get() = when (newer) {
        0 -> null
        1 -> "1 newer message in this conversation"
        else -> "$newer newer messages in this conversation"
    }
}
/** Retain only the page boundary when moving past a group of cached messages. */
internal class ReplyCursor(val id: String, val at: Long) {
    fun precedes(message: Message): Boolean {
        if (at != message.at) return at > message.at
        // SQLite's binary UTF-8 order follows Unicode code points, unlike String.compareTo on the JVM.
        var i = 0
        while (i < id.length && i < message.id.length) {
            val a = id.codePointAt(i)
            val b = message.id.codePointAt(i)
            if (a != b) return a > b
            i += Character.charCount(a)
        }
        return id.length > message.id.length
    }
}
@Serializable internal class ReplyConversation(val messages: List<Message>, val more: Boolean) {
    val next get() = if (more) messages.last().let { ReplyCursor(it.id, it.at) } else null
}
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
    inbox("Inbox"), all("All mail"), unread("All unread"), starred("Starred"), snoozed("Snoozed"), sent("Sent"),
    archive("Done"), spam("Spam"), trash("Trash"),
    important("Important"), needsReply("Needs reply"), waiting("Waiting"), newsletters("Newsletters"),
    reminders("Follow-ups"),
}
/** Groups a person can choose for a thread. Null on the wire returns to the automatic choice. */
enum class Group(val title: String) {
    important("Important"), needsReply("Needs reply"), waiting("Waiting"), newsletters("Newsletters"), other("Other")
}
@Serializable data class Receipt(val receipt: String, val changed: Int, val changedKeys: List<ThreadKey>? = null) {
    // A full batch already has its keys. Only partial batches repeat them across the bridge.
    fun affected(requested: List<ThreadKey>) = changedKeys ?: requested
}
@Serializable data class Outbox(
    val accountId: String, val draftId: String, val subject: String, val due: Long, val state: String, val ticket: String,
    val threadId: String? = null, val doneAfterSend: Boolean = false, val toPreview: String? = null,
    val fromPreview: String? = null, val needsSignIn: Boolean = false,
    /** Present only while one ticket covers all the separate emails. */
    val separateCount: Int? = null,
) {
    init { require(separateCount == null || separateCount in 2..25 && threadId == null && !doneAfterSend) }
    val heldSeparate get() = separateCount != null && (state == "failed" || state == "uncertain")
    override fun toString() = "Outbox(<redacted>)"
}
@Serializable data class Changes(
    val version: Long, val keys: List<ThreadKey>, val reset: Boolean, val draftMarkersOnly: Boolean = false
) {
    fun affectsMessages(key: ThreadKey) = reset || (!draftMarkersOnly && key in keys)
}
@Serializable data class SyncResult(
    val more: Boolean, val changed: Int, val incomplete: Boolean = false, val limited: Boolean = false,
    /** Epoch seconds when the local read budget refills. Delivery can continue. */
    val resumeAt: Long? = null,
    /** Only loadMessage can identify the picture layout it just stored. */
    val readerImageVersion: String? = null,
    /** A folder read failed. A successful page with older mail left is only incomplete. */
    val partial: Boolean = false,
)
/** [failed] counts changes the provider refused. [retryAfter] is when the provider accepts requests again. */
@Serializable data class Status(
    val failed: Int, val localAI: Boolean, val retryAfter: Long? = null, val outgoingError: String? = null,
    val lostEdits: Int = 0, val addressChange: AddressChange? = null, val nextSendAt: Long? = null,
    /** Epoch seconds of the last completed mailbox sync, if recorded by the store. */
    val lastSyncedAt: Long? = null,
    /** The Inbox can be checked while older mail is still being imported. */
    val inboxCheckedAt: Long? = null,
    val historyPending: Boolean = false, val historyMessages: Long? = null,
    val historyChecked: Long? = null, val historyStalled: Boolean = false,
    val historyRetryAfter: Long? = null,
    /** Epoch seconds when the local Gmail history listing budget refills. */
    val historyResumeAt: Long? = null,
    /** Message count from the Gmail profile while a history listing is pending. */
    val historyTotal: Long? = null,
    /** The next retry checks the Outlook folder list. */
    val folderListPaused: Boolean = false,
)
@Serializable data class FollowUp(
    val draftId: String, val revision: String, val due: Long, val recipient: String? = null, val count: Int = 1,
) {
    override fun toString() = "FollowUp(<redacted>)"
}
@Serializable internal class FollowUpResult(val threadId: String, val state: String, val receipt: String? = null)

/** Only a visible draft list or conversation picker requests the excerpt. The message and files load on open. */
@Serializable data class DraftRow(
    val id: String, val accountId: String, val updated: Long, val subject: String, val to: String, val hasAttachments: Boolean,
    val preview: String? = null, val hasCc: Boolean = false, val hasBcc: Boolean = false, val revision: Long? = null,
    val ccPreview: String? = null, val bccPreview: String? = null,
) {
    override fun toString() = "DraftRow(<redacted>)"
}
@Serializable data class DraftPage(val rows: List<DraftRow>, val more: Boolean)
/** The first page on the wire, then all draft rows after pagination. */
@Serializable internal class MailboxOverview<D>(
    val drafts: D, val delivery: Map<String, DeliveryIssues>, val outbox: List<Outbox>,
)
/** Why the newest version of a draft is not at the provider: conflict, missing, rejected, unconfirmed or retrying. */
@Serializable data class DraftTrouble(val draftId: String, val state: String)
/** A send that may have been delivered. [replied] means that a recipient has answered it. */
@Serializable data class UncertainSend(
    val accountId: String, val draftId: String, val internetId: String, val replied: Boolean,
)
/** A version that was delivered although its draft was taken back. [unchanged] means the draft still says the same. */
@Serializable data class EarlierSend(val draftId: String, val sentAt: Long, val unchanged: Boolean)
@Serializable data class DeliveryIssues(
    val drafts: List<DraftTrouble>, val uncertain: List<UncertainSend>, val earlier: List<EarlierSend>,
)

/** A suggested message without the signature. The engine knows by [proposalId] which draft and thread it was made for. */
@Serializable data class Proposal(
    val proposalId: String, val message: String, val sourceIds: List<String>, val revision: Long, val expiresAt: Long,
    val warnings: List<DraftWarning> = emptyList(),
)
@Serializable data class DraftWarning(val kind: String, val text: String)
@Serializable internal data class Summary(val text: String, val sourceIds: List<String>, val facts: List<Fact>) {
    @Serializable data class Fact(val source: Source)
    @Serializable data class Source(val accountId: String, val threadId: String, val messageId: String, val revision: String)

    // The store can already have a newer thread than the reader that asked for the summary.
    fun matches(key: ThreadKey, messages: List<Message>): Boolean {
        if (text.isEmpty() != facts.isEmpty() || sourceIds.toSet() != facts.map { it.source.messageId }.toSet()) return false
        return facts.all { (source) ->
            val message = messages.singleOrNull { it.id == source.messageId }
            source.accountId == key.accountId && source.threadId == key.threadId &&
                message != null && !message.isUnsent && message.accountId == source.accountId && message.threadId == source.threadId &&
                message.revision == source.revision
        }
    }
}
/** One name and query, stored with every account it covers. */
data class SavedSearch(val name: String, val query: String, val accounts: Set<String>)

internal const val EMPTY_REPLY = "Write a reply or attach a file."

class MailError(val code: String) : Exception() {
    val description get() = when (code) {
        "invalid" -> "Check the addresses, dates and attachments."
        "deliveryChanged" -> "Delivery options changed. Review them before sending."
        "groupConfirmationRequired" -> "Review who can see the addresses before sending one group email."
        "separateTooLarge" -> "The separate emails exceed 128 MiB in total. Remove files or use fewer recipients."
        "emptyReply" -> EMPTY_REPLY
        "loadBeforeForward" -> "Load the full message before forwarding it."
        "search" -> "Search not understood. Write dates as 2026-12-31."
        "conflict" -> "Mail changed. Reopen the thread or draft."
        "draftConflict" -> "This draft was also changed on another device. Decide which version to keep, then send it."
        "uncertain", "ambiguous" -> "Delivery unconfirmed. Look in Outbox before trying again."
        "sending" -> "Too late to undo. This message is already being sent."
        "cancelled" -> "Canceled."
        "wrongAccount" -> "Account mismatch. Choose the receiving account."
        "otherAccount" -> "This sign-in belongs to a different account than the mailbox. Use the original account."
        "syncBusy" -> "Sync is in progress. Try again when it finishes."
        "addressChanged" -> "The mailbox address changed. Review it in Settings."
        "replyTargetChanged" -> "This conversation changed. Check the latest message."
        "chooseSender" -> "Choose the address to reply from."
        "senderUnavailable" -> "This From address is no longer available. Check the draft before sending."
        "offline" -> "Offline. Showing cached mail."
        "smtpLogin" -> "Sending paused. Sign in again to the outgoing server."
        "smtpUnavailable" -> "Outgoing server unavailable. Queued messages will retry."
        "unauthorized" -> "Sign-in expired. Sign in again to get new mail."
        "denied" -> "Access denied. Sign in again and allow mail access, or ask your administrator."
        "appPassword" -> "The mail server did not accept the saved app password. Enter a new one to get new mail."
        "serverLogin" -> "The mail server did not accept the user name or app password. Check them, or create a new app password."
        "serverDenied" -> "The mail server refused access, or its certificate is not valid. Check the server names, or ask your provider."
        "certificate" -> "The mail server’s certificate is not valid. Check the server names, or ask your provider."
        "servers" -> "Check the server names, ports and user names."
        "unreachable" -> "Cannot reach the mail servers. Check their names and ports, and your connection."
        "unsupported" -> "Spoke cannot use these servers. Google and Microsoft accounts need their own sign-in."
        "addressTaken" -> "This address already has an account in Spoke."
        "email" -> "Enter a complete email address."
        "suggestionsOff" -> "Suggestions are off for this account."
        "instruction" -> "Spoke cannot write that. Try “ask for an invoice”, “ask about timing” or “hold the quote through Friday”."
        "rateLimited" -> "Provider limit reached. Spoke will try again later."
        "tooManyLogins" -> "Too many sign-ins. Wait a few minutes, then try again."
        "signin" -> "Sign-in failed. Try again."
        "signinOffline" -> "Check your connection and try signing in again."
        "signinUnavailable" -> "Couldn’t open Google sign-in. Try again."
        "googleAccount" -> "Google couldn’t select an account. Try again or add one to this device."
        "playServicesInvalid" -> "Google sign-in needs a valid installation of Google Play services."
        "playServicesMissing" -> "Google sign-in requires Google Play services on this device."
        "playServicesDisabled" -> "Enable Google Play services in Settings, then try again."
        "playServicesOutdated" -> "Update Google Play services, then try again."
        "playServicesUpdating" -> "Google Play services is updating. Try again when it finishes."
        "unregistered" -> "Sign-in is not set up in this build."
        "unsent" -> "This account has mail or changes that have not reached the provider."
        "storage" -> "Cannot open local mail. Check device storage and unlock the device."
        "credentials" -> "Mailbox removed. Its saved sign-in is not cleared yet. Spoke will try again."
        "attachment" -> "Cannot open file. Choose a readable file."
        "attachmentLimit" -> "Files can total 24 MB per message. Remove one or choose a smaller file."
        "graphLimit" -> "Files can total 2 MB per message from a Microsoft account. Remove one or choose a smaller file."
        "memory" -> "Not enough memory for these files. Remove one and try again."
        "native" -> "A compatible mail engine is missing. Reinstall Spoke for this device."
        "unavailable" -> "No longer available. Refresh and try again."
        else -> "Operation failed. Try again."
    }
}
internal val Throwable.code get() = (this as? MailError)?.code ?: "internal"
internal fun Throwable.description() = (this as? MailError ?: MailError("internal")).description
