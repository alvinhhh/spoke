package org.spoke.mail

import android.app.Activity
import android.content.Context
import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

// Drafts and outbox

/** Neither problem keeps a draft from being edited, sent or discarded. */
internal const val MISSING_DRAFT = "The provider’s draft is missing. This copy is saved on this device."
internal const val REJECTED_DRAFT = "The provider did not accept this draft. This copy is saved on this device."

private val DraftRow.copyFields get() = when {
    hasCc && hasBcc -> "Cc and Bcc"
    hasCc -> "Cc"
    hasBcc -> "Bcc"
    else -> null
}
internal val DraftRow.recipient get() = if (to.isNotBlank()) "To $to" else copyFields?.let { "$it only" } ?: "No recipient"

// With no To address the recipient label already names the copy fields.
internal val DraftRow.copies get() = when {
    to.isBlank() -> null
    hasCc && hasBcc -> "+ Cc + Bcc"
    else -> copyFields?.let { "+ $it" }
}
internal val DraftRow.title get() = subject.ifBlank { "No subject" }

internal fun DraftRow.spokenLabel(account: String?, time: String) = listOfNotNull(
    account?.takeIf { it.isNotBlank() }?.let { "From $it" }, recipient,
    if (to.isNotBlank()) copyFields?.let { "Includes $it" } else null,
    title, preview, time, "Has files".takeIf { hasAttachments },
).joinToString(", ")

private fun draftKey(accountId: String, id: String): Any = arrayListOf(accountId, id)

/** Brings the draft that was just closed back into view if saving it or a change elsewhere moved it out. */
@Composable internal fun ShowReturnedDraft(vm: Mailbox, list: LazyListState) {
    val returned = vm.returnedDraft
    LaunchedEffect(returned, list) {
        if (returned == null) return@LaunchedEffect
        if (!returned.listed) {
            // Someone who scrolls before the list is up to date is already looking elsewhere.
            snapshotFlow { list.isScrollInProgress }.first { it }
            vm.forgetReturned(returned)
            return@LaunchedEffect
        }
        // An activity can be recreated before this frame. Leave the request for its
        // replacement unless the user has already started scrolling.
        if (!list.isScrollInProgress) withFrameNanos { }
        if (vm.returnedDraft !== returned) return@LaunchedEffect
        if (!list.isScrollInProgress) {
            val index = vm.shownDrafts.indexOfFirst(returned::matches)
            if (index >= 0) {
                val layout = list.layoutInfo
                val item = layout.visibleItemsInfo.find { it.key == draftKey(returned.accountId, returned.id) }
                if (item == null || item.offset < layout.viewportStartOffset ||
                    item.offset + item.size > layout.viewportEndOffset - layout.afterContentPadding)
                    list.scrollToItem(index)
            }
        }
        vm.forgetReturned(returned)
    }
}

internal fun LazyListScope.drafts(vm: Mailbox, clock: Clock) {
    val drafts = vm.shownDrafts
    if (drafts.isEmpty() && vm.boxProblem == null) item("empty") { Empty("No drafts") }
    items(drafts, { draftKey(it.accountId, it.id) }) { draft ->
        Column(Modifier.animateItem(fadeOutSpec = null).fillMaxWidth()) {
            val fullTime = clock.full(draft.updated)
            val account = vm.listAccountName(draft.accountId)
            Entry(vm, draft.accountId, draft.recipient, draft.title,
                Modifier.clickable(onClickLabel = "Edit draft", role = Role.Button) { vm.edit(draft, fromList = true) }
                    .padding(horizontal = Edge)
                    .clearAndSetSemantics {
                        // Android reads only the first text item. Keep the row in one utterance.
                        this[SemanticsProperties.Text] = listOf(AnnotatedString(draft.spokenLabel(account, fullTime)))
                    },
                preview = draft.preview, copies = draft.copies,
                time = clock.brief(draft.updated, vm.minute), fullTime = fullTime, files = draft.hasAttachments)
            if (draft.hasCc) DraftCcButton(vm, draft, account, fullTime)
            // Warnings and their actions remain separate from the button that opens the draft.
            val inset = Modifier.padding(horizontal = Edge)
            when (vm.trouble(draft.accountId, draft.id)) {
                "conflict" -> Problem("Also changed on another device. Open it to choose a version.", inset)
                "missing" -> Problem(MISSING_DRAFT, inset, action = "Upload again", other = "Open Sent" to { vm.openSent(draft.accountId) }) {
                    vm.upload(draft.accountId, draft.id)
                }
                "rejected" -> Problem(REJECTED_DRAFT, inset)
            }
        }
    }
}

