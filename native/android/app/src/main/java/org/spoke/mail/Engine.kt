package org.spoke.mail

import androidx.compose.runtime.snapshots.Snapshot
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

private val excerptBreaks = Regex("""[\p{Z}\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]+""")
private const val DRAFT_PAGE_SIZE = 200

internal fun Message.canLoad(account: Account) =
    !account.sample && accountId == account.id && accountId.isNotBlank() && threadId.isNotBlank() && id.isNotBlank() &&
        folder.isNotBlank() && !isUnsent &&
        ("spoke:body-unavailable" in labels || needsImageRefresh() || wantsReaderHtml()) &&
        (revision.isNotBlank() || account.provider.standard && revision.isEmpty())

/** Enforce the wire limit in Unicode scalars, even for a malformed response. */
private fun draftExcerpt(text: String, limit: Int = 160): String? {
    if (text.length > 2 * limit || text.codePointCount(0, text.length) > limit) return null
    return text.replace(excerptBreaks, " ").trim().ifEmpty { null }
}

private fun copyExcerpt(text: String) = draftExcerpt(text, if (text.endsWith('…')) 501 else 500)

@Serializable private class DraftCc(
    val accountId: String, val draftId: String, val revision: Long, val ccPreview: String,
)

// Keep the wire list intact until duplicate owners have been checked.
@Serializable private class SavedSearchRow(val name: String, val query: String, val accountIds: List<String>)

/** Older engines return only the draft. Keep the fallback bounded even for a long message. */
internal fun ReplyStart.savedPreview(): String? {
    val text = replyContext?.preview ?: draft.body
    val end = text.offsetByCodePoints(0, minOf(160, text.codePointCount(0, minOf(text.length, 320))))
    return draftExcerpt(text.substring(0, end))
}

/** Only a previously registered server mailbox needs a receipt to resume sync. */
@Serializable internal class Enrollment(val account: Account, val receipt: String? = null)

internal interface Bridge {
    fun open(directory: String, key: String): Long
    fun call(handle: Long, requestId: Long, json: String): String
    fun cancel(handle: Long, requestId: Long)
    fun close(handle: Long)
}

internal object Native : Bridge {
    init {
        System.loadLibrary("spoke")
        val expected = when (BuildConfig.BUILD_TYPE) {
            "benchmark" -> "spoke.v1.benchmark"
            "probe" -> "spoke.v1.callback"
            else -> "spoke.v1.mail"
        }
        if (buildKind() != expected) throw UnsatisfiedLinkError("Unexpected Spoke engine")
    }
    private external fun buildKind(): String?
    external fun updates(request: String): String?
    external override fun open(directory: String, key: String): Long
    external fun openConnected(directory: String, key: String): Long
    external override fun call(handle: Long, requestId: Long, json: String): String
    external override fun cancel(handle: Long, requestId: Long)
    external override fun close(handle: Long)
}

