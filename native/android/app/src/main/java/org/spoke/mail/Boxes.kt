package org.spoke.mail

import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Email
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

// Drafts and outbox

/** Neither problem keeps a draft from being edited, sent or discarded. */
internal const val MISSING_DRAFT = "The provider’s draft is missing. This copy is saved on this device."
internal const val REJECTED_DRAFT = "The provider did not accept this draft. This copy is saved on this device."

internal val DraftRow.copies get() = when {
    hasCc && hasBcc -> "Cc, Bcc"
    hasCc -> "Cc"
    hasBcc -> "Bcc"
    else -> null
}
internal val DraftRow.recipient get() = to.ifBlank { copies ?: "No recipient" }
internal val DraftRow.title get() = subject.ifBlank { "No subject" }

internal fun DraftRow.spokenLabel(account: String?, time: String) = listOfNotNull(
    account, recipient, copies?.takeIf { to.isNotBlank() }, title, preview, time, "Has files".takeIf { hasAttachments },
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
                preview = draft.preview, copies = draft.copies?.takeIf { draft.to.isNotBlank() },
                time = clock.brief(draft.updated, vm.minute), fullTime = fullTime, files = draft.hasAttachments)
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

internal fun Outbox.status(now: Long, clock: Clock, uncertain: Boolean) = if (uncertain) "Delivery not confirmed" else when (state) {
    "queued" -> (if (due > now) "Sends " else "Waiting to send · Due ") + clock.full(due) + if (doneAfterSend) " · Done after sending" else ""
    "sending" -> "Sending now"
    "failed" -> "Not sent"
    else -> "Delivery not confirmed"
}

internal fun LazyListScope.outbox(vm: Mailbox, clock: Clock) {
    val waiting = vm.shownOutbox
    if (waiting.isEmpty() && vm.boxProblem == null) item("empty") { Empty("Nothing waiting to send") }
    val labels = waiting.map { it.actionLabel }
    val counts = labels.groupingBy { it }.eachCount()
    // A new time brings a new ticket. The row stays the same one, and keeps focus.
    itemsIndexed(waiting, { _, item -> arrayListOf(item.accountId, item.draftId) }) { index, item ->
        val label = labels[index]
        val position = if (counts.getValue(label) > 1) "${index + 1} of ${waiting.size}" else null
        OutboxItem(vm, item, clock, label, position, Modifier.animateItem())
    }
}

private val Outbox.actionLabel: String
    get() = listOfNotNull(subject.ifBlank { "No subject" }, toLine, fromLine).joinToString(", ")

@Composable private fun OutboxItem(vm: Mailbox, item: Outbox, clock: Clock, name: String, position: String?, modifier: Modifier) {
    val send = vm.uncertain(item)
    var again by remember(item.ticket, send) { mutableStateOf(false) }
    val status = item.status(vm.minute, clock, send != null)
    val label = if (position == null) name else "$name, ${vm.listAccountName(item.accountId)}, $status, $position"
    Column(modifier.fillMaxWidth().padding(horizontal = Edge)) {
        Entry(vm, item.accountId, item.subject.ifBlank { "No subject" }, status, preview = item.toLine, previewLines = Int.MAX_VALUE)
        item.fromLine?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium) }
        when {
            send == null && item.state == "sending" -> {}
            send == null && item.ticket.isBlank() && item.state in setOf("queued", "failed") ->
                Problem("Couldn’t load send details.", action = "Refresh Outbox", perform = vm::loadBoxes)
            send == null && item.state == "queued" -> QueuedActions(vm, item, clock, label, "Cancel and edit")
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
    if (again && send != null) Confirm("Edit this message again?",
        "It may already have been delivered. If you send it again, people could receive it twice.", "Edit again", { again = false }) { vm.editAgain(send) }
}

