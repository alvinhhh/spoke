package org.spoke.mail

import android.text.format.Formatter
import android.view.KeyEvent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.text.modifiers.TextAutoSizeLayoutScope
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

private fun bodyValue(body: String) = TextFieldValue(body, TextRange(BodyParts.messageEnd(body)))

/** The signature and forwarded mail remain editable in the same field, at their original offsets. */
internal fun bodyStyle(quiet: Color?, marks: WordMarks? = null, emphasis: SpanStyle = SpanStyle()) = VisualTransformation { input ->
    val start = if (quiet != null) BodyParts.messageEnd(input.text) else input.length
    // The IME may have advanced past the version on which the marks were computed.
    val active = marks?.takeIf { it.text.length == start && input.text.startsWith(it.text) }
    val display = if (start == input.length && active?.ranges.isNullOrEmpty()) input else buildAnnotatedString {
        append(input)
        if (quiet != null && start < input.length) addStyle(SpanStyle(color = quiet), start, input.length)
        active?.ranges?.forEach { addStyle(emphasis, it.first, it.last + 1) }
    }
    TransformedText(display, OffsetMapping.Identity)
}

@Composable private fun markedText(quiet: Color?, marks: WordMarks?): VisualTransformation {
    val colors = MaterialTheme.colorScheme
    return remember(quiet, marks, colors) {
        bodyStyle(quiet, marks, SpanStyle(colors.onSecondaryContainer, fontWeight = FontWeight.Bold, background = colors.secondaryContainer))
    }
}

/** Never use a keyboard completion with the revision that preceded it. */
internal fun TextFieldValue.matchesDraft(shown: Draft, current: Draft): Boolean =
    current === shown && composition == null && text == current.body

/** Only the current draft knows its recipients. Don't expose blind copies or guess at an incomplete list. */
internal fun Draft.recipientLabel(): String {
    val check = "Check recipients"
    if (bcc.isNotBlank()) return check
    // The shared splitter discards empty entries, including an address still being typed.
    for (line in listOf(to, cc)) {
        when (line.trimEnd().lastOrNull()) {
            ',', ';' -> return check
        }
    }
    val direct = recipients(to)
    if (direct.isEmpty()) return check
    val addresses = direct + recipients(cc)
    val seen = mutableSetOf<String>()
    for (entry in addresses) {
        if (!validRecipient(entry)) return check
        val address = entry.substringAfter('<').removeSuffix(">").trim().lowercase()
        if (!seen.add(address)) return check
    }
    return if (seen.size == 1) "1 recipient" else "${seen.size} recipients"
}

internal data class SendCautions(
    val messages: List<String>, val earlier: EarlierSend?, val revision: Long,
    val owner: Editor?, private val missing: Boolean,
    val andDone: Boolean = false, val separate: SeparateSend? = null, val group: GroupSend? = null,
) {
    fun matches(editor: Editor?, revision: Long, andDone: Boolean, separate: SeparateSend?) =
        owner === editor && this.revision == revision && this.andDone == andDone &&
            this.separate == separate && (if (separate == null) group == editor?.groupSend else editor != null && group == null)

    fun acknowledgesMissing(editor: Editor, andDone: Boolean = false, separate: SeparateSend? = null) =
        missing && matches(editor, editor.draft.revision, andDone, separate)
}

/** Provider state can change without an edit. Two different sends can also display the same minute. */
internal fun Mailbox.sendCautions(draft: Draft, clock: Clock, confirmed: SendCautions? = null,
                                  missingAtQueue: Boolean = false, andDone: Boolean = false,
                                  separate: SeparateSend? = null): SendCautions? {
    val prior = earlier(draft)
    val missing = missingAtQueue || trouble(draft.accountId, draft.id) == "missing"
    val messages = draft.cautions() + listOfNotNull(prior?.let {
        "${if (it.unchanged) "This message" else "An earlier version"} was already sent ${clock.full(it.sentAt)}."
    }, if (missing) "The provider’s draft is missing. This message may already have been sent from another device." else null)
    val owner = editor?.takeIf { it.draft === draft }
    val group = if (separate == null) owner?.groupSend else null
    if (messages.isEmpty() && separate == null && group == null) return null
    if (confirmed != null && confirmed.matches(owner, draft.revision, andDone, separate) &&
        (prior == null || prior == confirmed.earlier) && confirmed.messages.containsAll(messages)) return null
    return SendCautions(messages, prior, draft.revision, owner, missing, andDone, separate, group)
}

internal fun insertSnippet(value: TextFieldValue, snippet: String): TextFieldValue {
    val start = value.selection.min
    val text = value.text.replaceRange(start, value.selection.max, snippet)
    return TextFieldValue(text, TextRange(start + snippet.length))
}

@Composable internal fun Composer(vm: Mailbox, editor: Editor, messages: SnackbarHostState, modifier: Modifier = Modifier) =
    ComposerSelection {
        BoxWithConstraints(modifier, propagateMinConstraints = true) {
            ComposerPage(vm, editor, messages, maxWidth)
        }
    }

