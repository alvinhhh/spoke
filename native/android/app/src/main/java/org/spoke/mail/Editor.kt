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

/** A suggested message next to the draft and thread it was made for. It changes neither until someone uses it. */
internal class Review(val proposal: Proposal, basis: Draft, val thread: List<Message>) {
    var text by mutableStateOf(proposal.message); private set
    /** Why the suggestion can no longer be used. */
    var stale by mutableStateOf<String?>(null)
    /** What the person had already written. The suggestion replaces it. */
    val own = BodyParts(basis.body).message
    val sources = proposal.sourceIds.mapNotNull { id -> thread.find { it.id == id } }
    var warnings by mutableStateOf(proposal.warnings); private set
    var checking by mutableStateOf(false); private set
    var checkFailed by mutableStateOf(false); private set
    val canUse get() = stale == null && !checking && !checkFailed && text.isNotBlank()

    fun changed(value: String) {
        text = value
        checking = value.isNotBlank() && value != proposal.message
        warnings = if (value == proposal.message) proposal.warnings else emptyList()
        checkFailed = false
    }

    fun checked(result: List<DraftWarning>?) {
        warnings = result.orEmpty()
        checking = false
        checkFailed = result == null
    }
}

internal enum class Assist { Closed, Asking, Writing, Reviewing }