@Composable private fun DraftCcButton(vm: Mailbox, row: DraftRow, account: String, edited: String) {
    var show by remember(vm, vm.filter, vm.place, vm.visible, vm.editor, vm.removing, vm.account(row.accountId), row) {
        mutableStateOf(false)
    }
    val context = listOfNotNull(account.takeIf { it.isNotBlank() }?.let { "From $it" },
        row.recipient, row.title, edited).joinToString(", ")
    TextButton(onClick = { show = true }, modifier = Modifier.padding(horizontal = Edge).semantics {
        contentDescription = "Show Cc, $context"
    }) { Text("Show Cc") }
    if (!show) return

    // Keep the read and its result scoped to this disclosure, including during a refresh.
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { show = false }
    val preview by produceState("Loading…") {
        value = try {
            vm.draftCc(row)
        } catch (error: MailError) {
            if (error.code == "conflict") "Draft changed. Refresh Drafts." else "Couldn’t load Cc."
        }
    }
    AlertDialog(onDismissRequest = { show = false }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            Text("Cc", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)
            Text(preview, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            Text(context, Modifier.padding(top = 12.dp), style = MaterialTheme.typography.bodySmall)
        }
    }, confirmButton = { TextButton(onClick = { show = false }) { Text("Close") } })
}

/** Replies in one conversation that are not known to be sent, the next to go out first. */
internal fun List<Outbox>.waitingReplies(key: ThreadKey) =
    filter { it.state != "submitted" && it.accountId == key.accountId && it.threadId == key.threadId }.sortedBy { it.due }

/** The conversations with a reply that is still queued, now or for later. Built once for a whole list of rows. */
internal fun List<Outbox>.queuedReplyKeys(): Set<ThreadKey> = mapNotNullTo(HashSet<ThreadKey>()) { item ->
    val thread = item.threadId
    if (item.state != "queued" || item.accountId.isBlank() || thread.isNullOrBlank()) null else ThreadKey(item.accountId, thread)
}

private val addressSpace = Regex("\\s+")
private fun addressLine(label: String, preview: String?) =
    preview?.replace(addressSpace, " ")?.trim()?.takeIf { it.isNotEmpty() }?.let { "$label: $it" }

internal val Outbox.toLine: String? get() = addressLine("To", toPreview)
internal val Outbox.fromLine: String? get() = addressLine("From", fromPreview)

internal const val SIGN_IN_TO_SEND = "Sign in again to send"
internal const val SEND_TIME_NOTE = "Mail goes out from this device. It may be late if you’re offline or Android delays it."

// A scheduled send can fall between minute marks. Give it a full minute from its deadline.
private fun Outbox.overdue(now: Long, clock: Clock) = clock.mailDate(due) != null && now >= due + 60

// An offline refresh can mask a separate outgoing sign-in error. Check both before describing a retry.
private val retryableSendProblems = setOf(null, "offline", "rateLimited", "smtpUnavailable")
private fun Mailbox.hasAutomaticRetry(item: Outbox): Boolean {
    if (item.needsSignIn || boxProblem != null) return false
    val health = sync.health[item.accountId] ?: return false
    val status = health.status ?: return false
    return status.nextSendAt != null && health.problem in retryableSendProblems && status.outgoingError in retryableSendProblems
}

internal fun Outbox.status(now: Long, clock: Clock, uncertain: Boolean) = when {
    heldSeparate -> "On hold"
    uncertain -> "Delivery not confirmed"
    state == "queued" -> {
        val prefix = when {
            needsSignIn -> "$SIGN_IN_TO_SEND · Due "
            due > now -> "Sends "
            overdue(now, clock) -> "Overdue · "
            else -> "Waiting to send · Due "
        }
        prefix + clock.full(due) + if (doneAfterSend) " · Done after sending" else ""
    }
    state == "sending" -> "Sending now"
    state == "failed" -> "Not sent"
    else -> "Delivery not confirmed"
}

internal fun LazyListScope.outbox(vm: Mailbox, clock: Clock) {
    val waiting = vm.shownOutbox
    if (waiting.isEmpty() && vm.boxProblem == null) item("empty") { EmptyOutbox(vm) }
    val labels = waiting.map { it.actionLabel }
    val counts = labels.groupingBy { it }.eachCount()
    // A new time brings a new ticket. The row stays the same one, and keeps focus.
    itemsIndexed(waiting, { _, item -> arrayListOf(item.accountId, item.draftId) }) { index, item ->
        val label = labels[index]
        val position = if (counts.getValue(label) > 1) "${index + 1} of ${waiting.size}" else null
        OutboxItem(vm, item, clock, label, position, Modifier.animateItem())
    }
}

