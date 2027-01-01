package org.spoke.mail

import android.view.KeyEvent
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

@Composable internal fun MailCommandDialog(session: CommandSession, dismiss: () -> Unit, perform: (MailCommand) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    var index by remember(session) { mutableIntStateOf(0) }
    // Edits and Enter can arrive in the same frame.
    val matches by remember(session) { derivedStateOf { session.commands.matchingCommands(query, session.reading) } }
    val selection = session.selection
    val focus = remember { FocusRequester() }
    var finished by remember { mutableStateOf(false) }

    fun finish(command: MailCommand? = null) {
        if (finished) return
        finished = true
        if (command == null) dismiss() else perform(command)
    }
    fun submit() { matches.getOrNull(index)?.let { finish(it) } }
    fun edit(text: String) {
        query = text
        index = 0
    }
    fun move(delta: Int) {
        if (matches.isNotEmpty()) index = Math.floorMod(index + delta, matches.size)
        focus.requestFocus()
    }

    Dialog(onDismissRequest = { finish() }, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        val colors = MaterialTheme.colorScheme
        // Keep the search field still when the result list shrinks.
        Box(Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = 16.dp, vertical = 8.dp)
            .widthIn(max = 520.dp).fillMaxWidth().heightIn(max = 420.dp).fillMaxHeight()) {
            Spacer(Modifier.matchParentSize().pointerInput(Unit) { detectTapGestures { finish() } })
            Surface(Modifier.fillMaxWidth()
                .semantics { paneTitle = "Commands" }
                .onPreviewKeyEvent {
                    val key = it.nativeKeyEvent
                    when (key.keyCode) {
                        KeyEvent.KEYCODE_ESCAPE -> key.consumePress { finish() }
                        KeyEvent.KEYCODE_DPAD_UP -> key.hasNoModifiers() && key.consumePress { move(-1) }
                        KeyEvent.KEYCODE_DPAD_DOWN -> key.hasNoModifiers() && key.consumePress { move(1) }
                        else -> false
                    }
                }, shape = MaterialTheme.shapes.large) {
                BoxWithConstraints {
                    val scroll = rememberScrollState()
                    // Keep the same scroll container while filtering, even when the context disappears.
                    val type = MaterialTheme.typography
                    val stacked = maxWidth < 440.dp || LocalDensity.current.fontScale > 1.2f
                    val compact = with(LocalDensity.current) {
                        val line = type.bodyLarge.lineHeight.toDp()
                        val lines = if (stacked) 2 else 1
                        val context = if (selection == null) 0.dp else type.bodyMedium.lineHeight.toDp() * lines + 8.dp
                        val searchAndRow = maxOf(52.dp, line) + maxOf(48.dp, line + 16.dp)
                        maxHeight < searchAndRow + context + 20.dp
                    }
                    Column(if (compact) Modifier.verticalScroll(scroll) else Modifier) {
                        CommandSearch(query, matches.getOrNull(index), focus, ::edit, ::submit) { finish() }
                        if (selection != null && matches.any { it.actsOnConversation }) CommandContext(selection, stacked)
                        HorizontalDivider()
                        val results = if (compact) Modifier else Modifier.weight(1f, fill = false).verticalScroll(scroll)
                        Column(results.padding(vertical = 4.dp)) {
                            if (matches.isEmpty()) Text("No matching commands",
                                Modifier.fillMaxWidth().padding(16.dp).semantics { liveRegion = LiveRegionMode.Polite },
                                color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                            matches.forEachIndexed { position, command ->
                                key(command) {
                                    val reveal = remember { BringIntoViewRequester() }
                                    val current = position == index
                                    if (current) LaunchedEffect(query, scroll.viewportSize) { reveal.bringIntoView() }
                                    CommandRow(command, current, Modifier.bringIntoViewRequester(reveal)
                                        .onFocusChanged { if (it.isFocused) index = position }) { finish(command) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun CommandContext(selection: CommandSelection, stacked: Boolean) {
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    val style = MaterialTheme.typography.bodyMedium
    val context = Modifier.fillMaxWidth().padding(start = 50.dp, end = 16.dp, bottom = 8.dp)
        .semantics(mergeDescendants = true) { contentDescription = "Selected: ${selection.mailbox} · ${selection.conversation}" }
    if (stacked) Column(context) {
        Text(selection.mailbox, color = color, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(selection.conversation, color = color, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
    } else HStack(context) {
        Text(selection.mailbox, Modifier.maxShare(0.55f), color, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(" · ", color = color, style = style, maxLines = 1)
        Rest(selection.conversation, style, color = color, lines = 1)
    }
}

private inline fun KeyEvent.consumePress(action: () -> Unit): Boolean {
    if (this.action == KeyEvent.ACTION_DOWN && repeatCount == 0 && !isCanceled) action()
    return true
}

@Composable private fun CommandSearch(query: String, active: MailCommand?, focus: FocusRequester,
                                      edit: (String) -> Unit, submit: () -> Unit, dismiss: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodyLarge
    LaunchedEffect(Unit) { focus.requestFocus() }
    HStack(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp).heightIn(min = 52.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Outlined.Search, null, Modifier.size(22.dp), tint = colors.onSurfaceVariant)
        BasicTextField(query, edit, Modifier.weight(1f).padding(horizontal = 12.dp)
            .focusRequester(focus).semantics {
                contentDescription = "Search commands"
                stateDescription = active?.title ?: "No matching commands"
            }.onPreviewKeyEvent {
                val key = it.nativeKeyEvent
                when (key.keyCode) {
                    KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER ->
                        key.consumePress { if (key.hasNoModifiers()) submit() }
                    else -> false
                }
            },
            textStyle = style.copy(color = colors.onSurface), cursorBrush = SolidColor(colors.primary),
            singleLine = true, keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions { submit() }) { text ->
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) {
                if (query.isEmpty()) Text("Search commands", Modifier.clearAndSetSemantics {}, colors.onSurfaceVariant,
                    style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
                text()
            }
        }
        if (query.isEmpty()) Action(Icons.Outlined.Close, "Close commands", onClick = dismiss)
        else Action(Icons.Outlined.Close, "Clear search") { edit(""); focus.requestFocus() }
    }
}

@Composable private fun CommandRow(command: MailCommand, current: Boolean, modifier: Modifier, run: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val interactions = remember { MutableInteractionSource() }
    HStack(modifier.fillMaxWidth().background(if (current) colors.secondaryContainer else Color.Transparent)
        .rowHover(interactions).clickable(interactionSource = interactions, indication = LocalIndication.current,
            role = Role.Button, onClick = run).semantics { selected = current }
        .heightIn(min = 48.dp).padding(horizontal = 16.dp, vertical = 8.dp),
        Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Text(command.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge,
            color = if (current) colors.onSecondaryContainer else colors.onSurface,
            fontWeight = if (current) FontWeight.SemiBold else null)
        if (command.shortcut.isNotBlank()) Text(command.shortcut, Modifier.maxShare(0.4f),
            color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelMedium)
    }
}
