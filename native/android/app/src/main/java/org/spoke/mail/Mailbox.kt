package org.spoke.mail

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider.AndroidViewModelFactory.Companion.APPLICATION_KEY
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.collectLatest

/** Opens the connected store or the sample store. Each gets its own [Mailbox], so nothing carries over. */
internal class Shell(private val host: Host) : ViewModel() {
    companion object { val Factory = viewModelFactory { initializer { Shell(this[APPLICATION_KEY] as Host) } } }

    var mailbox by mutableStateOf<Mailbox?>(null); private set
    var problem by mutableStateOf<String?>(null); private set
    private var current: Job? = null

    init { open() }

    fun open(sample: Boolean? = null, notice: Notice? = null) {
        current?.cancel()
        mailbox = null; problem = null
        val job = SupervisorJob(viewModelScope.coroutineContext.job).also { current = it }
        val scope = CoroutineScope(viewModelScope.coroutineContext + job)
        scope.launch {
            try {
                val settings = host.settings().let { if (sample == null) it else it.copy(sample = sample) }
                val engine = host.engine(settings.sample)
                var accounts = engine.accounts()
                if (settings.sample && accounts.isEmpty()) accounts = engine.sample()
                if (accounts.any { it.sample != settings.sample }) throw MailError("wrongAccount")
                host.save(settings)
                if (accounts.isNotEmpty()) host.schedule(settings.sample)
                if (!settings.sample) host.unschedule(true)
                mailbox = Mailbox(host, engine, scope, settings, accounts, ::open).also { it.notice = notice }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.description() }
        }
    }

    /** Runs while a window is visible. */
    suspend fun foreground() = snapshotFlow { mailbox }.collectLatest { it?.foreground() }
    fun flush() { mailbox?.editor?.flush() }
    override fun onCleared() = flush()
}

internal enum class Tab(val title: String) { Mail("Mail"), Drafts("Drafts"), Outbox("Outbox"), Settings("Settings") }

/** The mail an action applies to. A selection is looked up again when the action runs. */
internal sealed interface Target {
    data object Selection : Target
    data class One(val key: ThreadKey) : Target
}
/** A reply that could come from more than one of the person's addresses. */
internal class SenderChoice(val account: Account, val mode: Mode, val key: ThreadKey?, val options: List<String>)
internal class Removal(val account: Account, val unsent: Boolean)