@Composable private fun EmptyOutbox(vm: Mailbox) {
    val account = vm.filter
    fun current() = vm.place == Place.Outbox && vm.filter == account && !vm.searching &&
        vm.query.isEmpty() && vm.opened == null && vm.selected == null
    if (!current()) return
    key(vm, account) {
        // Another account's queued mail can cause frequent refreshes. Keep this empty view in place.
        val ready = vm.outboxLoaded
        var shown by remember { mutableStateOf(false) }
        if (ready) SideEffect { shown = true }
        if (!ready && !shown) Waiting("Loading Outbox")
        else EmptyResult("Nothing waiting to send", announce = false) {
            EmptyAction("Open Sent", enabled = ready) {
                if (current() && vm.outboxLoaded && vm.shownOutbox.isEmpty()) vm.goTo(MailCommand.Sent)
            }
        }
    }
}

private val Outbox.actionLabel: String
    get() = listOfNotNull(subject.ifBlank { "No subject" }, separateCount?.let { "$it separate emails" }, toLine, fromLine)
        .joinToString(", ")

@Composable private fun OutboxItem(vm: Mailbox, item: Outbox, clock: Clock, name: String, position: String?, modifier: Modifier) {
    val send = vm.uncertain(item)
    var again by remember(item.ticket, item.state, item.separateCount, send) { mutableStateOf(false) }
    val status = item.status(vm.minute, clock, send != null)
    val group = item.separateCount
    val label = if (position == null) name else "$name, ${vm.listAccountName(item.accountId)}, $status, $position"
    Column(modifier.fillMaxWidth().padding(horizontal = Edge)) {
        Entry(vm, item.accountId, item.subject.ifBlank { "No subject" },
            if (group == null) status else "$group separate emails · $status", preview = item.toLine, previewLines = Int.MAX_VALUE)
        item.fromLine?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium) }
        when {
            item.heldSeparate -> {
                val warning = "Spoke hasn’t sent any of these copies. The original may have changed or been sent elsewhere. " +
                    "Check your provider’s Drafts and Sent."
                when {
                    send != null -> Problem(warning, action = "Edit draft") { again = true }
                    item.state == "failed" && item.ticket.isNotBlank() ->
                        Problem(warning, action = "Edit draft") { vm.recover(item) }
                    else -> Problem(warning, action = "Refresh Outbox", perform = vm::loadBoxes)
                }
            }
            group != null && (send != null || item.state != "queued") ->
                Problem("Refresh to check individual copies.", action = "Refresh Outbox", perform = vm::loadBoxes)
            send == null && item.state == "sending" -> {}
            send == null && item.ticket.isBlank() && item.state in setOf("queued", "failed") ->
                Problem("Couldn’t load send details.", action = "Refresh Outbox", perform = vm::loadBoxes)
            send == null && item.state == "queued" ->
                QueuedActions(vm, item, clock, label, if (group == null) "Cancel and edit" else "Cancel all and edit")
            send == null && item.state == "failed" -> Problem("The provider did not accept this message.", action = "Edit and send again") { vm.recover(item) }
            else -> {
                // Sending it again could deliver it twice, so looking comes first. Mail servers need not keep a copy in Sent.
                val copied = vm.account(item.accountId)?.provider?.standard != true
                val edit = send?.let { "Edit it again" to { again = true } }
                val text = when {
                    send?.replied == true -> "It may have been sent. A recipient has replied to it."
                    copied -> "It may have been sent. Check Sent first."
                    else -> "It may have been sent. Sent might not show it, so ask the recipient first."
                }
                if (copied) Problem(text, action = "Open Sent", other = edit) { vm.openSent(item.accountId) }
                else Problem(text, action = edit?.first) { again = true }
            }
        }
    }
    if (again && send != null) {
        if (item.heldSeparate) Confirm("Stop this send and edit the draft?",
            "The original may already have been sent elsewhere. Check your provider’s Drafts and Sent first.",
            "Stop and edit", { again = false }) { vm.editAgain(send, item) }
        else Confirm("Edit this message again?",
            "It may already have been delivered. If you send it again, people could receive it twice.", "Edit again", { again = false }) { vm.editAgain(send) }
    }
}

