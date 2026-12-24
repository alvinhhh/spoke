package org.spoke.mail

import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

internal interface Bridge {
    fun open(directory: String, key: String): Long
    fun call(handle: Long, requestId: Long, json: String): String
    fun cancel(handle: Long, requestId: Long)
    fun close(handle: Long)
}

internal object Native : Bridge {
    init { System.loadLibrary("spoke") }
    external override fun open(directory: String, key: String): Long
    external override fun call(handle: Long, requestId: Long, json: String): String
    external override fun cancel(handle: Long, requestId: Long)
    external override fun close(handle: Long)
}

internal class Engine internal constructor(
    private val bridge: Bridge, private val handle: Long, private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    companion object {
        suspend fun open(directory: File, key: String) = withContext(Dispatchers.IO) {
            try {
                directory.mkdirs()
                val handle = Native.open(directory.absolutePath, key)
                if (handle == 0L) throw MailError("storage")
                Engine(Native, handle)
            } catch (_: LinkageError) { throw MailError("native") }
        }
    }

    private val codec = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
    private val sequence = AtomicLong()
    private val closing = AtomicBoolean()
    private val lifetime = ReentrantReadWriteLock()
    private val edits = Mutex()
    private val refresh = Mutex()
    private val readers = io.limitedParallelism(3)
    private val cancels = CoroutineScope(SupervisorJob() + io)

    suspend fun close() = withContext(NonCancellable + io) {
        if (closing.compareAndSet(false, true)) {
            lifetime.write { bridge.close(handle) }
            cancels.cancel()
        }
    }

    private fun checkOpen() { if (closing.get()) throw CancellationException() }

    // Cancellation can arrive while a worker is blocked in JNI. close waits for both
    // that call and any concurrent cancellation that already acquired a read lock.
    private suspend fun invoke(payload: String): JsonElement = suspendCancellableCoroutine { cont ->
        val id = sequence.incrementAndGet()
        cont.invokeOnCancellation {
            cancels.launch {
                lifetime.read { if (!closing.get()) bridge.cancel(handle, id) }
            }
        }
        try {
            val response = lifetime.read {
                checkOpen()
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
        op: String, lane: Mutex? = null, crossinline fields: JsonObjectBuilder.() -> Unit = {},
    ): T {
        val execute: suspend () -> T = {
            withContext(if (lane == null) readers else io) {
                checkOpen()
                // A draft carries its files. One failed allocation must not take the app down with it.
                try {
                    val data = invoke(buildJsonObject { put("op", op); fields() }.toString())
                    checkOpen()
                    if (T::class == Unit::class) Unit as T else codec.decodeFromJsonElement<T>(data)
                } catch (_: OutOfMemoryError) { throw MailError("memory") }
                catch (_: IllegalArgumentException) { throw MailError("internal") }
            }
        }
        return if (lane == null) execute() else lane.withLock { execute() }
    }

    private fun JsonObjectBuilder.account(id: String?) { if (id != null) put("accountId", id) }
    private fun JsonObjectBuilder.thread(key: ThreadKey) { account(key.accountId); put("threadId", key.threadId) }
    suspend fun accounts() = request<List<Account>>("accounts")
    suspend fun sample() = request<List<Account>>("sample", edits)
    suspend fun list(accountId: String? = null, view: Folder = Folder.inbox, query: String = "",
                     limit: Int = 50, offset: Int = 0) = request<Page>("list") {
        account(accountId); put("view", view.name); put("query", query)
        put("limit", limit); put("offset", offset)
    }.also { page ->
        if (accountId != null && page.rows.any { it.accountId != accountId }) throw MailError("wrongAccount")
    }
    suspend fun thread(key: ThreadKey) = request<List<Message>>("thread") { thread(key) }.also { messages ->
        if (messages.any { it.accountId != key.accountId || it.threadId != key.threadId }) throw MailError("wrongAccount")
    }
    suspend fun attachment(id: String, messageId: String, index: Int) = request<Attachment>("attachment") {
        account(id); put("messageId", messageId); put("index", index)
    }
    suspend fun mutate(keys: List<ThreadKey>, action: Mutation) = request<Receipt>("mutate", edits) {
        put("keys", codec.encodeToJsonElement(keys)); put("action", codec.encodeToJsonElement(action))
    }
    suspend fun snooze(keys: List<ThreadKey>, until: Long) = request<Receipt>("snooze", edits) {
        put("keys", codec.encodeToJsonElement(keys)); put("until", until)
    }
    suspend fun undo(receipt: String) = request<Unit>("undo", edits) { put("receipt", receipt) }
    suspend fun compose(id: String, mode: Mode, threadId: String? = null, sender: String? = null) = request<Draft>("compose", edits) {
        account(id); if (threadId != null) put("threadId", threadId); put("mode", mode.name)
        if (sender != null) put("sender", sender)
    }.also { if (it.accountId != id || (mode in listOf(Mode.reply, Mode.replyAll) && it.threadId != threadId)) throw MailError("wrongAccount") }
    /** The address this draft is sent from, which can be an alias. */
    suspend fun identity(draft: Draft) = request<String>("identity") {
        account(draft.accountId); put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
    }
    suspend fun save(draft: Draft) = request<Draft>("save", edits) {
        put("draft", codec.encodeToJsonElement(draft))
    }.also {
        if (it.id != draft.id || it.accountId != draft.accountId || it.threadId != draft.threadId)
            throw MailError("wrongAccount")
        if (it.revision != draft.revision) throw MailError("conflict")
    }
    suspend fun drafts(id: String? = null) = request<List<Draft>>("drafts") { account(id) }.also { drafts ->
        if (id != null && drafts.any { it.accountId != id }) throw MailError("wrongAccount")
    }
    suspend fun discard(id: String, draftId: String) = request<Unit>("discard", edits) {
        account(id); put("draftId", draftId)
    }
    suspend fun queue(draft: Draft) = request<Outbox>("queue", edits) {
        put("draft", codec.encodeToJsonElement(draft))
    }.also {
        if (it.accountId != draft.accountId || it.draftId != draft.id) throw MailError("wrongAccount")
    }
    suspend fun outbox(id: String? = null) = request<List<Outbox>>("outbox") { account(id) }.also { items ->
        if (id != null && items.any { it.accountId != id }) throw MailError("wrongAccount")
    }
    suspend fun cancelSend(item: Outbox) = request<Draft>("cancelSend", edits) {
        account(item.accountId); put("draftId", item.draftId)
    }.also { if (it.accountId != item.accountId || it.id != item.draftId) throw MailError("wrongAccount") }
    suspend fun tick() = request<Unit>("tick", refresh)
    suspend fun changes(since: Long) = request<Changes>("changes") { put("since", since) }
    suspend fun remove(id: String, discardUnsent: Boolean) = request<Unit>("remove", edits) {
        account(id); put("discardUnsent", discardUnsent)
    }
    suspend fun connect(provider: Provider, token: String, expectedId: String? = null) = request<Account>("connect", refresh) {
        put("provider", provider.name); put("token", token); if (expectedId != null) put("expectedId", expectedId)
    }.also {
        if (it.sample || it.provider != provider || (expectedId != null && expectedId != it.id)) throw MailError("wrongAccount")
    }
    suspend fun sync(id: String, token: String) = request<SyncResult>("sync", refresh) {
        account(id); put("token", token)
    }
    suspend fun remoteSearch(id: String, token: String, query: String) = request<SyncResult>("remoteSearch", refresh) {
        account(id); put("token", token); put("query", query)
    }
    suspend fun setLocalAI(id: String, enabled: Boolean) = request<Unit>("setLocalAI", edits) {
        account(id); put("enabled", enabled)
    }
    /** File contents never leave the draft for a suggestion. */
    suspend fun suggest(draft: Draft, instruction: String) = request<Suggestion>("suggest") {
        account(draft.accountId); if (draft.threadId != null) put("threadId", draft.threadId)
        put("instruction", instruction)
        put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
    }.also { if (it.revision != draft.revision) throw MailError("conflict") }
    /** Pass the same [draft] that was given to [suggest]. The engine refuses if it or the thread changed. */
    suspend fun applySuggestion(proposalId: String, draft: Draft, editedBody: String? = null) = request<Draft>("applySuggestion", edits) {
        account(draft.accountId); put("proposalId", proposalId)
        put("draft", codec.encodeToJsonElement(draft.copy(attachments = emptyList())))
        if (editedBody != null) put("editedBody", editedBody)
    }.also {
        if (it.id != draft.id || it.accountId != draft.accountId || it.threadId != draft.threadId)
            throw MailError("wrongAccount")
        if (it.revision <= draft.revision) throw MailError("conflict")
    }
    suspend fun cancelSuggestion(id: String, proposalId: String) = request<Unit>("cancelSuggestion", edits) {
        account(id); put("proposalId", proposalId)
    }
    suspend fun summary(key: ThreadKey) = request<Suggestion>("summary") { thread(key) }
    suspend fun status(id: String) = request<Status>("status") { account(id) }
    suspend fun retry(id: String) = request<Unit>("retry", edits) { account(id) }
    suspend fun classify(key: ThreadKey, group: Group?) = request<Unit>("classify", edits) {
        thread(key); if (group != null) put("category", group.name)
    }
    suspend fun searches(id: String) = request<Map<String, String>>("searches") { account(id) }
    /** A null [query] deletes the search. */
    suspend fun saveSearch(id: String, name: String, query: String?) = request<Unit>("saveSearch", edits) {
        account(id); put("name", name); if (query != null) put("query", query)
    }
    suspend fun reminders(id: String) = request<List<Reminder>>("reminders") { account(id) }
    suspend fun dismiss(id: String, draftId: String) = request<Unit>("dismiss", edits) {
        account(id); put("draftId", draftId)
    }
}
