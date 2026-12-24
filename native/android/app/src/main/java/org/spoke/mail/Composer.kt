package org.spoke.mail

import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

private val snippets = listOf("Thank you.", "Could you confirm the details?", "I'll follow up.")

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Composer(vm: Mailbox, editor: Editor, messages: SnackbarHostState) {
    val draft = editor.draft
    val clock = rememberClock()
    val scroll = rememberScrollState()
    val scope = rememberCoroutineScope()
    val files = rememberLauncherForActivityResult(OpenMultipleDocuments()) { editor.attach(it) }
    var scheduling by remember { mutableStateOf(false) }
    var reminding by remember { mutableStateOf(false) }
    var inserting by remember { mutableStateOf(false) }
    var discarding by remember { mutableStateOf(false) }
    var cautions by remember { mutableStateOf<List<String>?>(null) }
    val enabled = !editor.busy
    Scaffold(Modifier.imePadding(), topBar = {
        TopAppBar(navigationIcon = {
            IconButton(enabled = enabled, onClick = { vm.closeEditor() }) { Icon(Icons.Outlined.Close, "Save and close") }
        }, title = {
            // The sending address stays in view while the message scrolls.
            Column {
                Text(if (draft.threadId == null) "New message" else "Reply", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)
                AccountName(vm, editor.account.id, text = "From ${editor.from}")
            }
        }, actions = {
            IconButton(enabled = enabled, onClick = { files.launch(arrayOf("*/*")) }) { Icon(Symbols.Attach, "Attach files") }
            Overflow(listOf(
                Item(if (draft.sendAt == null) "Send later" else "Change send time") { scheduling = true },
                Item(if (draft.remindAt == null) "Remind me if no one replies" else "Change reminder") { reminding = true },
                Item("Insert snippet") { inserting = true },
                Item("Discard draft") { if (draft.revision == 0L) vm.discardDraft() else discarding = true },
            ))
        })
    }, bottomBar = {
        ComposerActions(vm, editor) {
            val found = draft.cautions()
            if (!editor.check()) scope.launch { scroll.animateScrollTo(0) }
            else if (found.isEmpty()) vm.send() else cautions = found
        }
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.widthIn(max = ReadingWidth).fillMaxWidth()) {
                Problems(vm, editor)
                Fields(editor, enabled)
                draft.sendAt?.let { Extra("Sends ${clock.full(it)}", "Send without waiting", enabled) { editor.edit { copy(sendAt = null) } } }
                draft.remindAt?.let { Extra("Reminds you ${clock.full(it)} if no one replies", "Remove reminder", enabled) { editor.edit { copy(remindAt = null) } } }
                val context = LocalContext.current
                draft.attachments.forEachIndexed { index, file ->
                    Extra("${file.name}  ${Formatter.formatShortFileSize(context, file.bytes)}", "Remove ${file.name}", enabled) {
                        editor.edit { copy(attachments = attachments.filterIndexed { i, _ -> i != index }) }
                    }
                }
                if (editor.importing > 0) Text(if (editor.importing == 1) "Adding a file…" else "Adding ${editor.importing} files…",
                    Modifier.padding(16.dp), style = MaterialTheme.typography.bodyMedium)
                Suggestions(vm, editor, clock)
                Body(editor, enabled)
                if (editor.saved) Text("Saved on this device", Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }

    val note = "Mail leaves from this device. It can be late if the device is offline or Android delays it."
    if (scheduling) TimeSheet("Send later", laterTimes(clock.at(vm.now())), vm.now(), { scheduling = false },
        draft.sendAt?.let { "Send without waiting" to { editor.edit { copy(sendAt = null) } } }, note) { editor.edit { copy(sendAt = it) } }
    if (reminding) TimeSheet("Remind me if no one replies", reminderTimes(clock.at(draft.sendAt ?: vm.now())), vm.now(), { reminding = false },
        draft.remindAt?.let { "Remove reminder" to { editor.edit { copy(remindAt = null) } } },
        "A reply cancels the reminder after the next sync.") { editor.edit { copy(remindAt = it) } }
    if (inserting) Choice("Insert snippet", snippets.map { it to it }, null, dismiss = { inserting = false }) { text ->
        editor.edit { BodyParts(body).let { copy(body = it.with(if (it.message.isBlank()) text else "${it.message.trimEnd()}\n$text")) } }
    }
    if (discarding) Confirm("Discard this draft?", "It cannot be restored.", "Discard", { discarding = false }, "Keep editing") { vm.discardDraft() }
    cautions?.let { found ->
        Confirm("Check before sending", found.joinToString("\n"), "Send anyway", { cautions = null }, "Keep editing") { vm.send() }
    }
    if (editor.unsaved) Confirm("Draft not saved", editor.problem?.let { MailError(it).description }.orEmpty(), "Close without saving",
        { editor.unsaved = false }, "Keep editing") { vm.closeEditor(save = false) }
}

@Composable private fun Problems(vm: Mailbox, editor: Editor) {
    val edge = Modifier.padding(horizontal = 16.dp)
    val code = if (vm.conflicted(editor.draft)) "draftConflict" else editor.problem
    when (code) {
        null -> {}
        "conflict" -> {
            Problem("This draft was changed somewhere else. Keep one version.", edge, "Keep this version", editor::keepMine)
            TextButton(onClick = editor::useOther, Modifier.padding(start = 36.dp)) { Text("Open the other version") }
        }
        "draftConflict" -> Problem(MailError(code).description, edge, "Copy to a new draft", vm::copyDraft)
        else -> Problem("Not saved. ${MailError(code).description}", edge, "Try again", editor::flush)
    }
    if (editor.checked) editor.problems.forEach { Problem(it, edge.semantics { liveRegion = LiveRegionMode.Polite }) }
}

@Composable private fun Fields(editor: Editor, enabled: Boolean) {
    val draft = editor.draft
    var copies by rememberSaveable { mutableStateOf(draft.cc.isNotEmpty() || draft.bcc.isNotEmpty()) }
    val start = remember { FocusRequester() }
    var focused by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { if (!focused && draft.to.isBlank()) start.requestFocus(); focused = true }
    val address = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Next)
    Field("To", draft.to, enabled, address, Modifier.focusRequester(start), trailing = {
        if (!copies) TextButton(onClick = { copies = true }) { Text("Cc and Bcc") }
    }) { editor.edit { copy(to = it) } }
    if (copies) {
        Field("Cc", draft.cc, enabled, address) { editor.edit { copy(cc = it) } }
        Field("Bcc", draft.bcc, enabled, address) { editor.edit { copy(bcc = it) } }
    }
    Field("Subject", draft.subject, enabled, KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Next)) { editor.edit { copy(subject = it) } }
}