/** Moves a queued message or takes it back. [label] tells screen readers which one. Nothing happens once [current] is false. */
@Composable internal fun QueuedActions(vm: Mailbox, item: Outbox, clock: Clock, label: String, cancel: String,
                                       current: () -> Boolean = { true }) {
    // When the time choices opened. They close if the message starts sending or changes elsewhere.
    var choosing by remember(item.ticket, item.state, item.separateCount) { mutableStateOf<Long?>(null) }
    val ready = vm.canChangeSend(item)
    val needsWake = vm.needsDeliveryWake(item)
    val changeTime = if (item.separateCount == null) "Change time" else "Change time for all"
    if (needsWake) Problem("Keep Spoke open to send.")
    else if (vm.place == Place.Outbox && ready && item.overdue(vm.minute, clock) && vm.hasAutomaticRetry(item)) {
        Text("Spoke retries automatically. Don’t resend.", style = MaterialTheme.typography.bodyMedium)
    }
    FlowRow(Flush) {
        TextButton(onClick = { if (current()) choosing = vm.now() }, Modifier.semantics { contentDescription = "$changeTime, $label" }, ready) {
            Text(changeTime)
        }
        TextButton(onClick = { if (current()) vm.recover(item) }, Modifier.semantics { contentDescription = "$cancel, $label" }, ready) {
            Text(cancel)
        }
        if (needsWake) TextButton(
            onClick = { if (current()) vm.retryDeliveryWake(item) },
            modifier = Modifier.semantics { contentDescription = "Retry scheduling, $label" },
        ) { Text("Retry scheduling") }
    }
    choosing?.let { start ->
        val due = clock.mailDate(item.due)
        val summary = when {
            due == null -> null
            item.due > start -> "Scheduled for ${clock.full(item.due)}"
            else -> "Was due ${clock.full(item.due)}"
        }
        val title = item.separateCount?.let { "Change send time for $it emails" } ?: "Change send time"
        TimeSheet(title, queuedTimes(due, clock.at(start)), start, { choosing = null }, current = item.due,
            summary = listOfNotNull(summary, SEND_TIME_NOTE), earliest = { vm.now() + SEND_LEAD }) {
            choosing = null
            if (current()) vm.reschedule(item, it)
        }
    }
}

// Settings

@Composable internal fun PreviewChoice(vm: Mailbox, dismiss: () -> Unit) {
    Choice("Message preview", InboxPreview.entries.map { it to it.title }, vm.settings.preview, dismiss = dismiss) {
        vm.change(vm.settings.copy(preview = it))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun SettingsPage(vm: Mailbox, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val activity = LocalActivity.current
    val settings = vm.settings
    val scroll = rememberScrollState()
    var preview by rememberSaveable { mutableStateOf(false) }
    var undoSend by rememberSaveable { mutableStateOf(false) }
    var left by rememberSaveable { mutableStateOf(false) }
    var right by rememberSaveable { mutableStateOf(false) }
    var licenses by rememberSaveable { mutableStateOf(false) }
    var pairing by rememberSaveable { mutableStateOf(false) }
    if (pairing) { PairingPage(vm.pairing, messages, modifier, close = { pairing = false }); return }
    var counting by rememberSaveable { mutableStateOf<String?>(null) }
    val labeling = vm.labeling
    val counted = counting?.let(vm::account)
    if (licenses) { LicensesPage(modifier) { licenses = false }; return }
    var tracked by rememberSaveable { mutableStateOf<String?>(null) }
    tracked?.let(vm::account)?.let { TrackingPage(vm, it, messages, modifier) { tracked = null }; return }
    if (labeling != null) { LabelsPage(vm, labeling, messages, modifier); return }
    vm.writing.page?.let { WritingPage(vm, vm.writing, it, messages, modifier); return }
    if (counted != null) { RecordPage(vm, counted, messages, modifier) { counting = null }; return }
    if (vm.changingAddress) AlertDialog(onDismissRequest = {}, title = { Text("Updating address…") }, confirmButton = {})
    Scaffold(modifier, topBar = {
        Bar(scroll.canScrollBackward) {
            TopAppBar(title = { Text("Settings", Modifier.semantics { heading() }) }, navigationIcon = {
                Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = vm::back)
            })
        }
    }, bottomBar = {
        // Keep actions from the previous page clear of the last visible account.
        if (messages.currentSnackbarData != null) SnackbarHost(messages, Modifier.navigationBarsPadding())
    }) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(bottom = 24.dp)) {
            Section("Accounts")
            vm.accounts.forEach { AccountSettings(vm, it, activity) }
            if (!vm.sample) AddAccount(vm)
            // What covers every mailbox comes first. Each section after it has one line for each mailbox.
            Section("Mail list")
            keyboardHelpItem()?.let { Line(it.text, onClick = it.action) }
            Preference("Message preview", settings.preview.title) { preview = true }
            Toggle("Mark as read when opened", settings.markReadOnOpen) {
                vm.change(settings.copy(markReadOnOpen = it))
            }
            Preference("Swipe right", settings.right.title) { right = true }
            Preference("Swipe left", settings.left.title) { left = true }
            Section("Sending")
            Preference("Undo send", settings.undoSend.title) { undoSend = true }
            Section("Suggestions")
            Text("Summaries and replies, written on this device", Modifier.padding(horizontal = Edge, vertical = 4.dp),
                MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            WritingSettings(vm, vm.writing)
            vm.device?.let { DeviceModelSettings(it, vm.accounts, vm.writerInstallation) }
            PairingLine { pairing = true }
            vm.endpoints?.let { client ->
                Section("Model providers")
                vm.accounts.filter { it.sample == vm.sample }.forEach { account -> EndpointSettings(client, account) }
            }
            Section("Delivery options")
            vm.accounts.forEach { TrackingLine(vm, it) { tracked = it.id } }
            vm.alerts?.let { ReminderAlertSettings(vm, it) }
            Section(ORGANIZE)
            LabelSettings(vm)
            Section("Inbox Zero")
            RecordSettings(vm) { counting = it }
            Section("About")
            LocalUpdates.current?.let { updates ->
                Line("Spoke ${BuildConfig.VERSION_NAME}", detail = updates.label) { updates.show() }
            }
            HelpLinks(vm)
            Line("Open-source licenses") { licenses = true }
        }
    }
    if (preview) PreviewChoice(vm) { preview = false }
    if (undoSend) Choice("Undo send", UndoSend.entries.map { it to it.title }, settings.undoSend,
        dismiss = { undoSend = false }) { vm.change(settings.copy(undoSend = it)) }
    val swipes = Swipe.entries.map { it to it.title }
    if (left) Choice("Swipe left", swipes, settings.left, dismiss = { left = false }) { vm.change(settings.copy(left = it)) }
    if (right) Choice("Swipe right", swipes, settings.right, dismiss = { right = false }) { vm.change(settings.copy(right = it)) }
}

