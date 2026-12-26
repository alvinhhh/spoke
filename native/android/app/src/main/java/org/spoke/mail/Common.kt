package org.spoke.mail

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.maxLength
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import kotlinx.coroutines.launch

/** Every screen starts its text here. The unread dot hangs in the margin before it. */
internal val Edge = 24.dp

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

internal fun Mailbox.listAccountName(id: String): String = labels[id].orEmpty()

@Composable internal fun AccountName(vm: Mailbox, id: String, modifier: Modifier = Modifier,
                                     style: TextStyle = MaterialTheme.typography.bodySmall) =
    Text(vm.listAccountName(id), modifier, LocalPalette.current.accountInk(vm.account(id)?.provider),
        style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)

/** Shows the name of a control that is only an icon when someone holds it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Hint(name: String, modifier: Modifier = Modifier, content: @Composable () -> Unit) =
    TooltipBox(TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above), { PlainTooltip { Text(name) } },
        rememberTooltipState(), modifier, content = content)

@Composable internal fun Action(icon: ImageVector, name: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) =
    Hint(name, modifier) { IconButton(onClick, enabled = enabled) { Icon(icon, name, Modifier.size(22.dp)) } }

/** A bar on the page's own surface. A line as wide as the text appears once something scrolls under it. */
@Composable internal fun Bar(scrolled: Boolean, inset: Dp = Edge, content: @Composable () -> Unit) = Column {
    content()
    HorizontalDivider(Modifier.padding(horizontal = inset), color = if (scrolled) MaterialTheme.colorScheme.outlineVariant else Color.Transparent)
}

/** The step that finishes what a screen is for. There is one at a time. */
@Composable internal fun MainButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) =
    Button(onClick, modifier, enabled, shape = MaterialTheme.shapes.small, colors = ButtonDefaults.buttonColors(MaterialTheme.colorScheme.secondary, MaterialTheme.colorScheme.onSecondary)) { Text(text) }

/** Text that takes the rest of a line. It begins where the line does, even when it runs the other way. */
@Composable internal fun RowScope.Rest(text: String, style: TextStyle, modifier: Modifier = Modifier, color: Color = Color.Unspecified, lines: Int = Int.MAX_VALUE) =
    Box(modifier.weight(1f)) { Text(text, color = color, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis) }

/** A short label takes only the space it needs. A long one leaves room for the message in this pane. */
internal fun Modifier.maxShare(share: Float) = layout { measurable, constraints ->
    val width = (constraints.maxWidth * share).toInt().coerceAtLeast(constraints.minWidth)
    val child = measurable.measure(constraints.copy(maxWidth = width))
    layout(child.width, child.height) { child.placeRelative(0, 0) }
}

