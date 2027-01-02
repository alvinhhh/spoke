package org.spoke.mail

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.net.Uri
import java.util.UUID
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider.AndroidViewModelFactory.Companion.APPLICATION_KEY
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// WorkManager can be unavailable after a change is already saved. Keep
// foreground mail and Undo independent of background scheduling.
private inline fun backgroundUpdate(action: () -> Unit): Notice? = try {
    action()
    null
} catch (e: CancellationException) {
    throw e
} catch (_: Exception) {
    Notice("Keep Spoke open. Background updates are unavailable.")
}

/** Windows share the store and WorkManager uses one job per deadline, even across accounts. */
internal class DeliveryWakes(private val engine: Engine) {
    class Failure(val due: Long, val delayed: List<String>) {
        fun covers(item: Outbox) = item.due == due || (item.due < due && item.accountId in delayed)
    }
    private val pending = mutableSetOf<Long>()
    private val failed = mutableStateMapOf<Long, Failure>()
    val hasFailures get() = failed.isNotEmpty()
    fun failure(item: Outbox) = failed[item.due] ?: failed.values.firstOrNull { it.covers(item) }
    fun snapshot() = failed.toMap()

    // A registration belongs to the app. Closing the editor or taking back the send must not wait for it.
    fun request(host: Host, due: Long, restoredFor: List<String> = emptyList()) {
        if (!pending.add(due)) return
        host.scope.launch {
            try {
                host.keepDeliveryWake(due)
                failed.remove(due)
            } catch (_: Exception) {
                // A cancelled Operation can still leave a running app without a wake.
                ensureActive()
                // On reopen a provider hold can put the job later than the time printed in Outbox.
                val delayed = restoredFor.filter { id ->
                    try { engine.status(id).retryAfter == due } catch (_: MailError) { false }
                }
                failed[due] = Failure(due, delayed)
            } finally {
                pending.remove(due)
            }
        }
    }

    fun reconcile(beforeRead: Map<Long, Failure>, outbox: List<Outbox>) {
        // A delayed read cannot clear a failure that happened after it started.
        for ((due, failure) in beforeRead) {
            if (failed[due] === failure && outbox.none { it.state == "queued" && failure.covers(it) })
                failed.remove(due)
        }
    }
}

/** Reopens the same store after account changes or a failed launch. */
internal class Shell(private val host: Host, initialTap: ReminderTap? = null, unavailable: Boolean = false) : ViewModel() {
    companion object {
        fun factory(tap: ReminderTap?, unavailable: Boolean = false) = viewModelFactory {
            initializer { Shell(this[APPLICATION_KEY] as Host, tap, unavailable) }
        }
        val Factory = factory(null)
    }

    var mailbox by mutableStateOf<Mailbox?>(null); private set
    var problem by mutableStateOf<String?>(null); private set
    var reminderUnavailable by mutableStateOf(unavailable); private set
    private var pendingTap = initialTap
    val requireMailChoiceOnRestore get() = reminderUnavailable || pendingTap != null
    private var current: Job? = null

    init { if (!reminderUnavailable) open() }

    fun openReminder(tap: ReminderTap) {
        mailbox?.let { it.openReminder(tap); return }
        pendingTap = tap
        if (reminderUnavailable) open()
    }

    fun open(notice: Notice? = null) {
        val returnToSettings = mailbox?.changingAddress == true
        mailbox?.let { pendingTap = it.pendingReminder }
        current?.cancel()
        mailbox = null; problem = null; reminderUnavailable = false
        val job = SupervisorJob(viewModelScope.coroutineContext.job).also { current = it }
        val scope = CoroutineScope(viewModelScope.coroutineContext + job)
        scope.launch {
            try {
                val settings = host.settings()
                val cleanup = if (settings.sample) null else backgroundUpdate { host.unschedule(true) }
                val engine = host.engine(settings.sample)
                val accounts = engine.accountsForStore(settings.sample)
                host.save(settings)
                val scheduling = if (accounts.isEmpty()) null else backgroundUpdate { host.schedule(settings.sample) }
                // Resolve before publishing a window or reading the combined inbox.
                var reminderAccount: String? = null
                while (pendingTap != null) {
                    val tap = checkNotNull(pendingTap)
                    reminderAccount = tap.resolve(engine, settings.sample, accounts)
                    ensureActive()
                    if (pendingTap !== tap) continue
                    pendingTap = null
                    if (reminderAccount == null && accounts.isNotEmpty()) {
                        reminderUnavailable = true
                        return@launch
                    }
                }
                mailbox = Mailbox(host, engine, scope, settings, accounts, reminderAccount, ::open).also {
                    if (returnToSettings && reminderAccount == null) it.show(Place.Settings)
                    it.notice = notice ?: scheduling ?: cleanup
                    it.restoreDeliveryWakes()
                }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.description() }
        }
    }

    /** Runs while a window is visible. */
    suspend fun foreground() = snapshotFlow { mailbox }.collectLatest { it?.foreground() }
    fun flush() { mailbox?.editor?.flush() }
    override fun onCleared() = flush()
}

/** What the list shows. Settings opens over whichever of the others was there. */
internal enum class Place { Mail, Drafts, Outbox, Settings }

/** Saving moves a draft up the list, so its place is only known once the list is read again and it is [listed]. */
internal data class ReturnedDraft(val accountId: String, val id: String, val listed: Boolean = false) {
    fun matches(row: DraftRow) = row.accountId == accountId && row.id == id
}

/** The mail an action applies to. A selection is looked up again when the action runs. */
internal sealed interface Target {
    data object Selection : Target
    data class One(val key: ThreadKey) : Target
}
internal class SenderChoice(val options: List<String>, val newMessage: Boolean = false, val choose: (String) -> Unit)
internal class SavedReplyChoice(val resume: () -> Unit, val startNew: () -> Unit, val cancel: () -> Unit)
internal class OtherReplyChoice(
    val reason: OtherReply, val open: () -> Unit, val startNew: () -> Unit, val cancel: () -> Unit,
)
internal val OtherReply.destination get() = when (this) {
    OtherReply.drafts, OtherReply.withdrawn -> Place.Drafts
    OtherReply.outbox, OtherReply.uncertain -> Place.Outbox
}
internal class Removal(val account: Account, val unsent: Boolean)

// A display preference can hide or reveal cached HTML. Keep comparing the full
// source and manifest, and require both versions before ignoring that toggle.
private fun ReaderContent.samePictures(other: ReaderContent) = this == other ||
    (!version.isNullOrBlank() && !pictures?.version.isNullOrBlank() &&
        (html == null || other.html == null) && copy(html = other.html) == other)

/** Only a tap chooses a message. A list refresh must never retarget an open conversation. */
internal class ThreadVisit(val key: ThreadKey, val fromSearch: Boolean, match: SearchMatch?) {
    var markOnFirstRead = false
    // A watch read can supersede the reread started by a formatting save.
    var afterFormattingRead: ((List<Message>) -> Unit)? = null
    // The inbox row can lag a local save or disappear from a filtered list.
    var savedDraftId by mutableStateOf<String?>(null)
    var hit by mutableStateOf(match?.takeIf { fromSearch && it.folder != "drafts" }); private set
    val matchId get() = hit?.messageId
    private var openingContent: Map<String, ReaderContent>? = null
    class HtmlRetry(val ready: () -> Boolean) {
        var claimed by mutableStateOf(false)
    }
    class OpenBody(message: Message, manual: Boolean) {
        var content = message.readerContent()
            private set
        var manualOnly by mutableStateOf(manual)
        // Only this expansion can retry. A collapse or replacement discards the opportunity.
        var htmlRetry by mutableStateOf<HtmlRetry?>(null)
        var refreshedContent by mutableStateOf<ReaderContent?>(null)
            private set
        private var pendingVersion: String? = null

        fun redisplayed(message: Message) = OpenBody(message, manualOnly).also { next ->
            next.refreshedContent = refreshedContent?.takeIf { it.samePictures(next.content) }
        }

        fun candidate(thread: List<Message>) = thread.singleOrNull { it.id == content.id }?.takeIf {
            it.accountId == content.accountId && it.threadId == content.threadId && it.at == content.at &&
                it.folder == content.folder && it.from == content.from && it.internetId == content.internetId &&
                !it.isUnsent && "spoke:body-unavailable" !in it.labels && !it.pictures?.version.isNullOrBlank()
        }

        // Only a receipt for this expansion can carry permission into the newly stored layout.
        fun refreshed(request: Message, version: String?, thread: List<Message>) {
            if (!request.wantsReaderHtml() || request.readerContent() != content) return
            pendingVersion = version
            finishRead(thread)
        }

        // A storage error can outlive the download. Keep only the version
        // for this expansion until its next successful local read.
        fun awaitRead(version: String?) { pendingVersion = version }
        fun finishRead(thread: List<Message>) {
            val version = pendingVersion ?: return
            pendingVersion = null
            if (version.isBlank()) return
            val saved = candidate(thread)?.takeIf { it.pictures?.version == version } ?: return
            content = saved.readerContent()
            refreshedContent = content
        }
    }
    private val openedBodies = mutableStateMapOf<String, OpenBody>()
    private val htmlAttempts = mutableStateMapOf<String, Boolean>()
    private val retriedFlags = mutableSetOf<String>()

    // Expanding an arrival permits an explicit action, never an automatic download.
    fun openedBody(message: Message) {
        if (message.accountId == key.accountId && message.threadId == key.threadId && !message.isUnsent) {
            openedBodies[message.id] = OpenBody(message, manual = openingContent?.get(message.id) != message.readerContent())
        }
    }
    fun openBody(message: Message) = openedBodies[message.id]?.takeIf { it.content == message.readerContent() }
    fun closedBody(message: Message) {
        if (openBody(message) != null) openedBodies.remove(message.id)
    }
    fun triedHtml(message: Message) = message.id in htmlAttempts
    fun canAutoRefresh(message: Message): Boolean {
        val body = openBody(message) ?: return false
        return message.autoRefreshHtml() && !body.manualOnly &&
            (!triedHtml(message) || body.htmlRetry?.let { !it.claimed && it.ready() } == true)
    }

    fun claimHtmlRefresh(message: Message): Boolean {
        if (!canAutoRefresh(message)) return false
        val retry = openBody(message)?.htmlRetry
        if (retry == null) attemptedHtml(message) else retry.claimed = true
        return true
    }

    fun releaseHtmlRefresh(message: Message) { htmlAttempts.remove(message.id) }

    fun retryFlagChange(previous: Message, saved: Message) {
        if (!previous.contentVersion.isNullOrBlank() && previous.revision != saved.revision &&
            previous.readerContent() == saved.readerContent() && retriedFlags.add(previous.id)) {
            releaseHtmlRefresh(previous)
        }
    }

    fun attemptedHtml(message: Message) {
        if (message.accountId == key.accountId && message.threadId == key.threadId) {
            openBody(message)?.htmlRetry = null
            htmlAttempts[message.id] = true
        }
    }

    private var knownBodies: Map<String, Boolean>? = null
    private var unseenMessages by mutableStateOf(emptySet<String>())
    val hasNewMessage get() = unseenMessages.isNotEmpty()
    private var composeVersions = emptyMap<String, String>()
    // Kept apart, because changed recipients or files must hold back a reply but not Done.
    private var changedMessages by mutableStateOf(emptySet<String>())
    fun hasSeen(message: Message) = message.id !in unseenMessages && message.id !in changedMessages
    /** Set when a reply was refused, until the conversation has scrolled to its latest message. */
    var showLatest by mutableStateOf(false)
    var loadedMessageCount by mutableStateOf(0); private set

    /** New messages and text that replaces a header must enter the viewport before triage. */
    fun checkNewMessages(messages: List<Message>) {
        val delivered = buildMap {
            for (message in messages) {
                if (message.folder != "drafts") put(message.id, "spoke:body-unavailable" !in message.labels)
            }
        }
        val opening = openingContent
        if (opening == null) {
            openingContent = messages.filter { it.accountId == key.accountId && it.threadId == key.threadId && !it.isUnsent }
                .associate { it.id to it.readerContent() }
            val selected = matchId?.let { id -> messages.singleOrNull { it.id == id } }
            // Search opens both rows. Only the target was explicitly selected for a download.
            messages.getOrNull(latestIndex(messages))?.let { latest ->
                openedBody(latest)
                if (selected != null && selected != latest) openBody(latest)?.manualOnly = true
            }
            selected?.let(::openedBody)
        } else {
            val current = messages.associateBy { it.id }
            openingContent = buildMap {
                for ((id, content) in opening) {
                    val shown = current[id]?.readerContent() ?: continue
                    if (content.samePictures(shown)) put(id, if (shown.html == null) content else shown)
                }
            }
            // Retire the old expansion even if a later refresh restores the same message ID.
            for ((id, body) in openedBodies.toMap()) {
                val message = current[id]
                body.finishRead(messages)
                if (message == null || message.readerContent() != body.content) {
                    openedBodies.remove(id)
                    if (message != null && body.content.samePictures(message.readerContent())) {
                        // Retire stale menus, but keep any receipt for this still-open expansion.
                        openedBodies[id] = body.redisplayed(message)
                    } else if (message != null && message.at == body.content.at && message.folder == body.content.folder) {
                        openedBody(message)
                    }
                }
            }
        }
        knownBodies?.let { previous ->
            val arrivals = delivered.filter { (id, complete) ->
                id !in previous || (complete && previous[id] == false)
            }
            unseenMessages = (unseenMessages + arrivals.keys).intersect(delivered.keys)
        }
        knownBodies = delivered
        val versions = messages.mapNotNull { mail -> mail.composeVersion?.let { mail.id to it } }.toMap()
        val changed = versions.filter { (id, version) -> composeVersions[id].let { it != null && it != version } }
        changedMessages = (changedMessages + changed.keys).intersect(delivered.keys)
        composeVersions = composeVersions + versions
        loadedMessageCount = messages.size
    }

    fun acknowledgeMessages(visible: Set<String>) {
        unseenMessages = unseenMessages - visible
        changedMessages = changedMessages - visible
    }

    // A new arrival can scroll into view by itself. Acknowledging it must not authorize remote images.
    fun openedWith(message: Message): Boolean {
        val body = openBody(message) ?: return false
        if (message.pictures?.version.isNullOrBlank()) return false
        return openingContent?.get(message.id)?.samePictures(body.content) == true || body.refreshedContent != null
    }

    fun clearMatch() { hit = null }
    fun checkMatch(messages: List<Message>) {
        val current = hit ?: return
        val message = messages.singleOrNull { current.identifies(key, it) } ?: return clearMatch()
        if (current.field == "body" && current.bodyRange != null && current.bodyHit(key, message) == null) clearMatch()
    }
}

/** The message a reply or forward was offered for. Later mail never takes its place. */
internal class ReplyAnchor(val visit: ThreadVisit, val owner: Account, val source: ComposeSource) {
    fun answers(latest: Message) = latest.composeSource == source && visit.hasSeen(latest)
}

internal class MessageLoad(message: Message, val automatic: Boolean = false) {
    private val content = message.readerContent()
    private val revision = message.revision
    @Volatile var dispatched = false
    var problem by mutableStateOf<String?>(null)
    var beforeShow: (suspend (List<Message>) -> Unit)? = null
    fun sameBody(message: Message) = message.readerContent() == content
    fun matches(message: Message) = message.revision == revision && sameBody(message)
}

internal class ThreadDraftSource(val visit: ThreadVisit, val owner: Account)

internal sealed class ThreadDraftDialog(val source: ThreadDraftSource) {
    class Choice(source: ThreadDraftSource, val startNew: () -> Unit) : ThreadDraftDialog(source)
    class Picker(source: ThreadDraftSource, val page: DraftPage, val offset: Int) : ThreadDraftDialog(source)
    class Review(source: ThreadDraftSource, val row: DraftRow, val pickerOffset: Int?, val reply: ReplyStart,
                 val sender: String) : ThreadDraftDialog(source)
    class Conflict(source: ThreadDraftSource) : ThreadDraftDialog(source)
}

