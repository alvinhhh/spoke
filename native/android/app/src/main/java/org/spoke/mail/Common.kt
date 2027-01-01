package org.spoke.mail

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import kotlinx.coroutines.launch

/** Standard text inset for detail screens and sheets. */
internal val Edge = 24.dp

/** Reuses the control's hover interactions without recomposing its row content. */
@Composable internal fun Modifier.rowHover(interactions: MutableInteractionSource): Modifier {
    val hovered = interactions.collectIsHoveredAsState()
    val wash = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.04f)
    return drawBehind { if (hovered.value) drawRect(wash) }
}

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
                               count: Int = 1, files: Boolean = false, starred: Boolean = false,
                               hasDraft: Boolean = false, copies: String? = null, searchPreview: AnnotatedString? = null,
                               previewLines: Int? = null, earlierMatchTime: String? = null, latestTime: Boolean = false,
                               queuedReply: Boolean = false, related: Boolean = false) {
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val fontScale = LocalDensity.current.fontScale
    val accountName = vm.listAccountName(accountId)
    val account = when {
        vm.filter != null || vm.accounts.size < 2 || accountName.isBlank() -> ""
        vm.place == Place.Drafts -> "From $accountName"
        else -> accountName
    }
    val accountDescription = listOfNotNull(accountName.takeIf { it.isNotBlank() },
        vm.account(accountId)?.email?.takeIf { it.isNotBlank() && it != accountName }).joinToString(", ").ifBlank { accountId }
    // TalkBack can prefer a single icon description over all the text in a merged row.
    // Supply one description while keeping the original text available to accessibility services.
    val earlier = earlierMatchTime != null && searchPreview != null
    val entry = if (vm.place != Place.Mail) modifier else modifier.semantics {
        contentDescription = listOfNotNull(
            title, if (count > 1) "$count messages" else null, if (hasDraft) "Draft" else null,
            if (queuedReply) "Reply in Outbox" else null,
            if (related) "Related" else null, detail, if (files) "Has files" else null, if (starred) "Starred" else null,
            accountDescription, if (latestTime) "Latest message, $fullTime" else fullTime,
            preview?.takeIf { it.isNotBlank() },
            searchPreview?.let {
                if (earlier) "Search match, Earlier message, $earlierMatchTime, ${it.text}" else "Search match, ${it.text}"
            },
        ).joinToString(", ")
    }
    val gap = Arrangement.spacedBy(6.dp)
    val mail = vm.place == Place.Mail
    val height = if (!mail) 56.dp else if (previewLines == 0) 64.dp else 84.dp
    BoxWithConstraints(entry.fillMaxWidth().heightIn(min = height).padding(vertical = if (mail) 10.dp else 6.dp),
        contentAlignment = Alignment.CenterStart) {
        // Measure the text column after reserving the sender initial or checkbox.
        val stack = mail && (fontScale >= 1.3f || maxWidth < 256.dp * fontScale || '@' in account)
        val copiesBelow = copies != null && (fontScale >= 1.3f || maxWidth < 300.dp * fontScale)
        val lines = if (stack || copiesBelow || fontScale >= 1.5f) 2 else 1
        // At large type the time can force only the bold, unread sender onto a second
        // line. Give the name the full width so reading a message keeps its place.
        val timeBelow = mail && fontScale >= 1.5f && time.isNotEmpty()
        val timeText = if (latestTime) "Latest $time" else time
        val timeStyle = type.bodySmall.copy(fontFeatureSettings = "tnum", fontWeight = if (unread) FontWeight.Medium else FontWeight.Normal)
        val senderStyle = type.titleMedium.copy(lineHeight = if (mail) 22.sp else type.titleMedium.lineHeight,
            fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal)
        val subjectStyle = if (mail) type.bodyMedium.copy(fontSize = 15.sp, lineHeight = 21.sp,
            fontWeight = if (unread) FontWeight.Medium else FontWeight.Normal) else type.bodyMedium
        val accountBySender = mail && !stack && account.isNotBlank()
        val ink = LocalPalette.current.accountInk(vm.account(accountId)?.provider)
        val accountStyle = type.labelMedium
        // Shared domains use the full address. Two addresses can look identical in the
        // fraction of a line left beside a draft subject or a scheduled send time.
        val accountBelow = !mail && account.isNotBlank() && ('@' in account || fontScale >= 1.3f)
        val queued = @Composable { Icon(Symbols.Snooze, null, Modifier.size(15.dp), tint = quiet) }
        Column {
            HStack(horizontalArrangement = gap) {
                HStack(Modifier.weight(1f).alignByBaseline(), gap) {
                    Text(title, Modifier.weight(1f, fill = false).alignByBaseline(), maxLines = lines, overflow = TextOverflow.Ellipsis,
                        style = senderStyle)
                    if (copies != null && !copiesBelow) Text(copies, Modifier.maxShare(0.5f).alignByBaseline(), quiet,
                        style = type.labelMedium, maxLines = lines, overflow = TextOverflow.Ellipsis)
                    if (count > 1) Text("($count)", Modifier.maxShare(0.3f).alignByBaseline(), quiet,
                        style = type.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    // The last line of a stacked row can be empty. An icon there would make the row taller.
                    if (queuedReply && stack) Box(Modifier.align(Alignment.CenterVertically)) { queued() }
                    if (accountBySender) {
                        Text("·", Modifier.alignByBaseline().clearAndSetSemantics {}, quiet, style = accountStyle)
                        Text(account, Modifier.maxShare(0.44f).alignByBaseline(), ink,
                            style = accountStyle, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                if (!timeBelow && !copiesBelow && time.isNotEmpty()) Text(timeText, Modifier.maxShare(0.4f).alignByBaseline(), quiet,
                    style = timeStyle, maxLines = lines, overflow = TextOverflow.Ellipsis)
            }
            if (copiesBelow) {
                FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp, Alignment.Start),
                    itemVerticalAlignment = Alignment.CenterVertically) {
                    Text(copies, color = quiet, style = type.labelMedium)
                    if (!timeBelow && time.isNotEmpty()) Text(timeText, color = quiet, style = timeStyle)
                }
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
            val status = @Composable {
                if (queuedReply && !stack) queued()
                if (files) Icon(Symbols.Attach, null, Modifier.size(15.dp), tint = quiet)
                if (starred) Icon(Icons.Default.Star, null, Modifier.size(16.dp), tint = LocalPalette.current.star)
                if (hasDraft) Text("Draft", color = MaterialTheme.colorScheme.primary, style = type.labelMedium, fontWeight = FontWeight.SemiBold)
                if (!accountBySender && !accountBelow && account.isNotBlank()) Text(account,
                    if (stack) Modifier else Modifier.maxShare(if (vm.place == Place.Drafts) 0.42f else 0.28f), ink,
                    style = accountStyle, maxLines = if (stack) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis)
            }
            if (timeBelow) {
                FlowRow(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
                    HStack(horizontalArrangement = gap, verticalAlignment = Alignment.CenterVertically) { status() }
                    Text(timeText, Modifier.padding(start = 6.dp), quiet, style = timeStyle)
                }
            } else HStack(Modifier.fillMaxWidth(), gap, Alignment.CenterVertically) {
                // A send time must stay whole beside the account, even in a narrow window.
                if (!stack) Rest(detail, subjectStyle, lines = if (vm.place == Place.Outbox) Int.MAX_VALUE else lines)
                status()
            }
            if (!stack) snippet()
            if (accountBelow) Text(account, color = ink, style = accountStyle)
        }
    }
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
                                 keep: String = "Cancel", confirm: () -> Unit) =
    Confirm(title, body, action, dismiss, keep, actionDetail = null, confirm = confirm)

@Composable internal fun Confirm(title: String, body: String, action: String, dismiss: () -> Unit,
                                 keep: String = "Cancel", actionDetail: String?, confirm: () -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) },
        text = {
            val scroll = Modifier.verticalScroll(rememberScrollState())
            if (actionDetail == null) Text(body, scroll)
            else Column(scroll, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                // Announce the target once, on the action, even when focus goes straight to it.
                Text(actionDetail, Modifier.semantics { hideFromAccessibility() }, style = MaterialTheme.typography.titleSmall)
                Text(body)
            }
        },
        confirmButton = {
            val target = if (actionDetail == null) Modifier else Modifier.semantics { stateDescription = actionDetail }
            TextButton(onClick = { dismiss(); confirm() }, modifier = target) { Text(action) }
        },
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

@Composable internal fun Overflow(items: List<Item>, name: String = "More", icon: ImageVector = Icons.Outlined.MoreVert, enabled: Boolean = true,
                                  opened: () -> Unit = {}) {
    var show by remember { mutableStateOf(false) }
    Box {
        Action(icon, name, enabled = enabled) { opened(); show = true }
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
            Text(title, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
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
                              unread: InboxCount? = null, account: Boolean = false,
                              status: @Composable () -> Unit = {}, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val interactions = remember { MutableInteractionSource() }
    HStack(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).background(if (current) colors.secondaryContainer else Color.Transparent)
        .rowHover(interactions).clickable(interactionSource = interactions, indication = LocalIndication.current,
            role = Role.Button, onClick = onClick).semantics { selected = current }.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 4.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge,
                fontWeight = if (current) FontWeight.SemiBold else null,
                color = if (current) colors.onSecondaryContainer else colors.onSurface)
            if (detail != null) Text(detail, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            status()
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
    // A message scheduled on another device can be outside the calendar's range.
    val selected = start.takeIf { it.year in DatePickerDefaults.YearRange }
    val state = rememberDatePickerState(initialSelectedDateMillis = selected?.millis(), selectableDates = object : SelectableDates {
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

/**
 * Offers a few likely times, then any date and time. [summary] appears above the choices.
 * [earliest] is read when a picked time is set, and refuses one before it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun TimeSheet(title: String, options: List<TimeOption>, now: Long, dismiss: () -> Unit,
                                   clear: Pair<String, () -> Unit>? = null, note: String? = null, current: Long? = null,
                                   summary: List<String> = emptyList(), earliest: (() -> Long)? = null, choose: (Long) -> Unit) {
    val clock = rememberClock()
    val soonest = remember { clock.at(now).plusHours(1) }
    // Changing a time starts from the one that is already set, however near it is.
    val existing = remember { current?.let(clock::mailDate)?.takeIf { it.toEpochSecond() > now } }
    val start = existing ?: soonest
    var custom by remember { mutableStateOf(false) }
    var day by remember { mutableStateOf<LocalDate?>(null) }
    val date = day
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    if (!custom) Sheet(dismiss, title) { leave ->
        for (line in summary) Text(line, Modifier.padding(horizontal = Edge).padding(bottom = 8.dp),
            style = MaterialTheme.typography.bodyMedium, color = quiet)
        options.forEach { option ->
            Line(option.title, detail = clock.full(option.at)) { leave { choose(option.at) } }
        }
        Line("Pick a date and time") { custom = true }
        clear?.let { (text, action) -> Line(text) { leave(action) } }
        if (note != null) Text(note, Modifier.padding(horizontal = Edge, vertical = 8.dp),
            style = MaterialTheme.typography.bodyMedium, color = quiet)
    } else if (date == null) {
        // The hour-ahead suggestion may already be tomorrow.
        val first = clock.at(now).toLocalDate()
        DayDialog("Choose time", start.toLocalDate(), first, dismiss) { day = it }
    } else {
        val state = rememberTimePickerState(start.hour, if (existing == null) 0 else start.minute, DateFormat.is24HourFormat(LocalContext.current))
        val picked = pickedTime(date, LocalTime.of(state.hour, state.minute), start.zone, existing?.toEpochSecond())
        var late by remember(date, state.hour, state.minute) { mutableStateOf(false) }
        val problem = when {
            picked == null -> "A clock change skips or repeats this time. Choose another time."
            late -> "Choose a future time."
            else -> null
        }
        TimePickerDialog(onDismissRequest = dismiss, title = { Text("Choose a time", Modifier.padding(bottom = 16.dp)) }, confirmButton = {
            TextButton(enabled = picked != null, onClick = {
                // Keeping the time that is set is never too late. It changes nothing.
                if (picked == null || (earliest != null && picked != existing?.toEpochSecond() && picked < earliest())) late = true
                else { dismiss(); choose(picked) }
            }) { Text("Set time") }
        }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } }) {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                TimeInput(state)
                if (problem != null) Text(problem, Modifier.padding(top = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
            }
        }
    }
}
