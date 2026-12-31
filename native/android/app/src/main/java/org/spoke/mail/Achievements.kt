package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** What the engine last said about cleared inboxes, by account. Nothing here counts anything itself. */
internal class InboxRecords(
    private val host: Host, private val organizer: Organizer, private val scope: CoroutineScope,
    private val required: (String) -> Boolean = { false }, private val accounts: () -> List<Account>,
) {
    var histories by mutableStateOf(emptyMap<String, InboxHistory>()); private set
    /** Error codes of failed looks, by account. */
    var problems by mutableStateOf(emptyMap<String, String>()); private set
    private var reader: Job? = null
    private var generation = 0L
    var reading by mutableStateOf(false); private set

    private suspend fun ask(id: String, action: HistoryAction) {
        val answer = organizer.history(id, action, host.now())
        histories = histories + (id to answer)
        problems = problems - id
    }
    /** Reads counting accounts, the empty Inbox scope, or [all]. Status reads leave paused history paused. */
    fun refresh(all: Boolean = false) {
        reader?.cancel()
        val request = ++generation
        reading = true
        reader = scope.launch {
            try {
                for (account in accounts()) if (all || required(account.id) || histories[account.id]?.enabled != false) try { ask(account.id, HistoryAction.status) }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) { problems = problems + (account.id to e.code) }
            } finally { if (generation == request) reading = false }
        }
    }
    fun change(id: String, action: HistoryAction, failed: (Throwable) -> Unit) {
        // An older look must not cover the answer.
        reader?.cancel()
        val request = ++generation
        reading = true
        scope.launch {
            try { ask(id, action) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { failed(e) }
            finally { if (generation == request) reading = false }
        }
    }
}

internal enum class InboxEmptyState(val title: String, val detail: String? = null) {
    Clear("Inbox clear"),
    Checking("Checking Inbox"),
    Partial("No downloaded mail in Inbox"),
    Unconfirmed("No downloaded mail in Inbox", "Waiting for a complete sync."),
    Unavailable("Inbox status unavailable"),
    HiddenMail("No visible mail in Inbox", "Snoozed mail stays in the inbox count."),
}

/** A cleared view is only a cleared Inbox when every visible account confirms it. Counting days is optional. */
internal fun Mailbox.emptyInboxState(): InboxEmptyState {
    val shown = accounts.filter { filter == null || it.id == filter }
    val page = page ?: return InboxEmptyState.Checking
    if (shown.isEmpty() || problem != null || listProblem != null || shown.any { account ->
        account.id in records.problems || sync.health[account.id]?.let {
            (it.problem != null && it.problem != "offline") || (it.status?.failed ?: 0) > 0 || it.status?.addressChange != null
        } == true
    }) return InboxEmptyState.Unavailable
    if (page.offline || shown.any { sync.health[it.id]?.problem == "offline" }) return InboxEmptyState.Partial
    if (page.incomplete || page.more) return InboxEmptyState.Partial
    if (inboxSettling || shown.any { records.histories[it.id] == null }) return InboxEmptyState.Checking
    val histories = shown.map { records.histories.getValue(it.id) }
    if (histories.any { !it.complete }) return InboxEmptyState.Unconfirmed
    if (histories.any { it.inboxCount != 0L }) return InboxEmptyState.HiddenMail
    if (shown.any { it.id in sync.checkingOnOpen }) return InboxEmptyState.Checking
    return InboxEmptyState.Clear
}

private fun days(count: Int) = if (count == 1) "1 day" else "$count days"
/** The current run of days, if there is one. */
private val InboxHistory.run get() = when {
    streak > 1 -> "Cleared $streak days in a row"
    today -> "Cleared today"
    streak == 1 -> "Cleared yesterday"
    else -> null
}
/** Where the inbox stands today. */
private val InboxHistory.state get() = when {
    today -> "Cleared today"
    inboxCount > 0 -> if (inboxCount == 1L) "1 thread in the inbox" else "$inboxCount threads in the inbox"
    !complete -> "Waiting for a complete sync"
    else -> "Already empty"
}