/** Everything on screen for one open store. */
internal class Mailbox(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    settings: Settings, accounts: List<Account>, private val reopen: (Boolean?, Notice?) -> Unit,
) {
    companion object {
        const val PAGE = 50
        private const val CHUNK = 200
        private const val BATCH = 500
        private const val POLL = 2500L
    }

    val sample = settings.sample
    var settings by mutableStateOf(settings); private set
    var accounts by mutableStateOf(accounts); private set
    val labels by derivedStateOf { accountLabels(this.accounts) }
    var tab by mutableStateOf(Tab.Mail); private set
    var notice by mutableStateOf<Notice?>(null)
    /** An error code for a local problem that is not tied to one account. */
    var problem by mutableStateOf<String?>(null); private set
    val sync = Sync(host, engine, { this.accounts }) { if (!reading) reload() }

    fun account(id: String) = accounts.find { it.id == id }
    fun change(settings: Settings) { this.settings = settings; host.save(settings) }
    fun now() = host.now()

    private fun work(on: CoroutineScope = scope, action: suspend () -> Unit) = on.launch {
        try { action() }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { notice = Notice(e.description()) }
    }

    suspend fun foreground() = coroutineScope {
        launch { sync.run() }
        launch { watch() }
        Unit
    }

    /** Notices changes made by syncing, background work or another window. */
    private suspend fun watch() {
        var seen = page?.version ?: 0
        while (true) {
            delay(POLL)
            try {
                if (sample) engine.tick()
                val changes = engine.changes(seen)
                if (changes.version != seen) {
                    seen = changes.version
                    if (opened != null && (changes.reset || opened in changes.keys)) loadThread()
                    editor?.threadChanged()
                    loadBoxes()
                } else if (outbox.isNotEmpty()) loadBoxes()
                if (page != null && page?.version != changes.version && !reading) reload()
                problem = null
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.code }
        }
    }

    // List

    /** Null shows every account. */
    var filter by mutableStateOf<String?>(null); private set
    var folder by mutableStateOf(Folder.inbox); private set
    var searching by mutableStateOf(false); private set
    var query by mutableStateOf(""); private set
    var page by mutableStateOf<Page?>(null); private set
    var reading by mutableStateOf(false); private set
    /** An error code. */
    var listProblem by mutableStateOf<String?>(null); private set
    /** Null outside selection mode. */
    var selected by mutableStateOf<Set<ThreadKey>?>(null); private set
    /** Changes whenever the list shows something else, so the screen returns to the top. */
    val listing get() = listOf(filter, folder, query)
    private var window = PAGE
    private var loading: Job? = null

    /** Fetches everything the list has been extended to, so new mail never shortens it. */
    fun reload(wait: Long = 0) {
        loading?.cancel()
        if (accounts.isEmpty()) return
        reading = true
        loading = scope.launch {
            try {
                delay(wait)
                show(fetch(window))
                listProblem = null
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { listProblem = if (e.code == "invalid" && query.isNotBlank()) "search" else e.code }
            reading = false
        }
    }
    fun more() {
        val rows = page?.takeIf { it.more }?.rows?.size ?: return
        if (reading) return
        window = rows + PAGE
        reload()
    }
    private suspend fun fetch(count: Int): Page {
        val first = engine.list(filter, folder, query.trim(), minOf(count, CHUNK))
        var last = first
        var rows = first.rows
        while (last.more && rows.size < count && last.rows.isNotEmpty()) {
            last = engine.list(filter, folder, query.trim(), minOf(count - rows.size, CHUNK), rows.size)
            rows = rows + last.rows
        }
        // Mail can change between parts. Keeping the first version makes the next poll fetch again.
        return last.copy(rows = rows.distinctBy { it.key }, version = first.version)
    }
    private fun show(next: Page) {
        page = next
        val chosen = selected ?: return
        val visible = next.rows.mapTo(HashSet()) { it.key }
        // Mail that has left the list also leaves the selection.
        if (chosen.isNotEmpty()) selected = chosen.filterTo(mutableSetOf()) { it in visible }.ifEmpty { null }
    }
    private fun restart(wait: Long = 0) { window = PAGE; page = null; selected = null; listProblem = null; reload(wait) }

    fun refresh() { reload(); sync.refresh() }

    fun choose(account: String?, view: Folder = folder) {
        stopProvider()
        tab = Tab.Mail; filter = account; folder = view; query = ""; searching = false
        closeThread(); restart()
    }
    /** Shows one account or all of them, and keeps the view and the search. */
    fun narrow(account: String?) { stopProvider(); filter = account; closeThread(); restart() }
    fun show(tab: Tab) { this.tab = tab; selected = null; if (tab != Tab.Mail) loadBoxes() }
    fun openSearch() { searching = true; selected = null }
    fun closeSearch() { searching = false; if (query.isNotEmpty()) search("", 0) }
    fun search(text: String, wait: Long = 180) { stopProvider(); query = text; restart(wait) }

    private var remote: Job? = null
    var searchingProvider by mutableStateOf(false); private set
    private fun stopProvider() { remote?.cancel(); searchingProvider = false }
    /** Asks the providers for matches that are not on this device yet. */
    fun searchProvider() {
        val text = query.trim()
        if (text.isEmpty()) return
        stopProvider()
        searchingProvider = true
        remote = scope.launch {
            for (account in accounts.filter { !it.sample && (filter == null || it.id == filter) }) try {
                host.auth.refresh(engine, account, text)
                reload()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { notice = Notice("${labels[account.id]}: ${e.description()}") }
            searchingProvider = false
        }
    }

    fun startSelecting() { selected = emptySet() }
    fun stopSelecting() { selected = null }
    fun selectAll() { selected = page?.rows.orEmpty().mapTo(mutableSetOf()) { it.key } }
    fun toggle(key: ThreadKey) {
        val chosen = selected.orEmpty()
        selected = if (key in chosen) (chosen - key).ifEmpty { null } else chosen + key
    }

    // Actions

    private fun keys(target: Target) = when (target) {
        is Target.One -> listOf(target.key)
        Target.Selection -> page?.rows.orEmpty().map { it.key }.filter { it in selected.orEmpty() }
    }
    fun rows(target: Target) = keys(target).let { keys -> page?.rows.orEmpty().filter { it.key in keys } }

    fun act(target: Target, action: Mutation) {
        val (one, many) = when (action.kind) {
            "archive" -> "Archived" to "archived"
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
            preview = { row -> when (action.kind) {
                "read" -> row.copy(unread = action.value == false)
                "star" -> row.copy(starred = action.value == true)
                else -> row
            } }) { engine.mutate(it, action) }
    }
    fun snooze(target: Target, until: Long, label: String) {
        if (until <= now()) { notice = Notice("Choose a future time."); return }
        perform(target, "Snoozed until $label", "snoozed until $label", hides = true, closes = true) { engine.snooze(it, until) }
        host.schedule(sample, until)
    }
    fun swipe(row: Row, swipe: Swipe) = act(Target.One(row.key), when (swipe) {
        Swipe.Archive -> Mutation.archive
        Swipe.Trash -> Mutation.trash
        Swipe.Read -> Mutation.read(row.unread)
        Swipe.Star -> Mutation.star(!row.starred)
        Swipe.Off -> return
    })

    private fun perform(target: Target, one: String, many: String, hides: Boolean, closes: Boolean,
                        preview: (Row) -> Row = { it }, run: suspend (List<ThreadKey>) -> Receipt) {
        val keys = keys(target)
        if (keys.isEmpty()) { notice = Notice("The selected mail is no longer in this list."); return }
        if (target == Target.Selection) selected = null
        if (closes && opened in keys) closeThread()
        // Show the result at once. The reload below replaces this with the stored state.
        page = page?.let { shown ->
            val leaves = hides && folder == Folder.inbox && query.isBlank()
            shown.copy(rows = if (leaves) shown.rows.filterNot { it.key in keys }
                else shown.rows.map { if (it.key in keys) preview(it) else it })
        }
        work {
            val receipts = mutableListOf<Receipt>()
            try { keys.chunked(BATCH).forEach { receipts += run(it) } }
            finally {
                val done = receipts.filter { it.changed > 0 }
                val count = done.sumOf { it.changed }
                if (count > 0) notice = Notice(if (count == 1) one else "$count threads $many", "Undo") { undo(done) }
                reload(); if (opened in keys) loadThread()
            }
        }
    }
    private fun undo(receipts: List<Receipt>) = work {
        try { receipts.asReversed().forEach { engine.undo(it.receipt) } }
        catch (e: MailError) {
            if (e.code != "conflict") throw e
            notice = Notice("This mail has changed since. It was not undone.")
        } finally { reload(); if (opened != null) loadThread() }
    }

    fun classify(key: ThreadKey, group: Group?) = work { engine.classify(key, group); reload() }

    // Saved searches

    var searches by mutableStateOf(emptyList<SavedSearch>()); private set
    private fun loadSearches() = work {
        searches = accounts.flatMap { account -> engine.searches(account.id).map { Triple(it.key, it.value, account.id) } }
            .groupBy({ it.first to it.second }, { it.third })
            .map { (search, ids) -> SavedSearch(search.first, search.second, ids.toSet()) }.sortedBy { it.name.lowercase() }
    }
    fun saveSearch(name: String) {
        val text = query.trim()
        work {
            for (id in filter?.let(::listOf) ?: accounts.map { it.id }) engine.saveSearch(id, name.trim(), text)
            loadSearches(); notice = Notice("Search saved")
        }
    }
    fun deleteSearch(search: SavedSearch) = work {
        for (id in search.accounts) engine.saveSearch(id, search.name, null)
        loadSearches()
        notice = Notice("“${search.name}” deleted", "Undo") {
            work { for (id in search.accounts) engine.saveSearch(id, search.name, search.query); loadSearches() }
        }
    }
    fun run(search: SavedSearch) {
        filter = search.accounts.singleOrNull()
        search(search.query, 0)
    }

    // Thread

    var opened by mutableStateOf<ThreadKey?>(null); private set
    var messages by mutableStateOf(emptyList<Message>()); private set
    var threadProblem by mutableStateOf<String?>(null); private set
    var reminders by mutableStateOf(emptyList<Reminder>()); private set
    var summary by mutableStateOf<Suggestion?>(null); private set
    var summarizing by mutableStateOf(false); private set
    private var reader: Job? = null
    private var summarizer: Job? = null
    /** Labels seen in each account. The engine cannot list them. */
    private val known = mutableMapOf<String, Set<String>>()

    fun open(key: ThreadKey) { closeThread(); opened = key; loadThread() }
    fun closeThread() {
        reader?.cancel(); closeSummary()
        opened = null; messages = emptyList(); reminders = emptyList(); threadProblem = null
    }
    private fun loadThread() {
        val key = opened ?: return
        reader?.cancel()
        reader = scope.launch {
            try {
                val loaded = engine.thread(key)
                if (messages.isNotEmpty() && loaded.map { it.id to it.body } != messages.map { it.id to it.body }) closeSummary()
                messages = loaded; threadProblem = null
                known.merge(key.accountId, visibleLabels(loaded.flatMap { it.labels }).toSet()) { a, b -> a + b }
                reminders = engine.reminders(key.accountId).filter { it.threadId == key.threadId && it.state == "active" }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { threadProblem = e.code }
        }
    }
    fun knownLabels(accountId: String) = known[accountId].orEmpty()
    fun dismiss(reminder: Reminder) {
        val key = opened ?: return
        work { engine.dismiss(key.accountId, reminder.draftId); if (opened == key) loadThread() }
    }

    fun summarize() {
        val key = opened ?: return
        closeSummary()
        summarizing = true
        summarizer = scope.launch {
            try { summary = engine.summary(key) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { notice = Notice(e.description()) }
            summarizing = false
        }
    }
    fun closeSummary() { summarizer?.cancel(); summary = null; summarizing = false }

    fun export(message: Message, index: Int, to: Uri) = work(host.scope) {
        host.resolver.export(to, engine.attachment(message.accountId, message.id, index))
        notice = Notice("File saved")
    }

    // Drafts and outbox

    var drafts by mutableStateOf(emptyList<Draft>()); private set
    var outbox by mutableStateOf(emptyList<Outbox>()); private set
    var editor by mutableStateOf<Editor?>(null); private set
    var senderChoice by mutableStateOf<SenderChoice?>(null)
    /** Mailboxes where suggestions are turned on. */
    var assisted by mutableStateOf(emptySet<String>()); private set
    private var boxes: Job? = null

    private fun loadBoxes() {
        if (boxes?.isActive == true) return
        boxes = work { drafts = engine.drafts(); outbox = engine.outbox() }
    }

    fun compose(accountId: String, mode: Mode, sender: String? = null) {
        val account = account(accountId) ?: return
        val key = if (mode == Mode.new) null else opened ?: return
        val received = messages.lastOrNull { it.folder != "drafts" }
        work {
            try { edit(account, engine.compose(accountId, mode, key?.threadId, sender)) }
            catch (e: MailError) {
                if (e.code != "chooseSender" || sender != null) throw e
                val addressed = (received?.to.orEmpty() + received?.cc.orEmpty()).joinToString(" ")
                senderChoice = SenderChoice(account, mode, key,
                    account.addresses.filter { addressed.contains(it, true) }.ifEmpty { account.addresses })
            }
        }
    }
    fun edit(draft: Draft) { account(draft.accountId)?.let { edit(it, draft) } }
    private fun edit(account: Account, draft: Draft) {
        senderChoice = null
        editor = Editor(host, engine, scope, account, draft) { notice = it }
    }
    private fun closed() { editor = null; refreshBoxes() }
    private fun refreshBoxes() { boxes?.cancel(); boxes = null; loadBoxes() }

    fun closeEditor(save: Boolean = true) { if (save) editor?.close(::closed) else closed() }
    fun discardDraft() { editor?.discard(::closed) }
    /** The engine neither sends nor deletes a draft whose upload conflicted. A copy starts clean. */
    fun copyDraft() {
        val current = editor ?: return
        val old = current.draft
        work {
            val fresh = engine.compose(old.accountId, if (old.threadId == null) Mode.new else Mode.reply, old.threadId, current.from)
            edit(current.account, fresh)
            editor?.edit { old }
        }
    }
    fun conflicted(draft: Draft) = draft.id in sync.health[draft.accountId]?.status?.conflicts.orEmpty()
    fun send() {
        val current = editor ?: return
        if (!current.check()) return
        val reminder = current.draft.remindAt
        current.send { item ->
            closed()
            host.schedule(sample, item.due)
            if (reminder != null) host.schedule(sample, reminder)
            if (!sample) sync.expect(item.accountId, item.due)
            val later = item.due - now() > 60
            notice = Notice(if (later) "Scheduled" else if (sample) "Sending (simulated)" else "Sending", "Undo") { recover(item) }
        }
    }
    /** Takes a message back out of the outbox, if it has not started sending. */
    fun recover(item: Outbox) {
        if (editor != null) return
        work {
            val draft = try { engine.cancelSend(item) } catch (e: MailError) {
                refreshBoxes()
                throw if (e.code == "uncertain") MailError("sending") else e
            }
            refreshBoxes(); edit(draft)
        }
    }
    fun retry(accountId: String) = work { engine.retry(accountId); sync.expect(accountId, now()) }

    fun allowSuggestions(accountId: String, allow: Boolean) = work {
        engine.setLocalAI(accountId, allow)
        assisted = if (allow) assisted + accountId else assisted - accountId
        if (!allow) { closeSummary(); editor?.dismiss() }
    }

    // Accounts

    var signingIn by mutableStateOf<Provider?>(null); private set
    var removal by mutableStateOf<Removal?>(null)
    var removing by mutableStateOf(false); private set
    /** Google's own consent window, waiting to be opened. */
    var consent by mutableStateOf<PendingIntent?>(null); private set
    private var answer: CompletableDeferred<Intent?>? = null
    private var attempt: Job? = null

    fun available(provider: Provider) = host.auth.available(provider)
    fun takeConsent() = consent.also { consent = null }
    fun answer(intent: Intent?) { answer?.complete(intent) }

    fun signIn(activity: Activity, provider: Provider, expected: Account? = null) {
        if (signingIn != null || sample) return
        signingIn = provider
        attempt = host.scope.launch {
            try {
                val account = host.auth.connect(engine, provider, expected) { late ->
                    ask(activity, expected?.email, { window ->
                        CompletableDeferred<Intent?>().also { answer = it; consent = window }.await()
                    }, late)
                }
                accounts = engine.accounts()
                host.schedule(false)
                choose(account.id, Folder.inbox); loadSearches()
                sync.refresh()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { notice = Notice(if (e.code == "cancelled") "Sign-in canceled." else e.description()) }
            finally { signingIn = null; consent = null; answer = null }
        }
    }
    fun cancelSignIn() { attempt?.cancel() }

    fun remove(account: Account, discardUnsent: Boolean = false) {
        removal = null
        if (removing || account.sample) return
        removing = true
        host.scope.launch {
            try {
                val cleared = host.auth.remove(engine, account, discardUnsent)
                reopen(null, if (cleared) Notice("${account.email} removed") else Notice(MailError("credentials").description))
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (e.code == "unsent") removal = Removal(account, unsent = true) else notice = Notice(e.description())
            } finally { removing = false }
        }
    }
    fun leaveSample() = reopen(false, null)
    fun openSample() = reopen(true, null)

    // Last, because these read the state declared above.
    init {
        reload(); loadBoxes(); loadSearches()
        for (account in accounts) work { if (engine.status(account.id).localAI) assisted = assisted + account.id }
        if (!sample) work { host.auth.settle(engine) }
    }
}
