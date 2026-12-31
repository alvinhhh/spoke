package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

internal fun FollowUp.section(now: Long) = if (due <= now) "Overdue" else "Upcoming"

internal fun FollowUp.deadlineLabel(now: Long, time: String, inList: Boolean) = buildString {
    if (!inList) append("${section(now)} · ")
    append(time)
    if (due > now) append(" if no reply")
    if (inList && count > 1) append(" · $count follow-ups")
}

@Composable internal fun FollowUpLine(vm: Mailbox, key: ThreadKey, item: FollowUp, clock: Clock, inList: Boolean) {
    val now = vm.minute
    val recipient = item.recipient?.takeIf { it.isNotBlank() }
    val name = if (recipient == null) "Follow-up" else "Follow up with $recipient"
    val deadline = clock.full(item.due)
    val enabled = vm.canChangeFollowUp(key, inList)
    var choosing by remember(key, item) { mutableStateOf<Long?>(null) }
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween,
        itemVerticalAlignment = Alignment.CenterVertically) {
        Column {
            if (!inList) Text(name, style = MaterialTheme.typography.bodyMedium)
            val time = if (inList) clock.sent(item.due, now) else deadline
            Text(item.deadlineLabel(now, time, inList), style = MaterialTheme.typography.labelMedium,
                color = if (item.due <= now) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (!inList || vm.selected == null) FlowRow {
            val target = listOfNotNull(recipient, deadline).joinToString(", ")
            TextButton(enabled = enabled, onClick = { vm.changeFollowUp(key, item) },
                modifier = Modifier.semantics { contentDescription = "Stop reminder, $target" },
                contentPadding = PaddingValues(horizontal = 8.dp)) { Text("Stop reminder") }
            TextButton(enabled = enabled, onClick = { choosing = vm.now() },
                modifier = Modifier.semantics { contentDescription = "Reschedule follow-up, $target" },
                contentPadding = PaddingValues(horizontal = 8.dp)) { Text("Later") }
        }
    }
    choosing?.let { start ->
        TimeSheet("Reschedule follow-up", followUpTimes(clock.at(start)), start, dismiss = { choosing = null }) {
            choosing = null
            vm.changeFollowUp(key, item, it)
        }
    }
}