/** Everything on screen for one open store. */
internal class Mailbox(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    settings: Settings, accounts: List<Account>, reminderAccount: String? = null,
    private val reopen: (Notice) -> Unit,
) {
    companion object {
        const val PAGE = 50
        private const val PICKER_PAGE = 20
        private const val CHUNK = 200
        /** The most mail the engine changes at once, and so the most that can be marked. One action then has one Undo. */
        const val SELECTION = 500
        private const val POLL = 2500L
    }

    val sample = settings.sample
    val alerts = host.alerts(sample, engine)
    var savingAlert by mutableStateOf(false); private set
    fun setAlerts(accountId: String, enabled: Boolean) {
        val client = alerts ?: return
        if (savingAlert || removing || account(accountId) == null) return
        savingAlert = true
        work(host.scope) {
            try {
                if (!client.set(accountId, enabled)) notice = Notice("Couldn’t change follow-up alerts.")
            } finally { savingAlert = false }
        }
    }
    val device get() = engine.device
    val writerInstallation by lazy { WriterInstallation(scope) }
    val endpoints = engine.endpoints
    val opens = OpenActivityPages(engine, scope)
    val recentOpens get() = opens.mail
    val tracking = TrackingPages(host, engine.tracking, scope, opens::settingsChanged)
    var settings by mutableStateOf(settings); private set
    var accounts by mutableStateOf(accounts); private set
    val labels by derivedStateOf { accountLabels(this.accounts) }
    var place by mutableStateOf(Place.Mail); private set
    private var beneath = Place.Mail
    private var otherNotice by mutableStateOf<Notice?>(null)
    private var backgroundNotice by mutableStateOf<Notice?>(null)
    private var dismissedWakes by mutableStateOf(emptySet<DeliveryWakes.Failure>())
    private val wakeProblems by derivedStateOf {
        if (sample || !engine.deliveryWakes.hasFailures) emptySet() else shownOutbox.mapNotNull(::wakeProblem).toSet()
    }
    private val wakeNotice by derivedStateOf {
        val problems = wakeProblems
        if (problems.isEmpty() || problems == dismissedWakes) null
        else Notice("Keep Spoke open to send queued mail.", "Retry") {
            if (scope.isActive && !removing) wakeProblems.intersect(problems).forEach {
                engine.deliveryWakes.request(host, it.due, it.delayed)
            }
        }
    }
    private val backInInbox = Notice("Back in Inbox")
    private fun inMailScope(key: ThreadKey) =
        account(key.accountId) != null && (filter == null || filter == key.accountId)
    internal val mailActions = MailActionNotices(inScope = ::inMailScope, elapsed = host::elapsedMillis) { notice === it }
    private val sendNotices = SendNotices(scope, host, eligible = { owner, item ->
        !removing && canChangeSend(item) && account(owner.id) == owner && (filter == null || filter == owner.id)
    }) { finishSendNotice(it, performed = true) }
    val sendUndo: Notice? get() = sendNotices.current
    fun sendNoticeText(shown: Notice): SendNoticeText? {
        if (notice !== shown) return null
        val item = sendNotices.itemFor(shown) ?: return null
        val preview = settings.preview != InboxPreview.None
        val mailbox = listAccountName(item.accountId).takeIf { it.isNotBlank() && (preview || '@' !in it) }
        val current = outbox.firstOrNull(item::sameSend) ?: item
        val status = if (needsDeliveryWake(current)) "${shown.text} · Keep Spoke open" else shown.text
        return item.sendNoticeText(if (mailbox == null) status else "$status · $mailbox", preview)
    }
    var notice: Notice?
        get() = otherNotice ?: sendUndo ?: mailActions.current ?: wakeNotice ?: backgroundNotice
        set(value) {
            if (value != null || otherNotice != null) otherNotice = value
            else if (sendUndo != null) sendUndo?.let(sendNotices::take)
            else if (mailActions.current != null) mailActions.current?.let(mailActions::dismiss)
            else if (wakeNotice != null) dismissedWakes = wakeProblems
            else backgroundNotice = null
        }
    fun finishSendNotice(shown: Notice, performed: Boolean): Boolean {
        if (notice !== shown) return false
        val item = sendNotices.take(shown) ?: return false
        // The notice owns the exact ticket even before the first Outbox refresh.
        if (performed) recoverCurrent(item)
        return true
    }
    /** An error code for a local problem that is not tied to one account. */
    var problem by mutableStateOf<String?>(null); private set
    val pairing by lazy { PairingSetup(host, engine.pairing, scope, sample) { this.accounts } }
    val organizer = engine.organizer
    val records = InboxRecords(host, organizer, scope, required = { id ->
        wholeInbox && page?.rows?.isEmpty() == true && (filter == null || filter == id)
    }) { this.accounts }
    val sync = Sync(host, engine, { this.accounts }, alerts,
        showingAccounts = { place == Place.Settings }, changed = ::afterSync)
    private var syncRefresh: Job? = null
    private var listChanged = false

    /** Combine a burst of provider pages, letting a foreground read finish first. */
    fun afterSync() {
        listChanged = true
        if (syncRefresh?.isActive == true) return
        // Show the first page as soon as it arrives, including a provider's
        // confirmation that an inbox has just been cleared.
        val emptyInbox = page?.rows?.isEmpty() == true && folder == Folder.inbox && !searching
        syncRefresh = scope.launch {
            if (!emptyInbox) delay(300)
            loading?.join()
            reader?.join()
            if (listChanged && !reading) reload()
            loadBoxes()
            records.refresh()
        }
    }

    val writing = Writing(host, engine, scope, ::account, { notice = it }) { draft, sender ->
        if (editor == null) account(draft.accountId)?.let { edit(it, draft, expectedSender = sender) } else {
            refreshBoxes()
            notice = Notice("The reply is in Drafts.")
        }
    }

    fun account(id: String) = accounts.find { it.id == id }
    fun change(settings: Settings) { this.settings = settings; host.save(settings) }
    fun now() = host.now()
    /** The time to the minute. Reading it keeps labels such as Today right after midnight. */
    var minute by mutableLongStateOf(host.now()); private set

    private fun work(on: CoroutineScope = scope, action: suspend () -> Unit) = on.launch {
        try { action() }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { notice = Notice(e.description()) }
    }

    // Engine reads use a different dispatcher from edits. Wait only for the account
    // being opened, without holding an engine lock or tying a save to the reader job.
    private class DisplayWrite(val prefs: ImagePreferences, val job: Job)
    private val savingDisplay = mutableStateMapOf<String, DisplayWrite>()

    private suspend fun awaitDisplay(id: String) {
        while (true) (savingDisplay[id] ?: return).job.join()
    }

    suspend fun readDisplay(prefs: ImagePreferences) {
        if (prefs.busy) return // A reopened dialog already observes its own pending save.
        awaitDisplay(prefs.owner.id)
        if (!prefs.dialogClosed) prefs.status()
    }

    fun imagePreferences(owner: Account, source: ThreadVisit? = null): ImagePreferences {
        val pending = savingDisplay[owner.id]?.prefs
        if (source == null && pending?.owner == owner && pending.visit == null) return pending
        return ImagePreferences(engine, owner, source) {
            scope.isActive && !removing && account(owner.id) == owner && owner.sample == sample &&
                if (source == null) place == Place.Settings
                else visible && place == Place.Mail && visit === source && source.key.accountId == owner.id &&
                    (filter == null || filter == owner.id) && editor == null && setup == null && labeling == null &&
                    contactPreview == null && savingDisplay[owner.id]?.let { it.prefs.visit !== source } != true
        }
    }

    fun setMailboxImages(prefs: ImagePreferences, always: Boolean) {
        val settings = prefs.settings ?: return
        if (place == Place.Settings && settings.always != always) saveImages(prefs) { prefs.setAlways(always) }
    }

    fun removeImageSender(prefs: ImagePreferences, sender: String) {
        if (place == Place.Settings && sender in prefs.settings?.senders.orEmpty()) saveImages(prefs) { prefs.remove(sender) }
    }

    fun allowRemoteImages(prefs: ImagePreferences, message: Message, body: ThreadVisit.OpenBody,
                          version: Int, forAccount: Boolean, reading: () -> Boolean) {
        val source = prefs.visit ?: return
        val pictures = message.pictures ?: return
        // Bind the menu to this expansion and the policy that was shown before the tap.
        fun selected() = prefs.current() && visit === source && source.openBody(message) === body &&
            messages.singleOrNull { it.id == message.id } == message && prefs.revocation == version && reading()
        if (place != Place.Mail || source.key.accountId != prefs.owner.id || !source.openedWith(message) ||
            message.isUnsent || "spoke:body-unavailable" in message.labels || pictures.items.none { it.remote } ||
            (!forAccount && pictures.sender.isNullOrBlank()) || !selected()) return
        val policy = prefs.policy(message) ?: return
        if (policy.onceOnly || policy.allowed) return
        saveImages(prefs, ::selected) {
            if (forAccount) prefs.setAlways(true, from = message) else prefs.allow(message)
        }
    }

    private fun saveImages(prefs: ImagePreferences, inlineError: () -> Boolean = { false },
                           save: suspend () -> Boolean) =
        saveDisplay(prefs, "Couldn’t update remote image settings.", inlineError, save)

    // Saving outlives the dialog. Settings can cover an open thread without ending its visit.
    fun setFormatted(prefs: ImagePreferences, formatted: Boolean) {
        val settings = prefs.settings ?: return
        if (place == Place.Settings && settings.formatted != formatted) saveFormatting(prefs) { prefs.setFormatted(formatted) }
    }

    fun allowFormattedSender(prefs: ImagePreferences, message: Message,
                             body: ThreadVisit.OpenBody? = prefs.visit?.openBody(message), reading: () -> Boolean = { true }) {
        val sender = message.formattingOffer() ?: return
        val source = prefs.visit ?: return
        if (body == null) return
        if (place != Place.Mail || opened != ThreadKey(prefs.owner.id, message.threadId) ||
            message.accountId != prefs.owner.id || messages.singleOrNull { it.id == message.id } != message) return
        fun selected() = prefs.current() && visit === source && source.openBody(message) === body && reading()
        if (!selected()) return
        saveFormatting(prefs, onRead = { stored ->
            // Saving the preference may reveal an existing fragment. Only the tapped, still-visible
            // copy may need a download, including a short letter or a previous failed attempt.
            val saved = stored.singleOrNull { it.id == message.id }
            if (!prefs.failed && selected() && saved != null && saved.readerContent() == message.readerContent() &&
                saved.wantsReaderHtml() && prefs.settings?.formats(saved) == true) {
                scope.launch(start = CoroutineStart.UNDISPATCHED) {
                    // Another row may still own the loader while this save finishes.
                    val active = messageLoad
                    if (active?.automatic == true && !active.matches(saved)) messageLoader?.join()
                    startMessageLoad(source, saved, automatic = false, reading = ::selected, senderRequest = true)
                }
            }
        }) {
            val saved = prefs.setFormattedSender(sender, true)
            if (saved && visit === source) {
                // Other expanded letters from this sender may now become eligible too.
                // The preference change itself only requests the one that was tapped.
                for (shown in messages) {
                    if (shown.formatSender == sender) source.openBody(shown)?.manualOnly = true
                }
            }
            saved
        }
    }

    fun removeFormattedSender(prefs: ImagePreferences, sender: String) {
        if (place == Place.Settings && sender in prefs.settings?.formattedSenders.orEmpty()) {
            saveFormatting(prefs) { prefs.setFormattedSender(sender, false) }
        }
    }

    private fun saveFormatting(prefs: ImagePreferences, onRead: ((List<Message>) -> Unit)? = null,
                               save: suspend () -> Boolean) {
        val source = visit
        val failure = if (place == Place.Settings) "Couldn’t update formatting settings."
            else "Couldn’t save formatting for this sender."
        saveDisplay(prefs, failure) {
            val saved = save()
            if (saved && source != null && visit === source && source.key.accountId == prefs.owner.id &&
                account(prefs.owner.id) == prefs.owner && !removing && !changingAddress) {
                source.afterFormattingRead = onRead
                loadThread()
            }
            saved
        }
    }

    private fun saveDisplay(prefs: ImagePreferences, failure: String, inlineError: () -> Boolean = { false },
                            save: suspend () -> Boolean) {
        if (!prefs.current() || prefs.busy || prefs.owner.sample || changingAddress ||
            account(prefs.owner.id) != prefs.owner) return
        val inSettings = place == Place.Settings
        val id = prefs.owner.id
        if (id in savingDisplay || inSettings && prefs.dialogClosed) return
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            savingDisplay[id] = DisplayWrite(prefs, coroutineContext.job)
            try {
                if (!save() && account(id) == prefs.owner && !removing && !changingAddress) {
                    val shown = if (inSettings) prefs.current() && !prefs.dialogClosed else inlineError()
                    if (!shown) notice = Notice(failure)
                }
            } finally { savingDisplay.remove(id) }
        }
    }

    val inboxCounts = InboxCountStore(engine::inboxCounts)
    var visible by mutableStateOf(false)
        private set
    suspend fun foreground() = coroutineScope {
        visible = true
        updateDraftView()
        try {
            launch { sync.run { filter } }
            alerts?.refresh()
            watch()
        } finally {
            visible = false
            if (openingThreadDraft || threadDraftDialog != null) {
                cancelThreadDraft()
                resumeReminder()
            }
            updateDraftView()
        }
    }

    // A list refresh can finish while paused without updating the open thread or editor.
    private var watchedVersion: Long? = null

    /** Notices changes made by syncing, background work or another window. */
    private suspend fun watch() {
        if (watchedVersion == null) {
            watchedVersion = page?.version ?: 0
            delay(POLL)
        }
        // On return, read changes made while the window was stopped before waiting for another poll.
        while (true) {
            // A day can have ended. Sample mail has no sync that would notice.
            if (now() / 60 != minute / 60) { minute = now(); records.refresh(); alerts?.refresh() }
            try {
                if (sample) engine.tick()
                val changes = engine.changes(checkNotNull(watchedVersion))
                if (changes.version != watchedVersion) {
                    alerts?.refresh()
                    if (opened?.let(changes::affectsMessages) == true) loadThread()
                    // Keep the comparison page and any active file picker
                    // mounted when sync changed a different conversation.
                    editor?.let { current ->
                        val key = current.draft.key
                        if (key != null && changes.affectsMessages(key)) current.threadChanged()
                    }
                    loadBoxes()
                    watchedVersion = changes.version
                } else if (boxProblem != null) {
                    // The last read may have missed the first queued message.
                    if (boxes?.isActive != true) loadBoxes()
                } else if (outbox.isNotEmpty()) {
                    // Waiting for a scheduled send needn't reread every draft excerpt.
                    val view = draftView
                    if (view == null || engine.outbox() != outbox && draftView === view) loadBoxes()
                }
                if (page != null && page?.version != changes.version && !reading) reload()
                problem = null
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.code }
            delay(POLL)
        }
    }

    // List

    /** Null shows every account. It also applies to drafts and the outbox. */
    var filter by mutableStateOf(reminderAccount); private set
    var folder by mutableStateOf(if (reminderAccount == null) Folder.inbox else Folder.reminders); private set
    /** Leaves read mail out of the inbox. A search still covers all mail. */
    var unreadOnly by mutableStateOf(false); private set
    var searching by mutableStateOf(false); private set
    var searchInput by mutableStateOf(TextFieldValue()); private set
    val query get() = searchInput.text
    val searchTokens by derivedStateOf { SearchTokens(query) }
    /** The part of [query] that is complete enough to search for. */
    val terms get() = searchTokens.terms
    /** The From field, while it is open. It belongs to the account and the filter it was opened for. */
    var senderEdit by mutableStateOf<SenderEdit?>(null); private set
    /** Only here does an empty list mean an empty inbox. */
    private val wholeInbox get() = folder == Folder.inbox && !unreadOnly && terms.isEmpty()
    private fun inUnreadInbox(key: ThreadKey) = place == Place.Mail && folder == Folder.inbox &&
        unreadOnly && !searching && terms.isEmpty() && account(key.accountId) != null &&
        (filter == null || filter == key.accountId)
    private var loadedPage by mutableStateOf<Page?>(null)
    // Retain the pre-open row only until the list catches up with the automatic read.
    private var openedUnread: Row? = null
    // A sync can pause without changing any rows or the stored list version.
    val page: Page? by derivedStateOf {
        val loaded = loadedPage ?: return@derivedStateOf null
        if (loaded.incomplete) return@derivedStateOf loaded
        val unfinished = this.accounts.any { (filter == null || filter == it.id) && sync.health[it.id]?.incomplete == true }
        if (unfinished) loaded.copy(incomplete = true) else loaded
    }
    var reading by mutableStateOf(false); private set
    /** An error code. */
    var listProblem by mutableStateOf<String?>(null); private set
    /** Null outside selection mode. */
    private var selection by mutableStateOf<Set<ThreadKey>?>(null)
    var selected: Set<ThreadKey>?
        get() = selection
        private set(value) {
            if (selection != value) clearCompose()
            selection = value
        }
    /** Changes whenever the list shows something else, so the screen returns to the top. */
    val listing get() = listOf(filter, folder, unreadOnly, terms)
    private var window = PAGE
    private var loading: Job? = null
    private var pendingEdits = 0
    val inboxSettling get() = reading || pendingEdits > 0 || records.reading || sync.refreshing

    /** Fetches everything the list has been extended to, so new mail never shortens it. */
    fun reload(wait: Long = 0) = loadList(wait)
    private fun loadList(wait: Long, restored: ThreadKey? = null) {
        loading?.cancel()
        if (accounts.isEmpty()) return
        // The last edit reloads the current view, including any new search or account.
        if (pendingEdits > 0) { reading = page == null; return }
        reading = true
        loading = scope.launch {
            try {
                delay(wait)
                listChanged = false
                val next = fetch(window)
                window = maxOf(window, next.rows.size)
                show(next)
                listProblem = null
                // A failed or partial mark-read can put the row back in Unread after all.
                if (restored != null && inUnreadInbox(restored) && opened == null && notice == null &&
                    next.rows.none { it.key == restored }) notice = backInInbox
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { listProblem = if (e.code == "invalid" && terms.isNotEmpty()) "search" else e.code }
            reading = false
        }
    }
    fun more() {
        val rows = page?.takeIf { it.more }?.rows?.size ?: return
        // A reload that is under way would stop too early, so a longer one takes its place.
        if (reading && window >= rows + PAGE) return
        window = rows + PAGE
        reload()
    }
    private suspend fun fetch(count: Int): Page {
        val text = terms
        val unread = unreadOnly && folder == Folder.inbox && text.isEmpty()
        val first = engine.list(filter, folder, text, minOf(count, CHUNK), unreadInbox = unread)
        if (!first.more || first.rows.isEmpty()) return first
        val rows = first.rows.toMutableList()
        val seen = rows.mapTo(HashSet()) { it.key }
        var offset = rows.size
        var more = true
        var incomplete = first.incomplete
        var offline = first.offline
        var offlineAccounts = first.offlineAccounts
        while (more && (offset < count || selectionContinues(rows, seen))) {
            val part = if (offset < count) minOf(count - offset, CHUNK) else PAGE
            val next = engine.list(filter, folder, text, part, offset, unread)
            // Arrivals can repeat a boundary row. Advance by the provider's page size,
            // keeping the first version so the next poll notices a concurrent change.
            val previousSize = rows.size
            next.rows.filterTo(rows) { seen.add(it.key) }
            if (next.more && rows.size == previousSize) throw MailError("unavailable")
            offset += next.rows.size
            more = next.more
            incomplete = incomplete || next.incomplete
            offline = offline || next.offline
            if (next.offlineAccounts.isNotEmpty()) offlineAccounts = offlineAccounts + next.offlineAccounts
        }
        return first.copy(rows = rows, more = more, incomplete = incomplete, offline = offline,
            offlineAccounts = if (offline) emptySet() else offlineAccounts)
    }
    /** New mail can push marked rows past the loaded window. The list is ordered, so looking for them ends where they were. */
    private fun selectionContinues(rows: List<Row>, found: Set<ThreadKey>): Boolean {
        val chosen = selected.orEmpty()
        if (chosen.isEmpty()) return false
        val missing = page?.rows?.lastOrNull { it.key in chosen && it.key !in found } ?: return false
        val last = rows.lastOrNull() ?: return false
        // A newer related conversation can follow an older literal match.
        if (last.related != missing.related) return missing.related
        if (folder != Folder.reminders || terms.isNotEmpty()) return last.at >= missing.at
        val due = missing.followUp?.due ?: return last.at >= missing.at
        return last.followUp?.let { it.due <= due } == true
    }
    private fun show(next: Page) {
        openedUnread = null
        loadedPage = next
        // An empty Inbox needs current provider completeness even when history counting is paused.
        if (wholeInbox && next.rows.isEmpty()) records.refresh()
        inboxCounts.version = next.version
        staleFollowUpRows = emptySet()
        val chosen = selected ?: return
        val visible = next.rows.mapTo(HashSet()) { it.key }
        // Mail that has left the list also leaves the selection.
        if (chosen.isNotEmpty()) selected = chosen.filterTo(mutableSetOf()) { it in visible }.ifEmpty { null }
    }
    private fun restart(wait: Long = 0, count: Int = PAGE) {
        if (otherNotice === backInInbox) otherNotice = null
        openedUnread = null
        window = count; loadedPage = null; selected = null; listProblem = null; reload(wait)
    }

    fun refresh() { reload(); sync.refresh(filter) }

    var pendingReminder: ReminderTap? = null; private set
    private var resolvingTap: Job? = null

    fun openReminder(tap: ReminderTap) {
        resolvingTap?.cancel()
        pendingReminder = tap
        resumeReminder()
    }

    private fun reminderBlocked() = setup != null || labeling != null || signingIn != null ||
        refreshingAccounts || changingAddress || removal != null || removing ||
        writing.page != null || writing.using || writing.asking != null

    private val composeInProgress get() = preparingEditor || editor != null || senderChoice != null ||
        savedReply != null || otherReply != null || threadDraftDialog != null || openingThreadDraft

    private fun resumeReminder() {
        val tap = pendingReminder ?: return
        // Keep only the tap. The group may expire while a draft loads, a dialog is open or a save fails.
        if (composeInProgress) return
        resolvingTap = scope.launch {
            while (isActive) {
                if (reminderBlocked()) snapshotFlow { reminderBlocked() }.first { !it }
                val version = composeVersion
                val previous = listing
                val previousPlace = place
                val wasSearching = searching
                val owners = accounts
                val id = tap.resolve(engine, sample, owners)
                ensureActive()
                // A protected screen may have opened during the read. Discard its result, not the tap.
                if (reminderBlocked() || owners !== accounts) continue
                pendingReminder = null
                if (id != null && version == composeVersion && previous == listing &&
                    previousPlace == place && wasSearching == searching) {
                    choose(id, Folder.reminders)
                }
                return@launch
            }
        }
    }

    private fun selectAccount(account: String?) {
        filter = account
        mailActions.scopeChanged()
        checkSenderEdit()
        recentOpens.select(account, accounts)
        val current = followUpNotice ?: return
        if (account != null && account != current.key.accountId) {
            if (notice === current.message) notice = null
            followUpNotice = null
        }
    }

    /** Folder links follow the permanent account. A notification or explicit choice supplies its own. */
    fun chooseFolder(view: Folder) = choose(folderAccount, view)

    fun choose(account: String?, view: Folder = folder) {
        forgetSearchOrigin()
        stopProvider()
        place = Place.Mail; selectAccount(account); folder = view; unreadOnly = false; searchInput = TextFieldValue(); searching = false; senderEdit = null
        updateDraftView()
        closeThread(); restart()
    }
    /** Shows one account or all of them, and keeps the view and the search. */
    fun narrow(account: String?, forSearch: Boolean = false) {
        if (forSearch) {
            if (!searching || account == filter || (account != null && this.account(account) == null)) return
            keepSearchOrigin()
        } else forgetSearchOrigin()
        stopProvider(clearDescription = account != filter)
        selectAccount(account); updateDraftView(); closeThread(); restart()
    }
    /** Switches the inbox between unread and all mail. The account and an open thread stay. */
    fun toggleUnread() {
        if (place != Place.Mail || folder != Folder.inbox || searching) return
        forgetSearchOrigin()
        unreadOnly = !unreadOnly
        restart()
    }
    /** A folder link follows the permanent mailbox. A reply's Outbox link follows the open thread. */
    fun showBox(next: Place) = show(next, folderAccount)
    fun show(next: Place) = show(next, filter)
    private fun show(next: Place, account: String?) {
        selected = null
        if (next == Place.Settings) {
            if (place != next) reconnectProblem = null
            recentOpens.select(filter, accounts, force = true)
            clearCompose()
            if (place != next) beneath = place
            accounts.filterNot { it.sample }.forEach { work { sync.reread(it.id) } }
        } else { finishSearch(account); closeThread() }
        place = next
        updateDraftView(refresh = next == Place.Drafts || next == Place.Outbox)
    }
    /** Something failed to send, perhaps from a mailbox that is not on screen. */
    fun showStuck() { show(Place.Outbox); if (filter != null) narrow(null) }

    /** Whether [back] stays inside the app. */
    val inside get() = setup != null || editor != null || labeling != null || opened != null || selected != null || searching || place != Place.Mail || folder != Folder.inbox || unreadOnly
    fun back() {
        when {
            setup != null -> if (signingIn != null) cancelSignIn() else if (setup?.back() == false) adding = null
            editor != null -> closeEditor()
            labeling != null -> if (labeling?.back() == false) labeling = null
            place == Place.Settings -> { recentOpens.select(filter, accounts, force = true); place = beneath; updateDraftView() }
            contactPreview != null -> contactPreview = null
            selected != null -> stopSelecting()
            opened != null -> closeThread()
            senderEdit != null -> senderEdit = null
            searching -> closeSearch()
            else -> choose(filter, Folder.inbox)
        }
    }

    private class SearchOrigin(val owner: Account?, val folder: Folder, val window: Int, var position: MailPosition?)
    private var beforeSearch by mutableStateOf<SearchOrigin?>(null)
    var returnPosition: MailPosition? = null; private set

    // The same ID may now refer to a newly connected account.
    private val searchOrigin get() = beforeSearch?.takeIf {
        it.folder == folder && (it.owner == null || account(it.owner.id) === it.owner)
    }
    val folderAccount: String? get() {
        val origin = searchOrigin
        return if (origin != null) origin.owner?.id else filter?.takeIf { account(it) != null }
    }

    private fun forgetSearchOrigin() {
        beforeSearch = null
        returnPosition = null
    }

    private fun keepSearchOrigin() {
        // A permanent switch during search replaces the original mailbox and starts at the top.
        if (beforeSearch == null) beforeSearch = SearchOrigin(filter?.let(::account), folder, PAGE, MailPosition(null, 0, 0))
    }

    fun rememberSearchPosition(read: () -> MailPosition) {
        val origin = beforeSearch ?: return
        if (origin.position == null) origin.position = read()
    }

    fun takeReturnPosition() = returnPosition.also { returnPosition = null }

    fun openSearch() {
        if (!searching) {
            beforeSearch = SearchOrigin(filter?.let(::account), folder, window, returnPosition)
            returnPosition = null
        }
        searching = true
        selected = null
    }
    fun closeSearch() {
        val target = folderAccount
        if (target != filter) closeThread()
        finishSearch(target, searchOrigin)
    }

    private fun finishSearch(target: String?, origin: SearchOrigin? = null) {
        beforeSearch = null
        returnPosition = origin?.position
        val switched = target != filter
        val count = origin?.window ?: PAGE
        val searched = terms.isNotEmpty()
        searching = false
        selected = null
        senderEdit = null
        stopProvider()
        searchInput = TextFieldValue()
        if (switched) {
            selectAccount(target)
            updateDraftView()
        } else if (searched) visit?.clearMatch()
        if (switched || searched || count > window) restart(count = count)
    }
    // Losing focus can deliver a final selection or composition event for the old field.
    fun editSearch(previous: String, next: String) = editSearch(previous, TextFieldValue(next, TextRange(next.length)))
    fun editSearch(previous: String, next: TextFieldValue): Boolean {
        if (!searching || query != previous) return false
        if (next.text == previous) searchInput = next else search(next, 80)
        return true
    }
    fun search(text: String, wait: Long = 80) = search(TextFieldValue(text, TextRange(text.length)), wait)
    private fun search(input: TextFieldValue, wait: Long) {
        val before = terms
        searchInput = input
        checkSenderEdit()
        // A space or half of a filter changes nothing yet.
        if (terms != before) { visit?.clearMatch(); stopProvider(); restart(wait) }
    }
    private fun canEditFilters(): Boolean {
        if (!searching) return false
        if (!searchTokens.openQuote) return true
        notice = Notice("Close the quotation mark before changing filters.")
        return false
    }
    private fun applyFilter(input: TextFieldValue): Boolean {
        // A replacement can take more bytes without being longer.
        val size = input.text.toByteArray().size
        if (size > 2048 && size > query.toByteArray().size) {
            notice = Notice("Shorten the search to add a filter.")
            return false
        }
        search(input, 0)
        return true
    }
    fun toggleSearch(flag: SearchFlag) {
        if (canEditFilters()) applyFilter(searchTokens.toggle(flag, searchInput.selection))
    }
    fun clearSearchFlags(previous: String) {
        if (query != previous || !searchTokens.hasFlags || !canEditFilters()) return
        search(searchTokens.clearFlags(searchInput.selection), 0)
    }
    private fun checkSenderEdit() {
        val edit = senderEdit ?: return
        val senders = searchTokens.senders
        val current = searching && terms.isNotEmpty() && edit.account == filter &&
            if (edit.editing == null) senders.isEmpty() else edit.editing in senders
        if (!current) senderEdit = null
    }
    /** Opens the From field for one of the senders in the search, or for the first one. */
    fun editSender(sender: SearchSender? = null) {
        val open = senderEdit
        if (open != null && open.editing == sender) { open.focusing = true; return }
        if (terms.isEmpty() || !canEditFilters()) return
        senderEdit = SenderEdit(filter, sender)
        checkSenderEdit()
    }
    fun cancelSender(edit: SenderEdit) { if (senderEdit === edit) senderEdit = null }
    /** Whether the field is finished. It stays open when the search cannot take the sender yet. */
    fun applySender(edit: SenderEdit): Boolean {
        if (senderEdit !== edit || !edit.ready) return false
        if (edit.changed && (!canEditFilters() ||
                !applyFilter(searchTokens.withSender(edit.editing, edit.value, searchInput.selection)))) return false
        senderEdit = null
        return true
    }
    fun removeSender(sender: SearchSender): Boolean {
        if (sender !in searchTokens.senders || !canEditFilters()) return false
        search(searchTokens.withoutSender(sender, searchInput.selection), 0)
        return true
    }
    /** A second field would turn a pending prefix or partial date into an invalid search. */
    fun narrowSearch(filter: String) {
        if (!canEditFilters()) return
        if (searchTokens.pending) {
            notice = Notice("Finish the current filter first.")
            return
        }
        val space = if (query.isEmpty() || query.last().isWhitespace()) "" else " "
        val value = query + space + filter + if (filter.endsWith(':')) "" else " "
        applyFilter(TextFieldValue(value, TextRange(value.length)))
    }

    private var remote by mutableStateOf<Job?>(null)
    val searchingProvider get() = remote != null
    // Null before the first request. A missing answer after that can be retried.
    private var providerResults by mutableStateOf<Map<String, SyncResult>?>(null)
    private fun stopProvider(clearDescription: Boolean = true) {
        if (clearDescription) writing.search.clear()
        remote?.cancel()
        remote = null
        providerResults = null
    }
    /** The accounts on screen whose provider can also search mail that is not on this device. */
    private val elsewhere by derivedStateOf {
        this.accounts.filter { !it.sample && !it.provider.standard && (filter == null || it.id == filter) }
    }
    private val remainingProviders by derivedStateOf { elsewhere.filter { providerResults?.get(it.id)?.more != false } }
    val providerAction get() = when {
        remainingProviders.isEmpty() -> null
        providerResults == null -> "Search mail not on this device"
        providerResults.orEmpty().values.any { it.more } -> "Find more online"
        else -> "Retry online search"
    }
    val providerLimited get() = providerResults.orEmpty().values.any { it.limited }
    val providerPending get() = providerResults != null && remainingProviders.isNotEmpty()
    val incompleteSearch get() = terms.isNotEmpty() && elsewhere.isNotEmpty() &&
        (providerPending || providerLimited || (page?.incomplete ?: providerResults.orEmpty().values.any { it.incomplete }))

    /** One page per unfinished account. The provider keeps the cursor for these exact terms. */
    fun searchProvider() {
        val text = terms
        val providers = elsewhere
        val pending = remainingProviders
        if (text.isEmpty() || searchingProvider || pending.isEmpty() || removing || !scope.isActive) return
        if (providerResults == null) providerResults = emptyMap()
        remote = scope.launch(start = CoroutineStart.LAZY) {
            val request = coroutineContext.job
            fun current() = isActive && remote === request && terms == text && elsewhere == providers && !removing
            try {
                for (account in pending) {
                    if (!current()) return@launch
                    val result = try { host.auth.search(engine, account, text) }
                    catch (e: CancellationException) { throw e }
                    catch (e: Exception) {
                        if (!current()) return@launch
                        notice = Notice("${labels[account.id]}: ${e.description()}")
                        if (e.code == "addressChanged") work { sync.reread(account.id) }
                        null
                    }
                    if (!current()) return@launch
                    if (result != null) {
                        // The next list reflects any downloads since this response.
                        if (result.incomplete && loadedPage?.incomplete == false) loadedPage = loadedPage?.copy(incomplete = true)
                        providerResults = providerResults.orEmpty() + (account.id to result)
                        // Newer hits can push a selected row past the end of the loaded window.
                        window += result.changed
                    }
                    // A failed request may still have saved some mail.
                    reload()
                }
            } finally {
                if (remote === request) remote = null
            }
        }
        remote?.start()
    }

    fun startSelecting() { selected = emptySet() }
    fun stopSelecting() { selected = null }
    /** What [selectAll] would mark. Null when that adds nothing, or would unmark mail further down. */
    val selectAllLabel: String? get() {
        val current = page ?: return null
        val chosen = selected.orEmpty()
        val first = current.rows.take(SELECTION).mapTo(HashSet()) { it.key }
        return when {
            chosen.size >= first.size || !first.containsAll(chosen) -> null
            current.rows.size > SELECTION -> "Select first $SELECTION"
            current.more || current.incomplete -> "Select all loaded"
            else -> "Select all"
        }
    }
    /** Marks loaded rows only, from the top. Mail that loads or arrives later stays unmarked. */
    fun selectAll() {
        if (selectAllLabel != null) selected = page?.rows.orEmpty().take(SELECTION).mapTo(mutableSetOf()) { it.key }
    }
    /** Unmarks everything and keeps selecting. */
    fun clearSelection() { if (selected != null) selected = emptySet() }
    fun toggle(key: ThreadKey) {
        val chosen = selected.orEmpty()
        if (key !in chosen && chosen.size >= SELECTION) {
            notice = Notice("You can select up to $SELECTION threads at a time.")
            return
        }
        selected = if (key in chosen) (chosen - key).ifEmpty { null } else chosen + key
    }

    // Actions

    private fun keys(target: Target) = when (target) {
        is Target.One -> listOf(target.key)
        Target.Selection -> page?.rows.orEmpty().map { it.key }.filter { it in selected.orEmpty() }
    }
    fun rows(target: Target) = keys(target).toSet().let { keys -> page?.rows.orEmpty().filter { it.key in keys } }

    internal fun inInbox(key: ThreadKey): Boolean = page?.rows?.find { it.key == key }?.isInInbox
        ?: (opened == key && messages.any { it.folder == "inbox" })

    fun canDone(target: Target): Boolean {
        val keys = keys(target)
        return keys.isNotEmpty() && keys.all { key ->
            inInbox(key) && (opened != key || visit?.hasNewMessage == false &&
                page?.rows?.find { it.key == key }?.let { row ->
                    row.count <= (visit?.loadedMessageCount ?: 0) && (row.folder == "drafts" ||
                        row.at <= (messages.lastOrNull { it.folder != "drafts" }?.at ?: Long.MIN_VALUE))
                } != false)
        }
    }

    fun canRestoreToInbox(key: ThreadKey): Boolean {
        val row = page?.rows?.find { it.key == key }
        if (row?.isInInbox == true) return false
        // Only the unfiltered Done list guarantees an archived message behind a newer Sent reply.
        if (row != null && terms.isEmpty()) return folder == Folder.archive || row.folder == "archive"
        if (opened == key && messages.isNotEmpty()) {
            return messages.none { it.folder == "inbox" } && messages.any { it.folder == "archive" }
        }
        return row?.folder == "archive" || row?.matchFor(terms)?.folder == "archive"
    }

    fun act(target: Target, action: Mutation) {
        if ((action.kind == "archive" || action.kind == "move" && action.folder == "archive") && !canDone(target)) return
        val (one, many) = when (action.kind) {
            "archive" -> "Moved to Done" to "moved to Done"
            "trash" -> "Moved to Trash" to "moved to Trash"
            "move" -> Folder.valueOf(requireNotNull(action.folder)).title.let { "Moved to $it" to "moved to $it" }
            "read" -> if (action.value == true) "Marked read" to "marked read" else "Marked unread" to "marked unread"
            "star" -> if (action.value == true) "Starred" to "starred" else "Star removed" to "unstarred"
            else -> if (action.value == true) "Label “${action.label}” added" to "labeled “${action.label}”"
                else "Label “${action.label}” removed" to "no longer labeled “${action.label}”"
        }
        val moves = action.kind in setOf("archive", "trash", "move")
        perform(target, one, many, hides = moves && action.folder != Folder.inbox.name,
            closes = moves || (action.kind == "read" && action.value == false),
            destination = when {
                action.kind == "archive" -> Folder.archive
                action.kind == "move" -> Folder.valueOf(requireNotNull(action.folder))
                else -> null
            },
            preview = { row -> when (action.kind) {
                "read" -> row.copy(unread = action.value == false)
                "star" -> row.copy(starred = action.value == true)
                "archive", "trash" -> row.copy(inInbox = false)
                "move" -> row.copy(inInbox = action.folder == "inbox")
                else -> row
            } }) { engine.mutate(it, action) }
    }
    fun snooze(target: Target, until: Long, label: String) {
        if (until <= now()) { notice = Notice("Choose a future time."); return }
        perform(target, "Snoozed until $label", "snoozed until $label", hides = true, closes = true) { engine.snooze(it, until) }
        scheduleWake(until)
    }
    // A dismissal or accessibility action can finish after a page refresh.
    private fun currentRow(row: Row): Row? {
        if (place != Place.Mail || filter != null && filter != row.accountId || account(row.accountId) == null) return null
        return page?.rows?.find { it.key == row.key }?.takeIf {
            it.count == row.count && it.at == row.at && it.isInInbox == row.isInInbox && it.folder == row.folder
        }
    }

    fun toggleRow(row: Row): Boolean {
        if (currentRow(row) == null) return false
        toggle(row.key)
        return true
    }

    fun rowAction(row: Row, action: Mutation): Boolean {
        if (selected != null) return false
        val current = currentRow(row) ?: return false
        val target = Target.One(row.key)
        when (action.kind) {
            "read" -> if (action.value != current.unread) return false
            "star" -> if (action.value == current.starred) return false
            "archive" -> if (!canDone(target)) return false
            "move" -> if (action.folder != "inbox" || !canRestoreToInbox(row.key)) return false
            "trash" -> Unit
            else -> return false
        }
        act(target, action)
        return true
    }

    fun swipe(row: Row, swipe: Swipe) {
        val action = when (swipe) {
            Swipe.Archive -> Mutation.archive
            Swipe.Trash -> Mutation.trash
            // Back can precede the list refresh after opening an unread conversation.
            Swipe.Read -> Mutation.read(row.unread && openedUnread !== row)
            Swipe.Star -> Mutation.star(!row.starred)
            Swipe.Off -> return
        }
        rowAction(row, action)
    }

    private fun canNameArchive(key: ThreadKey?) = key != null && sample &&
        settings.preview != InboxPreview.None && account(key.accountId)?.sample == true

    /** Read only the affected conversation's text before its optimistic removal. */
    private fun archiveName(key: ThreadKey): String? {
        if (!canNameArchive(key)) return null
        val row = page?.rows?.firstOrNull { it.key == key }
        val message = if (row != null) null else messages.lastOrNull { it.accountId == key.accountId && it.threadId == key.threadId }
        val text = row?.let { it.subject.ifBlank { it.listSender } } ?: message?.let { it.subject.ifBlank { it.sender } } ?: return null
        val bounded = text.take(256).replace(Regex("[\\s\\p{Cc}\\p{Cf}]+"), " ").trim()
        return bounded.takeIf { it.isNotBlank() }?.let { if (it.length <= 40) it else it.take(39) + "…" }
    }

    private fun beginEdit() {
        if (otherNotice === backInInbox) otherNotice = null
        // A read started before this edit must not undo its preview.
        pendingEdits++
        loading?.cancel()
        reading = false
    }

    private fun finishEdit() {
        pendingEdits--
        if (pendingEdits == 0) reload()
    }

    private fun perform(target: Target, one: String, many: String, hides: Boolean, closes: Boolean, destination: Folder? = null,
                        preview: (Row) -> Row = { it }, run: suspend (List<ThreadKey>) -> Receipt) {
        val keys = keys(target)
        if (keys.isEmpty()) { notice = Notice("The selected mail is no longer in this list."); return }
        val number = mailActions.submit()
        val archiveKey = keys.singleOrNull()?.takeIf { destination == Folder.archive }
        val name = archiveKey?.let(::archiveName)
        val readArchive = archiveKey?.takeIf { key ->
            opened == key && inUnreadInbox(key) && messages.any { it.folder == "inbox" } &&
                !readerUnread(page?.rows?.find { it.key == key })
        }
        if (target == Target.Selection) selected = null
        if (closes && opened in keys) closeThread()
        beginEdit()
        // Show the result at once. The reload below replaces this with the stored state.
        loadedPage = loadedPage?.let { shown ->
            val leaves = hides && folder == Folder.inbox && terms.isEmpty()
            shown.copy(rows = if (leaves) shown.rows.filterNot { it.key in keys }
                else shown.rows.map { if (it.key in keys) preview(it) else it })
        }
        work {
            var receipt: Receipt? = null
            try { receipt = run(keys) }
            catch (e: Exception) { mailActionFailed(keys, e) }
            finally {
                val done = receipt
                val count = done?.changed ?: 0
                val affected = done?.affected(keys).orEmpty()
                mailActions.complete(number, count, affected, destination,
                    message = if (count == 1) one else "$count threads $many",
                    name = name.takeIf { count == keys.size }, eligible = { canNameArchive(archiveKey) }) {
                    if (done != null) undo(done, affected, readArchive?.takeIf { affected.singleOrNull() == it })
                }
                finishEdit()
                if (opened in keys) loadThread()
                records.refresh()
            }
        }
    }

    private fun mailActionFailed(keys: List<ThreadKey>, error: Exception, undo: Boolean = false) {
        if (error is CancellationException) throw error
        // A late failure must not cover the Undo in another mailbox.
        if (!keys.all(::inMailScope)) return
        notice = Notice(if (undo && error.code == "conflict") "This mail has changed since. It was not undone."
            else error.description())
    }

    private fun undo(receipt: Receipt, affected: List<ThreadKey>, readArchive: ThreadKey?) = work {
        var restored: ThreadKey? = null
        try {
            engine.undo(receipt.receipt)
            restored = readArchive
        } catch (e: Exception) {
            mailActionFailed(affected, e, undo = true)
        } finally {
            loadList(0, restored)
            if (opened != null) loadThread()
            records.refresh()
        }
    }

    fun classify(key: ThreadKey, group: Group?) = work { engine.classify(key, group); reload() }

    // Saved searches

    private class SavedList(accounts: List<Account>) {
        val owners = accounts.associateBy { it.id }
        var rows by mutableStateOf(emptyList<SavedSearch>())
    }
    private var saved by mutableStateOf(SavedList(emptyList()))
    private val searchEdits = Mutex()
    private fun SavedList.current() = this === saved && owners.size == accounts.size &&
        accounts.all { owners[it.id] === it }
    val searches get() = if (saved.current()) saved.rows else emptyList()
    val searchSavedHere get() = searches.any { search ->
        search.query == terms && (filter?.let { it in search.accounts } ?: (search.accounts == saved.owners.keys))
    }
    fun savedScope(search: SavedSearch) = search.accounts.singleOrNull()?.let(::listAccountName) ?: "All accounts"
    private val searchNameTaken = "Name in use. Choose another name."
    fun savedSearchNameProblem(name: String) = searchNameTaken.takeIf {
        searches.any { it.name == name && it.query != terms && (filter == null || filter in it.accounts) }
    }

    private fun loadSearches() {
        saved = SavedList(accounts)
        updateSearches()
    }

    // Keep a slow read from replacing a newer edit. Reconnecting invalidates old rows and Undo.
    private fun updateSearches(list: SavedList = saved, edit: suspend SavedList.() -> Unit = {}): Job = work {
        searchEdits.withLock {
            if (!list.current()) return@withLock
            var editError: String? = null
            try { list.edit() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (!list.current()) return@withLock
                // A write may have succeeded in only some mailboxes. Read back what was saved.
                list.rows = emptyList()
                editError = e.description()
                notice = Notice(editError)
            }
            try { list.readSearches() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (!list.current()) return@withLock
                list.rows = emptyList()
                notice = Notice(editError ?: e.description(), "Retry") { updateSearches(list) }
            }
        }
    }
    private suspend fun SavedList.readSearches() {
        if (!current() || owners.isEmpty()) return
        val choices = engine.savedSearches(owners.keys)
        if (current()) rows = choices
    }
    fun saveSearch(name: String) {
        val search = SavedSearch(name.trim(), terms, filter?.let(::setOf) ?: saved.owners.keys)
        updateSearches {
            if (writeSearch(search, conflict = searchNameTaken)) notice = Notice("Search saved")
        }
    }
    // The engine checks every named copy under the store lock before writing.
    private suspend fun SavedList.writeSearch(search: SavedSearch, delete: Boolean = false,
                                               conflict: String = "This saved search has changed."): Boolean {
        if (!current() || search.accounts.isEmpty() || !owners.keys.containsAll(search.accounts)) return false
        try {
            engine.editSavedSearch(search, delete) { current() }
        } catch (e: MailError) {
            if (e.code != "conflict") throw e
            if (current()) notice = Notice(conflict)
            return false
        }
        return current()
    }
    fun deleteSearch(search: SavedSearch): Job {
        // Check identity on tap. Another queued edit may rebuild unchanged rows before this one runs.
        val fromCurrentList = searches.any { it === search }
        return updateSearches {
            if (!fromCurrentList || search !in rows || !writeSearch(search, delete = true)) return@updateSearches
            val list = this
            notice = Notice("“${search.name}” deleted from ${savedScope(search)}", "Undo") {
                updateSearches(list) { writeSearch(search) }
            }
        }
    }
    fun run(search: SavedSearch) {
        if (searches.none { it === search }) return
        val owner = search.accounts.singleOrNull()
        if (searching) keepSearchOrigin() else forgetSearchOrigin()
        stopProvider()
        if (filter != owner) closeThread() else { visit?.clearMatch(); clearCompose() }
        senderEdit = null
        selectAccount(owner); searchInput = TextFieldValue(search.query, TextRange(search.query.length))
        updateDraftView()
        restart()
    }

    // Thread

    var visit by mutableStateOf<ThreadVisit?>(null); private set
    val opened get() = visit?.key
    var messages by mutableStateOf(emptyList<Message>()); private set
    var draftOnlySubject by mutableStateOf<String?>(null); private set
    var threadProblem by mutableStateOf<String?>(null); private set
    var followUps by mutableStateOf(emptyList<FollowUp>()); private set
    var followUpProblem by mutableStateOf(false); private set
    private var followUpReader: Job? = null
    var summary by mutableStateOf<Summary?>(null); private set
    var summarizing by mutableStateOf(false); private set
    private var reader: Job? = null
    private var messageLoader: Job? = null
    var messageLoad by mutableStateOf<MessageLoad?>(null); private set
    private var summarizer: Job? = null
    /** Labels seen in each account. The engine cannot list them. */
    private val known = mutableMapOf<String, Set<String>>()

    fun open(row: Row) {
        if (place != Place.Mail || row !in page?.rows.orEmpty() || account(row.accountId) == null || filter != null && filter != row.accountId) return
        open(ThreadVisit(row.key, terms.isNotBlank(), row.matchFor(terms)))
    }
    fun open(key: ThreadKey) = open(ThreadVisit(key, false, null))
    fun openRecentOpen(state: RecentOpens, row: OpenActivityRow): Boolean {
        val thread = row.threadId?.takeIf { it.isNotBlank() } ?: return false
        val owner = account(row.accountId) ?: return false
        if (state === recentOpens) {
            if (place == Place.Settings) return false
        } else if (place != Place.Settings || !opens.isSettingsPage(state, owner.id)) return false
        if (!scope.isActive || !state.enabled || state.rows?.any { it === row } != true || owner.sample != row.sample ||
            state.accountId != null && state.accountId != row.accountId ||
            composeInProgress || openingDraft?.isActive == true || reminderBlocked()) return false
        if (place != Place.Mail || filter != state.accountId) choose(state.accountId, Folder.sent)
        open(ThreadKey(row.accountId, thread))
        return true
    }
    fun contactSource(): ContactSource? {
        val source = visit ?: return null
        val owner = account(source.key.accountId) ?: return null
        if (!scope.isActive || threadProblem != null || place != Place.Mail || editor != null || setup != null ||
            labeling != null || removing || filter != null && filter != owner.id) return null
        return messages.contactSource(source, owner, page?.version)
    }

    suspend fun readContact(source: ContactSource): ContactSelection? {
        if (contactSource() != source) return null
        val info = engine.contactContext(source.visit.key) ?: return null
        if (contactSource() != source || !info.email.equals(source.email, ignoreCase = true)) return null
        return ContactSelection(source, info)
    }

    // Leave the reader visit in place so its list selection, search hit and disclosures survive Back.
    var contactPreview by mutableStateOf<ContactPreview?>(null); private set

    fun openContactPreview(contact: ContactSelection, message: ContactMessage): Boolean {
        if (contactPreview != null || contact.source != contactSource() || message !in contact.recent) return false
        contactPreview = ContactPreview(contact, message)
        return true
    }

    fun closeContactPreview(preview: ContactPreview) {
        if (contactPreview === preview) contactPreview = null
    }

    suspend fun readContactPreview(preview: ContactPreview): List<Message>? {
        fun current() = contactPreview === preview && preview.source == contactSource()
        if (!current()) return null
        val source = preview.source
        val thread = engine.contactMessages(source.visit.key, preview.message.threadId, preview.email)
        if (!current()) return null
        return thread.filter { it.inContactHistory(source.owner.provider == Provider.gmail) }
    }

    fun composeContact(contact: ContactSelection) {
        if (!contact.canCompose || contact.source != contactSource()) return
        startEditor(contact.source.owner.id, Mode.new, null, contact = contact)
    }

    private fun open(next: ThreadVisit) {
        closeThread()
        visit = next
        next.markOnFirstRead = visible && settings.markReadOnOpen
        loadThread()
    }
    fun retryThread(source: ThreadVisit) {
        if (visit !== source || threadProblem == null || reader?.isActive == true || !visible ||
            place != Place.Mail || editor != null || setup != null || labeling != null || removing || changingAddress ||
            account(source.key.accountId) == null || filter != null && filter != source.key.accountId) return
        threadProblem = null
        loadThread()
    }

    fun closeThread() {
        contactPreview = null
        clearCompose()
        messageLoader?.cancel(); messageLoad = null
        reader?.cancel(); closeSummary()
        followUpReader?.cancel(); followUps = emptyList(); followUpProblem = false
        visit = null; messages = emptyList(); localLabels = emptyList(); threadProblem = null
        draftOnlySubject = null
    }
    fun canLoadMessage(source: ThreadVisit, message: Message): Boolean {
        val owner = account(source.key.accountId) ?: return false
        return !sample && visit === source && source.key.threadId == message.threadId && message.canLoad(owner) &&
            place == Place.Mail && editor == null && setup == null && labeling == null && !removing &&
            (filter == null || filter == owner.id)
    }

    fun loadMessage(source: ThreadVisit, message: Message, reading: () -> Boolean = { false }) {
        startMessageLoad(source, message, automatic = false, reading = reading)
    }

    // False means the effect was interrupted and can resume when visible.
    suspend fun refreshReaderHtml(source: ThreadVisit, message: Message, reading: () -> Boolean): Boolean {
        val body = source.openBody(message) ?: return true
        if (!source.canAutoRefresh(message) && messageLoad?.automatic != true) return true
        while (true) {
            reader?.join()
            snapshotFlow { messageLoad?.let { it.problem == null } == true }.first { !it }
            awaitDisplay(source.key.accountId)
            // Another expansion may have resumed after the same settings write.
            if (messageLoad != null && messageLoad?.problem == null) continue
            val shown = messages.singleOrNull { it.id == message.id } ?: return true
            if (messageLoad != null || visit !== source || source.openBody(shown) !== body ||
                !source.canAutoRefresh(shown)) return true
            if (!visible || !reading()) return false
            val job = startMessageLoad(source, shown, automatic = true, reading = reading) ?: return true
            // A disappearing row cancels only its own request, never a manual download.
            try { job.join() } finally { job.cancel() }
            if (source.openBody(shown) !== body || !source.canAutoRefresh(shown)) return true
            if (messages.singleOrNull { it.id == shown.id }?.revision == shown.revision) return false
            // A flag edit changed the revision, but not the displayed content.
        }
    }

    private fun startMessageLoad(source: ThreadVisit, message: Message, automatic: Boolean, reading: () -> Boolean,
                                 senderRequest: Boolean = false): Job? {
        val owner = account(source.key.accountId) ?: return null
        val load = MessageLoad(message, automatic)
        val body = source.openBody(message)
        val retry = if (automatic) body?.htmlRetry else null
        fun selected() = scope.isActive && account(owner.id) == owner && canLoadMessage(source, message)
        fun stillReading() = body != null && source.openBody(message) === body && visible &&
            contactPreview == null && !changingAddress && reading()
        fun eligible() = selected() && messages.singleOrNull { it.id == message.id }?.let {
            load.matches(it) && it.canLoad(owner) &&
                (!automatic || it.autoRefreshHtml() && stillReading() && (retry == null || retry.ready())) &&
                (!senderRequest || it.wantsReaderHtml() && reading())
        } == true
        fun current() = eligible() && (!automatic || owner.id !in savingDisplay)
        suspend fun request(): SyncResult? {
            if (!automatic) return host.auth.loadMessage(engine, owner, message, needed = ::current)
            while (true) {
                // Only a veto before dispatch can wait and retry. A provider conflict is final.
                var blockedBySave = false
                fun needed(): Boolean {
                    if (!eligible()) return false
                    val write = savingDisplay[owner.id] ?: return true
                    blockedBySave = write.prefs.visit === source
                    return false
                }
                try {
                    val result = if (needed()) host.auth.loadMessage(engine, owner, message,
                        onDispatch = { load.dispatched = true }, needed = ::needed) else null
                    if (!blockedBySave) return result
                } catch (e: MailError) {
                    // Silent sign-in can be the first request to hit an outage.
                    if (retry == null && (e.code == "offline" || e.code == "rateLimited") &&
                        currentCoroutineContext().isActive && current() && account(owner.id) === owner) {
                        val recovered = sync.afterNextCheck(owner)
                        body?.htmlRetry = ThreadVisit.HtmlRetry { threadProblem == null && recovered() }
                    }
                    // The engine reports a veto on its refresh lane as a conflict.
                    if (!blockedBySave || e.code != "conflict") throw e
                }
                awaitDisplay(owner.id)
                if (!eligible() || !engine.imageSettings(owner.id).formats(message)) return null
            }
        }
        if (messageLoader?.isActive == true || !current()) return null
        if (automatic && !source.claimHtmlRefresh(message)) return null
        if (!automatic && message.wantsReaderHtml()) source.attemptedHtml(message)
        messageLoad = load
        val job = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val receipt = CompletableDeferred<String?>()
            try {
                if (retry != null) {
                    // The successful check may have replaced the saved body before the watch runs.
                    loadThread()
                    reader?.join()
                    if (threadProblem != null || !eligible()) return@launch
                }
                if (automatic && (!engine.imageSettings(owner.id).formats(message) || !eligible())) return@launch
                if (body != null && message.wantsReaderHtml()) {
                    // A watch read can observe the write before the provider call returns, or
                    // replace its reread. Keep the one-shot check with the request in either case.
                    load.beforeShow = check@{ stored ->
                        if (!receipt.isCompleted) {
                            val saved = body.candidate(stored) ?: return@check
                            if (saved.readerContent() == body.content) return@check
                        }
                        val version = receipt.await()
                        load.beforeShow = null
                        if (isActive && messageLoad === load && selected() && stillReading()) {
                            body.refreshed(message, version, stored)
                        }
                    }
                }
                // Authorization serializes each page and rechecks the open message after waiting.
                val result = request() ?: return@launch
                if (!isActive || !selected()) return@launch
                // Another window may already have cached the body. Read it even when changed is zero.
                loadThread()
                receipt.complete(result.readerImageVersion)
                if (!automatic) reload()
                reader?.join()
                // Follow a superseding read only while it still owes this expansion a check.
                while (load.beforeShow != null) (reader?.takeIf { it.isActive } ?: break).join()
                if (threadProblem == "storage" && load.beforeShow != null && current() && stillReading()) {
                    body?.awaitRead(result.readerImageVersion)
                }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                receipt.complete(null)
                if (!isActive || !selected()) return@launch
                if (automatic && retry == null && load.dispatched && e.code == "conflict" && stillReading()) {
                    loadThread()
                    reader?.join()
                    if (threadProblem == null && selected() && stillReading()) {
                        messages.singleOrNull { it.id == message.id }?.let { source.retryFlagChange(message, it) }
                    }
                    return@launch
                }
                if (!current()) return@launch
                // A permanent error can still update the issue on the saved message.
                if (message.wantsReaderHtml()) {
                    loadThread()
                    reader?.join()
                    if (messages.singleOrNull { it.id == message.id }?.formattingProblem() != null) return@launch
                }
                if (!automatic && isActive && current()) load.problem = when (e.code) {
                    "conflict", "invalid" -> "This message changed. Reopen the thread."
                    "unavailable" -> "The message is unavailable or too large to load."
                    "rateLimited" -> "Provider limit reached. Try again later."
                    "unauthorized" -> if (owner.provider.standard) MailError("appPassword").description else e.description()
                    "denied" -> if (owner.provider.standard) MailError("serverDenied").description else e.description()
                    else -> e.description()
                }
            } finally {
                // A cancelled request must also release a waiting watch read.
                receipt.complete(null)
                load.beforeShow = null
                if (messageLoad === load && automatic && !load.dispatched && (!isActive || !eligible())) {
                    if (retry == null) source.releaseHtmlRefresh(message) else retry.claimed = false
                }
                if (messageLoad === load && load.problem == null) messageLoad = null
            }
        }
        messageLoader = job
        return job
    }

    fun readerUnread(row: Row?) = row?.unread == true || messages.any { it.unread }

    private suspend fun markViewedRead(key: ThreadKey): Boolean {
        fun eligible(mail: Message) = mail.accountId == key.accountId && mail.threadId == key.threadId &&
            mail.unread && mail.folder != "drafts" && "spoke:body-unavailable" !in mail.labels
        val loaded = messages
        val viewed = loaded.filter(::eligible)
        if (viewed.isEmpty()) return false

        // Keep the row swipeable even in Unread until the store confirms the edit.
        beginEdit()
        val preview = loaded.map { if (eligible(it)) it.copy(unread = false) else it }
        messages = preview
        // The list may already include an arrival that wasn't in the reader's snapshot.
        val row = page?.rows?.find { it.key == key && it.unread && it.count <= loaded.size && it.at <= loaded.last().at }
        val read = row?.takeIf { preview.none { it.unread } }?.copy(unread = false)
        fun replace(before: Row, after: Row) {
            loadedPage = loadedPage?.let { shown -> shown.copy(rows = shown.rows.map { if (it === before) after else it }) }
        }
        if (row != null && read != null) {
            openedUnread = row
            replace(row, read)
        }
        fun rollback() {
            if (openedUnread === row) openedUnread = null
            // A later gesture or another account may already own either snapshot.
            if (messages === preview) messages = loaded
            if (row != null && read != null) replace(read, row)
        }

        // Enter the edit lane before the next gesture. Back cancels the reader, not this write.
        return scope.async(start = CoroutineStart.UNDISPATCHED) {
            try {
                if (engine.markViewedRead(key, viewed).changed == 0) rollback()
                true
            } catch (_: MailError) {
                rollback()
                false
            } finally {
                finishEdit()
            }
        }.await()
    }

    private fun loadThread() {
        val current = visit ?: return
        val key = current.key
        val owner = account(key.accountId)
        reader?.cancel()
        reader = scope.launch {
            fun showMessages(thread: List<Message>) {
                val loaded = if (current.fromSearch) thread.filterNot { it.folder == "drafts" } else thread
                current.checkMatch(loaded)
                current.checkNewMessages(thread)
                fun sources(mail: List<Message>) = mail.mapNotNull {
                    if (it.isUnsent) null else Triple(it.id, it.revision, it.contentVersion ?: it.body)
                }
                if ((summary != null || summarizing) && sources(loaded) != sources(messages)) closeSummary()
                draftOnlySubject = if (loaded.isEmpty()) thread.lastOrNull()?.subject else null
                messages = loaded; threadProblem = if (thread.isEmpty()) "unavailable" else null
                known.merge(key.accountId, visibleLabels(loaded.flatMap { it.labels }).toSet()) { a, b -> a + b }
            }
            fun sameVisit() = isActive && visit === current && owner != null && account(key.accountId) == owner &&
                (filter == null || filter == key.accountId) && !removing && !changingAddress
            try {
                awaitDisplay(key.accountId)
                if (!isActive || visit !== current || account(key.accountId) != owner) return@launch
                val thread = try {
                    engine.thread(key)
                } catch (e: MailError) {
                    // Read the saved body once more before losing its image
                    // receipt. This never requests a second provider download.
                    if (e.code != "storage" || !sameVisit() || !visible || messageLoad?.beforeShow == null) throw e
                    engine.thread(key)
                }
                if (!isActive || visit !== current || account(key.accountId) != owner) return@launch
                messageLoad?.beforeShow?.invoke(thread)
                if (!isActive || visit !== current || account(key.accountId) != owner) return@launch
                val opening = current.markOnFirstRead
                current.markOnFirstRead = false
                showMessages(thread)
                val onRead = current.afterFormattingRead
                current.afterFormattingRead = null
                onRead?.invoke(thread)
                if (opening && sameVisit() && visible && settings.markReadOnOpen && place == Place.Mail &&
                    editor == null && setup == null && labeling == null) {
                    if (markViewedRead(key)) try {
                        if (!sameVisit()) return@launch
                        // The receipt counts threads. Some revisions may have changed during the write.
                        val stored = engine.thread(key)
                        if (!sameVisit()) return@launch
                        messageLoad?.beforeShow?.invoke(stored)
                        if (!sameVisit()) return@launch
                        showMessages(stored)
                    } catch (_: MailError) {
                        // Keep the loaded conversation and any existing Undo.
                    }
                }
                // The mail can be read without them.
                localLabels = try { organizer.labels(key) } catch (_: MailError) { emptyList() }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (isActive && visit === current) {
                    current.afterFormattingRead = null
                    if (e.code != "storage") current.markOnFirstRead = false
                    threadProblem = e.code
                }
            }
        }
        loadFollowUps()
    }
    fun knownLabels(accountId: String) = known[accountId].orEmpty()

    fun loadFollowUps() {
        val current = visit ?: return
        followUpReader?.cancel()
        followUpReader = scope.launch {
            try {
                val items = engine.followUps(current.key)
                if (isActive && visit === current) { followUps = items; followUpProblem = false }
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) {
                if (isActive && visit === current) { followUps = emptyList(); followUpProblem = true }
            }
        }
    }

    var changingFollowUps by mutableStateOf(emptySet<ThreadKey>()); private set
    private var staleFollowUpRows by mutableStateOf(emptySet<ThreadKey>())
    private class FollowUpNotice(val key: ThreadKey, val message: Notice, val onEditFailure: ((String) -> Unit)?)
    private var followUpNotice: FollowUpNotice? = null
    val followUpUndo get() = followUpNotice?.message?.takeIf { it.action != null }

    private fun postFollowUp(key: ThreadKey, message: Notice, onEditFailure: ((String) -> Unit)? = null) {
        if (filter != null && filter != key.accountId) return
        followUpNotice = FollowUpNotice(key, message, onEditFailure)
        notice = message
    }

    fun canChangeFollowUp(key: ThreadKey, inList: Boolean) =
        key !in changingFollowUps && (!inList || key !in staleFollowUpRows)

    fun changeFollowUp(key: ThreadKey, item: FollowUp, due: Long? = null) {
        val inReader = opened == key && item in followUps
        if (!canChangeFollowUp(key, inList = !inReader)) return
        if (!inReader && page?.rows.orEmpty().none { it.key == key && it.followUp == item }) return
        if (due != null && due <= now()) { postFollowUp(key, Notice("Choose a future time.")); return }
        editFollowUp(key, item, due)
    }

    private fun editFollowUp(key: ThreadKey, item: FollowUp, due: Long?, undo: String? = null) {
        if (key in changingFollowUps || removing || account(key.accountId) == null) return
        if (undo != null) { notice = null; followUpNotice = null }
        changingFollowUps += key
        work(host.scope) {
            try {
                val result = if (undo == null) engine.changeFollowUp(key, item, due) else engine.undoFollowUp(key.accountId, undo)
                val expected = if (undo == null && due == null) "dismissed" else "active"
                when {
                    result.threadId != key.threadId -> throw MailError("conflict")
                    result.state == "answered" -> postFollowUp(key, Notice("Already answered"))
                    result.state != expected -> throw MailError("conflict")
                    else -> {
                        // Retire the old revision before unlocking. A failed list refresh
                        // leaves its row visible for reading, with actions disabled until retry.
                        if (page?.rows.orEmpty().any { it.key == key && it.followUp?.draftId == item.draftId })
                            staleFollowUpRows += key
                        if (opened == key) followUps = followUps.filterNot { it.draftId == item.draftId }
                        val deadline = if (undo == null) due else item.due
                        if (deadline != null && deadline > now()) scheduleWake(deadline)
                        if (undo == null) offerFollowUpUndo(key, item, due, result.receipt)
                    }
                }
            } catch (e: MailError) {
                val problem = when {
                    e.code == "conflict" || e.code == "unavailable" -> "This follow-up has changed."
                    undo != null -> "Couldn’t undo the follow-up change."
                    else -> e.description()
                }
                val keepUndo = followUpNotice?.takeIf { it.key == key && it.message === notice }?.onEditFailure
                if (keepUndo == null) postFollowUp(key, Notice(problem)) else keepUndo(problem)
            } finally {
                changingFollowUps -= key
                reload()
                if (opened == key) loadFollowUps()
                alerts?.refresh()
            }
        }
    }

    private fun offerFollowUpUndo(key: ThreadKey, item: FollowUp, due: Long?, receipt: String?) {
        val text = if (due == null) "Reminder stopped" else "Reminder rescheduled"
        if (receipt.isNullOrBlank()) { postFollowUp(key, Notice(text)); return }
        val expires = host.elapsed() + 30
        lateinit var latest: Notice
        fun showOffer(label: String, busy: Boolean = false) {
            lateinit var offer: Notice
            offer = Notice(label, "Undo") {
                if (notice === offer && host.elapsed() < expires) {
                    editFollowUp(key, item, null, receipt)
                    // The snackbar dismisses the tapped notice even when the thread is busy.
                    if (notice === offer) showOffer(label, busy = true)
                }
            }
            latest = offer
            if (busy) postFollowUp(key, offer) { problem -> showOffer("$problem Undo the previous change?") }
            else postFollowUp(key, offer)
        }
        showOffer(text)
        scope.launch {
            delay(30_000)
            if (notice === latest) notice = null
            if (followUpUndo === latest) followUpNotice = null
        }
    }

    fun summarize() {
        val key = opened ?: return
        if (key.accountId !in assisted || messages.isEmpty()) return
        closeSummary()
        summarizing = true
        summarizer = scope.launch {
            try {
                val result = engine.summary(key, messages)
                ensureActive()
                if (result.matches(key, messages)) summary = result
                else notice = Notice("The conversation changed. Refresh to summarize it.")
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                ensureActive()
                notice = Notice(when (e.code) {
                    "conflict" -> "The conversation changed. Refresh to summarize it."
                    "denied" -> e.suggesting().description()
                    else -> e.description()
                })
            }
            summarizing = false
        }
    }
    fun closeSummary() { summarizer?.cancel(); summary = null; summarizing = false }

    suspend fun previewAttachment(message: Message, index: Int): AttachmentPreview {
        if (removing || account(message.accountId) == null) throw MailError("wrongAccount")
        return engine.previewAttachment(message, index)
    }

    private val picker = FilePicker()
    fun chooseFile(message: Message, index: Int): String? = picker.begin(message, index).also {
        if (it == null) notice = Notice("Reopen the message to save this file.")
    }

    fun export(request: String?, message: Message, to: Uri?) {
        val index = picker.take(request, message)
        if (to == null) return
        if (index == null) {
            notice = Notice("The file selection expired. Choose the file again.")
            return
        }
        work(host.scope) {
            host.resolver.export(to, engine.attachment(message, index))
            notice = Notice("File saved")
        }
    }

    // Rules, local labels and cleanup

    /** What rules or a person labeled in the open thread. The provider knows nothing about it. */
    var localLabels by mutableStateOf(emptyList<MessageLabels>()); private set
    var labeling by mutableStateOf<Labeling?>(null); private set
    /** Opens the page for one account, and for the thread on screen if there is one. */
    fun organize(accountId: String) {
        val account = account(accountId) ?: return
        val thread = opened?.takeIf { it.accountId == accountId && place != Place.Settings }
        cancelThreadDraft()
        labeling = Labeling(organizer, scope, account, thread, { notice = it }, { reload(); loadThread() },
            mailActions::submit) { number, receipt, keys ->
            val affected = receipt?.affected(keys).orEmpty()
            mailActions.complete(number, receipt?.changed ?: 0, affected) {
                receipt?.let { undo(it, affected, readArchive = null) }
            }
            if (receipt == null || receipt.changed == 0) return@Labeling
            if (opened in keys) closeThread()
            reload(); records.refresh()
        }
    }
    /** Lists all mail with a label in one account. */
    fun showLabel(accountId: String, label: String) {
        labeling = null
        choose(accountId); openSearch(); narrowSearch(labelQuery(label))
    }

    // Drafts and outbox

    var drafts by mutableStateOf(emptyList<DraftRow>()); private set
    var outbox by mutableStateOf(emptyList<Outbox>()); private set
    /** An empty list is meaningful only after the latest overview has succeeded. */
    var outboxLoaded by mutableStateOf(false); private set
    val shownDrafts get() = drafts.filter { filter == null || it.accountId == filter }
    val shownOutbox get() = outbox.filter { filter == null || it.accountId == filter }
    val draftCount get() = folderAccount?.let { id -> drafts.count { it.accountId == id } } ?: drafts.size
    val outboxCount get() = folderAccount?.let { id -> outbox.count { it.accountId == id } } ?: outbox.size
    /** Messages in any mailbox that will not go out without a decision. */
    val stuck get() = outbox.count {
        it.state == "failed" || it.state == "uncertain" ||
            (it.state == "queued" && (it.needsSignIn || uncertain(it) != null))
    }
    /** The error code of the last failed look at drafts and outbox. */
    var boxProblem by mutableStateOf<String?>(null); private set
    private var issues by mutableStateOf(emptyMap<String, DeliveryIssues>())
    var editor by mutableStateOf<Editor?>(null); private set
    var senderChoice by mutableStateOf<SenderChoice?>(null); private set
    var savedReply by mutableStateOf<SavedReplyChoice?>(null); private set
    var otherReply by mutableStateOf<OtherReplyChoice?>(null); private set
    private var composeVersion = 0L
    private var preparingEditor = false
    /** Mailboxes where suggestions are turned on. */
    var assisted by mutableStateOf(emptySet<String>()); private set
    /** The draft that the editor last closed back into Drafts, until the list shows it. */
    var returnedDraft by mutableStateOf<ReturnedDraft?>(null); private set
    private var boxes: Job? = null
    private var boxesChanged = false

    /** A null view hides excerpts. A view with a null account shows all accounts. */
    private data class DraftView(val accountId: String?)
    private var draftView: DraftView? = null
    private var openingDraft: Job? = null
    private var threadDraftRead by mutableStateOf<Job?>(null)
    val openingThreadDraft get() = threadDraftRead != null
    var threadDraftDialog by mutableStateOf<ThreadDraftDialog?>(null); private set

    private fun cancelThreadDraft() {
        threadDraftDialog = null
        val read = threadDraftRead
        threadDraftRead = null
        read?.cancel()
    }

    private fun updateDraftView(refresh: Boolean = false) {
        val next = if (visible && place == Place.Drafts && editor == null) DraftView(filter) else null
        if (next != draftView) {
            // A scoped read may have skipped changes in other accounts. A poll that
            // already advanced past a canceled read won't tell us about them again.
            val catchUp = visible && editor == null && (draftView?.accountId != null || boxes?.isActive == true)
            boxes?.cancel(); boxes = null
            openingDraft?.cancel(); openingDraft = null
            if (draftView != null) drafts = drafts.map { if (it.preview == null) it else it.copy(preview = null) }
            draftView = next
            if (next != null || refresh || catchUp) loadBoxes()
        } else if (refresh) refreshBoxes()
    }

    fun loadBoxes() {
        outboxLoaded = false
        boxesChanged = true
        if (boxes?.isActive == true) return
        boxes = scope.launch {
            // A notice received during a read needs one follow-up, even if the watcher
            // has already advanced to that version and the next poll sees no change.
            while (boxesChanged) {
                boxesChanged = false
                try {
                    val view = draftView
                    val id = view?.accountId
                    val failedWakes = engine.deliveryWakes.snapshot()
                    val overview = engine.mailboxOverview(id, includePreview = view != null)
                    ensureActive()
                    if (boxesChanged) continue
                    // A filtered read leaves the counts for other mailboxes intact.
                    drafts = if (id == null) overview.drafts else
                        (overview.drafts + drafts.filter { it.accountId != id }).sortedByDescending { it.updated }
                    val source = visit
                    val saved = source?.savedDraftId
                    if (source != null && saved != null && (id == null || id == source.key.accountId) &&
                        overview.drafts.none { it.accountId == source.key.accountId && it.id == saved }) {
                        source.savedDraftId = null
                    }
                    returnedDraft?.takeIf { view != null && !it.listed }?.let { returned ->
                        returnedDraft = if (drafts.any(returned::matches)) returned.copy(listed = true) else null
                    }
                    outbox = overview.outbox
                    engine.deliveryWakes.reconcile(failedWakes, outbox)
                    sendNotices.reconcile(outbox)
                    issues = overview.delivery
                    boxProblem = null
                    outboxLoaded = true
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) { ensureActive(); boxProblem = e.code }
            }
        }
    }
    private fun refreshBoxes() { boxes?.cancel(); boxes = null; loadBoxes() }
    /** The list shows [returned], or was scrolled somewhere else first. */
    fun forgetReturned(returned: ReturnedDraft) { if (returnedDraft === returned) returnedDraft = null }
    /** What keeps a draft from the provider, if a person has to do something about it. */
    fun trouble(accountId: String, draftId: String) =
        issues[accountId]?.drafts?.find { it.draftId == draftId }?.state?.takeIf { it in setOf("conflict", "missing", "rejected") }
    fun uncertain(item: Outbox) = issues[item.accountId]?.uncertain?.find { it.draftId == item.draftId }
    fun earlier(draft: Draft) = issues[draft.accountId]?.earlier?.lastOrNull { it.draftId == draft.id }

    // Invalidate late results and dialog callbacks even if the same thread is reopened.
    private fun clearCompose(keepReminder: Boolean = false) {
        // An editor transition supersedes a lookup, but only independent navigation supersedes the tap.
        if (pendingReminder != null && (keepReminder || editor != null || !reminderBlocked())) {
            resolvingTap?.cancel()
            if (!keepReminder && editor == null) pendingReminder = null
        }
        preparingEditor = false
        returnedDraft = null
        composeVersion++
        cancelThreadDraft()
        senderChoice = null
        savedReply = null
        otherReply = null
    }

    private fun prepareEditor(version: Long, action: suspend () -> Unit): Job {
        preparingEditor = true
        return work {
            try { action() } finally {
                if (version == composeVersion) {
                    preparingEditor = false
                    resumeReminder()
                }
            }
        }
    }

    private fun cancelCompose() {
        clearCompose(keepReminder = true)
        resumeReminder()
    }

    fun dismissSender(choice: SenderChoice) {
        // Choice calls dismiss before choose on a row tap. Let choose start its request first.
        scope.launch {
            yield()
            if (senderChoice === choice) cancelCompose()
        }
    }

    fun compose(accountId: String, sender: String? = null) = startEditor(accountId, Mode.new, sender)

    /** Reply, reply all or forward. The anchor stays the same through every question this asks. */
    fun reply(anchor: ReplyAnchor, mode: Mode, sender: String? = null) =
        startEditor(anchor.owner.id, mode, sender, anchor = anchor)

    fun chooseAddress(anchor: ReplyAnchor, mode: Mode) {
        if (anchor.owner.usesGmailSenders) startEditor(anchor.owner.id, mode, null, choose = true, anchor = anchor)
    }

    private fun ReplyAnchor.current() = scope.isActive && this@Mailbox.visit === visit && account(owner.id) == owner
    private fun ReplyAnchor.stale() = replyTarget()?.let(::answers) != true
    private fun showChange(anchor: ReplyAnchor) {
        // Revealing the new message must not cover a time-limited Undo.
        if (notice?.action == null) notice = Notice(MailError("replyTargetChanged").description)
        anchor.visit.showLatest = true
    }

    private fun startEditor(accountId: String, mode: Mode, sender: String?, fresh: Boolean = false, reviewed: Draft? = null,
                            choose: Boolean = false, contact: ContactSelection? = null, anchor: ReplyAnchor? = null) {
        // A tap on a saved draft owns the editor until that read finishes.
        if (editor != null || openingDraft?.isActive == true || removing) return
        val account = account(accountId) ?: return
        if (if (mode == Mode.new) anchor != null else anchor?.current() != true) return
        val key = anchor?.visit?.key
        if (key != null && filter != null && filter != accountId) return
        if (anchor?.stale() == true) {
            cancelCompose()
            return showChange(anchor)
        }
        clearCompose(keepReminder = true)
        val version = composeVersion
        var verifiedVersion = contact?.source?.version
        fun current() = scope.isActive && version == composeVersion && editor == null &&
            this.account(accountId) == account && (anchor == null || anchor.current()) &&
            (contact == null || contact.source.copy(version = page?.version) == contactSource())
        // Only an accepted tap may outlive its list version. The store can be ahead
        // of the reader, so confirm the original address without taking a new target.
        suspend fun confirmed(): Boolean {
            if (!current()) return false
            if (contact == null) return true
            while (verifiedVersion != page?.version) {
                val source = contact.source.copy(version = page?.version)
                val checked = readContact(source)
                if (!current()) return false
                if (source.version != page?.version) continue
                if (checked == null) return false
                verifiedVersion = source.version
            }
            return true
        }
        suspend fun ask(options: List<String>) {
            if (!confirmed()) return
            if (anchor?.stale() == true) return showChange(anchor)
            senderChoice = SenderChoice(options, newMessage = mode == Mode.new) {
                if (current() && it in options) startEditor(accountId, mode, it, contact = contact, anchor = anchor)
            }
        }
        prepareEditor(version) {
            if (!confirmed()) return@prepareEditor
            if ((mode == Mode.new || choose) && sender == null && account.usesGmailSenders) {
                val options = engine.senderOptions(account).addresses
                if (choose || options.size > 1) { ask(options); return@prepareEditor }
                if (!confirmed()) return@prepareEditor
            }
            try {
                val reply = if (!fresh && key != null && (mode == Mode.reply || mode == Mode.replyAll))
                    engine.beginReply(key, mode, sender, anchor?.source) else null
                val created = reply?.draft ?: engine.compose(accountId, mode, key?.threadId, sender, anchor?.source)
                if (!confirmed()) return@prepareEditor
                val draft = if (contact == null) created else {
                    if (created.threadId != null || created.to.isNotBlank() || created.cc.isNotBlank() || created.bcc.isNotBlank())
                        throw MailError("conflict")
                    created.copy(to = contact.info.email)
                }
                // An envelope can change while the recipient warning is on screen.
                if (reviewed != null && (reply?.resumed != true || reviewed != draft)) throw MailError("conflict")
                val other = reply?.otherReply
                if (other == OtherReply.drafts) {
                    val source = ThreadDraftSource(visit ?: return@prepareEditor, account)
                    if (source.current()) threadDraftDialog = ThreadDraftDialog.Choice(source) {
                        if (current() && source.current() && threadDraftDialog?.source === source)
                            startEditor(accountId, mode, sender, fresh = true, anchor = anchor)
                    }
                } else if (other != null) {
                    otherReply = OtherReplyChoice(other,
                        open = {
                            if (current()) {
                                if (filter != accountId) narrow(accountId)
                                show(other.destination)
                            }
                        },
                        startNew = { if (current()) startEditor(accountId, mode, sender, fresh = true, anchor = anchor) },
                        cancel = { if (current()) cancelCompose() },
                    )
                } else if (reviewed == null && reply?.recipientsChanged == true) {
                    savedReply = SavedReplyChoice(
                        resume = { if (current()) startEditor(accountId, mode, sender, reviewed = draft, anchor = anchor) },
                        startNew = { if (current()) startEditor(accountId, mode, sender, fresh = true, anchor = anchor) },
                        cancel = { if (current()) cancelCompose() },
                    )
                } else edit(account, draft, alreadySaved = reply?.resumed == true, expectedSender = sender,
                    forwarding = mode == Mode.forward, startAtRecipients = reviewed != null, newMessage = mode == Mode.new)
            } catch (e: MailError) {
                if (!current()) return@prepareEditor
                if (anchor != null && e.code == "replyTargetChanged") {
                    // The store is ahead of the reader. Load the change before pointing at it.
                    reload(); loadThread()
                    while (true) (reader?.takeIf { it.isActive } ?: break).join()
                    if (current()) showChange(anchor)
                    return@prepareEditor
                }
                if (e.code == "chooseSender" && (fresh || reviewed != null)) throw MailError("conflict")
                if (e.code != "chooseSender" || sender != null) throw e
                if (anchor?.stale() == true) return@prepareEditor showChange(anchor)
                ask(engine.replySenders(account, messages))
            }
        }
    }

    private fun ThreadDraftSource.current() = scope.isActive && this@Mailbox.visit === visit && place == Place.Mail &&
        labeling == null && setup == null && editor == null && !removing && account(owner.id) == owner &&
        (filter == null || filter == owner.id)

    fun openThreadDraft(source: ThreadVisit) {
        val owner = account(source.key.accountId) ?: return
        val target = ThreadDraftSource(source, owner)
        if (!target.current() || openingThreadDraft || threadDraftDialog != null || openingDraft?.isActive == true) return
        clearCompose(keepReminder = true)
        readThreadDraft(target)
    }

    fun dismissThreadDraft(dialog: ThreadDraftDialog) {
        if (threadDraftDialog === dialog) cancelCompose()
    }

    fun continueThreadDraft(choice: ThreadDraftDialog.Choice) {
        if (threadDraftDialog !== choice || !choice.source.current()) return
        clearCompose(keepReminder = true)
        readThreadDraft(choice.source)
    }

    fun backToThreadDrafts(review: ThreadDraftDialog.Review) {
        val offset = review.pickerOffset ?: return
        if (threadDraftDialog === review && review.source.current()) readThreadDraft(review.source, offset = offset)
    }

    fun pageThreadDrafts(picker: ThreadDraftDialog.Picker, forward: Boolean) {
        if (threadDraftDialog !== picker || !picker.source.current()) return
        val offset = if (forward && picker.page.more) picker.offset + picker.page.rows.size
            else if (!forward && picker.offset > 0) maxOf(0, picker.offset - PICKER_PAGE) else return
        readThreadDraft(picker.source, offset = offset)
    }

    fun pickThreadDraft(picker: ThreadDraftDialog.Picker, row: DraftRow) {
        if (threadDraftDialog === picker && picker.source.current() && row in picker.page.rows)
            readThreadDraft(picker.source, offset = picker.offset, selected = row)
    }

    fun acceptThreadDraft(review: ThreadDraftDialog.Review) {
        if (threadDraftDialog === review && review.source.current())
            readThreadDraft(review.source, offset = review.pickerOffset, selected = review.row, review = review)
    }

    fun checkThreadDraft(conflict: ThreadDraftDialog.Conflict, destination: Place) {
        if (threadDraftDialog !== conflict || !conflict.source.current()) return
        if (destination == Place.Drafts || destination == Place.Outbox) show(destination)
    }

    private fun readThreadDraft(target: ThreadDraftSource, offset: Int? = null, selected: DraftRow? = null,
                                review: ThreadDraftDialog.Review? = null) {
        val key = target.visit.key
        // Consume this specific dialog before starting IO. A delayed tap cannot act on the next page.
        threadDraftDialog = null
        threadDraftRead = scope.launch(start = CoroutineStart.LAZY) {
            val read = coroutineContext.job
            fun current() = read.isActive && threadDraftRead === read && target.current()
            try {
                if (!current()) return@launch
                // Only the initial read can identify a sole draft. A picker page always needs a tap.
                val row = if (selected == null && offset == null) {
                    val first = engine.threadDraftRows(key)
                    if (!current()) return@launch
                    if (first.rows.isEmpty()) throw MailError("conflict")
                    first.rows.singleOrNull()?.takeUnless { first.more }
                } else selected
                if (row == null) {
                    val start = offset ?: 0
                    if (start > 10_000) throw MailError("conflict")
                    val page = engine.threadDraftRows(key, PICKER_PAGE, start, includePreview = true)
                    if (!current()) return@launch
                    if (page.rows.isEmpty()) throw MailError("conflict")
                    threadDraftDialog = ThreadDraftDialog.Picker(target, page, start)
                    return@launch
                }
                val reply = engine.openThreadDraft(key, row, requireSingle = offset == null)
                if (!current()) return@launch
                val draft = reply.draft
                if (review != null && (review.reply.draft != draft || review.reply.replyContext != reply.replyContext ||
                    review.reply.recipientsChanged != reply.recipientsChanged)) throw MailError("conflict")
                var sender = reply.replyContext?.sender
                if (review != null || reply.recipientsChanged || draft.cc.isNotBlank() || draft.bcc.isNotBlank()) {
                    // Older engines report the saved From address through identity.
                    sender = sender ?: engine.identity(draft)
                    if (!current()) return@launch
                    if (sender.isBlank()) throw MailError("conflict")
                    if (review == null) {
                        threadDraftDialog = ThreadDraftDialog.Review(target, row, offset, reply, sender)
                        return@launch
                    }
                    if (review.sender != sender) throw MailError("conflict")
                }
                threadDraftRead = null
                edit(target.owner, draft, expectedSender = sender, startAtRecipients = review != null)
            } catch (e: MailError) {
                if (!current()) return@launch
                if (e.code == "conflict" || e.code == "unavailable") {
                    threadDraftDialog = ThreadDraftDialog.Conflict(target)
                    reload(); loadBoxes()
                } else notice = Notice(e.description)
            } finally {
                if (threadDraftRead === read) {
                    threadDraftRead = null
                    resumeReminder()
                }
            }
        }
        threadDraftRead?.start()
    }

    suspend fun draftCc(row: DraftRow): String {
        val view = draftView ?: throw MailError("conflict")
        fun current() = scope.isActive && visible && place == Place.Drafts && editor == null && !removing &&
            view === draftView && (filter == null || filter == row.accountId) && row in drafts && row.hasCc
        if (!current()) throw MailError("conflict")
        val cc = engine.draftCc(row)
        currentCoroutineContext().ensureActive()
        if (!current()) throw MailError("conflict")
        return cc
    }

    fun edit(row: DraftRow, fromList: Boolean = false) {
        if (editor != null || removing || account(row.accountId) == null) return
        // A list tap stays bound to its window even if the draft has no body to preview.
        val view = draftView
        if ((fromList || row.preview != null) && view == null) return
        val checkList = fromList || place == Place.Drafts || view != null
        fun current() = !checkList || (place == Place.Drafts && view === draftView &&
            (filter == null || filter == row.accountId) && row in drafts)
        if (!current()) return
        val (id, accountId) = row
        clearCompose(keepReminder = true)
        val version = composeVersion
        openingDraft?.cancel()
        openingDraft = prepareEditor(version) {
            val draft = engine.openDraft(accountId, id)
            if (!currentCoroutineContext().isActive || version != composeVersion || editor != null || removing) return@prepareEditor
            openingDraft = null
            if (!current()) return@prepareEditor
            if (row.revision != null && row.revision != draft.revision) {
                loadBoxes()
                throw MailError("conflict")
            }
            edit(draft)
        }
    }
    private fun edit(draft: Draft) { account(draft.accountId)?.let { edit(it, draft) } }
    private fun edit(account: Account, draft: Draft, alreadySaved: Boolean = true,
                     expectedSender: String? = null, replacing: Editor? = null, forwarding: Boolean = replacing?.forwarding == true,
                     startAtRecipients: Boolean = false, newMessage: Boolean = false) {
        // Only an explicit, successful copy may replace the editor that requested it.
        if (editor !== replacing || removing || this.account(account.id) != account || draft.accountId != account.id) return
        clearCompose(keepReminder = true)
        replacing?.finish()
        editor = Editor(host, engine, scope, account, draft, alreadySaved, expectedSender, forwarding,
            startAtRecipients = startAtRecipients, newMessage = newMessage, undoPreference = { settings.undoSend }) { notice = it }
        updateDraftView()
    }
    private fun closed() {
        returnedDraft = editor?.draft?.takeIf { place == Place.Drafts }?.let { ReturnedDraft(it.accountId, it.id) }
        editor?.stopWriting(); editor = null; updateDraftView(refresh = true)
        resumeReminder()
    }

    fun closeEditor(save: Boolean = true) {
        val current = editor ?: return
        val source = visit
        if (save) current.close {
            if (editor !== current) return@close
            if (source != null && source === visit && place == Place.Mail && source.key == current.draft.key &&
                account(source.key.accountId) == current.account && !current.untouched) {
                source.savedDraftId = current.draft.id
            }
            closed()
        } else if (!current.busy) { current.finish(); closed() }
    }
    fun discardDraft(current: Editor? = editor, revision: Long? = current?.draft?.revision) {
        if (current == null || editor !== current || current.draft.revision != revision) return
        val untouched = current.untouched
        val sender = current.previousSender ?: current.from
        if (!untouched && sender.isBlank()) {
            notice = Notice("Couldn’t check the From address. Try again before discarding.")
            current.retrySender()
            return
        }
        current.discard {
            if (editor === current) closed()
            if (!untouched) offerRestore(current.account, current.draft, sender, current.tracking.shown)
        }
    }

    // Keep the deleted text in the Undo action only. A repeated tap or a lost
    // response must never issue a second request ID or replace a newer editor.
    private fun offerRestore(owner: Account, original: Draft, sender: String, choice: TrackingSettings?) {
        val key = UUID.randomUUID().toString().replace("-", "")
        val version = composeVersion
        var active = false
        var offered: Notice? = null
        fun current() = scope.isActive && account(owner.id) == owner
        fun report(result: Notice) {
            // A later action in a different editor owns its own Undo or Retry.
            if (notice !== offered && notice?.action != null) return
            offered = result
            notice = result
        }
        fun restore() {
            if (active || !current()) return
            active = true
            work {
                if (!current()) return@work
                val copy = try {
                    engine.recoverDraft(original, sender, key, restoreDelivery = choice, undoDiscard = true)
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) {
                    if (!current()) return@work
                    if (e.code in setOf("conflict", "wrongAccount", "senderUnavailable", "invalid", "tooLarge")) {
                        report(Notice("Couldn’t restore this version. Check Drafts and Outbox."))
                    } else {
                        active = false
                        report(Notice("Couldn’t confirm the restore.", "Retry", ::restore))
                    }
                    return@work
                }
                if (!current()) return@work
                // Another window may have changed the copy since the first attempt.
                val restored = try {
                    engine.tracking.choice(owner, copy.id) == choice
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { false }
                if (!current()) return@work
                refreshBoxes()
                if (editor == null && version == composeVersion) edit(owner, copy, expectedSender = sender)
                val inEditor = editor?.draft?.let { it.accountId == owner.id && it.id == copy.id } == true
                val message = buildString {
                    if (!inEditor) append("${labels[owner.id] ?: owner.email} · ")
                    if (original.threadId != null && copy.threadId == null) append("Restored as a new message in Drafts.")
                    else append("Draft restored.")
                    if (!restored) append(" Check delivery options.")
                    if (original.sendAt != null || original.remindAt != null) {
                        append(if (inEditor) " Set send times and reminders again." else " Set send times and reminders again in that draft.")
                    }
                }
                report(Notice(message))
            }
        }
        offered = Notice("Draft discarded", "Undo", ::restore)
        notice = offered
    }
    /** For a draft that was changed, sent or deleted in another window. That version stays as it is. */
    fun copyDraft(current: Editor? = editor, revision: Long? = current?.draft?.revision) {
        if (current == null || editor !== current || current.draft.revision != revision) return
        val old = current.draft
        val address = current.previousSender ?: current.from
        current.recover { copy ->
            if (!scope.isActive || editor !== current || current.draft !== old) return@recover
            edit(current.account, copy, expectedSender = address, replacing = current)
            if (copy.threadId == old.threadId && current.previousSender == null) editor?.tracking?.adopt(current.tracking)
            refreshBoxes()
            if (old.threadId != null && copy.threadId == null)
                notice = Notice("Saved as a new message outside the original conversation. Check Sent before sending.")
        }
    }
    fun copyFromPrimary(current: Editor, revision: Long) {
        if (editor !== current || current.draft.revision != revision || account(current.account.id) != current.account) return
        current.copyFromPrimary { copy ->
            if (scope.isActive && editor === current && account(current.account.id) == current.account) {
                edit(current.account, copy, expectedSender = current.account.email, replacing = current)
                refreshBoxes()
            }
        }
    }
    /** For a draft that was also changed on another device. */
    fun keepBoth() {
        val current = editor ?: return
        val draft = current.draft
        work {
            val kept = engine.keepLocal(draft.accountId, draft.id)
            if (editor === current && account(draft.accountId) == current.account) current.noteSendHistory(kept)
            refreshBoxes()
            notice = Notice("Both versions kept")
        }
    }
    /** Shows what has gone out, in the mailbox on screen or in all of them. An open draft is saved first. */
    fun openSent(accountId: String) {
        val current = editor
        fun show() = choose(filter.takeIf { it == accountId }, Folder.sent)
        if (current == null) show() else current.close { if (editor === current) { closed(); show() } }
    }
    /** Uploads a draft that the provider refused or no longer has. Nothing does this unasked. */
    fun upload(accountId: String, draftId: String) {
        work { engine.retryDraft(accountId, draftId); refreshBoxes(); sync.expect(accountId, now()) }
    }
    fun send(current: Editor? = editor, revision: Long? = current?.draft?.revision,
             confirmed: SendCautions? = null, andDone: Boolean = false, separate: SeparateSend? = null,
             onGroupRequired: (Draft) -> Unit = { notice = Notice(MailError("groupConfirmationRequired").description) },
             onMissing: (Draft) -> Unit = { notice = Notice(MISSING_DRAFT) }) {
        if (!scope.isActive || current == null || editor !== current || current.draft.revision != revision) return
        if (confirmed?.separate != separate || separate != null && (andDone || separate != current.separateSend ||
            confirmed?.matches(current, current.draft.revision, false, separate) != true)) return
        if (confirmed?.group != null && !confirmed.matches(current, current.draft.revision, andDone, separate)) return
        current.pendingSendReview = null
        if (andDone && !current.canSendAndDone) return
        if (!current.check()) return
        val reminder = current.draft.remindAt
        val sendAt = current.draft.sendAt
        val scheduled = sendAt != null
        val undoSend = current.undoSend
        val number = sendNotices.submit()
        current.send(andDone = andDone, undoSend = undoSend, separate = separate, group = confirmed?.group, onGroupRequired = {
            if (scope.isActive && editor === current) onGroupRequired(current.draft)
        },
            acknowledgeMissing = confirmed?.acknowledgesMissing(current, andDone, separate) == true, onMissing = {
            val rejected = current.draft
            refreshBoxes()
            boxes?.join()
            if (scope.isActive && editor === current && current.draft === rejected) onMissing(rejected)
        }, unconfirmed = unknown@{
            // A lost reply can hide a committed send. Wake the worker without queuing again.
            expectSend(current.account.id, sendAt ?: (now() + undoSend.seconds))
            if (reminder != null) scheduleWake(reminder)
            if (notifyReplacement(current.account.id)) return@unknown
            if (editor === current) closed() else refreshBoxes()
            notice = Notice("Send status unknown. Check Outbox and Sent before sending again.", "Open Outbox") {
                if (editor == null && account(current.account.id) == current.account) showStuck()
            }
        }) { item ->
            if (item.state == "queued") {
                expectSend(item.accountId, item.due)
                if (reminder != null) scheduleWake(reminder)
            }
            if (notifyReplacement(item.accountId)) return@send
            if (item.state == "submitted") {
                if (editor === current) closed()
                notice = Notice("This message had already been sent. It was not sent again.")
                return@send
            }
            if (editor === current) {
                place = Place.Mail
                otherNotice = null
                val count = item.separateCount
                sendNotices.complete(number, current.account, item, when {
                    count != null -> if (scheduled) "$count separate emails scheduled" else "$count separate emails queued"
                    scheduled && andDone -> "Scheduled in Outbox · Done after sending"
                    scheduled -> "Scheduled in Outbox"
                    andDone -> "Queued · Done after sending"
                    else -> "Queued"
                }, undoSend, when {
                    count != null -> if (scheduled) "Cancel all and edit" else "Undo all"
                    scheduled -> "Cancel and edit"
                    else -> "Undo send"
                })
                closed()
            }
        }
    }
    private fun scheduleWake(due: Long? = null) {
        backgroundUpdate { host.schedule(sample, due) }?.let { backgroundNotice = it }
    }
    /** A process can stop after saving the queue but before WorkManager persists the wake. */
    fun restoreDeliveryWakes() {
        if (sample || accounts.isEmpty()) return
        host.scope.launch {
            backgroundUpdate {
                engine.deliverySchedule().entries.groupBy({ it.value }, { it.key }).forEach { (due, accounts) ->
                    engine.deliveryWakes.request(host, due, accounts)
                }
            }?.let { if (scope.isActive) backgroundNotice = it }
        }
    }
    private fun expectSend(accountId: String, due: Long) {
        if (sample) return scheduleWake(due)
        sync.expect(accountId, due)
        engine.deliveryWakes.request(host, due)
    }
    private fun wakeProblem(item: Outbox) = engine.deliveryWakes.failure(item)?.takeIf {
        !sample && item.state == "queued" && !item.needsSignIn && canChangeSend(item)
    }
    fun needsDeliveryWake(item: Outbox) = wakeProblem(item) != null
    fun retryDeliveryWake(item: Outbox) {
        if (!scope.isActive || removing) return
        val current = shownOutbox.firstOrNull(item::sameSend) ?: return
        val problem = wakeProblem(current) ?: return
        engine.deliveryWakes.request(host, problem.due, problem.delayed)
    }
    private var takeBackVersion = 0L
    private var changingSends by mutableStateOf(emptySet<Outbox>())
    fun hasSendTicket(item: Outbox) = item.ticket.isNotBlank() && uncertain(item) == null &&
        (item.separateCount == null || item.state == "queued" || item.state == "failed")
    fun canChangeSend(item: Outbox) = hasSendTicket(item) && changingSends.none(item::sameSend)
    private fun notifyReplacement(accountId: String): Boolean {
        if (scope.isActive) return false
        host.scope.launch(start = CoroutineStart.UNDISPATCHED) { engine.outboxEdited.emit(accountId) }
        return true
    }
    private fun refreshAfterSendEdit(accountId: String) {
        // Read the store even if the reply was lost. The edit may have committed.
        if (!notifyReplacement(accountId)) refreshBoxes()
    }

    private fun takeBack(accountId: String, inDrafts: String, action: suspend () -> Draft?) {
        // Always recover the draft. A new compose request or mailbox change only supersedes opening it.
        val version = composeVersion
        val request = ++takeBackVersion
        val owner = account(accountId)?.takeUnless { composeInProgress || reminderBlocked() }
        // Once accepted, this must reach the store even if the window closes while it waits for other edits.
        work(host.scope) {
            val draft = try { action() }
                catch (e: MailError) { if (scope.isActive) throw e else null }
                finally { refreshAfterSendEdit(accountId) }
            if (draft == null || !scope.isActive || request != takeBackVersion) return@work
            if (owner != null && version == composeVersion && !composeInProgress && !reminderBlocked() &&
                (filter == null || filter == accountId) && account(accountId) == owner && draft.accountId == accountId) {
                edit(owner, draft)
            } else if (notice?.action == null) notice = Notice(inDrafts)
        }
    }
    // Once the engine replaces a group with independent copies, an old row must not act on the group.
    private fun currentGroup(item: Outbox) = item.separateCount == null || outbox.any { it.sameSend(item) && it.state == item.state }

    fun recover(item: Outbox) {
        if (currentGroup(item)) recoverCurrent(item)
    }
    /** Takes a message back out of the outbox, if it has not started sending. */
    private fun recoverCurrent(item: Outbox) {
        if (!scope.isActive || removing || account(item.accountId) == null || (filter != null && filter != item.accountId) ||
            item.state !in setOf("queued", "failed") || !canChangeSend(item)) return
        sendNotices.retire(item)
        changingSends += item
        val previous = notice
        takeBack(item.accountId, "Not sent. The message is in Drafts.") {
            try {
                val draft = engine.cancelSend(item)
                // Cancellation is confirmed even if the next overview fails. Keep a later enqueue.
                outbox = outbox.filterNot(item::sameSend)
                draft
            } catch (e: MailError) {
                val problem = when (e.code) {
                    "conflict" -> "Send changed elsewhere. Check Drafts and Outbox."
                    "uncertain", "sending" -> MailError("sending").description
                    else -> "Couldn’t confirm Undo. Check Drafts, Outbox and Sent."
                }
                // A late result must not take the action away from a newer send or dialog.
                if (scope.isActive && (notice === previous || notice?.action == null)) notice = Notice(problem)
                null
            } finally { changingSends -= item }
        }
    }
    /** Moves a queued message to another time. It never leaves the outbox. */
    fun reschedule(item: Outbox, until: Long) {
        if (!scope.isActive || removing || account(item.accountId) == null || (filter != null && filter != item.accountId) ||
            item.state != "queued" || until == item.due || !canChangeSend(item) || !currentGroup(item)) return
        if (until < now() + SEND_LEAD) { notice = Notice("Choose a future time."); return }
        // Hide Undo while the write is pending. A rejected date keeps the original deadline.
        val previous = notice
        changingSends += item
        // Background work must learn the new time even if this window closes first.
        work(host.scope) {
            var rejected = false
            val problem = try {
                val moved = engine.rescheduleSend(item, until)
                expectSend(moved.accountId, moved.due)
                // Its old ticket is gone. The row must work even if the refresh below fails.
                outbox = outbox.map { if (it.sameSend(item)) moved else it }.sortedBy { it.due }
                null
            } catch (e: MailError) {
                rejected = e.code == "invalid"
                when (e.code) {
                    "invalid" -> "Choose a future time before the follow-up."
                    "conflict", "unavailable" -> "Send changed elsewhere. Check Drafts and Outbox."
                    "uncertain", "sending" -> "Too late to change the time. This message is already being sent."
                    else -> {
                        // The change may have been saved. Waking up for nothing is harmless.
                        expectSend(item.accountId, until)
                        "Couldn’t confirm the new time. Check Outbox."
                    }
                }
            } finally {
                if (!rejected) sendNotices.retire(item)
                changingSends -= item
                refreshAfterSendEdit(item.accountId)
            }
            if (!scope.isActive) return@work
            // A late result must not take the action away from a newer send or dialog.
            if (problem != null) { if (notice?.action == null || (rejected && notice === previous)) notice = Notice(problem) }
            else if (notice?.action == null && (filter == null || filter == item.accountId)) notice = Notice("Send time changed")
        }
    }
    /** For a message that may have been delivered. Call only after saying so. */
    fun editAgain(send: UncertainSend, held: Outbox? = null) {
        if (!scope.isActive) return
        if (held != null) {
            if (!held.heldSeparate || !currentGroup(held) || uncertain(held) != send ||
                removing || account(send.accountId) == null || filter?.let { it != send.accountId } == true ||
                changingSends.any(held::sameSend)) return
            changingSends += held
        }
        takeBack(send.accountId, "The message is in Drafts.") {
            try {
                engine.abandon(send).also { if (held != null) outbox = outbox.filterNot(held::sameSend) }
            } finally {
                if (held != null) changingSends -= held
            }
        }
    }
    fun dismissLostEdits(accountId: String) = work { engine.dismissLostEdits(accountId); sync.reread(accountId) }
    private val retrying = mutableSetOf<String>()
    fun retry(accountId: String) {
        val owner = account(accountId) ?: return
        fun current() = scope.isActive && !removing && account(accountId) == owner &&
            (filter == null || filter == accountId)
        if (!current() || !retrying.add(accountId)) return
        val previous = notice
        work(host.scope) {
            try {
                engine.retry(accountId)
            } catch (e: MailError) {
                if (current() && notice === previous && previous?.action == null) notice = Notice(e.description)
            } finally {
                retrying -= accountId
                // A lost reply can hide a committed retry. Never repeat the edit.
                try { expectSend(accountId, now()) }
                finally { refreshAfterSendEdit(accountId) }
            }
        }
    }

    fun allowSuggestions(accountId: String, allow: Boolean, current: () -> Boolean = { true },
                         onAllowed: () -> Unit = {}) = work {
        if (!current()) return@work
        engine.setLocalAI(accountId, allow)
        if (allow) {
            assisted = assisted + accountId
            if (current()) onAllowed()
        }
    }

    // Accounts

    var signingIn by mutableStateOf<Provider?>(null); private set
    private var reconnectProblem by mutableStateOf<Pair<Account, String>?>(null)
    fun reconnectProblem(account: Account) = reconnectProblem?.takeIf { it.first == account }?.second
    private var refreshingAccounts by mutableStateOf(false)
    /** The first mailbox is connected, but its inbox is not here yet. Leaving the page now would lose it. */
    val openingFirst get() = refreshingAccounts && accounts.isEmpty()
    var changingAddress by mutableStateOf(false); private set
    /** The first screen's address. It stays when someone comes back from the servers or a sign-in. */
    val welcome = Setup(host, engine, scope, onIncomplete = ::recheckEnrollment) { connected(it) }
    private var adding by mutableStateOf<Setup?>(null)
    /** The page that adds an account or renews an app password, while it is open. */
    val setup: Setup? get() = adding ?: welcome.takeIf { accounts.isEmpty() && !refreshingAccounts && it.step != Setup.Step.Address }
    var removal by mutableStateOf<Removal?>(null)
    var removing by mutableStateOf(false); private set
    /** Google's own consent window, waiting to be opened. */
    var consent by mutableStateOf<PendingIntent?>(null); private set
    private var answer: CompletableDeferred<Intent?>? = null
    private var attempt by mutableStateOf<Job?>(null)

    fun available(provider: Provider) = host.auth.available(provider)
    fun takeConsent() = consent.also { consent = null }
    fun answer(intent: Intent?) { answer?.complete(intent) }
    fun consentUnavailable() { answer?.completeExceptionally(MailError("signinUnavailable")) }

    /** Adds a mailbox, starting with its address, or takes a new app password for [expected]. */
    fun connectServers(expected: Account? = null) {
        if (signingIn == null && !sample && !refreshingAccounts) {
            val keepPlace = expected != null && place == Place.Mail
            cancelThreadDraft()
            adding = Setup(host, engine, scope, expected, ::recheckEnrollment) { adding = null; connected(it, keepPlace) }
        }
    }

    // Cleanup may finish after the user has left setup. Don't tear down the current screen.
    private val reloadAccounts = Notice("Couldn’t verify the account list.", "Reload") {
        if (composeInProgress || setup?.connecting == true || signingIn != null ||
            refreshingAccounts || changingAddress || removing) {
            backgroundNotice = reloadAccountsAfterRestart
        } else {
            reopen(Notice("Accounts reloaded."))
        }
    }
    private val reloadAccountsAfterRestart = Notice("Restart Spoke to check which accounts were saved.")
    private fun recheckEnrollment() { backgroundNotice = reloadAccounts }

    private suspend fun connected(account: Account, keepPlace: Boolean = false) {
        refreshingAccounts = true
        try {
            accounts = engine.accountsForStore(sample)
            if (backgroundNotice === reloadAccounts || backgroundNotice === reloadAccountsAfterRestart) backgroundNotice = null
            scheduleWake()
            if (!keepPlace) choose(account.id, Folder.inbox)
            loadSearches()
            if (keepPlace) sync.refreshAccount(account, manual = false) else sync.refresh(manual = false)
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) {
            // Enrollment already committed. Retry opening the store, never
            // ask the dismissed setup screen to request another grant.
            currentCoroutineContext().ensureActive()
            reopen(Notice("Account connected."))
        } finally { refreshingAccounts = false }
    }

    fun signIn(activity: Activity, provider: Provider, expected: Account? = null, address: String? = expected?.email) {
        if (signingIn != null || sample || changingAddress || refreshingAccounts) return
        val keepPlace = expected != null && place == Place.Mail
        val picker = if (expected == null) adding ?: welcome.takeIf { accounts.isEmpty() } else null
        picker?.signInProblem(provider, address, null)
        if (expected != null) reconnectProblem = null
        signingIn = provider
        // Consent results belong to this mailbox's activity launcher. Retain
        // them over rotation and release the lock when the view model is destroyed.
        // Install the cancellation handler before a second tap can cancel the job.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            attempt = coroutineContext.job
            try {
                ensureActive()
                val account = host.auth.connect(engine, provider, expected, ::recheckEnrollment) { late ->
                    ask(activity, address, { window ->
                        CompletableDeferred<Intent?>().also { answer = it; consent = window }.await()
                    }, late)
                }
                // Until then the page keeps its address for another try.
                attempt = null
                adding = null
                connected(account, keepPlace)
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (e.code == "addressChanged") {
                    // An Add account attempt may also identify an existing mailbox.
                    accounts.filter { it.provider == provider && (expected == null || it.id == expected.id) }
                        .forEach { work { sync.reread(it.id) } }
                }
                // An authorization refusal during setup isn't an expired session.
                val code = when (e.code) {
                    "unauthorized" -> "signin"
                    "offline" -> "signinOffline"
                    "rateLimited" -> "tooManyLogins"
                    else -> e.code
                }
                if (code == "cancelled") notice = Notice("Sign-in canceled.")
                else if (expected != null && expected in accounts && place == Place.Settings && code != "addressChanged") {
                    reconnectProblem = expected to code
                }
                else if (picker == null || picker !== (adding ?: welcome.takeIf { accounts.isEmpty() }) ||
                    !picker.signInProblem(provider, address, code)) {
                    notice = Notice(MailError(code).description)
                }
            } finally { attempt = null; signingIn = null; consent = null; answer = null }
        }
    }
    val cancelSignIn: () -> Unit get() {
        val pending = attempt
        return { if (pending === attempt) pending?.cancel() }
    }

    fun confirmAddress(account: Account, change: AddressChange) {
        if (sample || changingAddress || signingIn != null || removing || place != Place.Settings || editor != null) return
        if (this.account(account.id) != account || sync.health[account.id]?.status?.addressChange != change) return
        changingAddress = true
        scope.launch {
            val message = try {
                host.auth.confirmAddress(engine, account, change, ::now)
                "Address updated. Sign in again to resume sync."
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (e.code == "syncBusy") {
                    // The engine makes no change on this error. Reopening
                    // would immediately reschedule the work blocking review.
                    changingAddress = false
                    notice = Notice(e.description())
                    return@launch
                }
                if (e.code == "conflict") "Address confirmation expired or changed. Sign in again." else e.description()
            }
            // A reply can be lost after the engine commits. Drop all cached senders and drafts either way.
            reopen(Notice(message))
        }
    }

    fun remove(account: Account, discardUnsent: Boolean = false) {
        removal = null
        if (removing || account.sample) return
        removing = true
        opens.clear()
        stopProvider()
        clearCompose()
        host.scope.launch {
            try {
                val cleared = host.auth.remove(engine, account, discardUnsent)
                alerts?.refresh()
                reopen(if (cleared) Notice("${account.email} removed") else Notice(MailError("credentials").description))
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                recentOpens.select(filter, accounts)
                if (e.code == "unsent") removal = Removal(account, unsent = true) else notice = Notice(e.description())
            } finally { removing = false }
        }
    }

    // Last, because these read the state declared above.
    init {
        recentOpens.select(filter, accounts)
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            engine.outboxEdited.collect { id -> if (account(id) != null) loadBoxes() }
        }
        reload(); loadBoxes(); loadSearches(); records.refresh()
        val checks = accounts.associate { account ->
            account.id to work { if (engine.status(account.id).localAI) assisted = assisted + account.id }
        }
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            engine.suggestionsDisabled.collect { id ->
                checks[id]?.cancel()
                assisted = assisted - id
                writing.search.disabled(id)
                if (opened?.accountId == id) closeSummary()
                editor?.takeIf { it.account.id == id }?.dismiss()
            }
        }
        // A background pass already checks credentials before it starts refreshing mail.
        if (!sample) work { host.auth.settle(engine, onlyIfIdle = true) }
        endpoints?.let { work { it.reconcile() } }
    }
}