/** Keep the value beside its label when both fit on one line. */
@Composable private fun Preference(title: String, value: String, choose: () -> Unit) {
    FlowRow(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = choose)
        .heightIn(min = 48.dp).padding(horizontal = Edge, vertical = 8.dp),
        horizontalArrangement = Arrangement.SpaceBetween, verticalArrangement = Arrangement.Center) {
        Text(title, Modifier.padding(end = 12.dp), style = MaterialTheme.typography.bodyLarge)
        Text(value, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)
    }
}

/** The notices that the licenses of the software in this app ask for. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun LicensesPage(modifier: Modifier, close: () -> Unit) {
    val assets = LocalContext.current.assets
    val parts by produceState<List<String>?>(null, assets) {
        value = withContext(Dispatchers.IO) {
            try {
                assets.open("ThirdPartyNotices.txt").bufferedReader().use { it.readText() }
                    .split(Regex("\n{2,}")).filter { it.isNotBlank() }
            } catch (_: IOException) { emptyList() }
        }
    }
    val list = rememberLazyListState()
    BackHandler(onBack = close)
    Scaffold(modifier, topBar = {
        Bar(list.canScrollBackward) {
            TopAppBar(title = { Text("Open-source licenses", Modifier.semantics { heading() }) }, navigationIcon = {
                Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = close)
            })
        }
    }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding()), list, PaddingValues(Edge, 8.dp, Edge, padding.calculateBottomPadding() + 24.dp)) {
            if (parts == null) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
            else if (parts.isNullOrEmpty()) item { Text("Couldn’t open the bundled notices.") }
            items(parts.orEmpty()) { SelectionContainer { Text(it, Modifier.padding(bottom = 12.dp), style = MaterialTheme.typography.bodySmall) } }
        }
    }
}

@Composable internal fun Section(title: String) = Heading(title, Modifier.padding(horizontal = Edge).padding(top = 24.dp, bottom = 4.dp))

@Composable internal fun Toggle(title: String, checked: Boolean, modifier: Modifier = Modifier, change: (Boolean) -> Unit) =
    Line(title, modifier.toggleable(checked, role = Role.Switch, onValueChange = change), trailing = {
        Switch(checked, onCheckedChange = null, Modifier.padding(start = 16.dp))
    })

/** How this device reaches the mailbox. Sample mail reaches nothing. */
private val Account.access get() = when {
    sample -> null
    provider == Provider.pop3 -> "POP3"
    provider == Provider.imap -> "IMAP"
    else -> provider.company
}

