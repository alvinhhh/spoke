package org.spoke.mail

import androidx.compose.runtime.*
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable

@Serializable
internal data class InboxCounts(
    val inbox: Int, val important: Int, val needsReply: Int, val waiting: Int, val newsletters: Int,
    val incomplete: Boolean,
) {
    init { require(minOf(inbox, important, needsReply, waiting, newsletters) >= 0) }

    fun forFolder(folder: Folder): InboxCount? {
        val count = when (folder) {
            Folder.inbox -> inbox
            Folder.important -> important
            Folder.needsReply -> needsReply
            Folder.waiting -> waiting
            Folder.newsletters -> newsletters
            else -> return null
        }
        return if (count > 0) InboxCount(count, incomplete) else null
    }
}

internal data class InboxCount(val unread: Int, val incomplete: Boolean) {
    val description: String get() {
        val text = if (unread == 1) "1 unread conversation" else "$unread unread conversations"
        return if (incomplete) "$text, count incomplete" else text
    }

    fun label(rail: Boolean) = when {
        rail && unread > 99 -> "99+"
        unread > 999 -> "999+"
        else -> unread.toString()
    } + if (incomplete) "*" else ""
}

internal data class InboxCountKey(val accountId: String?, val accounts: List<String>, val version: Long)

/** The sheet and sidebar can be visible together. Share their read within one mailbox. */
internal class InboxCountStore(private val read: suspend (String?) -> InboxCounts) {
    // Keep the last delivered version while navigation temporarily clears the list.
    var version by mutableStateOf<Long?>(null)
    private val mutex = Mutex()
    private var cached: Pair<InboxCountKey, InboxCounts>? = null

    suspend fun load(key: InboxCountKey): InboxCounts? = mutex.withLock {
        currentCoroutineContext().ensureActive()
        if (key.version != version) return null
        cached?.takeIf { it.first == key }?.let { return it.second }
        val counts = try { read(key.accountId) } catch (_: MailError) { return null }
        currentCoroutineContext().ensureActive()
        if (key.version != version) return null
        cached = key to counts
        counts
    }
}

@Composable internal fun visibleInboxCounts(vm: Mailbox): InboxCounts? {
    if (!vm.visible || vm.accounts.isEmpty()) return null
    val store = vm.inboxCounts
    val version = store.version ?: return null
    val request = InboxCountKey(vm.folderAccount, vm.accounts.map { it.id }, version)
    // produceState alone would retain the previous account's result until the new read finishes.
    return key(store, request) {
        produceState<InboxCounts?>(null) { value = store.load(request) }.value
    }
}