@Composable private fun ComposerSelection(content: @Composable () -> Unit) {
    val accent = LocalPalette.current.unread
    val selection = remember(accent) { TextSelectionColors(accent, accent.copy(alpha = 0.24f)) }
    CompositionLocalProvider(LocalTextSelectionColors provides selection, content = content)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun ComposerPage(vm: Mailbox, editor: Editor, messages: SnackbarHostState, width: Dp) {
    val draft = editor.draft
    val clock = rememberClock()
    val scroll = rememberScrollState()
    val scope = rememberCoroutineScope()
    val files = rememberLauncherForActivityResult(OpenMultipleDocuments()) { editor.attach(it) }
    var scheduling by remember { mutableStateOf(false) }
    var reminding by remember { mutableStateOf(false) }
    var inserting by remember(editor) { mutableStateOf(false) }
    var reading by remember(editor, draft.key, draft.id, draft.revision) { mutableStateOf<ReplyView?>(null) }
    // Both views use one validated parent. Opening the conversation must
    // not issue another parent read or guess which message the reply answers.
    val version = editor.replyVersion
    var reference by remember(editor, draft.key, draft.id, version) { mutableStateOf<ReplyReference?>(null) }
    LaunchedEffect(editor, draft.key, draft.id, version) {
        if (draft.key != null && vm.editor === editor) {
            val result = editor.replyReference(version)
            if (vm.editor === editor && version == editor.replyVersion) reference = result
        }
    }
    // The encrypted draft owns the text. Keep only this editor's selection and IME session in memory.
    var input by remember(editor) { mutableStateOf(bodyValue(draft.body)) }
    val body = if (input.text == draft.body) input else bodyValue(draft.body)
    SideEffect { if (input.text != draft.body) input = body }
    fun update(value: TextFieldValue) {
        if (editor.busy) return
        if (value.text != editor.draft.body) editor.edit { copy(body = value.text) }
        input = value
    }
    val focus = LocalFocusManager.current
    var settling by remember(editor) { mutableStateOf(false) }
    fun withSettledText(action: () -> Unit) {
        if (settling || vm.editor !== editor || editor.busy) return
        fun applyIfCurrent() {
            if (vm.editor !== editor || editor.busy) return
            if (input.matchesDraft(draft, editor.draft)) action()
            else scope.launch { messages.showSnackbar("Draft changed. Review the text and try again.") }
        }
        if (input.composition == null) {
            applyIfCurrent()
            return
        }
        // Accept the displayed word and leave its IME session. An edit arriving
        // on focus loss invalidates this tap instead of changing what goes out.
        settling = true
        input = input.copy(composition = null)
        focus.clearFocus()
        scope.launch {
            withFrameNanos { }
            settling = false
            applyIfCurrent()
        }
    }
    var discarding by remember(editor, draft.revision) { mutableStateOf(false) }
    fun send(confirmed: SendCautions? = null, andDone: Boolean = false, separate: SeparateSend? = null) {
        editor.pendingSendReview = null
        if (andDone && !editor.canSendAndDone) return
        if (separate != null && (andDone || separate != editor.separateSend)) {
            vm.notice = Notice("The message or delivery options changed. Review them before sending.")
            return
        }
        if (!editor.check()) {
            scope.launch { scroll.animateScrollTo(0) }
            return
        }
        // Keep the typed addresses intact if the user backs out of review.
        val found = vm.sendCautions(draft, clock, confirmed, andDone = andDone, separate = separate)
        if (found != null) { editor.pendingSendReview = found; return }
        val missingReviewed = confirmed?.acknowledgesMissing(editor, andDone, separate) == true
        vm.send(editor, draft.revision, confirmed, andDone = andDone, separate = separate, onGroupRequired = { rejected ->
            editor.pendingSendReview = vm.sendCautions(rejected, clock, missingAtQueue = missingReviewed, andDone = andDone)
        }) missing@{ rejected ->
            // The queue rejection is authoritative even if the overview refresh failed.
            editor.pendingSendReview = vm.sendCautions(rejected, clock, missingAtQueue = true, andDone = andDone,
                separate = separate?.let { editor.separateSend ?: return@missing })
        }
    }
    val enabled = !editor.busy
    val mailbox = vm.listAccountName(editor.account.id).takeIf { vm.accounts.size > 1 && it.isNotBlank() && '@' !in it }
    val status = if (editor.saved && editor.from.isNotEmpty() && vm.trouble(draft.accountId, draft.id) == null) "Draft saved" else ""
    // Two lines of the largest text don't fit in the bar.
    val statusInBar = LocalDensity.current.fontScale <= 1.5f
    // Give the address the full line when it would compete with both To and Cc/Bcc.
    val column = valueColumn()?.takeIf { width - WindowInsets.navigationBars.asPaddingValues().horizontal() >= 360.dp }
    var senderEnd by remember(editor) { mutableIntStateOf(Int.MAX_VALUE) }
    val senderAway by remember(editor) { derivedStateOf { scroll.value >= senderEnd } }
    var recipientsEnd by remember(editor) { mutableIntStateOf(Int.MAX_VALUE) }
    val recipientsAway by remember(editor) { derivedStateOf { scroll.value >= recipientsEnd } }
    val compactReview = editor.startAtRecipients && column == null
    val hint = if (recipientsAway || compactReview) remember(draft.to, draft.cc, draft.bcc.isNotBlank()) {
        draft.recipientLabel()
    } else null
    val recipientLabel = hint.takeIf { recipientsAway }
    fun showRecipients() {
        if (vm.editor === editor && recipientsAway) scope.launch { scroll.animateScrollTo(senderEnd) }
    }
    if (inserting) {
        Snippets(editor.engine, draft.accountId, Modifier, { inserting = false }) { text ->
            if (vm.editor === editor && body.matchesDraft(draft, editor.draft)) update(insertSnippet(body, text))
        }
        return
    }
    val suggestion = if (draft.threadId == null) "Suggest text" else "Suggest reply"
    val delivery = if (draft.sendAt != null) "Schedule" else "Send"
    val later = if (editor.recoveryPending) null else draft.sendAt?.let { clock.sent(it, vm.minute) } ?: "Send later"
    val separate = editor.separateSend
    val alternate = when {
        editor.canSendAndDone && !editor.recoveryPending -> "$delivery & Done"
        separate != null -> "$delivery separately (${separate.recipients.size})"
        else -> null
    }
    val showDelivery = editor.assist == Assist.Closed && editor.pairedWriter == null &&
        editor.writer == null && editor.deviceWriter == null
    val layout = if (showDelivery) measureComposerActions(width, suggestion, delivery, later, alternate) else null
    @Composable fun Attach() {
        Action(Symbols.Attach, "Attach files", enabled = enabled) { files.launch(arrayOf("*/*")) }
    }
    val toFocus = remember(editor) { FocusRequester() }
    val bodyFocus = remember(editor) { FocusRequester() }
    var focused by rememberSaveable { mutableStateOf(false) }
    var copyFocus by remember(editor) { mutableStateOf<CopyField?>(null) }
    Scaffold(Modifier.imePadding().onPreviewKeyEvent { event ->
        val key = event.nativeKeyEvent
        if (editor.busy || settling || vm.editor !== editor || !key.isPhysicalKeyDown() ||
            !key.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)) return@onPreviewKeyEvent false
        copyFocus = when (key.keyCode) {
            KeyEvent.KEYCODE_C -> CopyField.Cc
            KeyEvent.KEYCODE_B -> CopyField.Bcc
            else -> return@onPreviewKeyEvent false
        }
        true
    }, topBar = {
        Bar(scroll.canScrollBackward) {
            TopAppBar(navigationIcon = {
                Action(Icons.Outlined.Close, if (editor.recoveryPending) "Close" else "Save and close",
                    Modifier.padding(start = 4.dp), enabled) { vm.closeEditor() }
            }, title = {
                ComposerTitle(when {
                    draft.threadId != null -> "Reply"
                    editor.forwarding -> "Forward"
                    else -> "New message"
                },
                    (editor.previousSender ?: editor.from).takeIf { senderAway && it.isNotEmpty() },
                    status.takeIf { statusInBar }, draft.revision > 0, recipientLabel.takeIf { statusInBar }, ::showRecipients)
            }, actions = {
                if (layout != ComposerLayout.WithAttachment) Attach()
                Overflow(listOfNotNull(
                    if (!statusInBar && recipientLabel != null) Item(recipientLabel, action = ::showRecipients) else null,
                    if (draft.threadId != null) Item("Review conversation") { reading = ReplyView.Conversation } else null,
                    if (draft.threadId != null) Item("Show original") { reading = ReplyView.Original } else null,
                    if (editor.canWriteOnDevice && editor.canStartWriting)
                        Item("Write on this device") { withSettledText(editor::startDeviceWriting) } else null,
                    if (editor.canAskComputer && editor.canStartWriting)
                        Item("Write with paired computer") { withSettledText(editor::askComputer) } else null,
                    if (editor.canUseEndpoint && editor.canStartWriting)
                        Item("Ask a model") { withSettledText(editor::startWriting) } else null,
                    if (!showDelivery && later != null) Item(if (draft.sendAt == null) "Send later" else "Change send time") { scheduling = true } else null,
                    if (!editor.recoveryPending) Item(if (draft.remindAt == null) "Remind me if no one replies" else "Change reminder") { reminding = true } else null,
                    Item("Insert snippet") { withSettledText { inserting = true } },
                    *(if (editor.recoveryPending) emptyArray() else trackingItems(editor.tracking)),
                    if (!editor.recoveryPending) Item("Discard draft") {
                        if (editor.untouched && editor.importing == 0) vm.discardDraft(editor, draft.revision) else discarding = true
                    } else null,
                ), enabled = enabled)
            })
        }
    }, bottomBar = {
        // A callable reference to a local function can compare equal even
        // when it captures an older draft. Bind each action to this revision.
        val settle = remember(editor, draft) { { action: () -> Unit -> withSettledText(action) } }
        ComposerActions(vm, editor, suggestion, delivery, later, alternate, layout, { Attach() }, settle,
            { scheduling = true }) { secondary ->
            when {
                !secondary -> send()
                separate != null -> send(separate = separate)
                else -> send(andDone = true)
            }
        }
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll)) {
            // Keep the status line between saves so autosave doesn't move the footer out of view.
            if (!statusInBar && !editor.untouched) Text(status,
                Modifier.padding(horizontal = Edge, vertical = 6.dp), MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodySmall)
            Problems(vm, editor)
            if (!editor.recoveryPending) TrackingProblem(editor.tracking)
            Sender(editor, mailbox, column, Modifier.onPlaced { senderEnd = (it.positionInParent().y + it.size.height).roundToInt() })
            Fields(editor, enabled, column, toFocus, bodyFocus, copyFocus, hint.takeIf { compactReview },
                { recipientsEnd = it }) { copyFocus = null }
            if (!editor.recoveryPending) draft.sendAt?.let { Extra("Schedule for ${clock.full(it)}", "Remove send time", enabled) { editor.edit { copy(sendAt = null) } } }
            if (!editor.recoveryPending) draft.remindAt?.let { Extra("Remind me ${clock.full(it)} if no reply", "Remove reminder", enabled) { editor.edit { copy(remindAt = null) } } }
            if (!editor.recoveryPending) TrackingRows(editor.tracking, enabled)
            if (editor.importing > 0) HStack(Modifier.fillMaxWidth().padding(start = Edge, end = Edge - 12.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text(if (editor.importing == 1) "Adding a file…" else "Adding ${editor.importing} files…",
                    Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                TextButton(onClick = editor::cancelImport) { Text("Cancel import") }
            }
            val context = LocalContext.current
            draft.attachments.forEachIndexed { index, file ->
                Extra(file.name, "Remove ${file.name}", enabled, Formatter.formatShortFileSize(context, file.bytes)) {
                    editor.edit { copy(attachments = attachments.filterIndexed { i, _ -> i != index }) }
                }
            }
            val review = editor.review
            var comparing by remember(review) { mutableStateOf(false) }
            val comparison = if (comparing && review != null && review.stale == null) {
                remember(review, review.text) { changes(review.own, review.text) }
            } else null
            Suggestions(vm, editor, clock, comparison, { comparing = !comparing }) { reading = ReplyView.Conversation }
            if (comparison != null) Text("Current draft", Modifier.padding(start = Edge, top = 12.dp),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Body(editor, body, enabled, comparison?.draft, bodyFocus, ::update)
            if (!editor.recoveryPending) DraftFooter(editor.tracking, enabled)
            // A reviewed reply opens at its addresses. Wait for the wrapped rows to be measured
            // before moving From into the toolbar, and never refocus on a later edit or resize.
            if (!focused && (!editor.startAtRecipients || senderEnd != Int.MAX_VALUE && recipientsEnd != Int.MAX_VALUE)) {
                LaunchedEffect(editor) {
                    if (editor.startAtRecipients && recipientsEnd > scroll.viewportSize) scroll.scrollTo(senderEnd)
                    if (editor.startAtRecipients || editor.draft.to.isBlank()) toFocus.requestFocus()
                    else bodyFocus.requestFocus()
                    focused = true
                }
            }
            if (draft.threadId != null && vm.editor === editor) key(editor, draft.key, draft.id) {
                ReplyCard(vm, editor, clock, vm.minute, enabled, reference) { reading = it }
            }
        }
    }

    val view = reading
    if (view != null && vm.editor === editor) key(editor, draft.key, draft.id, draft.revision) {
        ReplyReader(vm, editor, clock, view, reference?.message, { reading = it }) { reading = null }
    }
    editor.deviceWriter?.let { DeviceComposer(editor, it, clock) }
    editor.writer?.let { EndpointComposer(editor, it, clock) }
    editor.pairedWriter?.let { PairingComposer(editor, it, clock, vm.now(), editor::stopWriting) }
    if (scheduling && !editor.recoveryPending) TimeSheet(if (draft.sendAt == null) "Send later" else "Change send time",
        laterTimes(clock.at(vm.now())), vm.now(), { scheduling = false },
        draft.sendAt?.let { "Remove send time" to { editor.edit { copy(sendAt = null) } } },
        current = draft.sendAt, summary = listOf(SEND_TIME_NOTE)) { editor.edit { copy(sendAt = it) } }
    if (reminding && !editor.recoveryPending) TimeSheet("Remind me if no one replies", reminderTimes(clock.at(draft.sendAt ?: vm.now())), vm.now(), { reminding = false },
        draft.remindAt?.let { "Remove reminder" to { editor.edit { copy(remindAt = null) } } },
        "A reply cancels the reminder after the next sync.") { editor.edit { copy(remindAt = it) } }
    if (discarding) Confirm("Discard this draft?", "This removes the draft and its attachments.", "Discard", { discarding = false }, "Keep editing") {
        vm.discardDraft(editor, draft.revision)
    }
    editor.pendingSendReview?.takeIf { it.owner === editor && it.revision == draft.revision }?.let { found ->
        key(found) {
            fun dismiss() { if (editor.pendingSendReview === found) editor.pendingSendReview = null }
            if (found.separate != null) {
                SeparateReview(found, draft, clock, ::dismiss) {
                    withSettledText {
                        if (editor.pendingSendReview === found) send(found, separate = found.separate)
                    }
                }
            } else if (found.group != null) {
                GroupReview(found, clock, editor.separateSend != null, ::dismiss) {
                    withSettledText {
                        if (editor.pendingSendReview === found) send(found, andDone = found.andDone)
                    }
                }
            } else {
                val action = if (found.andDone) "$delivery & Done" else delivery
                Confirm("Check before sending", found.messages.joinToString("\n"), "$action anyway", ::dismiss, "Keep editing") {
                    withSettledText { send(found, andDone = found.andDone) }
                }
            }
        }
    }
    if (editor.unsaved && editor.recoveryPending) Confirm("Discard local edits?",
        "Closing removes unsaved changes. Any saved copy stays where it is.", "Discard local edits",
        { editor.unsaved = false }, "Keep editing") {
        if (vm.editor === editor && editor.draft === draft && editor.importing == 0 && editor.recoveryPending)
            vm.closeEditor(save = false)
    } else if (editor.unsaved) Confirm(if (editor.problem == null) "Delivery options not saved" else "Draft not saved",
        editor.problem?.let { MailError(it).description } ?: editor.tracking.trouble.orEmpty(), "Close without saving",
        { editor.unsaved = false }, "Keep editing") {
        if (vm.editor === editor && editor.draft === draft && editor.importing == 0 && !editor.recoveryPending) vm.closeEditor(save = false)
    }
}

@Composable private fun GroupReview(review: SendCautions, clock: Clock, canSeparate: Boolean, dismiss: () -> Unit, confirm: () -> Unit) {
    val group = requireNotNull(review.group)
    val draft = group.draft
    val action = if (draft.sendAt == null) "Send" else "Schedule"
    Sheet(dismiss, "$action one group email?") {
        Column(Modifier.fillMaxWidth().padding(horizontal = Edge), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val visible = if (draft.cc.isBlank()) "To" else "To and Cc"
            Text("Everyone can see the $visible addresses." + if (draft.bcc.isBlank()) "" else " Bcc addresses stay hidden.")
            if (canSeparate) Text("For individual copies, choose $action separately.")
            Text("From ${group.sender}", style = MaterialTheme.typography.titleSmall)
            Text("To ${draft.to}")
            if (draft.cc.isNotBlank()) Text("Cc ${draft.cc}")
            draft.sendAt?.let { Text("Scheduled for ${clock.full(it)}") }
            for (warning in review.messages) Text(warning, color = MaterialTheme.colorScheme.error)
            ReviewActions("$action as group" + if (review.andDone) " & Done" else "", dismiss, confirm)
        }
    }
}

@Composable private fun ReviewActions(label: String, dismiss: () -> Unit, confirm: () -> Unit) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        MainButton(label, Modifier.heightIn(min = 48.dp), onClick = confirm)
        TextButton(onClick = dismiss, modifier = Modifier.heightIn(min = 48.dp)) { Text("Keep editing") }
    }
}