/** One mailbox: who it is and how it is reached, then what is wrong, then what can be done about it. */
@Composable private fun AccountSettings(vm: Mailbox, account: Account, activity: Activity?) {
    val health = vm.sync.health[account.id]
    val problem = health?.problem
    val label = vm.labels.getValue(account.id)
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val access = account.access
    // Large text leaves the whole line to the address.
    val below = LocalDensity.current.fontScale >= 1.3f
    HStack(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = Edge, vertical = 8.dp).semantics(mergeDescendants = true) {},
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(label, style = type.titleMedium)
            if (account.email != label) Text(account.email, color = quiet, style = type.bodyMedium)
            if (access != null && below) Text(access, color = quiet, style = type.bodyMedium)
            if (!account.sample) {
                val clock = rememberClock()
                val synced = health?.status?.lastSyncedAt
                val checked = health?.status?.inboxCheckedAt
                remember(clock, synced, checked, vm.minute) { clock.lastSync(synced, vm.now(), checked) }?.let {
                    Text(it, color = quiet, style = type.bodyMedium)
                }
                if (health?.refreshProblem == null) health?.status?.historyNote(vm.now(), clock)?.let {
                    Text(it, color = quiet, style = type.bodyMedium)
                }
            }
        }
        if (access != null && !below) Text(access, color = quiet, style = type.bodyMedium)
    }
    val reconnect = vm.reconnectProblem(account)
    if (reconnect != null) SignInProblem(reconnect, Modifier.padding(horizontal = Edge))
    if (problem != null && problem != "addressChanged" && (reconnect == null ||
        problem !in setOf("unauthorized", "denied", "otherAccount", reconnect))) {
        Problem(MailError(problem).description, Modifier.padding(horizontal = Edge))
    }
    if (account.canChangeAddress) AddressChangeSettings(vm, account)
    if (!account.sample) FlowRow(CellInset) {
        val ready = vm.signingIn == null
        val refreshing = account.id in vm.sync.refreshingAccounts
        TextButton(
            onClick = { vm.sync.refreshAccount(account) },
            enabled = ready && !vm.removing && !vm.changingAddress && vm.sync.canRefresh(account),
            modifier = Modifier.semantics { contentDescription = if (refreshing) "Refreshing $label" else "Refresh $label" },
        ) { Text(if (refreshing) "Refreshing…" else "Refresh") }
        if (vm.available(account.provider)) TextButton(enabled = ready && activity != null, onClick = {
            if (account.provider.standard) vm.connectServers(account) else vm.signIn(activity!!, account.provider, account)
        }) { Text("Sign in again") }
        AccessReview(vm, account, ready)
        ImageSettingsButton(vm, account, ready)
        TextButton(enabled = ready, onClick = { vm.removal = Removal(account, unsent = false) }) { Text("Remove account") }
    }
}

// Adding a mailbox

internal const val MAIL_ACCESS = "Spoke reads, organizes and sends mail. A copy stays on this device."

/** A provider's own window is open. Nothing else starts until it answers or someone cancels. */
@Composable internal fun SignInProgress(vm: Mailbox, provider: Provider, inset: Dp = Edge) {
    HStack(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = inset, end = (inset - 12.dp).coerceAtLeast(0.dp)),
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        // The text beside it already says what is happening.
        CircularProgressIndicator(Modifier.size(24.dp).clearAndSetSemantics {}, strokeWidth = 2.5.dp)
        Text("Waiting for ${provider.company}…", Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.bodyLarge)
        TextButton(onClick = vm.cancelSignIn) { Text("Cancel") }
    }
}

/** Adds a mailbox beside the ones in Settings, or shows the sign-in that one of them is waiting for. */
@Composable private fun AddAccount(vm: Mailbox) {
    val pending = vm.signingIn
    if (pending != null) SignInProgress(vm, pending)
    else Line("Add account", icon = Icons.Outlined.Add) { vm.connectServers() }
}

@Composable private fun HelpLinks(vm: Mailbox) {
    val browser = LocalUriHandler.current
    fun read(page: String) {
        try {
            browser.openUri("https://spoke.alvinhua.ng/$page")
        } catch (_: IllegalArgumentException) {
            vm.notice = Notice("No browser found. Visit spoke.alvinhua.ng/$page.")
        } catch (_: SecurityException) {
            vm.notice = Notice("This device blocks browser links.")
        }
    }
    FlowRow(Modifier.padding(horizontal = Edge).then(Flush)) {
        TextButton(onClick = { read("privacy") }) { Text("Privacy") }
        TextButton(onClick = { read("support") }) { Text("Support") }
    }
}

// First run

private const val PREVIEW_TAG = "welcome-preview"

/** The launcher icon at text size, then the name. It is the page's heading only where there is no room for the [headline]. */
@Composable private fun Wordmark(headline: Boolean) {
    HStack(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(28.dp).clip(RoundedCornerShape(8.dp)), contentAlignment = Alignment.Center) {
            // A launcher shows the middle two thirds of these layers.
            for (layer in listOf(R.drawable.icon_background, R.drawable.icon_foreground)) {
                Image(painterResource(layer), contentDescription = null, modifier = Modifier.requiredSize(42.dp))
            }
        }
        Text("Spoke", if (headline) Modifier else Modifier.semantics { heading() },
            style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
    }
}