@Composable private fun Input(value: String, label: String, enabled: Boolean, keyboard: KeyboardOptions, height: Dp, modifier: Modifier, change: (String) -> Unit) =
    BasicTextField(value, change, modifier.semantics { contentDescription = label }, enabled,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary), keyboardOptions = keyboard, decorationBox = { text ->
            // The padding is part of the field, so touching anywhere in it starts typing.
            Box(Modifier.heightIn(min = height).padding(vertical = 12.dp), contentAlignment = Alignment.TopStart) { text() }
        })

@Composable private fun Field(label: String, value: String, enabled: Boolean, keyboard: KeyboardOptions, modifier: Modifier = Modifier,
                              trailing: @Composable () -> Unit = {}, change: (String) -> Unit) {
    HStack(Modifier.padding(start = 16.dp, end = 4.dp)) {
        Text(label, Modifier.padding(vertical = 12.dp).widthIn(min = 56.dp).padding(end = 12.dp).clearAndSetSemantics {},
            style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        // Addresses and subjects wrap so they can be checked, but never contain a line break.
        Input(value, label, enabled, keyboard, 48.dp, modifier.weight(1f)) { change(it.replace(Regex("[\\r\\n]+"), " ")) }
        trailing()
    }
    HorizontalDivider(Modifier.padding(horizontal = 16.dp))
}

@Composable private fun Body(editor: Editor, enabled: Boolean) {
    val focus = remember { FocusRequester() }
    var focused by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { if (!focused && editor.draft.to.isNotBlank()) focus.requestFocus(); focused = true }
    Input(editor.draft.body, "Message", enabled, KeyboardOptions(KeyboardCapitalization.Sentences), 200.dp,
        Modifier.fillMaxWidth().padding(horizontal = 16.dp).focusRequester(focus)) { editor.edit { copy(body = it) } }
}

/** Something added to the message, with a way to take it off again. */
@Composable private fun Extra(text: String, remove: String, enabled: Boolean, onRemove: () -> Unit) {
    HStack(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        IconButton(enabled = enabled, onClick = onRemove) { Icon(Icons.Outlined.Close, remove) }
    }
    HorizontalDivider(Modifier.padding(horizontal = 16.dp))
}

/** One filled button at a time: whatever moves this message forward. */
@Composable private fun ComposerActions(vm: Mailbox, editor: Editor, send: () -> Unit) {
    var allow by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val account = editor.account
    fun suggest() { focus.clearFocus(); editor.suggest() }
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        FlowRow(Modifier.navigationBarsPadding().fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
            when (editor.assist) {
                Assist.Closed -> {
                    if (editor.draft.threadId == null) Spacer(Modifier)
                    else TextButton(enabled = !editor.busy, onClick = {
                        if (account.id in vm.assisted) editor.ask() else allow = true
                    }) { Text("Suggest reply") }
                    Button(enabled = !editor.busy, onClick = send) {
                        Text(if (vm.sample) "Simulate send" else if (editor.draft.sendAt != null) "Schedule" else "Send")
                    }
                }
                Assist.Asking -> {
                    TextButton(onClick = editor::dismiss) { Text("Cancel") }
                    Button(onClick = ::suggest) { Text("Suggest") }
                }
                Assist.Writing -> {
                    Text("Writing a suggestion…", style = MaterialTheme.typography.bodyMedium)
                    TextButton(onClick = editor::ask) { Text("Stop") }
                }
                Assist.Reviewing -> {
                    TextButton(enabled = !editor.busy, onClick = editor::dismiss) { Text("Dismiss") }
                    if (editor.review?.stale == null) Button(enabled = !editor.busy && editor.review?.text?.isNotBlank() == true,
                        onClick = editor::accept) { Text("Use reply") }
                    else Button(onClick = editor::ask) { Text("Ask again") }
                }
            }
        }
    }
    if (allow) AllowSuggestions(vm, account, { allow = false }) { editor.ask() }
}