/** Lines for an inbox that is empty right now, in accounts that count it. A filter, a gap or unsent changes add nothing. */
internal fun Mailbox.clearedInboxes(): List<String> {
    if (folder != Folder.inbox || terms.isNotEmpty() || page?.incomplete == true || page?.offline == true) return emptyList()
    val shown = accounts.filter { filter == null || it.id == filter }
    return shown.mapNotNull { account ->
        if (account.id in records.problems || sync.health[account.id]?.problem != null) return@mapNotNull null
        val run = records.histories[account.id]?.takeIf { it.enabled && it.complete && it.today && it.inboxCount == 0L }?.run ?: return@mapNotNull null
        if (shown.size == 1) run else "${labels[account.id]}: $run"
    }
}

/** One line for each account in Settings. */
@Composable internal fun RecordSettings(vm: Mailbox, open: (String) -> Unit) {
    LaunchedEffect(Unit) { vm.records.refresh(all = true) }
    vm.accounts.forEach { account ->
        val history = vm.records.histories[account.id]
        Line(vm.labels.getValue(account.id), detail = when {
            history == null -> vm.records.problems[account.id]?.let { MailError(it).description }.orEmpty()
            !history.enabled -> if (history.days == 0) "Off" else "Paused"
            else -> history.run ?: history.state
        }) { open(account.id) }
    }
}

@Composable internal fun RecordPage(vm: Mailbox, account: Account, messages: SnackbarHostState, modifier: Modifier = Modifier, close: () -> Unit) {
    val scroll = rememberScrollState()
    val history = vm.records.histories[account.id]
    val problem = vm.records.problems[account.id]
    BackHandler(onBack = close)
    LaunchedEffect(Unit) { vm.records.refresh(all = true) }
    Frame("Inbox Zero", close, scroll.canScrollBackward, messages, modifier) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(bottom = 24.dp)) {
            Quiet(account.email)
            if (problem != null) Problem(MailError(problem).description, Modifier.padding(horizontal = Edge), "Try again") { vm.records.refresh(all = true) }
            if (history != null) Record(account, history, problem == null) { action -> vm.records.change(account.id, action) { vm.notice = Notice(it.description()) } }
            else if (problem == null) Waiting()
        }
    }
}

@Composable private fun Record(account: Account, history: InboxHistory, available: Boolean, change: (HistoryAction) -> Unit) {
    var erasing by remember(account.id) { mutableStateOf(false) }
    Toggle("Count cleared days", history.enabled) { change(if (it) HistoryAction.enable else HistoryAction.disable) }
    Quiet("A day counts after you clear the inbox here and all changes sync. Snoozed mail stays in the count. History stays on this device.")
    if (history.enabled || history.days > 0) {
        if (available) {
            Text(if (history.enabled) history.state else "Paused. The history is kept.",
                Modifier.padding(horizontal = Edge).padding(top = 16.dp, bottom = 4.dp).semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.titleMedium)
            if (history.days == 0) Quiet("No days recorded")
        }
        if (history.days > 0) {
            Value("Days cleared", history.days.toString())
            if (available && history.enabled && history.complete && history.streak > 0) {
                Value("Current streak", days(history.streak))
            }
            if (history.best > 0) Value("Longest streak", days(history.best))
        }
        if (history.milestones.isNotEmpty()) {
            Section("Milestones")
            history.milestones.forEach {
                Value(if (it.days == 1) "First clear" else "${it.days} days in a row", if (it.earned) "Reached" else null)
            }
        }
    }
    if (history.days > 0) Line("Erase history") { erasing = true }
    if (erasing) Confirm("Erase this history?", "This deletes the cleared days and milestones of ${account.email} and stops counting. Your mail stays as it is.",
        "Erase", { erasing = false }) { change(HistoryAction.reset) }
}

/** Keep the value with its label in TalkBack even when it wraps onto a second line. */
@Composable private fun Value(name: String, value: String?) {
    val colors = MaterialTheme.colorScheme
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 8.dp).semantics(mergeDescendants = true) {
            if (value == null) stateDescription = "Not reached"
        },
        horizontalArrangement = Arrangement.SpaceBetween,
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        Text(name, Modifier.padding(end = 12.dp), color = if (value == null) colors.onSurfaceVariant else colors.onSurface,
            style = MaterialTheme.typography.bodyLarge)
        if (value != null) Text(value, color = colors.primary, style = MaterialTheme.typography.titleSmall)
    }
}