/** Leave room for the address and Continue on short screens. */
@Composable private fun WelcomeIntro(headline: Boolean, summary: String?, size: TextUnit, modifier: Modifier = Modifier) {
    Column(modifier) {
        Wordmark(headline)
        if (headline) Text(buildAnnotatedString {
            append("Set up email")
            withStyle(SpanStyle(LocalPalette.current.unreadMarker)) { append(".") }
        }, Modifier.padding(top = 20.dp).semantics { heading() }, style = MaterialTheme.typography.headlineMedium.copy(
            fontSize = size, lineHeight = 1.06.em, letterSpacing = (-0.035).em, fontWeight = FontWeight.Bold))
        if (summary != null) Text(summary, Modifier.padding(top = 12.dp),
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)
    }
}

/** Real screens at about the size they are shown, because at full size both take 25 MB. */
private suspend fun Context.preview(id: Int, pixels: Int, shown: Float): ImageBitmap? = withContext(Dispatchers.IO) {
    var sample = 1
    while (pixels / (sample * 2) >= shown) sample *= 2
    BitmapFactory.decodeResource(resources, id, BitmapFactory.Options().apply { inSampleSize = sample })?.asImageBitmap()
}

/**
 * The app on a desk and a phone, only to look at. The edges fade where the window cuts it off.
 * [images] outlives this preview, which comes and goes with the keyboard.
 */
@Composable private fun WelcomePreview(images: MutableMap<Int, ImageBitmap>, below: Boolean, modifier: Modifier = Modifier) {
    val end = if (LocalLayoutDirection.current == LayoutDirection.Rtl) Brush.horizontalGradient(0f to Color.Transparent, 0.12f to Color.Black)
        else Brush.horizontalGradient(0.88f to Color.Black, 1f to Color.Transparent)
    BoxWithConstraints(modifier.testTag(PREVIEW_TAG).clipToBounds()
        .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
        .drawWithContent {
            drawContent()
            drawRect(end, blendMode = BlendMode.DstIn)
            drawRect(Brush.verticalGradient(0.86f to Color.Black, 1f to Color.Transparent), blendMode = BlendMode.DstIn)
        }) {
        val context = LocalContext.current
        @Composable fun Screen(id: Int, pixels: Int, aspect: Float, x: Dp, y: Dp, width: Dp, tilt: Float, corner: Dp) {
            val shown = with(LocalDensity.current) { width.toPx() }
            LaunchedEffect(id) { if (id !in images) context.preview(id, pixels, shown)?.let { images[id] = it } }
            val line = DarkPalette.colors.outlineVariant
            Box(Modifier.wrapContentSize(Alignment.TopStart, unbounded = true).offset(x, y).size(width, width / aspect).graphicsLayer {
                rotationZ = tilt
                shadowElevation = 16.dp.toPx()
                shape = RoundedCornerShape(corner)
                clip = true
            }.background(DarkPalette.colors.surface).border(1.5.dp, line, RoundedCornerShape(corner))) {
                images[id]?.let { Image(it, contentDescription = null, modifier = Modifier.fillMaxSize(), contentScale = ContentScale.Crop,
                    filterQuality = FilterQuality.Medium) }
            }
        }
        val desk = if (below) maxWidth * 1.2f else minOf(maxWidth * 1.3f, maxHeight * 1.2f)
        val deskAspect = 2432f / 1544
        // Tilting lifts one corner by about a twenty-fifth of the width.
        val top = if (below) desk * 0.05f + 8.dp else (maxHeight - desk / deskAspect) / 2 - 24.dp
        Screen(R.drawable.welcome_inbox, 2432, deskAspect, Edge, top, desk, -4.6f, 14.dp)
        val phone = minOf(maxWidth * 0.3f, desk * 0.26f)
        Screen(R.drawable.welcome_thread, 1078, 1078f / 2338, minOf(maxWidth - phone - 32.dp, Edge + desk - phone * 0.7f),
            top + desk / deskAspect * 0.4f, phone, 6f, 20.dp)
    }
}

@Composable internal fun ConnectionButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true,
                                        icon: @Composable () -> Unit, onClick: () -> Unit) {
    OutlinedButton(onClick, modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = enabled,
        shape = MaterialTheme.shapes.medium, contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface)) {
        icon()
        // Balance the leading icon so both provider names stay centered as the type grows.
        Text(text, Modifier.weight(1f).padding(horizontal = 10.dp), textAlign = TextAlign.Center,
            style = MaterialTheme.typography.titleMedium)
        Spacer(Modifier.width(20.dp))
    }
}

