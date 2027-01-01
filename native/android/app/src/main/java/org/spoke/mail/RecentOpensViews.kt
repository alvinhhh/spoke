package org.spoke.mail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable internal fun RecentOpensSheet(vm: Mailbox, state: RecentOpens = vm.recentOpens, dismiss: () -> Unit) {
    LaunchedEffect(state) { state.open() }
    // A settings change may disable the feature while its sheet is open.
    LaunchedEffect(state.enabled) { if (!state.enabled) dismiss() }
    if (!state.enabled) return
    Sheet(dismiss) {
        RecentOpensContent(vm, state, dismiss)
    }
}

@Composable internal fun RecentOpensContent(
    vm: Mailbox, state: RecentOpens, close: (() -> Unit)? = null, opened: (() -> Unit)? = close,
) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    val clock = rememberClock()
    val inset = Modifier.padding(horizontal = Edge)
    Column(Modifier.fillMaxWidth()) {
        HStack(inset.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("Recent opens", Modifier.semantics { heading() }, style = type.titleSmall)
                Text(state.accountId?.let(vm::listAccountName) ?: "All accounts", color = quiet, style = type.bodySmall)
            }
            IconTarget(Icons.Outlined.Refresh, "Refresh recent opens", enabled = !state.loading, onClick = state::refresh)
            if (close != null) IconTarget(Icons.Outlined.Close, "Close recent opens", onClick = close)
        }
        Text("Image loads can come from proxies or scanners and do not prove a message was read.", inset.padding(top = 4.dp, bottom = 12.dp),
            color = quiet, style = type.bodySmall)
        if (state.loading) LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = Edge)
            .semantics { contentDescription = if (state.refreshing) "Refreshing image loads" else "Loading image loads" })
        state.problem?.let {
            val message = if (state.rows == null) "Couldn’t load recent opens. "
                else "Couldn’t refresh recent opens. Cached results may be out of date. "
            Problem(message + MailError(it).description, inset.padding(vertical = 8.dp),
                "Try again", perform = state::refresh)
        }
        if (state.partial) Text("Some results may be missing or out of date.", inset.padding(bottom = 8.dp),
            color = quiet, style = type.bodySmall)
        if (state.rows?.isEmpty() == true) Text("No image loads recorded", inset.padding(vertical = 16.dp),
            color = quiet, style = type.bodyMedium)
        for (row in state.rows.orEmpty()) key(state, state.accountId, row.accountId, row.eventId) {
            RecentOpenRow(vm, state, row, clock, all = state.accountId == null, opened = opened)
        }
    }
}

@Composable private fun RecentOpenRow(vm: Mailbox, state: RecentOpens, row: OpenActivityRow, clock: Clock, all: Boolean, opened: (() -> Unit)?) {
    var details by remember { mutableStateOf(false) }
    val addressLines = if (details) Int.MAX_VALUE else 2
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val last = clock.sent(row.lastLoadAt, vm.minute)
    val source = row.lastLoadSource?.note
    val linked = !row.threadId.isNullOrBlank()
    Column(Modifier.fillMaxWidth().clickable(role = Role.Button,
        onClickLabel = if (linked) "Open conversation" else if (details) "Hide image load details" else "Show image load details",
        onClick = {
            // A refresh can replace this row with an equal one without recomposing it. Press the one now shown.
            val shown = state.rows?.find { it.accountId == row.accountId && it.eventId == row.eventId }
            if (linked && shown != null && vm.openRecentOpen(state, shown)) opened?.invoke() else details = !details
        })
        .semantics { stateDescription = if (details) "Expanded" else "Collapsed" }
        .heightIn(min = 48.dp).padding(horizontal = Edge, vertical = 12.dp), Arrangement.spacedBy(4.dp)) {
        if (all) Text("From ${vm.account(row.accountId)?.email.orEmpty()}", color = quiet, style = type.labelSmall,
            maxLines = addressLines, overflow = TextOverflow.Ellipsis)
        HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(row.recipientLabel, Modifier.weight(1f), style = type.bodyMedium, fontWeight = FontWeight.Medium,
                maxLines = addressLines, overflow = TextOverflow.Ellipsis)
            if (row.sample) Text("Sample", Modifier.padding(start = 8.dp), color = MaterialTheme.colorScheme.primary,
                style = type.labelSmall)
        }
        Text(row.subject.ifBlank { "No subject" }, style = type.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
        HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Latest image load $last" + source?.let { "\n$it" }.orEmpty(), Modifier.weight(1f).semantics {
                contentDescription = "Latest image load ${clock.full(row.lastLoadAt)}" + source?.let { ". $it" }.orEmpty()
            }, color = quiet, style = type.bodySmall)
            IconTarget(if (details) Icons.Outlined.KeyboardArrowUp else Icons.Outlined.KeyboardArrowDown,
                if (details) "Hide image load details" else "Show image load details") { details = !details }
        }
        if (details) {
            Text("First image load ${clock.full(row.firstLoadAt)}", color = quiet, style = type.bodySmall)
            if (row.sample) Text("Simulated image loads", color = quiet, style = type.bodySmall)
        }
    }
    HorizontalDivider(Modifier.padding(horizontal = Edge), color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
}

/** An icon control whose own bounds are a full touch target, not only the space around it. */
@Composable private fun IconTarget(icon: ImageVector, name: String, enabled: Boolean = true, onClick: () -> Unit) =
    Hint(name) { IconButton(onClick = onClick, modifier = Modifier.size(48.dp), enabled = enabled) { Icon(icon, name, Modifier.size(22.dp)) } }
