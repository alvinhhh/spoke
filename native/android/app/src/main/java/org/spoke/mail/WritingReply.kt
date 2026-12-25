package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A reply that was written before anyone asked. It can only become a draft in the account and thread of [key]. */
internal class PreparedReply(val key: ThreadKey, val review: Review) {
    var senders: List<String> = emptyList()
}

/** Writing help for one open store. [open] shows a draft that was just made. */
internal class Writing(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    private val account: (String) -> Account?, private val notify: (Notice) -> Unit, private val open: (Draft, String?) -> Unit,
) {
    val search = SearchDescription(engine, scope)

    /** The page for one mailbox in Settings, while it is open. */
    var page by mutableStateOf<WritingPreferences?>(null); private set
    fun show(account: Account) { page = WritingPreferences(engine, scope, account, notify) }
    fun back() { if (page?.back() == false) page = null }

    private var prepared by mutableStateOf<PreparedReply?>(null)
    fun reply(key: ThreadKey) = prepared?.takeIf { it.key == key }
    private fun remove(reply: PreparedReply) { if (prepared === reply) prepared = null }
    /** Whether a reply is on its way into a draft. */
    var using by mutableStateOf(false); private set
    /** A reply that could come from more than one of the person's addresses. */
    var asking by mutableStateOf<PreparedReply?>(null)

    /**
     * Keeps a reply ready for the thread on screen, until this is cancelled. [thread] is what the screen shows of it.
     * A refusal stays silent, because nobody asked for a reply.
     */
    suspend fun prepare(key: ThreadKey, thread: List<Message>) {
        if (thread.isEmpty() || thread.any { ThreadKey(it.accountId, it.threadId) != key }) return
        while (true) {
            val proposal = try { engine.prepareReply(key) } catch (_: MailError) { return }
            val remaining = proposal.expiresAt - host.now()
            if (remaining <= 0) return
            val reply = PreparedReply(key, Review(proposal, Draft("", key.accountId, key.threadId), thread))
            prepared = reply
            try {
                delay(remaining * 1000)
                if (prepared !== reply) return
            } finally {
                // A change of account, visible messages or permission cancels this screen's job.
                remove(reply)
                if (asking === reply) asking = null
            }
        }
    }

    /** Puts the reply in a new draft of its own thread and opens that. No other draft changes. */
    fun use(reply: PreparedReply, sender: String? = null) {
        if (using || prepared !== reply || sender != null && sender !in reply.senders) return
        val mailbox = account(reply.key.accountId) ?: return
        using = true; asking = null
        host.scope.launch {
            try {
                val blank = try { engine.compose(reply.key.accountId, Mode.reply, reply.key.threadId, sender) }
                catch (e: MailError) {
                    if (e.code != "chooseSender" || sender != null) throw e
                    val options = engine.replySenders(mailbox, reply.review.thread)
                    if (prepared === reply && account(reply.key.accountId) == mailbox) {
                        reply.senders = options
                        asking = reply
                    }
                    return@launch
                }
                val draft = engine.applySuggestion(reply.review.proposal.proposalId, blank, expectedRevision = -1)
                remove(reply); open(draft, sender)
            } catch (e: MailError) {
                if (e.code in setOf("conflict", "unavailable")) {
                    remove(reply); notify(Notice("This reply is out of date. No draft was created."))
                } else notify(Notice(e.writing()))
            } finally { using = false }
        }
    }

    /** The engine does not offer a dismissed reply again, so the reply stays on screen until the engine knows. */
    fun dismiss(reply: PreparedReply) {
        host.scope.launch {
            try { engine.cancelSuggestion(reply.key.accountId, reply.review.proposal.proposalId) }
            catch (e: MailError) { if (e.code != "unavailable") { notify(Notice(e.writing())); return@launch } }
            remove(reply)
        }
    }
}

/** Asks for a reply while a thread is on screen and its mailbox allows suggestions. */
@Composable internal fun PrepareReply(vm: Mailbox, writing: Writing, account: Account, key: ThreadKey) {
    val thread = vm.messages
    val allowed = account.id in vm.assisted
    LaunchedEffect(key, thread, allowed) { if (allowed) writing.prepare(key, thread) }
    writing.asking?.takeIf { it.key == key }?.let { reply ->
        Choice("Reply from", reply.senders.map { it to it }, null, null,
            { writing.asking = null }) { writing.use(reply, it) }
    }
}

/** Shows a prepared reply after the mail it answers, apart from every draft. */
internal fun LazyListScope.preparedReply(vm: Mailbox, writing: Writing, key: ThreadKey, clock: Clock) {
    val reply = writing.reply(key) ?: return
    if (key.accountId in vm.assisted) item("prepared") { PreparedReplyView(vm, writing, reply, clock) }
}

@Composable private fun PreparedReplyView(vm: Mailbox, writing: Writing, reply: PreparedReply, clock: Clock) {
    val review = reply.review
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge)) {
        HorizontalDivider()
        Heading("Prepared reply", Modifier.padding(top = 16.dp, bottom = 4.dp))
        SelectionContainer { Text(review.text, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodyLarge) }
        val missing = remember(review) { review.unsupported }
        if (missing.isNotEmpty()) Problem("Not found in this thread: ${missing.joinToString()}. Check before sending.")
        Sources(review.sources, clock, vm.now())
        FlowRow(Flush) {
            TextButton(enabled = !writing.using, onClick = { writing.use(reply) }) { Text("Use in a reply") }
            TextButton(enabled = !writing.using, onClick = { writing.dismiss(reply) }) { Text("Dismiss") }
        }
    }
}
