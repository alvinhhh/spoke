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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.io.IOException
import kotlinx.coroutines.Dispatchers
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

internal fun LazyListScope.drafts(vm: Mailbox, clock: Clock) {
    problem(vm)
    val drafts = vm.shownDrafts
    if (drafts.isEmpty() && vm.boxProblem == null) item("empty") { Empty("No drafts") }
    items(drafts, { arrayListOf(it.accountId, it.id) }) { draft ->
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

internal fun LazyListScope.outbox(vm: Mailbox, clock: Clock) {
    problem(vm)
    val waiting = vm.shownOutbox
    if (waiting.isEmpty() && vm.boxProblem == null) item("empty") { Empty("Nothing waiting to send") }
    items(waiting, { arrayListOf(it.accountId, it.draftId, it.ticket) }) { item -> OutboxItem(vm, item, clock, Modifier.animateItem()) }
}

private fun LazyListScope.problem(vm: Mailbox) {
    val code = vm.boxProblem ?: return
    item("problem") { Problem(MailError(code).description, Modifier.padding(horizontal = Edge), "Try again", perform = vm::loadBoxes) }
}

@Composable private fun OutboxItem(vm: Mailbox, item: Outbox, clock: Clock, modifier: Modifier) {
    var again by remember { mutableStateOf(false) }
    val send = vm.uncertain(item)
    Column(modifier.fillMaxWidth().padding(horizontal = Edge)) {
        Entry(vm, item.accountId, item.subject.ifBlank { "No subject" }, when (item.state) {
            "queued" -> if (item.due > vm.minute) "Sends ${clock.sent(item.due, vm.minute)}" else "Waiting to send"
            "sending" -> "Sending now"
            "failed" -> "Not sent"
            else -> "Delivery not confirmed"
        })
        when (item.state) {
            "queued" -> TextButton(onClick = { vm.recover(item) }, Flush) { Text("Stop and edit") }
            "sending" -> {}
            "failed" -> Problem("The provider did not accept this message.", action = "Edit and send again") { vm.recover(item) }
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
    var left by remember { mutableStateOf(false) }
    var right by remember { mutableStateOf(false) }
    var licenses by rememberSaveable { mutableStateOf(false) }
    var pairing by rememberSaveable { mutableStateOf(false) }
    if (pairing && vm.sample) { PairingPage(vm.pairing, messages, modifier, close = { pairing = false }); return }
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
            Line("Message preview", detail = settings.preview.title) { preview = true }
            Line("Swipe right", detail = settings.right.title) { right = true }
            Line("Swipe left", detail = settings.left.title) { left = true }
            Section("Suggestions")
            Text("Summaries and replies, written on this device", Modifier.padding(horizontal = Edge, vertical = 4.dp),
                MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            WritingSettings(vm, vm.writing)
            vm.device?.let { DeviceModelSettings(it, vm.accounts, vm.writerInstallation) }
            if (vm.sample) PairingLine { pairing = true }
            vm.endpoints?.let { client ->
                Section("Composer endpoints")
                vm.accounts.filter { it.sample }.forEach { account -> EndpointSettings(client, account) }
            }
            Section("Delivery tracking")
            vm.accounts.forEach { TrackingLine(vm, it) { tracked = it.id } }
            vm.alerts?.let { ReminderAlertSettings(vm, it) }
            Section(ORGANIZE)
            LabelSettings(vm)
            Section("Inbox Zero")
            RecordSettings(vm) { counting = it }
            if (vm.signingIn == null && !vm.changingAddress) {
                Section("Sample mail")
                if (vm.sample) Line("Close sample mail", detail = "Mail delivery is simulated.") { vm.leaveSample() }
                else Line("Open sample mail", detail = "Kept apart from your accounts") { vm.openSample() }
            }
            Section("About")
            HelpLinks(vm)
            Line("Open-source licenses") { licenses = true }
        }
    }
    if (preview) PreviewChoice(vm) { preview = false }
    val swipes = Swipe.entries.map { it to it.title }
    if (left) Choice("Swipe left", swipes, settings.left, dismiss = { left = false }) { vm.change(settings.copy(left = it)) }
    if (right) Choice("Swipe right", swipes, settings.right, dismiss = { right = false }) { vm.change(settings.copy(right = it)) }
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
        TextButton(enabled = ready, onClick = { vm.removal = Removal(account, unsent = false) }) { Text("Remove account") }
    }
}

// Adding a mailbox

/** Google wants an app to say this right before its sign-in opens. */
private const val ACCESS = "Spoke reads, organizes and sends mail for the account you choose, and keeps a copy on this device."
private const val SERVERS = "iCloud, Yahoo and other IMAP or POP3 mail"
private const val NO_SIGN_INS = "Gmail and Outlook sign-in are unavailable in this build."

@Composable private fun Say(text: String, style: TextStyle = MaterialTheme.typography.bodyMedium) =
    Text(text, Modifier.padding(horizontal = Edge, vertical = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = style)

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
    Say(ACCESS)
    val pending = vm.signingIn
    if (pending != null) SignInProgress(vm, pending) else {
        providers.forEach { Line("Add ${it.company} account", icon = Icons.Outlined.Add) { if (activity != null) vm.signIn(activity, it) } }
        Line(if (providers.isEmpty()) "Connect to mail server" else "Add other account", detail = SERVERS, icon = Icons.Outlined.Add) {
            vm.connectServers()
        }
    }
    if (providers.isEmpty()) Say(NO_SIGN_INS)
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
    HStack(Modifier.padding(horizontal = Edge), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Box(Modifier.size(40.dp).clip(MaterialTheme.shapes.medium)) {
            Image(painterResource(R.drawable.icon_background), contentDescription = null, modifier = Modifier.fillMaxSize())
            Image(painterResource(R.drawable.icon_foreground), contentDescription = null, modifier = Modifier.fillMaxSize().scale(1.45f))
        }
        Text("Spoke", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
    }
}

/** Whose screen this is, what to do on it, and what that lets Spoke do. */
@Composable private fun Introduction(providers: Boolean) {
    Wordmark()
    Text(if (providers) "Choose your email provider" else "Add your email account",
        Modifier.padding(horizontal = Edge).padding(top = 24.dp).semantics { heading() }, style = MaterialTheme.typography.headlineMedium)
    Say(ACCESS, MaterialTheme.typography.bodyLarge)
}

/** The one filled kind of button on the first screen. */
@Composable private fun WelcomeButton(text: String, onClick: () -> Unit) =
    Button(onClick, Modifier.fillMaxWidth().heightIn(min = 56.dp), shape = MaterialTheme.shapes.medium) {
        Text(text, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
    }

/** A provider's own sign-in comes first, then an address typed by hand, then mail that is not real. */
@Composable private fun WelcomeChoices(vm: Mailbox, activity: Activity?) {
    val pending = vm.signingIn
    if (pending != null) { SignInProgress(vm, pending); return }
    val providers = vm.signIns()
    val opens = @Composable {
        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.padding(start = 16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 8.dp), Arrangement.spacedBy(12.dp)) {
        providers.forEach { provider -> WelcomeButton("Add ${provider.company} account") { if (activity != null) vm.signIn(activity, provider) } }
        if (providers.isEmpty()) WelcomeButton("Add account") { vm.connectServers() }
    }
    if (providers.isEmpty()) Say(SERVERS) else Line("Add other account", detail = SERVERS, trailing = opens) { vm.connectServers() }
    Line("Open sample mail", detail = "Try two fictional inboxes without signing in. Nothing is sent.", trailing = opens, onClick = vm::openSample)
    if (providers.isEmpty()) Say(NO_SIGN_INS)
}

@Composable internal fun Welcome(vm: Mailbox, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val activity = LocalActivity.current
    val providers = vm.signIns().isNotEmpty()
    Scaffold(modifier, snackbarHost = { SnackbarHost(messages) }) { padding ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
            val height = maxHeight
            val scroll = rememberScrollState()
            // A phone on its side has room for the choices beside the introduction, not below it. Large text needs the full width.
            if (maxWidth >= 560.dp && height < 480.dp && LocalDensity.current.fontScale < 1.3f) {
                HStack(Modifier.fillMaxSize().verticalScroll(scroll).padding(vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) { Introduction(providers); HelpLinks(vm) }
                    Column(Modifier.weight(1f)) { WelcomeChoices(vm, activity) }
                }
            } else {
                // At least as tall as the window, so that the links rest at its bottom edge until the page has to scroll.
                Column(Modifier.widthIn(max = 460.dp).fillMaxWidth().verticalScroll(scroll).heightIn(min = height)
                    .padding(top = if (height >= 720.dp) 48.dp else 16.dp, bottom = 16.dp)) {
                    Introduction(providers)
                    Spacer(Modifier.height(8.dp))
                    WelcomeChoices(vm, activity)
                    Spacer(Modifier.weight(1f))
                    HelpLinks(vm)
                }
            }
        }
    }
}