@Composable internal fun Entry(vm: Mailbox, accountId: String, title: String, detail: String, modifier: Modifier = Modifier,
                               preview: String? = null, time: String = "", fullTime: String = time, unread: Boolean = false,
                               count: Int = 1, files: Boolean = false, starred: Boolean = false, dot: Boolean = true,
                               hasDraft: Boolean = false, copies: String? = null, searchPreview: AnnotatedString? = null,
                               previewLines: Int? = null, earlierMatchTime: String? = null, latestTime: Boolean = false) {
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val fontScale = LocalDensity.current.fontScale
    val account = if (vm.filter == null && vm.accounts.size > 1) vm.listAccountName(accountId) else ""
    // TalkBack can prefer a single icon description over all the text in a merged row.
    // Supply one description while keeping the original text available to accessibility services.
    val earlier = earlierMatchTime != null && searchPreview != null
    val entry = if (vm.place != Place.Mail) modifier else modifier.semantics {
        contentDescription = listOfNotNull(
            title, if (count > 1) "$count messages" else null, if (hasDraft) "Draft" else null,
            detail, if (files) "Has files" else null, if (starred) "Starred" else null,
            account.takeIf { it.isNotBlank() }, if (latestTime) "Latest message, $fullTime" else fullTime,
            preview?.takeIf { it.isNotBlank() },
            searchPreview?.let {
                if (earlier) "Search match, Earlier message, $earlierMatchTime, ${it.text}" else "Search match, ${it.text}"
            },
        ).joinToString(", ")
    }
    val gap = Arrangement.spacedBy(6.dp)
    BoxWithConstraints(entry.fillMaxWidth().heightIn(min = 56.dp).padding(vertical = 6.dp)) {
        // Use the space left in this pane after the selection box and margins.
        val stack = vm.place == Place.Mail && (fontScale >= 1.3f || maxWidth < 300.dp)
        val lines = if (stack || fontScale >= 1.5f) 2 else 1
        val subjectStyle = if (unread) type.titleSmall else type.bodyMedium
        Column {
            HStack(if (unread && dot) Modifier.unreadDot(LocalPalette.current.unread) else Modifier, gap) {
                HStack(Modifier.weight(1f).alignByBaseline(), gap) {
                    Text(title, Modifier.weight(1f, fill = false).alignByBaseline(), maxLines = lines, overflow = TextOverflow.Ellipsis,
                        style = type.titleMedium.copy(fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal))
                    if (copies != null) Text(copies, Modifier.maxShare(0.5f).alignByBaseline(), quiet,
                        style = type.labelMedium, maxLines = lines, overflow = TextOverflow.Ellipsis)
                    if (count > 1) Text("($count)", Modifier.maxShare(0.3f).alignByBaseline(), quiet,
                        style = type.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (hasDraft && !stack) Text("Draft", Modifier.maxShare(0.3f).alignByBaseline().padding(end = 4.dp),
                    MaterialTheme.colorScheme.tertiary, style = type.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (time.isNotEmpty()) Text(if (latestTime) "Latest $time" else time, Modifier.maxShare(0.4f).alignByBaseline(), quiet,
                    style = type.bodySmall.copy(fontFeatureSettings = "tnum"), maxLines = lines, overflow = TextOverflow.Ellipsis)
            }
            val snippet = @Composable {
                if (!preview.isNullOrBlank()) {
                    Text(preview, color = quiet, style = type.bodyMedium,
                        maxLines = previewLines?.coerceAtLeast(1) ?: lines, overflow = TextOverflow.Ellipsis)
                }
                if (searchPreview != null) {
                    if (earlier) Text("Earlier match · $earlierMatchTime", Modifier.padding(top = 4.dp),
                        style = type.labelMedium, color = MaterialTheme.colorScheme.onSurface)
                    Text(searchPreview, color = quiet, style = type.bodyMedium,
                        maxLines = lines + 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (stack) {
                Text(detail, style = subjectStyle, maxLines = 3, overflow = TextOverflow.Ellipsis)
                snippet()
            }
            HStack(Modifier.fillMaxWidth(), gap, Alignment.CenterVertically) {
                if (!stack) Rest(detail, subjectStyle, lines = lines)
                else if (hasDraft) Text("Draft", color = MaterialTheme.colorScheme.tertiary, style = type.labelMedium)
                if (files) Icon(Symbols.Attach, null, Modifier.size(15.dp), tint = quiet)
                if (starred) Icon(Icons.Default.Star, null, Modifier.size(16.dp), tint = LocalPalette.current.star)
                if (account.isNotBlank()) Text(account, if (stack) Modifier else Modifier.maxShare(0.28f), LocalPalette.current.accountInk(vm.account(accountId)?.provider),
                    style = type.bodySmall.copy(fontWeight = FontWeight.Medium), maxLines = if (stack) 2 else 1, overflow = TextOverflow.Ellipsis)
            }
            if (!stack) snippet()
        }
    }
}

/** Hangs in the margin, level with the line it belongs to at any text size. */
private fun Modifier.unreadDot(color: Color) = drawBehind {
    val out = 12.dp.toPx()
    drawCircle(color, 4.dp.toPx(), Offset(if (layoutDirection == LayoutDirection.Ltr) -out else size.width + out, size.height / 2))
}

/** A problem and, where there is one, the action that solves it. [other] is a second way out. */
@Composable internal fun Problem(text: String, modifier: Modifier = Modifier, action: String? = null, other: Pair<String, () -> Unit>? = null,
                                 perform: () -> Unit = {}) {
    Column(modifier.fillMaxWidth()) {
        HStack(Modifier.padding(top = 8.dp, bottom = if (action == null) 8.dp else 0.dp)) {
            Icon(Icons.Outlined.Warning, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.error)
            Text(text, Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
        }
        if (action != null) FlowRow(Modifier.padding(start = 20.dp)) {
            TextButton(onClick = perform) { Text(action) }
            if (other != null) TextButton(onClick = other.second) { Text(other.first) }
        }
    }
}

@Composable internal fun Confirm(title: String, body: String, action: String, dismiss: () -> Unit,
                                 keep: String = "Cancel", confirm: () -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) },
        text = { Text(body, Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = { TextButton(onClick = { dismiss(); confirm() }) { Text(action) } },
        dismissButton = { TextButton(onClick = dismiss) { Text(keep) } })
}

/** Asks for one line of text. [problem] says why a text is not accepted. */
@Composable internal fun TextPrompt(title: String, label: String, action: String, initial: String = "", max: Int = 120,
                                    problem: (String) -> String? = { null }, keyboard: KeyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences),
                                    dismiss: () -> Unit, extra: @Composable ColumnScope.() -> Unit = {}, confirm: (String) -> Unit) {
    val value = rememberTextFieldState(initial)
    val text = value.text.trim().toString()
    val refused = problem(text)
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            OutlinedTextField(value, Modifier.fillMaxWidth(), label = { Text(label) }, isError = refused != null,
                supportingText = refused?.let { { Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) } },
                lineLimits = TextFieldLineLimits.SingleLine, inputTransformation = InputTransformation.maxLength(max),
                keyboardOptions = keyboard)
            extra()
        }
    }, confirmButton = {
        TextButton(enabled = text.isNotEmpty() && refused == null, onClick = { dismiss(); confirm(text) }) { Text(action) }
    }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } })
}