@Composable private fun SeparateReview(review: SendCautions, draft: Draft, clock: Clock, dismiss: () -> Unit, confirm: () -> Unit) {
    val separate = requireNotNull(review.separate)
    val count = separate.recipients.size
    val action = if (draft.sendAt == null) "Send" else "Schedule"
    Sheet(dismiss, "$action $count separate emails?") {
        Column(Modifier.fillMaxWidth().padding(horizontal = Edge), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("From ${separate.sender}", style = MaterialTheme.typography.titleSmall)
            Text("Each recipient gets a separate email and sees only their own address in To.")
            SeparateDelivery(separate.delivery)
            draft.sendAt?.let { Text("Scheduled for ${clock.full(it)}") }
            draft.remindAt?.let { Text("Reminder for each copy without a reply on ${clock.full(it)}") }
            for (warning in review.messages) Text(warning, color = MaterialTheme.colorScheme.error)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("To", style = MaterialTheme.typography.titleSmall)
                for (recipient in separate.recipients) Text(recipient)
            }
            ReviewActions("$action $count emails", dismiss, confirm)
        }
    }
}

/** Where From, To and Subject put their values. Large text needs the width, so there each value follows its own label. */
@Composable private fun valueColumn(): Dp? = with(LocalDensity.current) {
    if (fontScale >= 1.3f) null else Edge + 14.sp.toDp() * 5 + 8.dp
}