/** Moves a queued message or takes it back. [label] tells screen readers which one. Nothing happens once [current] is false. */
@Composable internal fun QueuedActions(vm: Mailbox, item: Outbox, clock: Clock, label: String, cancel: String,
                                       current: () -> Boolean = { true }) {
    // When the time choices opened. They close if the message starts sending or changes elsewhere.
    var choosing by remember(item.ticket, item.state) { mutableStateOf<Long?>(null) }
    val ready = vm.canChangeSend(item)
    FlowRow(Flush) {
        TextButton(onClick = { if (current()) choosing = vm.now() }, Modifier.semantics { contentDescription = "Change time, $label" }, ready) {
            Text("Change time")
        }
        TextButton(onClick = { if (current()) vm.recover(item) }, Modifier.semantics { contentDescription = "$cancel, $label" }, ready) {
            Text(cancel)
        }
    }
    choosing?.let { start ->
        val due = clock.mailDate(item.due)
        val summary = when {
            due == null -> null
            item.due > start -> "Scheduled for ${clock.full(item.due)}"
            else -> "Was due ${clock.full(item.due)}"
        }
        TimeSheet("Change send time", queuedTimes(due, clock.at(start)), start, { choosing = null }, current = item.due,
            summary = summary, earliest = { vm.now() + SEND_LEAD }) {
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
            if (!vm.sample) SignInOptions(vm, activity)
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
            Section("Delivery tracking")
            vm.accounts.forEach { TrackingLine(vm, it) { tracked = it.id } }
            vm.alerts?.let { ReminderAlertSettings(vm, it) }
            Section(ORGANIZE)
            LabelSettings(vm)
            Section("Inbox Zero")
            RecordSettings(vm) { counting = it }
            Section("About")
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
    val problem = vm.sync.health[account.id]?.problem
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
        }
        if (access != null && !below) Text(access, color = quiet, style = type.bodyMedium)
    }
    if (problem != null && problem != "addressChanged") Problem(MailError(problem).description, Modifier.padding(horizontal = Edge))
    if (account.canChangeAddress) AddressChangeSettings(vm, account)
    if (!account.sample) FlowRow(CellInset) {
        val ready = vm.signingIn == null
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
private const val SERVERS = "IMAP or POP3"

/** The providers whose own sign-in this build can open. */
private fun Mailbox.signIns() = listOf(Provider.gmail, Provider.graph).filter { available(it) }

/** A provider's own window is open. Nothing else starts until it answers or someone cancels. */
@Composable private fun SignInProgress(vm: Mailbox, provider: Provider) {
    HStack(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = Edge, end = Edge - 12.dp),
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        // The text beside it already says what is happening.
        CircularProgressIndicator(Modifier.size(24.dp).clearAndSetSemantics {}, strokeWidth = 2.5.dp)
        Text("Waiting for ${provider.company}…", Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.bodyLarge)
        TextButton(onClick = vm::cancelSignIn) { Text("Cancel") }
    }
}

/** Ways to add a mailbox beside the ones that are here already, in Settings and in the account switcher. */
@Composable internal fun SignInOptions(vm: Mailbox, activity: Activity?) {
    val providers = vm.signIns()
    Text(MAIL_ACCESS, Modifier.padding(horizontal = Edge, vertical = 8.dp),
        color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    val pending = vm.signingIn
    if (pending != null) SignInProgress(vm, pending) else {
        providers.forEach { Line("Add ${it.company} account", icon = Icons.Outlined.Add) { if (activity != null) vm.signIn(activity, it) } }
        Line(SERVERS, icon = Icons.Outlined.Add) {
            vm.connectServers()
        }
    }
}

@Composable private fun HelpLinks(vm: Mailbox) {
    val browser = LocalUriHandler.current
    fun read(page: String) {
        try {
            browser.openUri("https://github.com/alvinhhh/spoke/blob/main/docs/$page.md")
        } catch (_: IllegalArgumentException) {
            vm.notice = Notice("No browser found. See github.com/alvinhhh/spoke.")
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

@Composable private fun Wordmark() {
    Text("Spoke", Modifier.semantics { heading() }, style = MaterialTheme.typography.displaySmall,
        fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
}

@Composable private fun WelcomeLetter(size: Dp) {
    Image(painterResource(R.drawable.welcome_letter), contentDescription = null,
        modifier = Modifier.size(size).testTag("welcome-letter"))
}

@Composable private fun ConnectionButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true,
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

@Composable private fun WelcomeChoices(vm: Mailbox) {
    val pending = vm.signingIn
    if (pending != null) {
        BackHandler(onBack = vm::cancelSignIn)
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            SignInProgress(vm, pending)
            Text(MAIL_ACCESS, Modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        }
        return
    }
    val activity = LocalActivity.current
    val providers = vm.signIns()
    // Keep the provider marks and labels aligned when any of the choices wraps.
    Column(Modifier.fillMaxWidth().height(IntrinsicSize.Max), Arrangement.spacedBy(12.dp)) {
        providers.forEach { provider ->
            ProviderButton(provider, enabled = activity != null, modifier = Modifier.weight(1f)) {
                vm.signIn(activity!!, provider)
            }
        }
        ConnectionButton(if (providers.isEmpty()) "Add email account" else "Other email account", modifier = Modifier.weight(1f),
            icon = { Icon(Icons.Outlined.Email, null, Modifier.size(20.dp)) }) { vm.connectServers() }
    }
}

@Composable internal fun Welcome(vm: Mailbox, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    var pairing by rememberSaveable { mutableStateOf(false) }
    if (pairing) { PairingPage(vm.pairing, messages, modifier, close = { pairing = false }); return }
    val showPairing by produceState(false, vm) { value = vm.pairing.needsRemovalControls() }
    Scaffold(modifier, bottomBar = {
        if (showPairing && vm.signingIn == null) Box(Modifier.fillMaxWidth().navigationBarsPadding(), contentAlignment = Alignment.Center) {
            TextButton(onClick = { pairing = true }) { Text("Paired computer") }
        }
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.Center) {
            val page = Modifier.verticalScroll(rememberScrollState()).heightIn(min = maxHeight).padding(horizontal = Edge, vertical = 16.dp)
            val largeText = LocalDensity.current.fontScale >= 1.3f
            val short = maxHeight < 480.dp
            val spacing = Arrangement.spacedBy(24.dp, Alignment.CenterVertically)
            if (!largeText && short && maxWidth >= 560.dp) {
                // Keep all three choices in view on a landscape phone.
                HStack(page, Arrangement.spacedBy(32.dp), Alignment.CenterVertically) {
                    Wordmark()
                    Box(Modifier.widthIn(max = 344.dp)) { WelcomeChoices(vm) }
                }
            } else if (!largeText && !short && maxWidth >= 720.dp) {
                val gap = (maxWidth * 0.06f).coerceIn(40.dp, 72.dp)
                val available = maxWidth - Edge * 2 - gap
                val choices = minOf(344.dp, available - 300.dp)
                val letter = minOf(400.dp, available - choices, maxHeight - 96.dp)
                HStack(page, Arrangement.spacedBy(gap), Alignment.CenterVertically) {
                    WelcomeLetter(letter)
                    Column(Modifier.width(choices), spacing, Alignment.CenterHorizontally) {
                        Wordmark()
                        WelcomeChoices(vm)
                    }
                }
            } else {
                val width = if (largeText) 440.dp else 344.dp
                val letter = minOf(232.dp, maxWidth * 0.56f, maxHeight * 0.32f, maxHeight - 360.dp)
                Column(Modifier.widthIn(max = width + Edge * 2).then(page), spacing, Alignment.CenterHorizontally) {
                    if (!largeText && !short) WelcomeLetter(letter)
                    Wordmark()
                    WelcomeChoices(vm)
                }
            }
        }
    }
}
