package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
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
    private val host: Host, private val organizer: Organizer, private val scope: CoroutineScope, private val accounts: () -> List<Account>,
) {
    var histories by mutableStateOf(emptyMap<String, InboxHistory>()); private set
    /** Error codes of failed looks, by account. */
    var problems by mutableStateOf(emptyMap<String, String>()); private set
    private var reader: Job? = null

    private suspend fun ask(id: String, action: HistoryAction) {
        val answer = organizer.history(id, action, host.now())
        histories = histories + (id to answer)
        problems = problems - id
    }
    /** Looks at the accounts that keep count, or at [all]. The first look also gives the engine this device's time zone. */
    fun refresh(all: Boolean = false) {
        reader?.cancel()
        reader = scope.launch {
            for (account in accounts()) if (all || histories[account.id]?.enabled != false) try { ask(account.id, HistoryAction.status) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { problems = problems + (account.id to e.code) }
        }
    }
    fun change(id: String, action: HistoryAction, failed: (Throwable) -> Unit) {
        // An older look must not cover the answer.
        reader?.cancel()
        scope.launch {
            try { ask(id, action) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { failed(e) }
        }
    }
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
            if (history != null) Record(account, history) { action -> vm.records.change(account.id, action) { vm.notice = Notice(it.description()) } }
            else if (problem == null) Waiting()
        }
    }
}

@Composable private fun Record(account: Account, history: InboxHistory, change: (HistoryAction) -> Unit) {
    var erasing by remember { mutableStateOf(false) }
    Toggle("Count cleared days", history.enabled) { change(if (it) HistoryAction.enable else HistoryAction.disable) }
    Quiet("A day counts when you clear the whole inbox on this device and every change is synced. Snoozed mail still counts as inbox mail. The history stays on this device.")
    if (history.enabled || history.days > 0) {
        Text(if (history.enabled) history.state else "Paused. The history is kept.",
            Modifier.padding(horizontal = Edge, vertical = 16.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.titleMedium)
        Value("Current streak", days(history.streak))
        Value("Longest streak", days(history.best))
        Value("Days cleared", "${history.days}")
        Section("Milestones")
        history.milestones.forEach {
            Value(if (it.days == 1) "First clear" else "${it.days} days in a row", if (it.earned) "Reached" else "", if (it.earned) null else "Not reached")
        }
    }
    if (history.days > 0) Line("Erase history") { erasing = true }
    if (erasing) Confirm("Erase this history?", "This deletes the cleared days and milestones of ${account.email} and stops counting. Your mail stays as it is.",
        "Erase", { erasing = false }) { change(HistoryAction.reset) }
}

/** A name and its value, which screen readers read together. [state] is only for them. */
@Composable private fun Value(name: String, value: String, state: String? = null) =
    Line(name, Modifier.semantics(mergeDescendants = true) { if (state != null) stateDescription = state }, trailing = {
        Text(value, Modifier.padding(start = 16.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)
    })