@Composable internal fun ProviderButton(provider: Provider, enabled: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    ConnectionButton("Sign in with ${provider.company}", modifier, enabled, icon = {
        val mark = if (provider == Provider.gmail) R.drawable.google_sign_in else R.drawable.microsoft_sign_in
        Image(painterResource(mark), contentDescription = null, modifier = Modifier.size(20.dp))
    }, onClick = onClick)
}

@Composable internal fun Welcome(vm: Mailbox, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    var pairing by rememberSaveable { mutableStateOf(false) }
    if (pairing) { PairingPage(vm.pairing, messages, modifier, close = { pairing = false }); return }
    MaterialTheme(LocalPalette.current.welcome) { WelcomePage(vm, messages, modifier) { pairing = true } }
}

@Composable private fun WelcomePage(vm: Mailbox, messages: SnackbarHostState, modifier: Modifier, openPairing: () -> Unit) {
    val setup = vm.welcome
    BackHandler(vm.signingIn != null || setup.route != null) { if (vm.signingIn != null) vm.cancelSignIn() else setup.back() }
    val scroll = rememberScrollState()
    RevealSetup(setup, scroll)
    val images = remember { mutableStateMapOf<Int, ImageBitmap>() }
    val showPairing by produceState(false, vm) { value = vm.pairing.needsRemovalControls() }
    val ground = MaterialTheme.colorScheme.background
    // Also cover the strips beside this page that a display cutout leaves to the window.
    Scaffold(modifier.drawBehind { drawRect(ground, Offset(-size.width, 0f), Size(size.width * 3, size.height)) }, bottomBar = {
        if (showPairing && vm.signingIn == null) Box(Modifier.fillMaxWidth().navigationBarsPadding(), contentAlignment = Alignment.Center) {
            TextButton(onClick = openPairing) { Text("Paired computer") }
        }
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) {
            // Arrange by the size without the keyboard. Switching layouts as it opens would drop the focused field.
            val width = maxWidth
            val height = maxHeight
            val largeText = LocalDensity.current.fontScale >= 1.3f
            val short = height < 480.dp
            val entry = if (largeText) 440.dp else 392.dp
            val margin = (width * 0.05f).coerceIn(Edge, 72.dp)
            val beside = !largeText && short && width >= 560.dp
            val wide = !short && width - margin - entry - Edge >= 320.dp
            // The choices that follow the address matter more than what came before them.
            val choosing = setup.route != null || vm.signingIn != null
            val headline = beside || height >= if (largeText) 540.dp else 360.dp
            val summaryHeight = if (beside) 300.dp else if (largeText) 800.dp else 440.dp
            val summary = if ((wide || !choosing) && height >= summaryHeight) setup.supportedMail else null
            if (wide) WelcomePreview(images, below = false,
                Modifier.align(Alignment.CenterEnd).width(width - margin - entry - Edge).fillMaxHeight())
            BoxWithConstraints(Modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.Center) {
                val page = Modifier.verticalScroll(scroll).fillMaxWidth().heightIn(min = maxHeight)
                val visible = constraints.maxHeight
                if (beside) {
                    // Keep the address and its button in view on a landscape phone.
                    HStack(page.padding(horizontal = Edge, vertical = 16.dp), Arrangement.spacedBy(32.dp), Alignment.CenterVertically) {
                        WelcomeIntro(headline, summary, 30.sp, Modifier.weight(1f))
                        Box(Modifier.width(minOf(344.dp, (width - Edge * 2 - 32.dp) * 0.55f))) { AddressEntry(vm, setup) }
                    }
                } else {
                    var filled by remember { mutableIntStateOf(0) }
                    Column(page, if (wide) Arrangement.Center else Arrangement.Top, if (wide) Alignment.Start else Alignment.CenterHorizontally) {
                        Column(Modifier.onSizeChanged { filled = it.height }
                            .padding(start = if (wide) margin else Edge, end = Edge, top = if (short) 16.dp else 24.dp, bottom = 16.dp)
                            .widthIn(max = entry).fillMaxWidth(), Arrangement.spacedBy(if (short) 16.dp else 24.dp)) {
                            WelcomeIntro(headline, summary, when {
                                wide -> if (largeText) 36.sp else 48.sp
                                largeText -> 24.sp
                                width < 360.dp -> 34.sp
                                else -> 40.sp
                            })
                            AddressEntry(vm, setup)
                        }
                        // A shallow crop shows only the toolbar.
                        val room = with(LocalDensity.current) { (visible - filled).toDp() }
                        if (!wide && !choosing && !largeText && filled > 0 && room >= maxOf(160.dp, width * 0.6f)) {
                            WelcomePreview(images, below = true, Modifier.fillMaxWidth().height(room))
                        }
                    }
                }
            }
        }
    }
}