@Composable private fun Suggestions(vm: Mailbox, editor: Editor, clock: Clock) {
    val focus = LocalFocusManager.current
    val review = editor.review
    if (editor.assist != Assist.Asking && review == null) return
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 16.dp)) {
        if (review != null) ReviewView(editor, review, clock, vm.now())
        else {
            OutlinedTextField(editor.instruction, { editor.instruction = it }, Modifier.fillMaxWidth(), label = { Text("What should the reply say?") },
                supportingText = { Text("Optional") }, maxLines = 4, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences))
            if (BodyParts(editor.draft.body).message.isNotBlank()) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("Shorten" to "shorten", "Expand" to "expand", "More formal" to "formal").forEach { (name, instruction) ->
                    SuggestionChip(onClick = { focus.clearFocus(); editor.suggest(instruction) }, label = { Text(name) })
                }
            }
            editor.assistProblem?.let { Problem(it) }
        }
    }
    HorizontalDivider(Modifier.padding(horizontal = 16.dp))
}

@Composable private fun ReviewView(editor: Editor, review: Review, clock: Clock, now: Long) {
    var compare by remember(review) { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    val own = review.basis.body.isNotBlank()
    OutlinedTextField(review.text, { review.text = it }, Modifier.fillMaxWidth(), enabled = review.stale == null && !editor.busy,
        label = { Text("Suggested reply") }, supportingText = {
            Text(if (own) "Replaces your text. Your signature stays." else "Edit it here, or after you use it.")
        }, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences))
    review.stale?.let { Problem("$it Ask again for a new one.", Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
    val missing = remember(review.text) { review.unsupported }
    if (missing.isNotEmpty()) Problem("Not found in this thread: ${missing.joinToString()}. Check before sending.")
    Sources(review.sources, clock, now)
    if (own) {
        TextButton(onClick = { compare = !compare }) { Text(if (compare) "Hide changes" else "Show changes") }
        if (compare) {
            val parts = remember(review.text) { changes(review.basis.body, review.text) }
            Text(buildAnnotatedString {
                parts.forEach { part ->
                    when (part.edit) {
                        Edit.Same -> append(part.text)
                        Edit.Removed -> withStyle(SpanStyle(colors.onSurfaceVariant, textDecoration = TextDecoration.LineThrough)) { append(part.text) }
                        Edit.Added -> withStyle(SpanStyle(colors.onPrimaryContainer, fontWeight = FontWeight.SemiBold, background = colors.primaryContainer)) { append(part.text) }
                    }
                }
            }, Modifier.semantics {
                contentDescription = parts.filter { it.edit != Edit.Same }.joinToString(". ") { "${it.edit.name}: ${it.text.trim()}" }.ifEmpty { "No changes" }
            }, style = MaterialTheme.typography.bodyLarge)
        }
    }
}
