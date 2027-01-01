package org.spoke.mail

import android.net.Uri
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** [action] is the button's label. [perform] runs when it is pressed. */
internal class Notice(text: String, val action: String? = null, val perform: () -> Unit = {}) {
    // Changing sign-in status must not replace the snackbar that owns an Undo tap.
    var text by mutableStateOf(text)
}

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

/** The choices a sender reviewed for one separate send. Neither the action nor the review is saved in the draft. */
internal data class SeparateSend(val recipients: List<String>, val sender: String, val delivery: TrackingSettings) {
    override fun toString() = "SeparateSend(<redacted>)"
}

internal data class GroupSend(val sender: String, val draft: Draft) {
    override fun toString() = "GroupSend(<redacted>)"
}

/** One open draft. It keeps the account and thread it was created with. */
internal class Editor(
    private val host: Host, val engine: Engine, private val scope: CoroutineScope,
    val account: Account, draft: Draft, alreadySaved: Boolean = draft.revision > 0,
    private var expectedSender: String? = null, val forwarding: Boolean = false,
    val startAtRecipients: Boolean = false, newMessage: Boolean = false,
    private val undoPreference: () -> UndoSend = { UndoSend.Ten },
    private val notify: (Notice) -> Unit,
) {
    private val originalComposition = !forwarding && draft.threadId == null && (newMessage || draft.newComposition)
    private var wasSeparate by mutableStateOf(draft.wasSeparate)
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
    private val imports = mutableStateMapOf<Job, Int>()
    val importing get() = imports.values.sum()
    /** The error code of the last failed save. */
    var problem by mutableStateOf<String?>(null); private set
    /** Set once a send was tried, so half-typed addresses are not reported while typing. */
    var checked by mutableStateOf(false); private set
    // A provider refusal may arrive while Android is replacing the activity.
    // Keep the unanswered question with this editor, never a grant to send.
    var pendingSendReview by mutableStateOf<SendCautions?>(null)
    // Local revisions count edits, including keystrokes that have never reached the store.
    // A write may have committed even when the reply never arrived. Keep both possible values.
    private class Attempt(val value: Draft, val appliedTo: Draft? = null, val suggestion: Review? = null) {
        val submitted = suggestion?.text
    }
    private var discardUnconfirmed by mutableStateOf(false)
    private var confirmed by mutableStateOf(draft.takeIf { alreadySaved })
    private var attempted by mutableStateOf<Attempt?>(null)
    private val stored get() = confirmed?.revision ?: -1L
    val untouched get() = attempted == null && stored == -1L && draft.revision == 0L
    val saved get() = !recoveryPending && !discardUnconfirmed && attempted == null && confirmed == draft && problem == null &&
        !busy && importing == 0 && tracking.saved
    private var finished = false
    private var recovering = false
    private var recovery by mutableStateOf<Recovery?>(null)
    val recoveryPending get() = recovery != null
    val needsNewCopy get() = recovery?.rejected == true
    private val writing = Mutex()
    private var timer: Job? = null
    private var working: Job? = null

    /** Image tracking, read receipts and the footer belong to this draft without changing its text. */
    val tracking = DraftTracking(host, engine.tracking, scope, account, draft.id) { !busy && !finished && !recoveryPending }

    /** The newest mail in the draft's thread, to read while writing. A reply can answer an earlier one. */
    var latest by mutableStateOf<Message?>(null); private set
    var conversationAction by mutableStateOf("Review conversation"); private set
    var replyVersion by mutableIntStateOf(0); private set

    /** Typing doesn't change the parent. A thread refresh invalidates even an in-flight read. */
    suspend fun replyReference(version: Int): ReplyReference? {
        val key = draft.key ?: return null
        val id = draft.id
        fun current() = !finished && scope.isActive && key.accountId == account.id &&
            draft.key == key && draft.id == id && replyVersion == version
        if (!current()) return null
        val source = try { engine.replySource(key, id) } catch (_: MailError) { return null }
        return if (current()) ReplyReference(source) else null
    }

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
        pendingSendReview = null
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
        // A confirmation to drop earlier local edits cannot cover this change.
        if (recoveryPending) unsaved = false
        // Every save carries the files again, so wait for a longer pause when there are some.
        timer = scope.launch { delay(if (draft.attachments.sumOf { it.data.length } > 1_000_000) 1500 else 240); flush() }
    }

    /** The window can stop while an operation that normally saves the draft is still pending. */
    fun flush() {
        if (finished || needsNewCopy) return
        val target = recovery
        val pending = working.takeIf { busy }
        host.scope.launch {
            pending?.join()
            if (target == null) store() else flushRecovery(target)
        }
    }

    /** History can arrive for an older revision while the user is still typing. */
    fun noteSendHistory(value: Draft) {
        if (finished || wasSeparate || !value.wasSeparate || value.accountId != account.id || value.id != draft.id) return
        wasSeparate = true
        pendingSendReview = null
    }

    private fun acknowledge(value: Draft?) {
        if (value != null) noteSendHistory(value)
        confirmed = value
        attempted = null
        problem = null
        if (tracking.saved && value == draft) unsaved = false
    }

    /** Called under writing. A newly displayed suggestion needs a fresh action before sending. */
    private suspend fun reconcile(): Boolean {
        try {
            // A committed discard may have lost both responses. Never rely on the
            // old save receipt to close or queue until the exact draft is editable.
            if (discardUnconfirmed) {
                val prior = checkNotNull(confirmed)
                val found = try { engine.openDraft(account.id, prior.id) }
                catch (e: MailError) {
                    if (e.code != "unavailable") throw e
                    throw MailError("conflict")
                }
                if (found != prior) throw MailError("conflict")
                discardUnconfirmed = false
                acknowledge(found)
            }
            val pending = attempted ?: return false
            val current = try { engine.openDraft(account.id, pending.value.id) }
            catch (e: MailError) {
                if (e.code != "unavailable") throw e
                // A first write may never have reached storage. Keep the create-only precondition.
                if (confirmed != null || engine.outbox(account.id).any { it.draftId == pending.value.id })
                    throw MailError("conflict")
                null
            }
            if (current != confirmed && current != pending.value) throw MailError("conflict")
            if (current == pending.value && pending.appliedTo != null) {
                if (finished || recoveryPending || draft !== pending.appliedTo) throw MailError("conflict")
                useSuggestion(pending.appliedTo, pending.value, pending)
                return true
            }
            acknowledge(current)
            return false
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.code; throw e }
    }

    /** Saves the newest version. Returns whether it is stored. */
    private suspend fun store(saveUntouched: Boolean = false): Boolean = writing.withLock {
        // Even after Undo Send makes the original writable, these edits belong to the copy.
        if (finished || recovering || recoveryPending) return false
        try {
            if (reconcile() || finished || recoveryPending) return false
            val value = draft
            if (value == confirmed || untouched && !saveUntouched) return true
            attempted = Attempt(value)
            val result = try { engine.save(value, expectedRevision = stored) }
            catch (e: MailError) {
                if (e.code == "conflict") attempted = null
                throw e
            }
            if (result != value) throw MailError("conflict")
            acknowledge(result)
            true
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.code; false }
    }

    private fun work(cancelAutosave: Boolean = true, action: suspend () -> Unit) {
        if (busy || finished) return
        busy = true
        if (cancelAutosave) timer?.cancel()
        working = host.scope.launch {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { notify(Notice(e.description())) }
            finally { busy = false }
        }
    }

    /** Set when closing failed because the draft could not be saved. */
    var unsaved by mutableStateOf(false)
    fun close(closed: () -> Unit) {
        if (busy || finished) return
        if (importing > 0) {
            flush()
            notify(Notice("Files are loading. Wait or cancel the import."))
            return
        }
        work {
            val closing = draft
            if (store() && draft === closing && tracking.settle()) {
                finish()
                closed()
            } else if (draft === closing) unsaved = true
        }
    }
    fun discard(closed: () -> Unit) = work {
        writing.withLock {
            if (finished || recovering || recoveryPending) return@work
            if (!discardUnconfirmed && reconcile()) return@work
            val id = draft.id
            val revision = stored
            // A repeated discard is idempotent. Absence from Drafts alone proves nothing.
            discardUnconfirmed = confirmed != null
            for (attempt in 0..1) try {
                engine.discard(account.id, id, expectedRevision = revision)
                discardUnconfirmed = false
                break
            } catch (e: MailError) {
                if (attempt == 0 && e.code in setOf("storage", "internal", "memory", "native")) continue
                problem = e.code
                throw e
            }
            // Stop a queued flush from recreating the draft when we release the lock.
            finish()
        }
        closed()
    }

    fun finish() { finished = true; pendingSendReview = null; cancelImport(); timer?.cancel(); dismiss() }

    /** A lost reply can leave either the initial copy or a later save in Drafts. */
    private class Recovery(val original: Draft, val sender: String) {
        val id = UUID.randomUUID().toString().replace("-", "")
        var rejected by mutableStateOf(false)
        var confirmed: Draft? = null
            private set
        var attempted: Draft? = null

        fun confirm(copy: Draft): Draft {
            // A retry can omit history already learned for this exact copy.
            if (confirmed?.wasSeparate == true) copy.wasSeparate = true
            copy.newComposition = false
            confirmed = copy
            attempted = null
            return copy
        }
    }

    /** Only the explicit new-copy action can replace a rejected request. Keep the original locked throughout. */
    fun prepareNewCopy(expected: Draft): Boolean {
        val prior = recovery ?: return false
        if (!prior.rejected || finished || busy || draft !== expected || importing > 0 || tracking.loading) return false
        recovery = Recovery(expected, prior.sender)
        return true
    }

    /** Stopping a window must never allocate another ID or switch back to the original. */
    private suspend fun flushRecovery(intent: Recovery) = writing.withLock {
        if (finished || recovering || recovery !== intent || intent.rejected) return@withLock
        try { recoverCopy(intent) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { notify(Notice(e.description())) }
    }

    private suspend fun recoverCopy(intent: Recovery): Draft = try {
        saveCopy(intent)
    } catch (e: MailError) {
        if (e.code == "conflict" || e.code == "invalid") intent.rejected = true
        throw e
    }

    private suspend fun saveCopy(intent: Recovery): Draft {
        fun checkCurrent() {
            if (finished || recovery !== intent || intent.rejected) throw CancellationException()
            if ((previousSender ?: from) != intent.sender) throw MailError("wrongAccount")
        }
        checkCurrent()
        val known = intent.confirmed
        val copy = if (known == null) {
            // Even if the user kept typing, only the exact original request can retrieve this copy.
            engine.recoverDraft(intent.original, intent.sender, intent.id)
        } else {
            // Replaying recoverDraft after a committed save would now conflict.
            val current = try { engine.openDraft(known.accountId, known.id) }
            catch (e: MailError) {
                // A queued or discarded copy is no longer in the editable draft list.
                if (e.code == "unavailable") throw MailError("conflict")
                throw e
            }
            if (current != known && current != intent.attempted) throw MailError("conflict")
            current
        }
        checkCurrent()
        if (!engine.identity(copy).equals(intent.sender, ignoreCase = true)) throw MailError("wrongAccount")
        checkCurrent()
        intent.confirm(copy)
        val latest = draft.copy(id = copy.id, threadId = copy.threadId, sendAt = null, remindAt = null, revision = copy.revision)
        if (latest == copy) return copy
        val next = latest.copy(revision = copy.revision + 1)
        intent.attempted = next
        val saved = engine.save(next, expectedRevision = copy.revision)
        if (saved != next) throw MailError("conflict")
        checkCurrent()
        return intent.confirm(saved)
    }

    /** Keep the local edits, even if the original has been sent or deleted. */
    fun recover(open: (Draft) -> Unit) {
        if (finished || busy || needsNewCopy) return
        val address = previousSender ?: from
        if (address.isEmpty()) { retrySender(); return }
        if (importing > 0) { notify(Notice("Wait for files to finish loading before copying.")); return }
        if (tracking.loading) { notify(Notice("Wait for delivery options to load before copying.")); return }
        val intent = recovery ?: Recovery(draft, address).also { recovery = it }
        // Block flushes already scheduled on the host, then wait for any write in flight.
        recovering = true
        unsaved = false
        work {
            try {
                writing.withLock {
                    if (intent.rejected) return@withLock
                    val copy = recoverCopy(intent)
                    if (!finished && scope.isActive) open(copy)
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

    val emptyReply get() = draft.isEmptyReply(account.signature)
    val canSendAndDone get() = draft.threadId != null && !forwarding
    // An unmarked draft can be a forward even if it has no thread ID.
    private val separateTo by derivedStateOf {
        if (originalComposition && !recoveryPending && from.isNotBlank()) this.draft.separateTo() else null
    }
    val separateHint get() = separateTo?.hint
    val groupSend: GroupSend? get() = if (wasSeparate && draft.hasGroupRecipients) GroupSend(from, draft.preparedForSend()) else null
    val separateSend: SeparateSend? get() {
        val delivery = tracking.shown ?: return null
        return SeparateSend(separateTo?.addresses ?: return null, from, delivery)
    }
    val undoSend get() = if (draft.sendAt == null) undoPreference() else UndoSend.Ten
    val problems get() = draft.problems(account, host.now(), undoSend)
    /** Returns whether the draft can be queued. The screen shows [problems] if not. */
    fun check(): Boolean { checked = true; return canStartWriting && problems.isEmpty() && tracking.shown != null }

    fun send(unconfirmed: () -> Unit = { notify(Notice("Send status unknown. Check Outbox and Sent.")) },
             acknowledgeMissing: Boolean = false,
             onMissing: suspend () -> Unit = { notify(Notice(MISSING_DRAFT)) },
             andDone: Boolean = false,
             undoSend: UndoSend = this.undoSend,
             separate: SeparateSend? = null,
             group: GroupSend? = null,
             onGroupRequired: () -> Unit = { notify(Notice(MailError("groupConfirmationRequired").description)) },
             queued: (Outbox) -> Unit) {
        if (!canStartWriting || emptyReply || (andDone && !canSendAndDone)) return
        if (separate != null && (andDone || group != null || separate != separateSend)) return
        if (separate == null && group != groupSend) { onGroupRequired(); return }
        pendingSendReview = null
        queue(draft, unconfirmed, acknowledgeMissing, onMissing, andDone, undoSend, separate, group, onGroupRequired, queued)
    }

    private fun queue(requested: Draft, unconfirmed: () -> Unit, acknowledgeMissing: Boolean,
                      onMissing: suspend () -> Unit, andDone: Boolean, undoSend: UndoSend,
                      separate: SeparateSend?, group: GroupSend?, onGroupRequired: () -> Unit, queued: (Outbox) -> Unit) = work {
        // A concurrent flush can discover an applied suggestion while this send waits.
        writing.withLock {
            if (finished || recoveryPending || draft !== requested || reconcile()) return@work
        }
        // Only normalize the exact draft approved for sending. A later edit cannot inherit consent.
        val prepared = requested.preparedForSend()
        draft = prepared
        if (!store(saveUntouched = group != null)) return@work
        // Another window can take a separate send back while this editor is open. Save may be the first hint.
        if (separate == null && group != groupSend) { onGroupRequired(); return@work }
        if (!tracking.store(onlyIfChanged = separate != null)) {
            notify(Notice("Not sent. ${tracking.trouble}"))
            return@work
        }
        val submitted = draft
        if (separate != null && (submitted !== prepared || separate != separateSend)) throw MailError("deliveryChanged")
        // “Keep both versions” can reveal a separate send while delivery settings are saving.
        val staleGroup = group != null && (submitted !== prepared || stored != submitted.revision)
        if (separate == null && (group != groupSend || staleGroup)) {
            onGroupRequired()
            return@work
        }
        val item = try {
            engine.queue(submitted, from, expectedRevision = stored,
                acknowledgeMissing = acknowledgeMissing && submitted === prepared, andDone = andDone,
                undoSend = undoSend, separate = separate, acknowledgeGroup = group != null)
        } catch (e: Exception) {
            if (e is MailError) when (e.code) {
                "draftMissing" -> { onMissing(); return@work }
                "groupConfirmationRequired" -> {
                    wasSeparate = true
                    if (separate != null || group != null || groupSend == null) throw e
                    onGroupRequired()
                    return@work
                }
                "senderUnavailable" -> { resolveSender(); throw e }
                "conflict" -> {
                    val provider = try { engine.deliveryIssues(account.id).drafts.any { it.draftId == submitted.id && it.state == "conflict" } }
                        catch (_: MailError) { false }
                    if (provider) throw MailError("draftConflict")
                    problem = e.code
                    throw e
                }
                "deliveryChanged" -> { tracking.reloadAfterChange(); throw e }
                "tooLarge" -> throw if (separate == null) e else MailError("separateTooLarge")
                "invalid", "emptyReply", "originalGone", "originalChanged" -> throw e
            }
            // A queue response may be lost after committing. An outbox item
            // with the same draft ID could be another window's later send.
            // Only an exact editable copy lets this editor stay open.
            val editable = try { engine.openDraft(account.id, submitted.id) == submitted }
                catch (_: Exception) { false }
            if (editable) throw e
            finish()
            unconfirmed()
            if (e is CancellationException) throw e
            return@work
        }
        if (item.state !in setOf("queued", "submitted") || item.ticket.isBlank()) {
            finish()
            unconfirmed()
            return@work
        }
        finish(); queued(item)
    }

    fun attach(files: List<Uri>) = add(files.map { uri -> { room -> host.resolver.pick(uri, room) } })

    fun cancelImport() {
        // A provider can keep reading after cancellation. Release the UI immediately.
        val pending = imports.keys.toList()
        imports.clear()
        pending.forEach { it.cancel() }
    }

    /** Each entry reads one file of at most the given number of bytes. */
    fun add(files: List<suspend (Long) -> Attachment>) {
        if (files.isEmpty() || finished) return
        if (recovering) { notify(Notice("Add the files again after the draft is copied.")); return }
        if (busy) { notify(Notice("Draft busy. Try adding the files again.")); return }
        unsaved = false
        val limit = account.fileBudget
        // Register before add returns so a close or send on the same turn sees the files.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val batch = coroutineContext.job
            try {
                for ((index, read) in files.withIndex()) {
                    ensureActive()
                    imports[batch] = files.size - index
                    try {
                        val file = read(draft.attachments.room(limit))
                        // A discard or suggestion may have started during the read.
                        while (busy) checkNotNull(working).join()
                        ensureActive()
                        // Other batches may have consumed the remaining space.
                        val updated = draft.attachments + file
                        if (!updated.fits(limit)) throw account.fileLimit
                        edit { copy(attachments = updated) }
                    } catch (e: CancellationException) { throw e }
                    catch (e: Exception) {
                        ensureActive()
                        notify(Notice((if (e.code == "attachmentLimit") account.fileLimit else e).description()))
                    }
                }
            } finally { imports.remove(batch) }
        }
    }

    val canStartWriting get() = from.isNotEmpty() && !finished && !busy && !recoveryPending && importing == 0 && writer == null && deviceWriter == null &&
        pairedWriter == null && assist == Assist.Closed
    val canWriteOnDevice get() = engine.device != null && account.id == draft.accountId
    var deviceWriter by mutableStateOf<DeviceWriter?>(null); private set
    fun startDeviceWriting() {
        if (!canWriteOnDevice || !canStartWriting) return
        deviceWriter = DeviceWriter(host, scope, checkNotNull(engine.device), this)
    }

    val canAskComputer get() = account.canPair && account.id == draft.accountId && !draft.threadId.isNullOrBlank()
    // Connected requests need an exact stored draft, even before the first keystroke.
    suspend fun storeForPairing() = canAskComputer && store(saveUntouched = !account.sample)
    var pairedWriter by mutableStateOf<PairingWriter?>(null); private set
    fun askComputer() {
        if (!canAskComputer || !canStartWriting) return
        pairedWriter = PairingWriter(host, scope, engine.pairing, this, ::storeForPairing, engine::thread, ::finishWriting)
    }

    val canUseEndpoint get() = account.id == draft.accountId && engine.endpoints != null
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
        if (finished || busy || recoveryPending) return
        val original = draft.body
        stopWriting()
        edit { copy(body = body) }
        offerUndo(original, body)
    }

    private fun offerUndo(original: String, body: String, message: String = "Suggestion used") {
        notify(Notice(message, "Undo") {
            if (finished || busy || recoveryPending) return@Notice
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
        if (finished || recoveryPending || from.isEmpty() || busy || writer != null || pairedWriter != null || deviceWriter != null) return
        // Stop and Ask again both return to the instruction field.
        cancelSuggestion()
        assist = Assist.Asking
    }

    fun suggest(text: String = instruction) {
        if (finished || recoveryPending || from.isEmpty() || busy || writer != null || pairedWriter != null || deviceWriter != null) return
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
        val version = ++replyVersion
        fun received(messages: List<Message>) = messages.filter { it.folder != "drafts" }
        fun content(messages: List<Message>) = messages.map { listOf(it.id, it.from, it.subject, it.body) }
        val now = try { received(engine.thread(key)) } catch (_: MailError) { emptyList() }
        if (finished || version != replyVersion) return
        val revisions = now.map { it.id to it.revision }
        if (threadRevisions != null && revisions != threadRevisions) {
            writer?.changed()
            deviceWriter?.changed()
            pairedWriter?.changed()
        }
        threadRevisions = revisions
        latest = now.lastOrNull()
        // This window can omit older mail. Only advertise what we have seen.
        val files = now.any { it.attachments.isNotEmpty() }
        conversationAction = when {
            now.size > 1 && files -> "View earlier messages and attachments"
            now.size > 1 -> "View earlier messages"
            files -> "View message and attachments"
            else -> "Review conversation"
        }
        val current = review ?: return
        if (content(now) != content(received(current.thread)) && current.stale == null) current.stale = "This thread has changed."
    }

    /** Puts the reviewed text in the draft. The engine checks it and stores the result in one step. */
    fun accept() {
        val current = review ?: return
        if (!current.canUse) return
        // The engine can reject the suggestion. Other edits still need their autosave.
        work(cancelAutosave = false) {
            // No save may run beside this one, or an older version could replace the result.
            writing.withLock {
                if (finished || recovering || recoveryPending || reconcile() || review !== current || !current.canUse) return@work
                val before = draft
                val expected = before.copy(body = BodyParts(before.body).with(current.text), revision = before.revision + 1)
                val applying = Attempt(expected, before, current)
                attempted = applying
                val used = try {
                    engine.applySuggestion(current.proposal.proposalId, before, current.text.takeIf { it != current.proposal.message },
                        expectedRevision = stored)
                } catch (e: MailError) {
                    if (e.code in setOf("conflict", "unavailable", "denied", "invalid")) {
                        attempted = null
                        if (e.code !in setOf("conflict", "unavailable")) throw e.suggesting()
                        current.stale = "The draft or thread has changed."
                        return@work
                    }
                    if (reconcile()) return@work
                    throw e.suggesting()
                }
                if (used != expected || finished || draft !== before) {
                    problem = "conflict"
                    throw MailError("conflict")
                }
                useSuggestion(before, used, applying)
            }
        }
    }

    private fun useSuggestion(before: Draft, used: Draft, applying: Attempt) {
        draft = used
        acknowledge(used)
        val visible = review
        if (visible != null && (visible !== applying.suggestion || visible.text != applying.submitted)) {
            checkEdit?.cancel()
            visible.stale = "Earlier wording was saved. Copy these changes to keep them."
            offerUndo(before.body, used.body, "Earlier wording saved")
            return
        }
        review = null
        dismiss()
        offerUndo(before.body, used.body)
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