/** An address is easier to check on one line, so it gets slightly smaller before it wraps at full size. */
private object AddressSize : TextAutoSize {
    override fun TextAutoSizeLayoutScope.getFontSize(constraints: Constraints, text: AnnotatedString): TextUnit {
        for (size in 16 downTo 12) {
            val layout = performLayout(constraints, text, size.sp)
            if (layout.lineCount == 1 && !layout.hasVisualOverflow) return size.sp
        }
        return 16.sp
    }
    override fun equals(other: Any?) = other === this
    override fun hashCode() = 1
}

/** Once From has scrolled away, [address] takes the place of the title, so the sending address stays in view. */
@Composable private fun ComposerTitle(title: String, address: String?, status: String?, edited: Boolean,
                                      recipientLabel: String?, showRecipients: () -> Unit) {
    val action = if (recipientLabel == null) Modifier else Modifier.heightIn(min = 48.dp)
        .clickable(role = Role.Button, onClickLabel = "Show recipients", onClick = showRecipients)
    val small = MaterialTheme.typography.bodySmall
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Column(action, verticalArrangement = Arrangement.Center) {
        // The From field already says the address, and Send repeats it. The heading stays the same for a screen reader.
        Text(address ?: title, Modifier.clearAndSetSemantics { heading(); text = AnnotatedString(title) },
            autoSize = if (address == null) null else TextAutoSize.StepBased(10.sp, 16.sp),
            maxLines = if (status == null) 2 else 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
        if (recipientLabel != null || !status.isNullOrEmpty()) {
            HStack(verticalAlignment = Alignment.CenterVertically) {
                if (recipientLabel != null) {
                    Text(recipientLabel, style = small, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Icon(Icons.Outlined.KeyboardArrowUp, null, Modifier.size(16.dp), tint = quiet)
                    if (!status.isNullOrEmpty()) Spacer(Modifier.width(8.dp))
                }
                if (!status.isNullOrEmpty()) Text(status, color = quiet, style = small,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        // Hold the line between saves, so the title doesn't move while someone types.
        else if (status != null && edited) Spacer(Modifier.height(with(LocalDensity.current) { small.lineHeight.toDp() }))
    }
}

/** The address was chosen when the draft was created, so this reads like the other fields but takes no input. */
@Composable private fun Sender(editor: Editor, mailbox: String?, column: Dp?, modifier: Modifier) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val status = when {
        editor.previousSender != null -> null
        editor.senderUnavailable -> "Sender unavailable"
        editor.from.isEmpty() -> "Checking sender…"
        else -> null
    }
    val address = editor.previousSender ?: editor.from
    val spoken = status ?: "From $address"
    FieldRow("From", column, modifier, note = if (mailbox == null) null else ({ place ->
        Text(mailbox, place.maxShare(0.4f).padding(start = 12.dp), LocalPalette.current.accountInk(editor.account.provider),
            style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    })) {
        Column(Modifier.weight(1f).alignByBaseline().heightIn(min = 48.dp).padding(vertical = 12.dp)) {
            Text(status ?: address, Modifier.clearAndSetSemantics { text = AnnotatedString(spoken) },
                color = if (status == null) MaterialTheme.colorScheme.onSurface else quiet,
                autoSize = AddressSize, style = MaterialTheme.typography.bodyLarge)
            if (!editor.account.sample && editor.from.isNotEmpty() && !editor.from.equals(editor.account.email, true))
                Text("Through ${editor.account.email}", color = quiet, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable private fun Problems(vm: Mailbox, editor: Editor) {
    val edge = Modifier.padding(horizontal = Edge)
    val draft = editor.draft
    if (editor.recoveryPending) {
        val newCopy = editor.needsNewCopy
        Column(edge.fillMaxWidth()) {
            Problem(if (newCopy) "Couldn’t save these edits to the previous copy."
                else "A copy may already be in Drafts. Retry to save the latest edits.",
                Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            TextButton(
                modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                enabled = !editor.busy && editor.importing == 0 && !editor.tracking.loading,
                onClick = {
                    if (vm.editor === editor && (!newCopy || editor.prepareNewCopy(draft)))
                        vm.copyDraft(editor, draft.revision)
                },
            ) { Text(if (newCopy) "Save a new copy" else "Retry") }
        }
        return
    }
    var deleting by remember(editor, draft.revision) { mutableStateOf(false) }
    if (editor.previousSender != null && editor.problem != "conflict") {
        Problem("This From address is no longer available. A copy keeps the original in Drafts and drops scheduling, reminders and tracking.",
            edge, "Copy using ${editor.account.email}", "Check again" to editor::retrySender) { vm.copyFromPrimary(editor, draft.revision) }
    } else if (editor.senderUnavailable && editor.previousSender == null) {
        Problem("Couldn’t verify the From address.", edge, "Try again", perform = editor::retrySender)
    }
    when (val code = editor.problem) {
        null -> {}
        "conflict" -> Problem("Not saved. This draft was changed, sent or deleted in another window.", edge,
            "Copy to new draft") {
            vm.copyDraft(editor, draft.revision)
        }
        else -> Problem("Not saved. ${MailError(code).description}", edge, "Try again", perform = editor::flush)
    }
    when (vm.trouble(draft.accountId, draft.id)) {
        "conflict" -> Problem("This draft was also changed on another device.", edge, "Keep both versions", "Delete this version" to { deleting = true }, vm::keepBoth)
        "missing" -> Problem(MISSING_DRAFT, edge, "Upload again", "Open Sent" to { vm.openSent(draft.accountId) }) { vm.upload(draft.accountId, draft.id) }
        "rejected" -> if (editor.previousSender == null) Problem(REJECTED_DRAFT, edge, "Try again") { vm.upload(draft.accountId, draft.id) }
    }
    if (deleting) Confirm("Delete this version?", "The version from the other device stays in your drafts at the provider.", "Delete",
        { deleting = false }) { vm.discardDraft(editor, draft.revision) }
    if (editor.checked) editor.problems.forEach { Problem(it, edge.semantics { liveRegion = LiveRegionMode.Polite }) }
}

private enum class CopyField { Cc, Bcc }

@Composable private fun Fields(editor: Editor, enabled: Boolean, column: Dp?, start: FocusRequester, bodyFocus: FocusRequester,
                               copyFocus: CopyField?, hint: String?, onRecipientsEnd: (Int) -> Unit, onFocused: () -> Unit) {
    val draft = editor.draft
    var copies by rememberSaveable { mutableStateOf(draft.cc.isNotEmpty() || draft.bcc.isNotEmpty()) }
    val showCopies = copies || copyFocus != null
    val cc = remember { FocusRequester() }
    val subject = remember { FocusRequester() }
    val address = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Next)
    Field("To", draft.to, enabled, address, column, start, if (showCopies) cc else subject, if (showCopies) null else ({
        TextButton(onClick = { copies = true }, enabled = enabled,
            colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
            Text("Cc/Bcc", style = MaterialTheme.typography.bodyMedium)
        }
    }), hint = hint.takeIf { showCopies }) { editor.edit { copy(to = it) } }
    if (showCopies) {
        val bcc = remember { FocusRequester() }
        Field("Cc", draft.cc, enabled, address, column, cc, bcc) { editor.edit { copy(cc = it) } }
        Field("Bcc", draft.bcc, enabled, address, column, bcc, subject) { editor.edit { copy(bcc = it) } }
        // Request focus only after both text fields are attached, including on the first shortcut.
        if (copyFocus != null) LaunchedEffect(copyFocus) {
            copies = true
            if (!editor.busy) (if (copyFocus == CopyField.Cc) cc else bcc).requestFocus()
            onFocused()
        }
    }
    editor.separateHint?.let {
        Text(it, Modifier.padding(horizontal = Edge, vertical = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant,
            style = MaterialTheme.typography.bodySmall)
    }
    // Follow wrapping and expanded copy fields without changing the focused text field.
    Spacer(Modifier.onPlaced { onRecipientsEnd(it.positionInParent().y.roundToInt()) })
    Field("Subject", draft.subject, enabled, KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Next),
        column, subject, bodyFocus) {
        editor.edit { copy(subject = it) }
    }
}

@Composable private fun Input(value: String, label: String, enabled: Boolean, keyboard: KeyboardOptions,
                              height: Dp, modifier: Modifier, next: FocusRequester, change: (String) -> Unit) =
    BasicTextField(value, change, modifier.semantics { contentDescription = label }.onPreviewKeyEvent {
        // Headers wrap. Handle Return before the text field turns it into a line break.
        val key = it.nativeKeyEvent
        if (enabled && (key.keyCode == KeyEvent.KEYCODE_ENTER || key.keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) &&
            key.hasNoModifiers() && key.isPhysicalKeyDown()) {
            next.requestFocus()
            true
        } else false
    }, enabled,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
        cursorBrush = SolidColor(LocalPalette.current.unread), keyboardOptions = keyboard,
        keyboardActions = KeyboardActions(onNext = { next.requestFocus() }), decorationBox = { text ->
            // The padding is part of the field, so touching anywhere in it starts typing.
            Box(Modifier.heightIn(min = height).padding(vertical = 12.dp), propagateMinConstraints = true) { text() }
        })

/** One line of the header. [button] brings its own touch target. [note] is only text. */
@Composable private fun FieldRow(label: String, column: Dp?, modifier: Modifier = Modifier, button: (@Composable () -> Unit)? = null,
                                 note: (@Composable (Modifier) -> Unit)? = null, value: @Composable RowScope.() -> Unit) = Column(modifier) {
    val end = if (button == null) Edge else Edge - 12.dp
    @Composable fun Label(modifier: Modifier) {
        Text(label, modifier.clearAndSetSemantics {}, style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (column == null) {
        HStack(Modifier.padding(start = Edge, end = end, top = if (button == null) 8.dp else 0.dp), verticalAlignment = Alignment.CenterVertically) {
            Label(Modifier.weight(1f))
            note?.invoke(Modifier)
            button?.invoke()
        }
    }
    // Keep the same text field and IME session when the window changes width.
    HStack(Modifier.padding(start = Edge, end = if (column == null) Edge else end)) {
        if (column != null) Label(Modifier.alignByBaseline().padding(vertical = 12.dp).widthIn(min = column - Edge).padding(end = 12.dp))
        value()
        if (column != null) {
            note?.invoke(Modifier.alignByBaseline())
            button?.invoke()
        }
    }
    HorizontalDivider(Modifier.padding(horizontal = Edge))
}

@Composable private fun Field(label: String, value: String, enabled: Boolean, keyboard: KeyboardOptions, column: Dp?,
                              focus: FocusRequester, next: FocusRequester, button: (@Composable () -> Unit)? = null,
                              hint: String? = null, change: (String) -> Unit) =
    FieldRow(label, column, button = button, note = if (hint == null) null else ({ place ->
        Text(hint, place.maxShare(0.8f), MaterialTheme.colorScheme.onSurfaceVariant,
            style = MaterialTheme.typography.bodySmall)
    })) {
        // Addresses and subjects wrap so they can be checked, but never contain a line break.
        Input(value, label, enabled, keyboard, 48.dp, Modifier.weight(1f).alignByBaseline().focusRequester(focus), next) {
            change(it.replace(Regex("[\\r\\n]+"), " "))
        }
    }

@Composable private fun Body(editor: Editor, value: TextFieldValue, enabled: Boolean, marks: WordMarks?,
                             focus: FocusRequester, change: (TextFieldValue) -> Unit) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val hint = when {
        !enabled -> null
        value.text.isEmpty() -> if (editor.draft.threadId != null) "Write a reply" else "Write a message"
        editor.emptyReply && value.text.startsWith("\n\n") -> "Write a reply"
        else -> null
    }
    BasicTextField(value, change,
        Modifier.fillMaxWidth().padding(horizontal = Edge).focusRequester(focus)
            .semantics {
                contentDescription = "Message"
                if (hint != null) stateDescription = hint
            }, enabled,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
        cursorBrush = SolidColor(LocalPalette.current.unread),
        visualTransformation = markedText(quiet, marks),
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences),
        decorationBox = { text ->
            Box(Modifier.heightIn(min = 200.dp).padding(vertical = 12.dp), propagateMinConstraints = true) {
                if (hint != null) Text(hint, Modifier.clearAndSetSemantics {}, color = quiet,
                    style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                text()
            }
        })
}

private enum class ReplyView(val title: String) { Conversation("Conversation on this device"), Original("Original message") }

/** Keep the draft and its selection mounted. Only the current sheet page owns a read or file picker. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun ReplyReader(vm: Mailbox, editor: Editor, clock: Clock, view: ReplyView, parent: Message?,
                                    switch: (ReplyView) -> Unit, dismiss: () -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = state, containerColor = MaterialTheme.colorScheme.surface) {
        Column(Modifier.fillMaxHeight(0.94f).fillMaxWidth().semantics { paneTitle = view.title }) {
            Box(Modifier.weight(1f)) { ReplyPage(vm, editor, clock, view, parent) }
            HorizontalDivider(Modifier.padding(horizontal = Edge))
            FlowRow(CellInset, horizontalArrangement = Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
                if (view == ReplyView.Original) {
                    TextButton(onClick = { switch(ReplyView.Conversation) }) { Text("Review conversation") }
                } else {
                    TextButton(onClick = { switch(ReplyView.Original) }) { Text("Show original") }
                }
                FilledTonalButton(modifier = Modifier.padding(end = Edge - 12.dp, top = 4.dp, bottom = 4.dp),
                    onClick = { scope.launch { state.hide(); dismiss() } }) { Text("Back to draft") }
            }
        }
    }
}

@Composable private fun ReplyPage(vm: Mailbox, editor: Editor, clock: Clock, view: ReplyView, parent: Message?) {
    val conversation = view == ReplyView.Conversation
    // Keep the return position while the original is open. Drop all anchors
    // on a change to the thread instead of reusing one for another version.
    var cursors by remember(editor.replyVersion) { mutableStateOf(emptyList<ReplyCursor>()) }
    var attempt by remember { mutableIntStateOf(0) }
    val path = if (conversation) cursors else emptyList()
    val before = path.lastOrNull()
    val historyScroll = remember(editor.replyVersion, cursors.lastOrNull()) { LazyListState() }
    val originalScroll = remember(editor.replyVersion) { LazyListState() }
    val pendingScroll = remember { LazyListState() }
    // A fresh composition drops the previous page, its file pickers and its scroll position.
    key(conversation, before, attempt, editor.replyVersion) {
        var source by remember { mutableStateOf<ReplySource?>(null) }
        var page by remember { mutableStateOf<ReplyConversation?>(null) }
        var problem by remember { mutableStateOf<String?>(null) }
        LaunchedEffect(Unit) {
            if (vm.editor !== editor) return@LaunchedEffect
            try {
                if (conversation) {
                    val result = editor.conversation(before)
                    if (vm.editor === editor) page = result
                } else {
                    val result = editor.original()
                    if (vm.editor === editor) source = result
                }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { if (vm.editor === editor) problem = e.code }
        }
        val error = problem
        val exact = source
        val cached = page
        val scroll = if (cached != null) historyScroll else if (exact != null) originalScroll else pendingScroll
        LazyColumn(Modifier.fillMaxSize(), state = scroll,
            contentPadding = PaddingValues(start = Edge, end = Edge, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Heading(if (before == null) view.title else "Earlier messages on this device")
                    ReceivingMailbox(vm, editor.account)
                }
            }
            if (before != null) item {
                TextButton(onClick = { cursors = path.dropLast(1) }) { Text("Newer messages") }
            }
            if (exact == null && cached == null) item {
                val text = when {
                    error == null -> "Loading…"
                    conversation -> when (error) {
                        "unavailable" -> "No messages are available on this device."
                        "conflict" -> "The conversation has changed."
                        else -> "Couldn’t open the conversation."
                    }
                    error == "unavailable" -> "The original message is unavailable."
                    error == "conflict" -> "The original message has changed. Check the conversation before sending."
                    else -> "Couldn’t open the original message."
                }
                Text(text, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
            exact?.notice?.let { item { Text(it, style = MaterialTheme.typography.titleSmall) } }
            if (error != null) item {
                val restart = before != null && (error == "conflict" || error == "unavailable")
                TextButton(onClick = { if (restart) cursors = emptyList() else attempt++ }) {
                    Text(if (restart) "Show newest messages" else "Retry")
                }
            }
            if (exact != null) item { ReplyMessage(vm, exact.message, clock, latest = exact.newer == 0, replying = true) }
            if (cached != null) {
                itemsIndexed(cached.messages) { index, message ->
                    if (index > 0) HorizontalDivider(Modifier.padding(vertical = 8.dp))
                    val replying = parent != null && parent.accountId == message.accountId &&
                        parent.threadId == message.threadId && parent.id == message.id && parent.revision == message.revision
                    val previous = cached.messages.getOrNull(index - 1)
                    // Leave out only an exact repeat. The message being answered always shows its address.
                    ReplyMessage(vm, message, clock, latest = before == null && index == 0, replying = replying,
                        showSubject = previous?.subject != message.subject,
                        showAddress = replying || previous == null || previous.from != message.from || previous.sender != message.sender,
                        showEarlier = before == null)
                }
                cached.next?.let { next -> item {
                    TextButton(onClick = { cursors = path + next }) { Text("Older messages") }
                } }
            }
        }
    }
}

/** The account this mail is in. Each message names its own sender below. */
@Composable private fun ReceivingMailbox(vm: Mailbox, account: Account) {
    val name = vm.listAccountName(account.id).takeIf { it.isNotBlank() && '@' !in it }
    val ink = LocalPalette.current.accountInk(account.provider)
    Text(buildAnnotatedString {
        append("Mailbox: ")
        if (name != null) {
            withStyle(SpanStyle(ink, fontWeight = FontWeight.Medium)) { append(name) }
            append(", ")
        }
        append(account.email)
    }, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
}

@Composable private fun ReplyMessage(vm: Mailbox, message: Message, clock: Clock, latest: Boolean,
                                      replying: Boolean = false, showSubject: Boolean = true,
                                      showAddress: Boolean = true, showEarlier: Boolean = true) {
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    SelectionContainer {
        Column(Modifier.fillMaxWidth()) {
            if (showSubject) Text(message.subject.ifBlank { "No subject" }, Modifier.padding(bottom = 12.dp).semantics { heading() },
                style = type.titleLarge)
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
                val date = clock.full(message.at)
                val position = when {
                    replying && !latest -> "Replying to this message"
                    latest -> "Latest"
                    else -> "Earlier"
                }
                Text(message.sender, Modifier.padding(end = 8.dp).semantics {
                    heading()
                    contentDescription = "$position, $date, " + message.sender
                    liveRegion = LiveRegionMode.Polite
                }, style = type.titleSmall)
                // The heading of an earlier page already says so for every message on it.
                Text(if (latest || replying || showEarlier) "$position · $date" else date,
                    Modifier.clearAndSetSemantics {}, color = quiet, style = type.bodySmall)
            }
            if (showAddress && message.sender != message.from) Text(message.from, color = quiet, style = type.bodySmall)
            Spacer(Modifier.height(8.dp))
            if ("spoke:body-unavailable" in message.labels) Text("Part of this message is unavailable.")
            // Keep the earlier price visible, with emphasis on the latest
            // message and on the one the reply actually addresses.
            val emphasis = latest || replying
            Text(message.body.ifBlank { "No message text" },
                color = if (emphasis) MaterialTheme.colorScheme.onSurface else quiet, style = type.bodyLarge)
        }
    }
    MessageFiles(vm, message, inset = 0.dp)
}

/** This reference stays outside the editable message and its outgoing attachments. */
@Composable private fun ReplyCard(vm: Mailbox, editor: Editor, clock: Clock, now: Long, enabled: Boolean,
                                   reply: ReplyReference?, open: (ReplyView) -> Unit) {
    if (reply == null) {
        HStack(Modifier.fillMaxWidth().padding(horizontal = Edge - 12.dp)) {
            TextButton(onClick = { open(ReplyView.Conversation) }, enabled = enabled,
                modifier = Modifier.weight(1f, fill = false).heightIn(min = 48.dp)) { Text("View conversation") }
            TextButton(onClick = { open(ReplyView.Original) }, enabled = enabled,
                modifier = Modifier.weight(1f, fill = false).heightIn(min = 48.dp)) { Text("Show original") }
        }
        return
    }
    val message = reply.message
    val byline = message.byline(clock, now)
    val line = MaterialTheme.colorScheme.outline
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge).padding(top = 8.dp, bottom = 12.dp).drawBehind {
        val width = 2.dp.toPx()
        drawRect(line, Offset(if (layoutDirection == LayoutDirection.Ltr) 0f else size.width - width, 0f), Size(width, size.height))
    }.padding(start = 16.dp)) {
        Column(Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = "Show original") { open(ReplyView.Original) }
            .padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Heading(if (reply.newer == 0) "Latest from $byline" else "Replying to an earlier message from $byline")
            reply.bodyWarning?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
            Text(reply.excerpt, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
        val count = message.attachments.size
        if (count == 1) MessageFiles(vm, message, inset = 0.dp)
        else if (count > 1) {
            var expanded by remember(message.id, message.revision) { mutableStateOf(false) }
            val label = if (expanded) "Hide received files" else "Show $count received files"
            HStack(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                .clickable(enabled = enabled, role = Role.Button, onClickLabel = label) { expanded = !expanded },
                Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                Icon(Symbols.Attach, null, Modifier.size(20.dp))
                Text(if (expanded) label else safeFileName(message.attachments.first().name), Modifier.weight(1f),
                    style = MaterialTheme.typography.bodyMedium, maxLines = if (expanded) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis)
                if (!expanded) Text("+${count - 1}", style = MaterialTheme.typography.labelLarge)
            }
            if (expanded) MessageFiles(vm, message, inset = 0.dp)
        }
        val actionColor = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f)
        HStack(Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = "View conversation") { open(ReplyView.Conversation) }
            .padding(vertical = 4.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
            Text(reply.conversationAction(editor.conversationAction), Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.labelLarge, color = actionColor)
            Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, contentDescription = null,
                modifier = Modifier.size(20.dp), tint = actionColor)
        }
    }
}

/** Something added to the message, with a way to take it off again. */
@Composable internal fun Extra(text: String, remove: String, enabled: Boolean, detail: String = "", onRemove: () -> Unit) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    HStack(Modifier.fillMaxWidth().padding(start = Edge, end = Edge - 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Rest(text, MaterialTheme.typography.bodyMedium)
        if (detail.isNotEmpty()) Text(detail, Modifier.padding(start = 12.dp), quiet, style = MaterialTheme.typography.bodyMedium)
        Action(Icons.Outlined.Close, remove, enabled = enabled, onClick = onRemove)
    }
    HorizontalDivider(Modifier.padding(horizontal = Edge))
}

private fun PaddingValues.horizontal() = calculateLeftPadding(LayoutDirection.Ltr) + calculateRightPadding(LayoutDirection.Ltr)

internal enum class ComposerLayout { WithAttachment, Inline, Stacked }

private val ActionPadding = PaddingValues(8.dp)

@Composable private fun measureComposerActions(width: Dp, suggestion: String, delivery: String, later: String?, done: String?): ComposerLayout {
    val measurer = rememberTextMeasurer()
    val style = MaterialTheme.typography.labelLarge
    val density = LocalDensity.current
    fun label(text: String) = with(density) { measurer.measure(text, style, softWrap = false).size.width.toDp() }
    val available = width - WindowInsets.navigationBars.asPaddingValues().horizontal()
    return composerLayout(available, label(suggestion), label(delivery), later?.let(::label), done?.let(::label))
}

/** Move Attach up first, then give the send time and primary action their own row. */
internal fun composerLayout(available: Dp, suggestion: Dp, delivery: Dp, later: Dp?, done: Dp?): ComposerLayout {
    fun button(label: Dp, padding: PaddingValues = ActionPadding) =
        (label + padding.horizontal()).coerceAtLeast(ButtonDefaults.MinWidth)
    // ActionBar starts at 12 dp. The filled button ends at the page margin.
    val actions = 12.dp + Edge + button(suggestion) + (done?.let { button(it) } ?: 0.dp) +
        (later?.let { button(it) + 8.dp } ?: 0.dp) + button(delivery, ButtonDefaults.ContentPadding)
    return when {
        available >= actions + 48.dp + 8.dp -> ComposerLayout.WithAttachment
        available >= actions -> ComposerLayout.Inline
        else -> ComposerLayout.Stacked
    }
}

/** One filled button at a time: whatever moves this message forward. */
@Composable private fun ComposerActions(vm: Mailbox, editor: Editor, suggestion: String, delivery: String,
                                        later: String?, alternate: String?, layout: ComposerLayout?, attach: @Composable () -> Unit,
                                        settle: (() -> Unit) -> Unit, schedule: () -> Unit, send: (Boolean) -> Unit) {
    editor.pairedWriter?.let {
        PairingBar(it, editor::stopWriting)
        return
    }
    if (editor.writer != null || editor.deviceWriter != null) {
        ActionBar(Arrangement.SpaceBetween) {
            Text(if (editor.deviceWriter != null) "Writing on this device…" else "Requesting a suggestion…", Modifier.weight(1f).padding(horizontal = 12.dp), style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = editor::stopWriting) { Text("Stop") }
        }
        return
    }
    var allow by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val account = editor.account
    fun suggest() = settle { focus.clearFocus(); editor.suggest() }
    val edge = Modifier.padding(horizontal = Edge - 12.dp)
    ActionBar(Arrangement.SpaceBetween) {
        when (editor.assist) {
            Assist.Closed -> {
                val stacked = layout == ComposerLayout.Stacked
                val row = if (stacked) Modifier.fillMaxWidth() else Modifier
                val emptyReply = editor.emptyReply
                val canSend = editor.canStartWriting && !editor.tracking.loading && !emptyReply
                val identity = listOf(vm.listAccountName(account.id), editor.from)
                    .filter(String::isNotBlank).distinct().joinToString(", ")
                val sender = Modifier.semantics {
                    if (emptyReply) stateDescription = EMPTY_REPLY
                    else if (identity.isNotEmpty()) stateDescription = "From $identity"
                }
                HStack(row, horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                    if (layout == ComposerLayout.WithAttachment) {
                        attach()
                        Spacer(Modifier.width(8.dp))
                    }
                    val secondary = if (stacked && alternate != null) Modifier.weight(1f, fill = false) else Modifier
                    TextButton(modifier = secondary, contentPadding = ActionPadding, enabled = editor.canStartWriting, onClick = {
                        settle { if (account.id in vm.assisted) editor.ask() else allow = true }
                    }) { Text(suggestion) }
                    if (alternate != null) {
                        // Leave room for "separately" on a narrow screen with large text.
                        val split = !editor.canSendAndDone
                        val slot = if (stacked && split) Modifier.weight(1.25f, fill = false) else secondary
                        TextButton(modifier = slot.then(sender).heightIn(min = 48.dp), contentPadding = ActionPadding,
                            shape = if (split) MaterialTheme.shapes.small else ButtonDefaults.textShape,
                            enabled = canSend, onClick = { settle { send(true) } }) {
                            Text(alternate, textAlign = TextAlign.Center)
                        }
                    }
                }
                HStack(row.padding(end = Edge - 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    verticalAlignment = Alignment.CenterVertically) {
                    if (later != null) TextButton(modifier = Modifier.weight(1f, fill = false).semantics {
                        if (editor.draft.sendAt != null) {
                            contentDescription = "Change send time"
                            stateDescription = later
                        }
                    }, contentPadding = ActionPadding, enabled = !editor.busy, onClick = schedule) { Text(later) }
                    MainButton(delivery, sender, canSend) { settle { send(false) } }
                }
            }
            Assist.Asking -> {
                TextButton(onClick = editor::dismiss) { Text("Cancel") }
                // Only a thread says enough to write something without being told what.
                MainButton("Suggest", edge, editor.draft.threadId != null || editor.instruction.isNotBlank(), ::suggest)
            }
            Assist.Writing -> {
                Text("Writing a suggestion…", Modifier.padding(horizontal = 12.dp), style = MaterialTheme.typography.bodyMedium)
                TextButton(onClick = editor::ask) { Text("Stop") }
            }
            Assist.Reviewing -> {
                TextButton(enabled = !editor.busy, onClick = editor::dismiss) { Text("Dismiss") }
                if (editor.review?.stale == null) MainButton("Use this text", edge, !editor.busy && editor.review?.canUse == true) { settle(editor::accept) }
                else MainButton("Ask again", edge, onClick = editor::ask)
            }
        }
    }
    if (allow) AllowSuggestions(vm, account, { allow = false }) { editor.ask() }
}

@Composable private fun fieldColors() = OutlinedTextFieldDefaults.colors(cursorColor = LocalPalette.current.unread)

@Composable private fun Suggestions(vm: Mailbox, editor: Editor, clock: Clock,
                                    comparison: Comparison?, compare: () -> Unit, conversation: () -> Unit) {
    val focus = LocalFocusManager.current
    val review = editor.review
    if (editor.assist != Assist.Asking && review == null) return
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 16.dp)) {
        if (review != null) ReviewView(vm, editor, review, clock, comparison, compare, conversation)
        else {
            val reply = editor.draft.threadId != null
            OutlinedTextField(editor.instruction, { editor.instruction = it }, Modifier.fillMaxWidth(),
                label = { Text(if (reply) "What should the reply say?" else "What should the message say?") },
                supportingText = { Text("For example, “ask about timing”." + if (reply) " Leave it empty for a short reply." else "") },
                maxLines = 4, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences), colors = fieldColors())
            if (BodyParts(editor.draft.body).message.isNotBlank()) FlowRow(Flush) {
                listOf("Shorten" to "shorten", "Expand" to "expand", "More formal" to "formal").forEach { (name, instruction) ->
                    TextButton(onClick = { focus.clearFocus(); editor.suggest(instruction) }) { Text(name) }
                }
            }
            editor.assistProblem?.let { Problem(it) }
        }
    }
    HorizontalDivider(Modifier.padding(horizontal = Edge))
}

@Composable private fun ReviewView(vm: Mailbox, editor: Editor, review: Review, clock: Clock,
                                   comparison: Comparison?, compare: () -> Unit, conversation: () -> Unit) {
    val own = review.own.isNotBlank()
    OutlinedTextField(review.text, editor::editSuggestion, Modifier.fillMaxWidth(), readOnly = review.stale != null || editor.busy,
        visualTransformation = markedText(null, comparison?.suggestion),
        label = { Text("Suggested text · Local templates") },
        supportingText = if (!own || review.stale != null) null else ({
            Text(when {
                comparison?.unchanged == true -> "No changes"
                comparison != null -> "Changes are in bold."
                else -> "Replaces the message. Keeps the signature and quoted mail."
            })
        }), keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences), colors = fieldColors())
    review.stale?.let { Problem(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
    if (review.stale == null) {
        if (review.checkFailed) {
            Problem("Couldn’t check these changes. Try again or shorten the text.")
            TextButton(onClick = { editor.editSuggestion(review.text) }) { Text("Check again") }
        } else if (review.checking) {
            Text("Checking changes…", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        } else DraftWarnings(review.warnings)
    }
    // A replacement suggestion can cite the very same messages. Close the old dialog in that case.
    key(review) {
        Sources(review.sources, clock, vm.now(), conversation.takeIf { editor.draft.threadId != null }) { message ->
            if (vm.editor === editor && editor.review === review && editor.account.id == editor.draft.accountId) {
                review.suggestionFor(editor.draft, message)?.let { SuggestedReplyPreview(it, editor) }
            }
        }
    }
    if (own && review.stale == null) {
        TextButton(onClick = compare, Flush) { Text(if (comparison != null) "Hide changes" else "Show changes") }
    }
}

internal fun Review.suggestionFor(draft: Draft, message: Message): String? {
    if (stale != null || draft.accountId != message.accountId || draft.threadId != message.threadId ||
        message !in sources) return null
    return text.takeIf { it.isNotBlank() }
}

@Composable private fun SuggestedReplyPreview(text: String, editor: Editor) {
    Column(Modifier.fillMaxWidth().heightIn(max = 160.dp)) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("Suggested reply", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall)
            val sender = editor.from
            val mailbox = editor.account.email
            val identity = when {
                sender.isBlank() || editor.senderUnavailable -> "Mailbox: $mailbox"
                sender.equals(mailbox, ignoreCase = true) -> "From: $sender"
                else -> "From: $sender through $mailbox"
            }
            Text(identity, style = MaterialTheme.typography.bodySmall)
            MessageText(AnnotatedString(text))
        }
        HorizontalDivider(Modifier.padding(vertical = 8.dp))
    }
}