internal class Item(val text: String, val enabled: Boolean = true, val action: () -> Unit)

@Composable internal fun Overflow(items: List<Item>, name: String = "More", icon: ImageVector = Icons.Outlined.MoreVert, enabled: Boolean = true) {
    var show by remember { mutableStateOf(false) }
    Box {
        Action(icon, name, enabled = enabled) { show = true }
        DropdownMenu(show, { show = false }) {
            items.forEach { item ->
                DropdownMenuItem(text = { Text(item.text, style = MaterialTheme.typography.bodyLarge) }, enabled = item.enabled,
                    onClick = { show = false; item.action() })
            }
        }
    }
}

/** A row that opens something or changes one value. */
@Composable internal fun Line(title: String, modifier: Modifier = Modifier, detail: String? = null, icon: ImageVector? = null, inset: Dp = Edge,
                              trailing: @Composable () -> Unit = {}, onClick: (() -> Unit)? = null) {
    HStack(modifier.fillMaxWidth().then(if (onClick == null) Modifier else Modifier.clickable(onClick = onClick))
        .heightIn(min = 56.dp).padding(horizontal = inset, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) Icon(icon, null, Modifier.padding(end = 16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        trailing()
    }
}

/** Moves a text button so that its label, not its outline, lines up with the text above it. */
internal val Flush = Modifier.offset(x = (-12).dp)
/** Holds [Cell]s so that their names, not their outlines, line up with other text. */
internal val CellInset = Modifier.fillMaxWidth().padding(horizontal = Edge - 12.dp)
/** Two short lists side by side, so both are in view without scrolling. Large text puts one below the other. */
@Composable internal fun Columns(left: @Composable ColumnScope.() -> Unit, right: @Composable ColumnScope.() -> Unit) {
    if (LocalDensity.current.fontScale >= 1.3f) Column(CellInset) { left(); right() }
    else HStack(CellInset, Arrangement.spacedBy(8.dp)) {
        listOf(left, right).forEach { side -> Column(Modifier.weight(1f).semantics { isTraversalGroup = true }, content = side) }
    }
}
/** One place to go to. */
@Composable internal fun Cell(title: String, current: Boolean = false, count: Int = 0, detail: String? = null,
                              unread: InboxCount? = null, account: Boolean = false, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    // In the mailbox picker a check identifies the account and a tint marks the folder.
    val selectedFolder = current && !account
    HStack(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).background(if (selectedFolder) colors.secondaryContainer else Color.Transparent)
        .clickable(role = Role.Button, onClick = onClick).semantics { selected = current }.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 4.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge,
                fontWeight = if (current) FontWeight.SemiBold else null,
                color = if (selectedFolder) colors.onSecondaryContainer else colors.onSurface)
            if (detail != null) Text(detail, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
        if (unread != null) UnreadCount(unread)
        if (count > 0) Text("$count", color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        if (account && current) Icon(Icons.Outlined.Check, null, Modifier.size(20.dp))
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

/** [content] receives a function that carries out a choice and then lets the sheet slide away. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Sheet(dismiss: () -> Unit, title: String? = null, content: @Composable ColumnScope.(leave: (() -> Unit) -> Unit) -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = state) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) {
            if (title != null) Text(title, Modifier.padding(horizontal = Edge).padding(bottom = 8.dp).semantics { heading() },
                style = MaterialTheme.typography.titleLarge)
            content { choice -> choice(); scope.launch { state.hide() }.invokeOnCompletion { dismiss() } }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun DayDialog(action: String, start: LocalDate, earliest: LocalDate? = null, dismiss: () -> Unit, choose: (LocalDate) -> Unit) {
    fun LocalDate.millis() = atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
    val state = rememberDatePickerState(initialSelectedDateMillis = start.millis(), selectableDates = object : SelectableDates {
        override fun isSelectableDate(utcTimeMillis: Long) = earliest == null || utcTimeMillis >= earliest.millis()
        override fun isSelectableYear(year: Int) = earliest == null || year >= earliest.year
    })
    DatePickerDialog(onDismissRequest = dismiss, confirmButton = {
        TextButton(enabled = state.selectedDateMillis != null, onClick = {
            state.selectedDateMillis?.let { choose(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate()) }
        }) { Text(action) }
    }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } }) {
        DatePicker(state, Modifier.verticalScroll(rememberScrollState()))
    }
}

/** Offers a few likely times, then any date and time. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun TimeSheet(title: String, options: List<TimeOption>, now: Long, dismiss: () -> Unit,
                                   clear: Pair<String, () -> Unit>? = null, note: String? = null, choose: (Long) -> Unit) {
    val clock = rememberClock()
    val start = remember { clock.at(now).plusHours(1) }
    var custom by remember { mutableStateOf(false) }
    var day by remember { mutableStateOf<LocalDate?>(null) }
    val date = day
    if (!custom) Sheet(dismiss, title) { leave ->
        options.forEach { option ->
            Line(option.title, detail = clock.full(option.at)) { leave { choose(option.at) } }
        }
        Line("Pick a date and time") { custom = true }
        clear?.let { (text, action) -> Line(text) { leave(action) } }
        if (note != null) Text(note, Modifier.padding(horizontal = Edge, vertical = 8.dp),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    } else if (date == null) DayDialog("Choose time", start.toLocalDate(), start.toLocalDate(), dismiss) { day = it }
    else {
        val state = rememberTimePickerState(start.hour, 0, DateFormat.is24HourFormat(LocalContext.current))
        TimePickerDialog(onDismissRequest = dismiss, title = { Text("Choose a time", Modifier.padding(bottom = 16.dp)) }, confirmButton = {
            TextButton(onClick = {
                dismiss()
                choose(ZonedDateTime.of(date, LocalTime.of(state.hour, state.minute), start.zone).toEpochSecond())
            }) { Text("Set time") }
        }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } }) { TimeInput(state) }
    }
}