internal class Engine internal constructor(
    private val bridge: Bridge, private val handle: Long, private val io: CoroutineDispatcher = Dispatchers.IO,
    endpointKeys: Shelf? = null, deviceRuntime: DeviceRuntime? = null,
) {
    companion object {
        suspend fun open(directory: File, key: String, endpointKeys: Shelf? = null, deviceRuntime: DeviceRuntime? = null) = withContext(Dispatchers.IO) {
            try {
                directory.mkdirs()
                val handle = Native.openConnected(directory.absolutePath, key)
                if (handle == 0L) throw MailError("storage")
                Engine(Native, handle, endpointKeys = endpointKeys, deviceRuntime = deviceRuntime)
            } catch (_: LinkageError) { throw MailError("native") }
        }
    }

    private val codec = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
    private val deliveryCodec = Json { encodeDefaults = true } // Include origin even when it is null.
    private val sequence = AtomicLong()
    private val closing = AtomicBoolean()
    private val lifetime = ReentrantReadWriteLock()
    private val edits = Mutex()
    private val refresh = Mutex()
    private val refreshes = RefreshGate(refresh)
    private val readers = io.limitedParallelism(3)
    private val cancels = CoroutineScope(SupervisorJob() + io)
    /** Visible windows listen here. They sync this store themselves, so background work only asks them to do it now. */
    val windows = MutableSharedFlow<Unit>()
    /** Windows share the open store. Recreating one is not another cold launch. */
    private val launchRefresh = AtomicBoolean(true)
    fun claimLaunchRefresh() = launchRefresh.getAndSet(false)
    /** A send edit finished after its window closed. A replacement may have read the old ticket. */
    val outboxEdited = MutableSharedFlow<String>()
    val deliveryWakes = DeliveryWakes(this)

    suspend fun close() = withContext(NonCancellable + io) {
        if (closing.compareAndSet(false, true)) {
            lifetime.write { bridge.close(handle) }
            cancels.cancel()
        }
    }

    private fun checkOpen() { if (closing.get()) throw CancellationException() }

    // Cancellation can arrive while a worker is blocked in JNI. close waits for both
    // that call and any concurrent cancellation that already acquired a read lock.
    private suspend fun invoke(payload: String, eligible: (() -> Boolean)? = null): JsonElement = suspendCancellableCoroutine { cont ->
        val id = sequence.incrementAndGet()
        cont.invokeOnCancellation {
            cancels.launch {
                lifetime.read { if (!closing.get()) bridge.cancel(handle, id) }
            }
        }
        try {
            val response = lifetime.read {
                checkOpen()
                if (eligible?.invoke() == false) throw MailError("conflict")
                if (!cont.isActive) return@read null
                bridge.call(handle, id, payload)
            } ?: return@suspendCancellableCoroutine
            checkOpen()
            val result = codec.parseToJsonElement(response).jsonObject
            if (result["ok"]?.jsonPrimitive?.boolean != true) {
                throw MailError(result["error"]?.jsonPrimitive?.content ?: "internal")
            }
            cont.resume(result.getValue("data"))
        } catch (e: Exception) {
            cont.resumeWithException(if (e is MailError || e is CancellationException) e else MailError("internal"))
        } catch (_: LinkageError) { cont.resumeWithException(MailError("native")) }
    }

    private suspend inline fun <reified T> request(
        op: String, lane: Mutex? = null, noinline eligible: (() -> Boolean)? = null, syncAccount: String? = null,
        crossinline fields: JsonObjectBuilder.() -> Unit = {},
    ): T {
        val execute: suspend () -> T = {
            withContext(if (lane == null) readers else io) {
                checkOpen()
                // A draft carries its files. One failed allocation must not take the app down with it.
                try {
                    val data = invoke(buildJsonObject { put("op", op); fields() }.toString(), eligible)
                    checkOpen()
                    if (T::class == Unit::class) Unit as T else codec.decodeFromJsonElement<T>(data).also { result ->
                        if (result is Draft) readDraftHistory(op, result, data.jsonObject)
                    }
                } catch (_: OutOfMemoryError) { throw MailError("memory") }
                catch (_: IllegalArgumentException) { throw MailError("internal") }
            }
        }
        return when (lane) {
            null -> execute()
            refresh -> refreshes.withLock(syncAccount, execute)
            else -> lane.withLock { execute() }
        }
    }

    /** Copies can still require group review, but never count as new compositions. */
    private fun readDraftHistory(op: String, draft: Draft, data: JsonObject) {
        when (op) {
            "compose", "save", "openDraft", "cancelSend", "keepLocal", "abandon" ->
                draft.newComposition = draft.threadId == null && data["newComposition"] == JsonPrimitive(true)
            "copyFromPrimary", "recoverDraft" -> Unit
            else -> return
        }
        draft.wasSeparate = data["wasSeparate"] == JsonPrimitive(true)
    }

    private fun JsonObjectBuilder.account(id: String?) { if (id != null) put("accountId", id) }
    private fun JsonObjectBuilder.thread(key: ThreadKey) { account(key.accountId); put("threadId", key.threadId) }
    private fun JsonObjectBuilder.draft(id: String, draftId: String) { account(id); put("draftId", draftId) }
    suspend fun accounts() = request<List<Account>>("accounts")
    suspend fun accountsForStore(sample: Boolean) = accounts().also { owners ->
        if (owners.any { it.sample != sample }) throw MailError("wrongAccount")
    }
    /** Instrumentation seeds its own temporary store. */
    @androidx.annotation.VisibleForTesting(otherwise = androidx.annotation.VisibleForTesting.NONE)
    suspend fun sample() = request<List<Account>>("sample", edits)
    suspend fun inboxCounts(accountId: String? = null) = request<InboxCounts>("inboxCounts") { account(accountId) }
    suspend fun list(accountId: String? = null, view: Folder = Folder.inbox, query: String = "",
                     limit: Int = 50, offset: Int = 0, unreadInbox: Boolean = false) = request<Page>("list") {
        account(accountId)
        put("view", if (unreadInbox) "unreadInbox" else if (view == Folder.reminders) "followUps" else view.name)
        put("query", query)
        put("limit", limit); put("offset", offset)
    }.also { page ->
        if (accountId != null && page.rows.any { it.accountId != accountId }) throw MailError("wrongAccount")
    }
    private fun List<Message>.checkedThread(key: ThreadKey): List<Message> {
        if (any { it.accountId != key.accountId || it.threadId != key.threadId }) throw MailError("wrongAccount")
        return this
    }
    suspend fun thread(key: ThreadKey) = request<List<Message>>("thread") { thread(key) }.checkedThread(key)
    suspend fun contactMessages(source: ThreadKey, threadId: String, email: String) = request<List<Message>>("contactMessages") {
        account(source.accountId)
        put("sourceThreadId", source.threadId)
        put("threadId", threadId)
        put("email", email)
    }.checkedThread(ThreadKey(source.accountId, threadId))
    suspend fun imageSettings(accountId: String) = request<ImageSettings>("readerImages") {
        account(accountId); put("action", "status")
    }
    /** The engine decides from the stored message, including its folder and the sites its images use. */
    suspend fun imagePolicy(message: Message) = request<ImagePolicy>("readerImages") {
        val pictures = message.pictures ?: throw MailError("conflict")
        if (pictures.version.isBlank()) throw MailError("conflict")
        account(message.accountId); put("action", "policy")
        put("messageId", message.id); put("version", pictures.version)
    }
    suspend fun setMailboxImages(accountId: String, always: Boolean) = request<ImageSettings>("readerImages", edits) {
        account(accountId); put("action", "setMailbox"); put("always", always)
    }
    suspend fun setFormatted(accountId: String, formatted: Boolean) = request<ImageSettings>("readerImages", edits) {
        account(accountId); put("action", "setFormatted"); put("formatted", formatted)
    }
    suspend fun setFormattedSender(accountId: String, sender: String, allowed: Boolean) = request<ImageSettings>("readerImages", edits) {
        account(accountId); put("action", "setFormattedSender"); put("sender", sender); put("allowed", allowed)
    }
    suspend fun allowImageSender(message: Message) = request<ImageSettings>("readerImages", edits) {
        val pictures = message.pictures ?: throw MailError("conflict")
        if (pictures.sender.isNullOrBlank() || pictures.version.isBlank()) throw MailError("conflict")
        account(message.accountId); put("action", "allowSender")
        put("messageId", message.id); put("version", pictures.version)
    }
    suspend fun removeImageSender(accountId: String, sender: String) = request<ImageSettings>("readerImages", edits) {
        account(accountId); put("action", "removeSender"); put("sender", sender)
    }
    suspend fun readerImage(message: Message, index: Int, once: Boolean, eligible: (() -> Boolean)? = null) =
        request<ImageData>("readerImages", eligible = eligible) {
            val pictures = message.pictures ?: throw MailError("conflict")
            val item = pictures.items.getOrNull(index) ?: throw MailError("conflict")
            if (pictures.version.isBlank() || once && !item.remote) throw MailError("conflict")
            account(message.accountId); put("action", "load")
            put("messageId", message.id); put("version", pictures.version)
            put("index", index); put("once", once)
        }

    private fun JsonObjectBuilder.file(message: Message, index: Int, info: AttachmentInfo) {
        account(message.accountId); put("messageId", message.id); put("index", index); put("fileVersion", info.version)
    }
    suspend fun attachment(message: Message, index: Int): Attachment {
        val info = message.fileAt(index) ?: throw MailError("conflict")
        return request<Attachment>("attachment") { file(message, index, info) }
    }
    suspend fun previewAttachment(message: Message, index: Int): AttachmentPreview {
        val info = message.fileAt(index)?.takeIf { it.canPreviewText } ?: throw MailError("conflict")
        return request<AttachmentPreview>("previewAttachment") { file(message, index, info) }
    }
    suspend fun mutate(keys: List<ThreadKey>, action: Mutation) = request<Receipt>("mutate", edits) {
        put("keys", codec.encodeToJsonElement(keys)); put("action", codec.encodeToJsonElement(action))
    }
    suspend fun markViewedRead(key: ThreadKey, messages: List<Message>) = request<Receipt>("markViewedRead", edits) {
        thread(key)
        versions(messages)
    }
    private fun JsonObjectBuilder.versions(messages: List<Message>, includeContent: Boolean = false) {
        putJsonArray("messages") {
            for (message in messages) addJsonObject {
                put("id", message.id)
                put("revision", message.revision)
                if (includeContent) message.contentVersion?.let { put("contentVersion", it) }
                if ("spoke:body-unavailable" in message.labels) put("bodyMissing", true)
            }
        }
    }
    suspend fun snooze(keys: List<ThreadKey>, until: Long) = request<Receipt>("snooze", edits) {
        put("keys", codec.encodeToJsonElement(keys)); put("until", until)
    }
    suspend fun undo(receipt: String) = request<Unit>("undo", edits) { put("receipt", receipt) }
    suspend fun snippets(accountId: String, command: SnippetCommand) =
        request<List<Snippet>>("snippets", if (command is SnippetCommand.List) null else edits) {
            account(accountId)
            command.write(this, accountId)
        }.also { rows ->
            if (rows.any { it.accountId != accountId }) throw MailError("wrongAccount")
        }

    private fun JsonObjectBuilder.expected(source: ComposeSource?) {
        if (source != null) put("expectedSource", codec.encodeToJsonElement(source))
    }
    suspend fun compose(id: String, mode: Mode, threadId: String? = null, sender: String? = null,
                        source: ComposeSource? = null) = request<Draft>("compose", edits) {
        account(id); if (threadId != null) put("threadId", threadId); put("mode", mode.name)
        if (sender != null) put("sender", sender)
        expected(source)
    }.also {
        if (it.accountId != id || (mode in listOf(Mode.reply, Mode.replyAll) && it.threadId != threadId)) throw MailError("wrongAccount")
        if (mode != Mode.new && it.newComposition) throw MailError("internal")
        if (it.id.isBlank() || it.revision != 0L) throw MailError("internal")
    }
    suspend fun beginReply(key: ThreadKey, mode: Mode, sender: String? = null, source: ComposeSource? = null): ReplyStart {
        require(mode == Mode.reply || mode == Mode.replyAll)
        return request<ReplyStart>("beginReply", edits) {
            thread(key); put("mode", mode.name)
            if (sender != null) put("sender", sender)
            expected(source)
        }.also {
            if (it.draft.key != key) throw MailError("wrongAccount")
            if (it.draft.id.isBlank() || it.draft.revision < 0 || !it.resumed && it.draft.revision != 0L) throw MailError("internal")
            if (it.recipientsChanged && !it.resumed || it.otherReply != null && it.resumed) throw MailError("internal")
        }
    }
    suspend fun replySource(key: ThreadKey, draftId: String) = request<ReplySource>("replySource") {
        thread(key); put("draftId", draftId)
    }.also {
        if (it.message.accountId != key.accountId || it.message.threadId != key.threadId) throw MailError("wrongAccount")
        if (!it.message.reviewable || it.newer < 0 || it.earlier < 0) throw MailError("internal")
    }
    suspend fun replyConversation(key: ThreadKey, draftId: String, before: ReplyCursor? = null) =
        request<ReplyConversation>("replyConversation") {
            thread(key); put("draftId", draftId)
            if (before != null) put("messageId", before.id)
        }.also { page ->
            if (page.messages.isEmpty()) throw MailError("unavailable")
            if (page.messages.size > 8) throw MailError("internal")
            val seen = mutableSetOf<String>()
            var previous = before
            for (message in page.messages) {
                if (message.accountId != key.accountId || message.threadId != key.threadId) throw MailError("wrongAccount")
                if (!message.reviewable || !seen.add(message.id)) throw MailError("internal")
                if (message.id == before?.id || previous?.precedes(message) == false) throw MailError("conflict")
                previous = ReplyCursor(message.id, message.at)
            }
        }
    suspend fun senderOptions(mailbox: Account, draftId: String? = null): SenderOptions {
        if (!mailbox.usesGmailSenders) return SenderOptions(mailbox.id, mailbox.email,
            if (mailbox.sample) mailbox.addresses else listOf(mailbox.email))
        return request<SenderOptions>("senderOptions") {
            account(mailbox.id)
            if (draftId != null) put("draftId", draftId)
        }.also { options ->
            if (options.accountId != mailbox.id || !options.email.equals(mailbox.email, true) ||
                !options.addresses.firstOrNull().equals(mailbox.email, true)) throw MailError("wrongAccount")
            val all = options.addresses + listOfNotNull(options.previousSender)
            if (draftId == null && options.previousSender != null || options.addresses.size > 256 ||
                all.any { '<' in it || it.length > 254 || !validRecipient(it) } || all.distinctBy { it.lowercase() }.size != all.size)
                throw MailError("internal")
        }
    }
    /** The address this draft is sent from, which can be an alias. */
    suspend fun identity(draft: Draft) = request<String>("identity") {
        account(draft.accountId); put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
    }
    /** The old sender and revision must still match. The original stays in Drafts. */
    suspend fun copyFromPrimary(original: Draft, sender: String) = request<Draft>("copyFromPrimary", edits) {
        draft(original.accountId, original.id); put("sender", sender); expected(original.revision)
    }.also { copy ->
        if (copy.accountId != original.accountId || copy.threadId != original.threadId) throw MailError("wrongAccount")
        if (copy.id.isBlank() || copy.id == original.id ||
            copy != original.copy(id = copy.id, sendAt = null, remindAt = null, revision = 1)) throw MailError("internal")
    }
    private fun JsonObjectBuilder.expected(revision: Long?) {
        if (revision != null) put("expectedRevision", revision)
    }
    suspend fun save(draft: Draft, expectedRevision: Long? = null) = request<Draft>("save", edits) {
        expected(expectedRevision)
        put("draft", codec.encodeToJsonElement(draft))
    }.also {
        if (it.id != draft.id || it.accountId != draft.accountId || it.threadId != draft.threadId)
            throw MailError("wrongAccount")
        if (it.revision != draft.revision) throw MailError("conflict")
    }
    /** Only explicit discard Undo may restore a retired reply's parent, even without delivery options. */
    suspend fun recoverDraft(
        draft: Draft, sender: String, recoveryId: String? = null, restoreDelivery: TrackingSettings? = null,
        undoDiscard: Boolean = false,
    ) = request<Draft>("recoverDraft", edits) {
        put("draft", codec.encodeToJsonElement(draft)); put("sender", sender)
        if (recoveryId != null) put("recoveryId", recoveryId)
        if (undoDiscard) {
            if (recoveryId.isNullOrBlank()) throw MailError("invalid")
            put("undoDiscard", true)
        }
        if (restoreDelivery != null) {
            if (restoreDelivery.accountId != draft.accountId) throw MailError("wrongAccount")
            if (recoveryId.isNullOrBlank()) throw MailError("invalid")
            put("restoreDelivery", deliveryCodec.encodeToJsonElement(restoreDelivery))
        }
    }.also {
        if (it.accountId != draft.accountId || it.threadId != null && it.threadId != draft.threadId) throw MailError("wrongAccount")
        if (it.id.isBlank() || it.id == draft.id || it != draft.copy(id = it.id, threadId = it.threadId,
                sendAt = null, remindAt = null, revision = 1)) throw MailError("internal")
    }
    /** Only the draft list follows the view filter. Delivery warnings cover every account. */
    suspend fun mailboxOverview(draftAccountId: String? = null, includePreview: Boolean = false): MailboxOverview<List<DraftRow>> {
        val overview = request<MailboxOverview<DraftPage>>("mailboxOverview") {
            if (draftAccountId != null) put("draftAccountId", draftAccountId)
            put("includePreview", includePreview)
            put("limit", DRAFT_PAGE_SIZE)
        }
        if (overview.delivery.any { (id, issues) -> issues.uncertain.any { it.accountId != id } })
            throw MailError("wrongAccount")
        val rows = draftRows(draftAccountId, includePreview, overview.drafts)
        return MailboxOverview(rows, overview.delivery, overview.outbox)
    }
    /** Every draft that is not waiting to be sent, newest first. */
    suspend fun draftRows(accountId: String? = null, includePreview: Boolean = false) =
        draftRows(accountId, includePreview, null)

    private suspend fun draftRows(accountId: String?, includePreview: Boolean, firstPage: DraftPage?): List<DraftRow> {
        val rows = mutableListOf<DraftRow>()
        do {
            val page = if (firstPage != null && rows.isEmpty()) firstPage else request<DraftPage>("draftRows") {
                account(accountId); put("limit", DRAFT_PAGE_SIZE); put("offset", rows.size)
                if (includePreview) put("includePreview", true)
            }
            for (row in page.rows) {
                if (accountId != null && row.accountId != accountId) throw MailError("wrongAccount")
                val preview = if (includePreview) row.preview?.let(::draftExcerpt) else null
                rows += if (preview == row.preview && row.ccPreview == null && row.bccPreview == null) row
                    else row.copy(preview = preview, ccPreview = null, bccPreview = null)
            }
        } while (page.more && page.rows.isNotEmpty() && rows.size <= 10_000)
        return rows.distinctBy { it.accountId to it.id }
    }
    private suspend fun stored(op: String, id: String, draftId: String, lane: Mutex? = null, fields: JsonObjectBuilder.() -> Unit = {}) =
        request<Draft>(op, lane) { draft(id, draftId); fields() }.also {
            if (it.accountId != id || it.id != draftId) throw MailError("wrongAccount")
        }
    suspend fun openDraft(id: String, draftId: String) = stored("openDraft", id, draftId)
    suspend fun draftCc(row: DraftRow): String {
        val revision = row.revision ?: throw MailError("conflict")
        if (!row.hasCc || row.accountId.isBlank() || row.id.isBlank() || revision < 0) throw MailError("conflict")
        val result = request<DraftCc>("draftCc") {
            draft(row.accountId, row.id); expected(revision)
        }
        if (result.accountId != row.accountId || result.draftId != row.id) throw MailError("wrongAccount")
        if (result.revision != revision) throw MailError("conflict")
        return copyExcerpt(result.ccPreview) ?: throw MailError("internal")
    }
    suspend fun threadDraftRows(key: ThreadKey, limit: Int = 2, offset: Int = 0, includePreview: Boolean = false): DraftPage {
        require(limit in 1..200 && offset in 0..10_000)
        val page = request<DraftPage>("threadDraftRows") {
            thread(key); put("limit", limit); put("offset", offset); put("includePreview", includePreview)
        }
        if (page.rows.any { it.accountId != key.accountId }) throw MailError("wrongAccount")
        if (page.rows.size > limit || page.more && page.rows.isEmpty() ||
            page.rows.distinctBy { it.id }.size != page.rows.size) throw MailError("conflict")
        return page.copy(rows = page.rows.map { row ->
            if (row.id.isBlank() || row.revision == null || row.revision < 0) throw MailError("conflict")
            fun copies(value: String?) = if (includePreview) value?.let(::copyExcerpt) else null
            row.copy(preview = if (includePreview) row.preview?.let(::draftExcerpt) else null,
                ccPreview = copies(row.ccPreview), bccPreview = copies(row.bccPreview))
        })
    }
    suspend fun openThreadDraft(key: ThreadKey, row: DraftRow, requireSingle: Boolean): ReplyStart {
        if (row.accountId != key.accountId) throw MailError("wrongAccount")
        val revision = row.revision ?: throw MailError("conflict")
        if (row.id.isBlank() || revision < 0) throw MailError("conflict")
        return request<ReplyStart>("openThreadDraft") {
            thread(key); put("draftId", row.id); expected(revision); put("requireSingle", requireSingle)
        }.also {
            if (it.draft.key != key || it.draft.id != row.id) throw MailError("wrongAccount")
            if (!it.resumed || it.otherReply != null || it.draft.revision != revision ||
                it.replyContext?.sender?.isBlank() == true ||
                it.replyContext?.parentVerified == false && !it.recipientsChanged) throw MailError("conflict")
        }
    }
    /** Uploads this version as an additional draft and leaves the other device's version alone. */
    suspend fun keepLocal(id: String, draftId: String) = stored("keepLocal", id, draftId, edits)
    suspend fun retryDraft(id: String, draftId: String) = request<Unit>("retryDraft", edits) { draft(id, draftId) }
    suspend fun discard(id: String, draftId: String, expectedRevision: Long? = null) = request<Unit>("discard", edits) {
        draft(id, draftId); expected(expectedRevision)
    }
    suspend fun deliveryIssues(id: String) = request<DeliveryIssues>("deliveryIssues") { account(id) }
    suspend fun queue(draft: Draft, sender: String, expectedRevision: Long? = null,
                      acknowledgeMissing: Boolean = false, andDone: Boolean = false,
                      undoSend: UndoSend = UndoSend.Ten, separate: SeparateSend? = null, acknowledgeGroup: Boolean = false): Outbox {
        if (acknowledgeGroup && (separate != null || expectedRevision != draft.revision)) throw MailError("invalid")
        val op = when {
            separate != null -> {
                if (andDone || separate.sender != sender || draft.accountId != separate.delivery.accountId ||
                    draft.separateRecipients() != separate.recipients) throw MailError("invalid")
                "queueSeparately"
            }
            andDone -> "queueAndDone"
            else -> "queue"
        }
        return request<Outbox>(op, edits) {
            expected(expectedRevision)
            if (draft.sendAt == null && undoSend != UndoSend.Ten) put("undoSeconds", undoSend.seconds)
            if (acknowledgeMissing) put("acknowledgeMissing", true)
            if (acknowledgeGroup) put("acknowledgeGroup", true)
            put("sender", sender)
            put("draft", codec.encodeToJsonElement(draft))
            if (separate != null) {
                put("recipientCount", separate.recipients.size)
                val delivery = separate.delivery
                putJsonObject("delivery") {
                    put("origin", delivery.origin)
                    put("pixel", delivery.pixel)
                    put("receipt", delivery.receipt)
                    put("spokeFooter", delivery.spokeFooter)
                }
            }
        }.also {
            if (it.accountId != draft.accountId || it.draftId != draft.id) throw MailError("wrongAccount")
            if (it.separateCount != separate?.recipients?.size) throw MailError("internal")
        }
    }
    suspend fun deliverySchedule() = request<Map<String, Long>>("deliverySchedule")
    suspend fun outbox(id: String? = null) = request<List<Outbox>>("outbox") { account(id) }.also { items ->
        if (id != null && items.any { it.accountId != id }) throw MailError("wrongAccount")
    }
    suspend fun cancelSend(item: Outbox) = stored("cancelSend", item.accountId, item.draftId, edits) {
        if (item.ticket.isBlank()) throw MailError("conflict")
        put("ticket", item.ticket)
    }
    /** Moves a queued message to [until]. It stays queued, and [item]'s ticket stops working. */
    suspend fun rescheduleSend(item: Outbox, until: Long): Outbox {
        if (item.ticket.isBlank()) throw MailError("conflict")
        return request<Outbox>("rescheduleSend", edits) {
            draft(item.accountId, item.draftId); put("ticket", item.ticket); put("until", until)
        }.also {
            if (it.accountId != item.accountId || it.draftId != item.draftId) throw MailError("wrongAccount")
            if (it.state != "queued" || it.due != until || it.ticket.isBlank() || it.ticket == item.ticket ||
                it.threadId != item.threadId || it.doneAfterSend != item.doneAfterSend || it.separateCount != item.separateCount)
                throw MailError("internal")
        }
    }
    /** Only after a person was told that [send] may have been delivered and still wants to edit it. */
    suspend fun abandon(send: UncertainSend) = stored("abandon", send.accountId, send.draftId, edits) {
        put("internetId", send.internetId); put("confirmed", true)
    }
    suspend fun tick() = request<Unit>("tick", refresh)
    /** Background cache pruning must not reserve both refresh slots behind a slow download. */
    suspend fun tickIfIdle() {
        refreshes.ifIdle { request<Unit>("tick") }
    }
    suspend fun changes(since: Long) = request<Changes>("changes") { put("since", since) }
    // A peer may take minutes to approve a request. Leave readers and the
    // edit queue available, including for a cancellation from the same window.
    private val peers = io.limitedParallelism(4)
    val pairing = Pairing(::accounts) { fields ->
        withContext(peers) {
            checkOpen()
            try { invoke(fields.toString()).also { checkOpen() } }
            catch (_: OutOfMemoryError) { throw MailError("memory") }
        }
    }

    val device = deviceRuntime?.let { DevicePermissions(this, it) }
    // The endpoint vault is separate from mailbox sign-in credentials.
    val endpoints = endpointKeys?.let { Endpoints(this, it, io) }
    suspend fun deviceModel(id: String, action: String, fields: JsonObjectBuilder.() -> Unit) =
        request<JsonElement>("deviceModel", if (action == "consent") edits else null) {
            account(id); put("action", action); fields()
        }
    suspend fun endpoint(id: String, action: String, fields: JsonObjectBuilder.() -> Unit) =
        request<JsonElement>("endpoint") { account(id); put("action", action); fields() }
    val tracking = DeliveryTracking(this)
    suspend fun openActivity(accountId: String?, refresh: Boolean = false, statusOnly: Boolean = false) =
        request<OpenActivity>("openActivity", if (refresh && !statusOnly) this.refresh else null) {
            put("accountId", accountId?.let(::JsonPrimitive) ?: JsonNull)
            put("refresh", refresh); put("statusOnly", statusOnly)
        }.also { activity ->
            if (activity.accountId != accountId || accountId != null && activity.rows.any { it.accountId != accountId })
                throw MailError("wrongAccount")
        }
    suspend fun track(id: String, command: TrackingCommand) = request<JsonElement>("tracking", when (command) {
        is TrackingCommand.Status, is TrackingCommand.Events -> null
        is TrackingCommand.Choose -> edits
        // The engine refuses these while a mailbox syncs, so they wait for their turn.
        is TrackingCommand.Configure, is TrackingCommand.Refresh, is TrackingCommand.Revoke -> refresh
    }) { account(id); command.fields.forEach { (name, value) -> put(name, value) } }
    /** Local labels, sender cleanup and inbox history. */
    val organizer = Organizer(this, io)
    suspend fun organize(op: String, id: String, change: Boolean, fields: JsonObjectBuilder.() -> Unit) =
        request<JsonElement>(op, if (change) edits else null) { account(id); fields() }

    suspend fun remove(id: String, discardUnsent: Boolean) {
        suspend fun removeMailbox() = request<Unit>("remove", edits) {
            account(id); put("discardUnsent", discardUnsent)
        }
        try { endpoints?.remove(id, ::removeMailbox) ?: removeMailbox() }
        finally { device?.invalidate(id) }
    }
    suspend fun connect(provider: Provider, token: String, expectedId: String? = null) = request<Account>("connect", refresh) {
        put("provider", provider.name); put("token", token); if (expectedId != null) put("expectedId", expectedId)
    }.also {
        if (it.sample || it.provider != provider || (expectedId != null && expectedId != it.id)) throw MailError("wrongAccount")
        device?.invalidate(it.id)
    }
    suspend fun confirmAddress(expected: Account, change: AddressChange, now: () -> Long) = request<Account>("confirmAddress", refresh) {
        if (!change.matches(expected)) throw MailError("wrongAccount")
        if (change.expiresAt <= now()) throw MailError("conflict")
        account(change.accountId)
        put("previousAddress", change.previousAddress)
        put("newAddress", change.newAddress)
        put("challenge", change.challenge)
    }.also {
        if (it.sample || it.provider != expected.provider || it.id != expected.id || it.email != change.newAddress)
            throw MailError("wrongAccount")
        device?.invalidate(it.id)
    }
    suspend fun sync(id: String, token: String, inboxFirst: Boolean = false) = request<SyncResult>("sync", refresh, syncAccount = id) {
        account(id); put("token", token)
        if (inboxFirst) put("inboxFirst", true)
    }
    /** Several pages in one call, so that Outlook gets to the inbox among its folders. */
    suspend fun backgroundSync(id: String, token: String) = request<SyncResult>("backgroundSync", refresh, syncAccount = id) {
        account(id); put("token", token)
    }
    private fun JsonObjectBuilder.receiveFrom(mailbox: Account, credential: String) {
        if (mailbox.sample) throw MailError("wrongAccount")
        if (mailbox.provider.standard) ServerPasswords.validate(credential)
        account(mailbox.id)
        put(if (mailbox.provider.standard) "appPassword" else "token", credential)
    }
    /** Receive only. Never submit queued messages or pending mailbox edits. */
    suspend fun checkReplies(mailbox: Account, credential: String) = request<SyncResult>("checkReplies", refresh) {
        receiveFrom(mailbox, credential)
    }
    suspend fun loadMessage(mailbox: Account, message: Message, credential: String, needed: () -> Boolean = { true }) =
        request<SyncResult>("loadMessage", refresh, syncAccount = mailbox.id, eligible = {
            // A viewport or account can change while waiting for the engine's refresh lane.
            val snapshot = Snapshot.takeSnapshot()
            try { snapshot.enter { needed() } } finally { snapshot.dispose() }
        }) {
            if (!message.canLoad(mailbox)) throw MailError("conflict")
            receiveFrom(mailbox, credential)
            put("threadId", message.threadId)
            put("messageId", message.id)
            put("messageRevision", message.revision)
        }
    /** What this device knows about an address. Nothing is sent anywhere. */
    suspend fun mailSettings(email: String) = request<MailSettings>("mailSettings") { put("email", email) }
    private fun JsonObjectBuilder.appPassword(passwords: ServerPasswords) {
        val outgoing = passwords.outgoing
        if (outgoing == null) put("appPassword", passwords.incoming)
        else putJsonObject("appPassword") {
            put("incoming", passwords.incoming)
            put("outgoing", outgoing)
        }
    }
    suspend fun prepareStandard(settings: MailServerSettings, password: String, expectedId: String? = null) =
        prepareStandard(settings, ServerPasswords(password), expectedId)
    /** Verifies both servers without resuming an existing mailbox. */
    suspend fun prepareStandard(settings: MailServerSettings, passwords: ServerPasswords, expectedId: String? = null) = request<Enrollment>("prepareStandard", refresh) {
        put("settings", codec.encodeToJsonElement(settings)); appPassword(passwords)
        if (expectedId != null) put("expectedId", expectedId)
    }.also { result ->
        val account = result.account
        if (account.sample || account.provider != settings.provider || (expectedId != null && expectedId != account.id)) throw MailError("wrongAccount")
        if (result.receipt?.isBlank() == true) throw MailError("internal")
        device?.invalidate(account.id)
    }
    suspend fun resumeStandard(id: String, receipt: String) = request<Unit>("resumeStandard", refresh) {
        account(id); put("receipt", receipt)
    }
    suspend fun serverSettings(id: String) = request<MailServerSettings>("serverSettings") { account(id) }
    suspend fun syncStandard(id: String, password: String, background: Boolean) =
        syncStandard(id, ServerPasswords(password), background)
    /** Like [sync], or like [backgroundSync] with [background]. */
    suspend fun syncStandard(id: String, passwords: ServerPasswords, background: Boolean) = request<SyncResult>("syncStandard", refresh, syncAccount = id) {
        account(id); appPassword(passwords); put("background", background)
    }
    suspend fun remoteSearch(id: String, token: String, query: String) = request<SyncResult>("remoteSearch", refresh) {
        account(id); put("token", token); put("query", query)
    }
    /** Every window on this store must discard results when access is revoked. */
    val suggestionsDisabled = MutableSharedFlow<String>()
    suspend fun setLocalAI(id: String, enabled: Boolean) {
        suspend fun save() = request<Unit>("setLocalAI", edits) {
            account(id); put("enabled", enabled)
        }
        if (enabled) return save()
        // Closing Settings must not lose the revocation. The write may also outlive its reply.
        withContext(NonCancellable) {
            try { save() }
            catch (e: MailError) { if (status(id).localAI) throw e }
            suggestionsDisabled.emit(id)
        }
    }
    /** Files stay out of the request, because suggestions never read them. */
    suspend fun suggest(draft: Draft, instruction: String) = request<Proposal>("suggest", edits) {
        account(draft.accountId); if (draft.threadId != null) put("threadId", draft.threadId)
        put("instruction", instruction); put("hasAttachments", draft.attachments.isNotEmpty())
        put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
    }.also { if (it.revision != draft.revision) throw MailError("conflict") }
    /** Recheck edited text against this proposal's evidence without preparing another suggestion. */
    suspend fun suggestionWarnings(id: String, draft: Draft, text: String) = request<List<DraftWarning>>("suggestionWarnings") {
        account(draft.accountId); put("proposalId", id); put("editedBody", text)
        put("hasAttachments", draft.attachments.isNotEmpty())
        put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
    }

    /**
     * Replaces the message in [draft], stores the result and returns it. Pass the whole current draft, with its files.
     * The engine refuses if the recipients, the message or the thread changed after the suggestion was made.
     */
    suspend fun applySuggestion(proposalId: String, draft: Draft, editedBody: String? = null,
                                expectedRevision: Long? = null) = request<Draft>("applySuggestion", edits) {
        expected(expectedRevision)
        account(draft.accountId); put("proposalId", proposalId)
        put("draft", codec.encodeToJsonElement(draft))
        if (editedBody != null) put("editedBody", editedBody)
    }.also {
        if (it.id != draft.id || it.accountId != draft.accountId || it.threadId != draft.threadId)
            throw MailError("wrongAccount")
        if (it.revision <= draft.revision) throw MailError("conflict")
    }
    suspend fun cancelSuggestion(id: String, proposalId: String) = request<Unit>("cancelSuggestion", edits) {
        account(id); put("proposalId", proposalId)
    }
    suspend fun summary(key: ThreadKey, visible: List<Message>) = request<Summary>("summary") {
        thread(key)
        versions(visible.filterNot { it.isUnsent }, includeContent = true)
    }
    suspend fun status(id: String) = request<Status>("status") { account(id) }
    suspend fun dismissLostEdits(id: String) = request<Unit>("dismissLostEdits", edits) { account(id) }
    suspend fun retry(id: String) = request<Unit>("retry", edits) { account(id) }
    suspend fun classify(key: ThreadKey, group: Group?) = request<Unit>("classify", edits) {
        thread(key); if (group != null) put("category", group.name)
    }
    suspend fun savedSearches(owners: Set<String>): List<SavedSearch> {
        val seen = mutableSetOf<Pair<String, String>>()
        return request<List<SavedSearchRow>>("savedSearches").map { row ->
            if (row.name.isBlank() || row.query.isBlank()) throw MailError("internal")
            val ids = row.accountIds.toSet()
            // A non-singleton opens All accounts, so a partial or stale set must never reach the UI.
            if (ids.isEmpty() || ids.size != row.accountIds.size || ids.size > 1 && ids != owners ||
                ids.any { it.isBlank() || it !in owners || !seen.add(it to row.name) }) throw MailError("wrongAccount")
            SavedSearch(row.name, row.query, ids)
        }
    }
    suspend fun editSavedSearch(search: SavedSearch, remove: Boolean, eligible: (() -> Boolean)? = null) =
        request<Unit>("editSavedSearch", edits, eligible) {
            put("accountIds", codec.encodeToJsonElement(search.accounts))
            put("name", search.name); put("query", search.query); put("remove", remove)
        }

    /** Seed and inspect individual copies in storage and recovery tests. */
    @androidx.annotation.VisibleForTesting(otherwise = androidx.annotation.VisibleForTesting.NONE)
    suspend fun searches(id: String) = request<Map<String, String>>("searches") { account(id) }
    @androidx.annotation.VisibleForTesting(otherwise = androidx.annotation.VisibleForTesting.NONE)
    suspend fun saveSearch(id: String, name: String, query: String?) = request<Unit>("saveSearch", edits) {
        account(id); put("name", name); if (query != null) put("query", query)
    }
    suspend fun followUps(key: ThreadKey) = request<List<FollowUp>>("followUp") {
        put("action", "list"); thread(key)
    }
    suspend fun changeFollowUp(key: ThreadKey, item: FollowUp, due: Long?) = request<FollowUpResult>("followUp", edits) {
        put("action", if (due == null) "dismiss" else "reschedule"); thread(key)
        put("draftId", item.draftId); put("revision", item.revision)
        if (due != null) put("due", due)
    }
    suspend fun undoFollowUp(accountId: String, receipt: String) = request<FollowUpResult>("followUp", edits) {
        put("action", "undo"); account(accountId); put("receipt", receipt)
    }
    suspend fun alertList() = request<AlertList>("reminderAlerts") { put("action", "list") }
    suspend fun setAlerts(accountId: String, enabled: Boolean) = request<Unit>("reminderAlerts", edits) {
        put("action", "set"); account(accountId); put("enabled", enabled)
    }
    suspend fun acknowledgeAlert(accountId: String, id: String, revision: String) = request<Unit>("reminderAlerts", edits) {
        put("action", "acknowledge"); account(accountId); put("id", id); put("revision", revision)
    }
}
