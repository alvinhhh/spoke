package org.spoke.mail

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime

@Composable internal fun rememberClock(): Clock {
    val context = LocalContext.current
    val locale = LocalConfiguration.current.locales[0]
    val hours24 = DateFormat.is24HourFormat(context)
    val zone = ZoneId.systemDefault()
    return remember(locale, hours24, zone) { Clock(zone, locale, hours24) { DateFormat.getBestDateTimePattern(locale, it) } }
}

@Composable internal fun Heading(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant)

/** Names the mailbox that received or sends the mail. The color only repeats what the name says. */
@Composable internal fun AccountName(vm: Mailbox, id: String, modifier: Modifier = Modifier, text: String = vm.labels[id].orEmpty()) =
    Text(text, modifier, color = vm.accent(id).text, style = MaterialTheme.typography.labelMedium,
        maxLines = 1, overflow = TextOverflow.Ellipsis)

/** Decorative. The sender's name is always next to it, so the letters keep one size at every font scale. */
@Composable internal fun Avatar(sender: String, accent: Accent, checked: Boolean = false, size: Dp = 40.dp) {
    val colors = MaterialTheme.colorScheme
    Box(Modifier.size(size).clip(CircleShape).background(if (checked) colors.primary else accent.container),
        contentAlignment = Alignment.Center) {
        if (checked) Icon(Icons.Default.Check, null, tint = colors.onPrimary)
        else Text(initials(sender), color = accent.onContainer, maxLines = 1, style = MaterialTheme.typography.labelLarge
            .copy(fontSize = with(LocalDensity.current) { (size * 0.36f).toSp() }))
    }
}

/** A problem and, where there is one, the action that solves it. */
@Composable internal fun Problem(text: String, modifier: Modifier = Modifier, action: String? = null, perform: () -> Unit = {}) {
    Column(modifier.fillMaxWidth()) {
        HStack(Modifier.padding(top = 8.dp, bottom = if (action == null) 8.dp else 0.dp)) {
            Icon(Icons.Outlined.Warning, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.error)
            Text(text, Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
        }
        if (action != null) TextButton(onClick = perform, Modifier.padding(start = 20.dp)) { Text(action) }
    }
}

@Composable internal fun Confirm(title: String, body: String, action: String, dismiss: () -> Unit,
                                 keep: String = "Cancel", confirm: () -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) },
        text = { Text(body, Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = { TextButton(onClick = { dismiss(); confirm() }) { Text(action) } },
        dismissButton = { TextButton(onClick = dismiss) { Text(keep) } })
}

/** Asks for one line of text. */
@Composable internal fun TextPrompt(title: String, label: String, action: String, initial: String = "",
                                    dismiss: () -> Unit, extra: @Composable ColumnScope.() -> Unit = {}, confirm: (String) -> Unit) {
    var value by remember { mutableStateOf(initial) }
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            OutlinedTextField(value, { value = it.take(120) }, Modifier.fillMaxWidth(), singleLine = true, label = { Text(label) },
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences))
            extra()
        }
    }, confirmButton = {
        TextButton(enabled = value.isNotBlank(), onClick = { dismiss(); confirm(value.trim()) }) { Text(action) }
    }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } })
}

internal class Item(val text: String, val enabled: Boolean = true, val action: () -> Unit)

@Composable internal fun Overflow(items: List<Item>, label: String = "More", icon: ImageVector = Icons.Outlined.MoreVert) {
    var show by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { show = true }) { Icon(icon, label) }
        Menu(show, { show = false }, items)
    }
}
@Composable internal fun Menu(show: Boolean, dismiss: () -> Unit, items: List<Item>) {
    DropdownMenu(expanded = show, onDismissRequest = dismiss) {
        items.forEach { item ->
            DropdownMenuItem(text = { Text(item.text) }, enabled = item.enabled, onClick = { dismiss(); item.action() })
        }
    }
}

/** A row that opens something or changes one value. */
@Composable internal fun Line(title: String, modifier: Modifier = Modifier, detail: String? = null,
                              trailing: @Composable () -> Unit = {}, onClick: (() -> Unit)? = null) {
    HStack(modifier.fillMaxWidth().then(if (onClick == null) Modifier else Modifier.clickable(onClick = onClick))
        .heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        trailing()
    }
}

/** Picks one of a few values. */
@Composable internal fun <T> Choice(title: String, options: List<Pair<T, String>>, current: T?, detail: String? = null,
                                    dismiss: () -> Unit, choose: (T) -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            if (detail != null) Text(detail, Modifier.padding(bottom = 8.dp))
            options.forEach { (value, text) ->
                HStack(Modifier.fillMaxWidth().selectable(value == current, role = Role.RadioButton) { dismiss(); choose(value) }
                    .heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(value == current, onClick = null)
                    Text(text, Modifier.padding(start = 16.dp), style = MaterialTheme.typography.bodyLarge)
                }
            }
        }
    }, confirmButton = { TextButton(onClick = dismiss) { Text("Close") } })
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Sheet(title: String, dismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) {
            Text(title, Modifier.padding(horizontal = 16.dp).padding(bottom = 8.dp).semantics { heading() },
                style = MaterialTheme.typography.titleLarge)
            content()
        }
    }
}

/** Offers a few likely times, then any date and time. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun TimeSheet(title: String, options: List<TimeOption>, now: Long, dismiss: () -> Unit,
                                   clear: Pair<String, () -> Unit>? = null, note: String? = null, choose: (Long) -> Unit) {
    val clock = rememberClock()
    val start = remember { clock.at(now).plusHours(1) }
    var custom by remember { mutableStateOf(false) }
    var day by remember { mutableStateOf<Long?>(null) }
    val date = day
    if (!custom) Sheet(title, dismiss) {
        options.forEach { option ->
            Line(option.title, detail = clock.full(option.at)) { dismiss(); choose(option.at) }
        }
        Line("Pick a date and time") { custom = true }
        clear?.let { (text, action) -> Line(text) { dismiss(); action() } }
        if (note != null) Text(note, Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    } else if (date == null) {
        val today = start.toLocalDate().atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
        val state = rememberDatePickerState(initialSelectedDateMillis = today, selectableDates = object : SelectableDates {
            override fun isSelectableDate(utcTimeMillis: Long) = utcTimeMillis >= today
            override fun isSelectableYear(year: Int) = year >= start.year
        })
        DatePickerDialog(onDismissRequest = dismiss, confirmButton = {
            TextButton(enabled = state.selectedDateMillis != null, onClick = { day = state.selectedDateMillis }) { Text("Choose time") }
        }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } }) {
            DatePicker(state, Modifier.verticalScroll(rememberScrollState()))
        }
    } else {
        val state = rememberTimePickerState(start.hour, 0, DateFormat.is24HourFormat(LocalContext.current))
        TimePickerDialog(onDismissRequest = dismiss, title = { Text("Choose a time", Modifier.padding(bottom = 16.dp)) }, confirmButton = {
            TextButton(onClick = {
                dismiss()
                choose(ZonedDateTime.of(Instant.ofEpochMilli(date).atZone(ZoneOffset.UTC).toLocalDate(),
                    LocalTime.of(state.hour, state.minute), start.zone).toEpochSecond())
            }) { Text("Set time") }
        }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } }) { TimeInput(state) }
    }
}
