package org.spoke.mail

import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** [action] is the button's label. [perform] runs when it is pressed. */
internal class Notice(val text: String, val action: String? = null, val perform: () -> Unit = {})

/** A proposed reply. It belongs to exactly one version of the draft and thread, and changes neither until used. */
internal class Review(val suggestion: Suggestion, val basis: Draft, val thread: List<Message>) {
    var text by mutableStateOf(suggestion.text)
    /** Why the proposal can no longer be used. */
    var stale by mutableStateOf<String?>(null)
    val sources = suggestion.sourceIds.mapNotNull { id -> thread.find { it.id == id } }
    /** Figures that neither the thread nor the person's own text contains. */
    val unsupported get() = unsupported(text, thread.flatMap { listOf(it.subject, it.body) } + basis.body)
}

internal enum class Assist { Closed, Asking, Writing, Reviewing }

/** One open draft. It keeps the account and thread it was created with. */
internal class Editor(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    val account: Account, draft: Draft, private val notify: (Notice) -> Unit,
) {
    var draft by mutableStateOf(draft); private set
    /** The address the engine will send from. */
    var from by mutableStateOf(account.email); private set
    var busy by mutableStateOf(false); private set
    var importing by mutableIntStateOf(0); private set
    /** An error code. */
    var problem by mutableStateOf<String?>(null); private set
    /** Set once a send was tried, so half-typed addresses are not reported while typing. */
    var checked by mutableStateOf(false); private set
    private var stored by mutableLongStateOf(draft.revision)
    val saved get() = draft.revision > 0 && stored == draft.revision
    private val writing = Mutex()
    private var timer: Job? = null

    init {
        scope.launch { from = try { engine.identity(draft) } catch (_: MailError) { account.email } }
    }

    fun edit(change: Draft.() -> Draft) {
        if (busy) return
        replace(draft.change())
        if (assist == Assist.Writing) cancelSuggestion()
        review?.let { it.stale = "You changed the draft after this was written." }
        timer?.cancel()
        // Every save carries the files again, so wait for a longer pause when there are some.
        timer = scope.launch { delay(if (draft.attachments.sumOf { it.data.length } > 1_000_000) 1500 else 240); flush() }
    }
    private fun replace(next: Draft, after: Long = draft.revision) {
        draft = next.copy(id = draft.id, accountId = draft.accountId, threadId = draft.threadId, revision = after + 1)
    }

    /** Saves without waiting. The write finishes even if the window closes. */
    fun flush() { host.scope.launch { store() } }

    /** Saves the newest version. Returns whether it is stored. */
    private suspend fun store(): Boolean = writing.withLock {
        val value = draft
        if (value.revision == stored) return true
        try {
            engine.save(value)
            stored = value.revision
            problem = null
            true
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.code; false }
    }

    /** Keeps this version over the one that was saved elsewhere. */
    fun keepMine() = resolve { other -> replace(draft, maxOf(draft.revision, other.revision)); store() }
    fun useOther() = resolve { other -> draft = other; stored = other.revision; problem = null }
    private fun resolve(action: suspend (Draft) -> Unit) = work {
        action(engine.drafts(account.id).find { it.id == draft.id } ?: draft)
    }

    private fun work(action: suspend () -> Unit) {
        if (busy) return
        busy = true
        timer?.cancel()
        host.scope.launch {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { notify(Notice(e.description())) }
            finally { busy = false }
        }
    }

    /** Set when closing failed because the draft could not be saved. */
    var unsaved by mutableStateOf(false)
    fun close(closed: () -> Unit) = work {
        if (store()) { dismiss(); closed() } else unsaved = true
    }
    fun discard(closed: () -> Unit) = work {
        writing.withLock { if (stored > 0) whenIdle { engine.discard(account.id, draft.id) } }
        dismiss(); closed()
    }

    val problems get() = draft.problems(account, host.now())
    /** Returns whether the draft can be queued. The screen shows [problems] if not. */
    fun check(): Boolean { checked = true; return problems.isEmpty() && importing == 0 && !busy }

    fun send(queued: (Outbox) -> Unit) = work {
        if (draft.tidied() != draft) replace(draft.tidied())
        if (!store()) return@work
        val item = whenIdle { engine.queue(draft) }
        dismiss(); queued(item)
    }

    /** Uploading a draft to the provider holds it for a moment. Only a lasting conflict is worth reporting. */
    private suspend fun <T> whenIdle(action: suspend () -> T): T {
        repeat(6) {
            try { return action() }
            catch (e: MailError) {
                if (e.code != "conflict") throw e
                if (draft.id in engine.status(account.id).conflicts) throw MailError("draftConflict").also { problem = it.code }
            }
            delay(500)
        }
        return action()
    }

    fun attach(files: List<Uri>) {
        if (files.isEmpty()) return
        importing += files.size
        val limit = account.fileBudget
        scope.launch {
            for (uri in files) try {
                val file = host.resolver.pick(uri, draft.attachments.room(limit))
                // The draft can have changed while the file was read.
                if (!(draft.attachments + file).fits(limit)) throw account.fileLimit
                edit { copy(attachments = attachments + file) }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { notify(Notice((if (e.code == "attachmentLimit") account.fileLimit else e).description())) }
            finally { importing-- }
        }
    }

    // Suggestions

    var assist by mutableStateOf(Assist.Closed); private set
    var instruction by mutableStateOf("")
    var review by mutableStateOf<Review?>(null); private set
    var assistProblem by mutableStateOf<String?>(null); private set
    private var suggestion: Job? = null

    fun ask() { cancelSuggestion(); assist = Assist.Asking }

    fun suggest(text: String = instruction) {
        cancelSuggestion()
        val value = draft
        // The signature, forwarded mail and files stay out of the request, and stay as they are.
        val basis = value.copy(body = BodyParts(value.body).message.trim(), attachments = emptyList())
        assist = Assist.Writing
        suggestion = scope.launch {
            try {
                val result = engine.suggest(basis, text.trim())
                val next = Review(result, basis, value.key?.let { engine.thread(it) }.orEmpty())
                review = next; assist = Assist.Reviewing
                delay(((result.expiresAt ?: return@launch) - host.now()).coerceAtLeast(0) * 1000)
                if (review === next && next.stale == null) next.stale = "This suggestion has expired."
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { assistProblem = e.description(); assist = Assist.Asking }
        }
    }

    /** A proposal answers the thread as it was. New or edited mail makes it out of date. */
    suspend fun threadChanged() {
        val current = review ?: return
        val key = draft.key ?: return
        fun content(messages: List<Message>) = messages.map { listOf(it.id, it.from, it.subject, it.body) }
        val now = try { engine.thread(key) } catch (_: MailError) { emptyList() }
        if (content(now) != content(current.thread) && current.stale == null) current.stale = "This thread has changed."
    }

    /** Puts the reviewed text in the draft. The person's own version is stored first and can be restored. */
    fun accept() {
        val current = review ?: return
        if (current.stale != null) return
        work {
            val before = draft
            if (!store()) return@work
            val id = current.suggestion.proposalId
            val applied = try {
                if (id == null) current.basis.copy(body = current.text)
                else engine.applySuggestion(id, current.basis, current.text.takeIf { it != current.suggestion.text })
            } catch (e: MailError) {
                if (e.code != "conflict") throw e
                current.stale = "The draft or thread has changed."
                return@work
            }
            if (review !== current || draft != before) return@work
            // Always newer than anything stored, so no earlier autosave can replace it.
            replace(before.copy(body = BodyParts(before.body).with(applied.body)), maxOf(before.revision, applied.revision))
            val used = draft
            review = null; assist = Assist.Closed; instruction = ""
            store()
            notify(Notice("Suggestion used", "Undo") {
                if (draft.body == used.body) edit { copy(body = before.body) }
                else notify(Notice("The message has changed since. Nothing was undone."))
            })
        }
    }

    fun dismiss() { cancelSuggestion(); assist = Assist.Closed; instruction = "" }
    private fun cancelSuggestion() {
        suggestion?.cancel()
        assistProblem = null
        val id = review?.suggestion?.proposalId
        review = null
        if (assist == Assist.Writing || assist == Assist.Reviewing) assist = Assist.Asking
        // The proposal also expires on its own, so a failure here needs no report.
        if (id != null) host.scope.launch { try { engine.cancelSuggestion(account.id, id) } catch (_: MailError) {} }
    }
}