/** One open draft. It keeps the account and thread it was created with. */
internal class Editor(
    private val host: Host, val engine: Engine, private val scope: CoroutineScope,
    val account: Account, draft: Draft, alreadySaved: Boolean = draft.revision > 0,
    private var expectedSender: String? = null, private val notify: (Notice) -> Unit,
) {
    var draft by mutableStateOf(draft); private set
    /** The address the engine will send from. */
    var from by mutableStateOf(""); private set
    var senderUnavailable by mutableStateOf(false); private set
    /** Only a saved draft with a confirmed, unavailable address can be copied from the primary. */
    var previousSender by mutableStateOf<String?>(null); private set

    private fun resolveSender() {
        from = ""
        previousSender = null
        senderUnavailable = false
        scope.launch {
            try {
                if (draft.accountId != account.id) throw MailError("wrongAccount")
                val address = engine.identity(draft)
                if (expectedSender != null && !address.equals(expectedSender, ignoreCase = true)) throw MailError("wrongAccount")
                val options = engine.senderOptions(account, draft.id.takeIf { stored >= 0 })
                if (options.previousSender != null) {
                    if (!address.equals(options.previousSender, true)) throw MailError("wrongAccount")
                    expectedSender = address
                    previousSender = address
                    senderUnavailable = true
                    return@launch
                }
                if (address.isBlank() || options.addresses.none { it.equals(address, true) }) throw MailError("wrongAccount")
                from = address
                expectedSender = address
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { senderUnavailable = true }
        }
    }

    fun retrySender() { if (senderUnavailable && !finished && !busy) resolveSender() }

    var busy by mutableStateOf(false); private set
    var importing by mutableIntStateOf(0); private set
    /** The error code of the last failed save. */
    var problem by mutableStateOf<String?>(null); private set
    /** Set once a send was tried, so half-typed addresses are not reported while typing. */
    var checked by mutableStateOf(false); private set
    // Local revisions count edits, including keystrokes that have never reached the store.
    // Only a successful write advances this editor's view of the stored version.
    private var stored by mutableLongStateOf(if (alreadySaved) draft.revision else -1L)
    val untouched get() = stored == -1L && draft.revision == 0L
    val saved get() = stored >= 0 && stored == draft.revision && problem == null &&
        !busy && importing == 0 && tracking.saved
    private var finished = false
    private var recovering = false
    private val writing = Mutex()
    private var timer: Job? = null
    private var working: Job? = null

    /** Image tracking and the read receipt request. They belong to this draft, but are not part of its text. */
    val tracking = DraftTracking(host, engine.tracking, scope, account, draft.id) { !busy && !finished }

    /** The newest mail in the draft's thread, to read while writing. A reply can answer an earlier one. */
    var latest by mutableStateOf<Message?>(null); private set

    private suspend fun <T> readReply(read: suspend (ThreadKey, String) -> T): T {
        val basis = draft
        val key = basis.key ?: throw MailError("unavailable")
        if (key.accountId != account.id) throw MailError("wrongAccount")
        fun checkEditor() {
            if (finished || !scope.isActive || draft !== basis) throw CancellationException()
        }
        checkEditor()
        return try { read(key, basis.id) } finally { checkEditor() }
    }

    /** Read the message linked to this draft, even if newer messages have arrived. */
    suspend fun original() = readReply(engine::replySource)

    suspend fun conversation(before: ReplyCursor? = null) = readReply { key, id ->
        engine.replyConversation(key, id, before)
    }

    fun edit(change: Draft.() -> Draft) {
        if (busy || finished) return
        val before = draft
        draft = before.change().copy(id = before.id, accountId = before.accountId, threadId = before.threadId, revision = before.revision + 1)
        writer?.changed()
        deviceWriter?.changed()
        pairedWriter?.changed()
        // A suggestion depends on the message and its recipients. The rest can change during a review.
        if (listOf(draft.to, draft.cc, draft.bcc, draft.body) != listOf(before.to, before.cc, before.bcc, before.body)) {
            if (assist == Assist.Writing) cancelSuggestion()
            review?.let { it.stale = "You changed the message or its recipients." }
        }
        timer?.cancel()
        // Every save carries the files again, so wait for a longer pause when there are some.
        timer = scope.launch { delay(if (draft.attachments.sumOf { it.data.length } > 1_000_000) 1500 else 240); flush() }
    }

    /** Saves without waiting. The write finishes even if the window closes. */
    fun flush() { if (!finished && !busy) host.scope.launch { store() } }

    /** Saves the newest version. Returns whether it is stored. */
    private suspend fun store(): Boolean = writing.withLock {
        if (finished || recovering) return false
        val value = draft
        if (value.revision == stored || untouched) return true
        try {
            stored = engine.save(value, expectedRevision = stored).revision
            problem = null
            true
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.code; false }
    }

    private fun work(action: suspend () -> Unit) {
        if (busy || finished) return
        busy = true
        timer?.cancel()
        working = host.scope.launch {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { notify(Notice(e.description())) }
            finally { busy = false }
        }
    }

    /** Set when closing failed because the draft could not be saved. */
    var unsaved by mutableStateOf(false)
    fun close(closed: () -> Unit) = work {
        if (store() && tracking.settle()) {
            // Files already being read may still finish and be saved to this draft.
            if (importing == 0) finish() else dismiss()
            closed()
        } else unsaved = true
    }
    fun discard(closed: () -> Unit) = work {
        writing.withLock {
            try { engine.discard(account.id, draft.id, expectedRevision = stored) }
            catch (e: MailError) {
                if (e.code == "conflict") problem = e.code
                throw e
            }
            // Stop a queued flush from recreating the draft when we release the lock.
            finish()
        }
        closed()
    }

    fun finish() { finished = true; timer?.cancel(); dismiss() }

    /** Keep the local edits, even if the original has been sent or deleted. */
    fun recover(open: (Draft) -> Unit) {
        if (finished || busy) return
        val address = previousSender ?: from
        if (address.isEmpty()) { retrySender(); return }
        if (importing > 0) { notify(Notice("Wait for files to finish loading before copying.")); return }
        if (tracking.loading) { notify(Notice("Wait for delivery options to load before copying.")); return }
        // Block flushes already scheduled on the host, then wait for any write in flight.
        recovering = true
        work {
            try {
                writing.withLock {
                    if (finished) return@work
                    val copy = engine.recoverDraft(draft, address)
                    if (!finished) open(copy)
                }
            } finally { recovering = false }
        }
    }

    fun copyFromPrimary(open: (Draft) -> Unit) {
        val sender = previousSender ?: return
        if (finished || busy || stored < 0) return
        if (importing > 0) { notify(Notice("Wait for files to finish loading before copying.")); return }
        work {
            if (!store()) return@work
            if (!tracking.settle()) { notify(Notice("Couldn’t save delivery options.")); return@work }
            if (finished || importing > 0) return@work
            recovering = true
            try {
                val copy = engine.copyFromPrimary(draft, sender)
                if (!finished) open(copy)
            } finally { recovering = false }
        }
    }

    val problems get() = draft.problems(account, host.now())
    /** Returns whether the draft can be queued. The screen shows [problems] if not. */
    fun check(): Boolean { checked = true; return canStartWriting && problems.isEmpty() && tracking.shown != null }

    fun send(queued: (Outbox) -> Unit) {
        if (!canStartWriting) return
        queue(queued)
    }

    private fun queue(queued: (Outbox) -> Unit) = work {
        val tidy = draft.tidied()
        if (tidy != draft) draft = tidy.copy(revision = draft.revision + 1)
        if (!store()) return@work
        if (!tracking.store()) { notify(Notice("Not sent. ${tracking.trouble}")); return@work }
        val item = try { engine.queue(draft, from, expectedRevision = stored) } catch (e: MailError) {
            if (e.code == "senderUnavailable") resolveSender()
            if (e.code != "conflict") throw e
            // Another window can also have committed an edit since our save.
            val provider = try { engine.deliveryIssues(account.id).drafts.any { it.draftId == draft.id && it.state == "conflict" } }
                catch (_: MailError) { false }
            if (provider) throw MailError("draftConflict")
            problem = e.code
            throw e
        }
        finish(); queued(item)
    }

    fun attach(files: List<Uri>) = add(files.map { uri -> { room -> host.resolver.pick(uri, room) } })
    /** Each entry reads one file of at most the given number of bytes. */
    fun add(files: List<suspend (Long) -> Attachment>) {
        if (files.isEmpty() || finished) return
        if (recovering) { notify(Notice("Add the files again after the draft is copied.")); return }
        importing += files.size
        val limit = account.fileBudget
        scope.launch {
            for (read in files) try {
                val file = read(draft.attachments.room(limit))
                // Edits are refused while the draft is being stored or replaced, and the file would be lost.
                working?.join()
                // The draft can have changed while the file was read.
                if (!(draft.attachments + file).fits(limit)) throw account.fileLimit
                edit { copy(attachments = attachments + file) }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { notify(Notice((if (e.code == "attachmentLimit") account.fileLimit else e).description())) }
            finally { importing-- }
        }
    }

    val canStartWriting get() = from.isNotEmpty() && !finished && !busy && importing == 0 && writer == null && deviceWriter == null &&
        pairedWriter == null && assist == Assist.Closed
    val canWriteOnDevice get() = engine.device != null && account.id == draft.accountId
    var deviceWriter by mutableStateOf<DeviceWriter?>(null); private set
    fun startDeviceWriting() {
        if (!canWriteOnDevice || !canStartWriting) return
        deviceWriter = DeviceWriter(host, scope, checkNotNull(engine.device), this)
    }

    val canAskComputer get() = account.sample && account.id == draft.accountId && draft.threadId != null
    var pairedWriter by mutableStateOf<PairingWriter?>(null); private set
    fun askComputer() {
        if (!canAskComputer || !canStartWriting) return
        pairedWriter = PairingWriter(host, scope, engine.pairing, this, ::store, engine::thread, ::finishWriting)
    }

    val canUseEndpoint get() = account.sample && account.id == draft.accountId && engine.endpoints != null
    var writer by mutableStateOf<EndpointWriter?>(null); private set
    fun startWriting() {
        if (!canUseEndpoint || !canStartWriting) return
        writer = EndpointWriter(host, scope, checkNotNull(engine.endpoints), this)
    }
    fun stopWriting() {
        writer?.cancel(); writer = null
        deviceWriter?.cancel(); deviceWriter = null
        pairedWriter?.cancel(); pairedWriter = null
    }
    fun finishWriting(body: String) {
        val original = draft.body
        stopWriting()
        edit { copy(body = body) }
        notify(Notice("Suggestion used", "Undo") {
            if (draft.body == body) edit { copy(body = original) }
            else notify(Notice("The message has changed since. Nothing was undone."))
        })
    }

    // Suggestions

    var assist by mutableStateOf(Assist.Closed); private set
    var instruction by mutableStateOf("")
    var review by mutableStateOf<Review?>(null); private set
    var assistProblem by mutableStateOf<String?>(null); private set
    private var suggestion: Job? = null
    private var checkEdit: Job? = null

    fun editSuggestion(value: String) {
        val current = review ?: return
        if (current.stale != null || busy) return
        checkEdit?.cancel()
        current.changed(value)
        if (!current.checking) return
        val basis = draft
        checkEdit = scope.launch {
            delay(180)
            fun stillCurrent() = isActive && review === current && current.text == value && current.stale == null
            if (!stillCurrent()) return@launch
            try {
                val checked = engine.suggestionWarnings(current.proposal.proposalId, basis, value)
                if (stillCurrent()) current.checked(checked)
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (!stillCurrent()) return@launch
                current.checked(null)
                if (e is MailError && e.code in setOf("conflict", "unavailable", "denied", "wrongAccount")) {
                    current.stale = "The draft, conversation or writing access changed."
                }
            }
        }
    }

    fun ask() {
        if (from.isEmpty() || busy || writer != null || pairedWriter != null || deviceWriter != null) return
        // Stop and Ask again both return to the instruction field.
        cancelSuggestion()
        assist = Assist.Asking
    }

    fun suggest(text: String = instruction) {
        if (from.isEmpty() || busy || writer != null || pairedWriter != null || deviceWriter != null) return
        cancelSuggestion()
        val basis = draft
        assist = Assist.Writing
        suggestion = scope.launch {
            try {
                val proposal = engine.suggest(basis, text.trim())
                val next = Review(proposal, basis, basis.key?.let { engine.thread(it) }.orEmpty())
                review = next; assist = Assist.Reviewing
                delay((proposal.expiresAt - host.now()).coerceAtLeast(0) * 1000)
                if (review === next && next.stale == null) next.stale = "This suggestion has expired."
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { assistProblem = e.suggesting().description(); assist = Assist.Asking }
        }
    }

    /** A suggestion answers the thread as it was. New or edited mail makes it out of date. */
    private var threadRevisions: List<Pair<String, String>>? = null
    suspend fun threadChanged() {
        val key = draft.key ?: return
        fun received(messages: List<Message>) = messages.filter { it.folder != "drafts" }
        fun content(messages: List<Message>) = received(messages).map { listOf(it.id, it.from, it.subject, it.body) }
        val now = try { engine.thread(key) } catch (_: MailError) { emptyList() }
        val revisions = received(now).map { it.id to it.revision }
        if (threadRevisions != null && revisions != threadRevisions) {
            writer?.changed()
            deviceWriter?.changed()
            pairedWriter?.changed()
        }
        threadRevisions = revisions
        latest = received(now).lastOrNull()
        val current = review ?: return
        if (content(now) != content(current.thread) && current.stale == null) current.stale = "This thread has changed."
    }

    /** Puts the reviewed text in the draft. The engine checks it and stores the result in one step. */
    fun accept() {
        val current = review ?: return
        if (!current.canUse) return
        work {
            // No save may run beside this one, or an older version could replace the result.
            val (before, used) = writing.withLock {
                val before = draft
                val used = try {
                    engine.applySuggestion(current.proposal.proposalId, before, current.text.takeIf { it != current.proposal.message },
                        expectedRevision = stored)
                } catch (e: MailError) {
                    if (e.code !in setOf("conflict", "unavailable")) throw e.suggesting()
                    current.stale = "The draft or thread has changed."
                    return@work
                }
                draft = used; stored = used.revision; problem = null
                before to used
            }
            review = null; assist = Assist.Closed; instruction = ""
            notify(Notice("Suggestion used", "Undo") {
                if (draft.body == used.body) edit { copy(body = before.body) }
                else notify(Notice("The message has changed since. Nothing was undone."))
            })
        }
    }

    fun dismiss() { stopWriting(); cancelSuggestion(); assist = Assist.Closed; instruction = "" }
    private fun cancelSuggestion() {
        checkEdit?.cancel()
        suggestion?.cancel()
        assistProblem = null
        val id = review?.proposal?.proposalId
        review = null
        if (assist == Assist.Writing || assist == Assist.Reviewing) assist = Assist.Asking
        // The engine also drops it after a while, so a failure here needs no report.
        if (id != null) host.scope.launch { try { engine.cancelSuggestion(account.id, id) } catch (_: MailError) {} }
    }

    // Last, because these read the state declared above.
    init {
        resolveSender()
        scope.launch { threadChanged() }
    }
}

/** The engine uses these codes for more than suggestions, where they mean something else. */
internal fun Throwable.suggesting(): Throwable = when (code) {
    "denied" -> MailError("suggestionsOff")
    "unavailable" -> MailError("instruction")
    else -> this
}
