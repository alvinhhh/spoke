package org.spoke.mail

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** The widest comfortable column of text on a large window. */
internal val ReadingWidth = 640.dp

/** One thread. [back] is null while the list stays visible beside it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Conversation(vm: Mailbox, key: ThreadKey, modifier: Modifier = Modifier,
                                      messages: SnackbarHostState? = null, back: (() -> Unit)?) {
    val clock = rememberClock()
    val target = Target.One(key)
    val account = vm.account(key.accountId) ?: return
    val row = vm.page?.rows?.find { it.key == key }
    val starred = row?.starred ?: vm.messages.any { it.starred }
    val more = remember(key) { MoreState() }
    var allow by remember(key) { mutableStateOf(false) }
    val context = LocalContext.current
    Scaffold(modifier, topBar = {
        // The address stays in view while a long thread scrolls.
        TopAppBar(title = { AccountName(vm, account.id, text = account.email) }, navigationIcon = {
            if (back != null) IconButton(onClick = back) { Icon(Icons.AutoMirrored.Outlined.ArrowBack, "Back") }
        }, actions = {
            IconButton(onClick = { vm.act(target, Mutation.archive) }) { Icon(Symbols.Archive, "Archive") }
            IconButton(onClick = { vm.act(target, Mutation.trash) }) { Icon(Icons.Outlined.Delete, "Move to Trash") }
            Overflow(listOf(
                Item("Mark unread") { vm.act(target, Mutation.read(false)) },
                Item(if (starred) "Remove star" else "Star") { vm.act(target, Mutation.star(!starred)) },
                Item("Snooze") { more.snoozing = true },
            ) + moveItems(vm, target) + labelItem(vm, listOf(account.id), more) + listOfNotNull(
                row?.let { Item("Change group") { more.grouping = true } },
                Item("Summarize", vm.messages.isNotEmpty()) { if (account.id in vm.assisted) vm.summarize() else allow = true },
                Item("Share text", vm.messages.isNotEmpty()) {
                    val text = vm.messages.joinToString("\n\n") { "${it.sender}, ${clock.full(it.at)}\n\n${it.body.trim()}" }
                    context.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain")
                        .putExtra(Intent.EXTRA_TEXT, text).putExtra(Intent.EXTRA_SUBJECT, vm.messages.last().subject), null))
                },
            ))
        })
    }, bottomBar = { ReplyBar(vm, account) }, snackbarHost = { messages?.let { SnackbarHost(it) } }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding), contentPadding = PaddingValues(bottom = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            item("subject") {
                Column(Modifier.widthIn(max = ReadingWidth).fillMaxWidth().padding(horizontal = 16.dp)) {
                    HStack(Modifier.padding(top = 8.dp, bottom = 8.dp)) {
                        Text(vm.messages.lastOrNull()?.subject?.ifBlank { "No subject" }.orEmpty(), Modifier.weight(1f).semantics { heading() },
                            style = MaterialTheme.typography.headlineSmall)
                        if (starred) Icon(Icons.Default.Star, "Starred", Modifier.padding(start = 12.dp, top = 3.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    val labels = visibleLabels(vm.messages.flatMap { it.labels })
                    if (labels.isNotEmpty()) Text("Labels: ${labels.joinToString()}", style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                    vm.reminders.forEach { reminder ->
                        HStack(verticalAlignment = Alignment.CenterVertically) {
                            Text("Reminder ${clock.full(reminder.due)} if no one replies", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                            TextButton(onClick = { vm.dismiss(reminder) }) { Text("Remove") }
                        }
                    }
                    vm.threadProblem?.let { Problem(MailError(it).description) }
                    if (vm.messages.isEmpty() && vm.threadProblem == null) Waiting()
                    Summary(vm, clock)
                }
            }
            items(vm.messages, key = { it.id }) { message ->
                // A long thread opens at what is new. Earlier mail is one tap away.
                val open = message.unread || vm.messages.size <= 3 || message.id == vm.messages.last().id
                MessageView(vm, message, clock, open, Modifier.widthIn(max = ReadingWidth))
            }
        }
    }
    MoreDialogs(vm, target, more)
    if (more.grouping && row != null) Choice("Group", listOf<Pair<Group?, String>>(null to "Automatic") + Group.entries.map { it to it.title },
        Group.entries.find { it.name == row.category }, row.reason.ifBlank { null }?.let { "Now: $it" }, { more.grouping = false }) { vm.classify(key, it) }
    if (allow) AllowSuggestions(vm, account, { allow = false }) { vm.summarize() }
}

@Composable private fun ReplyBar(vm: Mailbox, account: Account) {
    val latest = vm.messages.lastOrNull { it.folder != "drafts" }
    val others = latest?.run { (listOf(from) + to + cc).filter { entry -> account.addresses.none { entry.contains(it, true) } }.distinct().size } ?: 0
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        FlowRow(Modifier.navigationBarsPadding().fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            Button(enabled = latest != null, onClick = { vm.compose(account.id, Mode.reply) }) {
                Icon(Symbols.Reply, null, Modifier.size(18.dp)); Text("Reply", Modifier.padding(start = 8.dp))
            }
            if (others > 1) TextButton(onClick = { vm.compose(account.id, Mode.replyAll) }) { Text("Reply all") }
            TextButton(enabled = latest != null, onClick = { vm.compose(account.id, Mode.forward) }) { Text("Forward") }
        }
    }
}

@Composable private fun MessageView(vm: Mailbox, message: Message, clock: Clock, open: Boolean, modifier: Modifier) {
    var expanded by rememberSaveable(message.id) { mutableStateOf(open) }
    var quoted by rememberSaveable(message.id) { mutableStateOf(false) }
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    val (text, quote) = remember(message.body) { splitQuote(message.body) }
    Column(modifier.fillMaxWidth()) {
        HorizontalDivider()
        HStack(Modifier.fillMaxWidth().clickable(onClickLabel = if (expanded) "Collapse" else "Expand", role = Role.Button) { expanded = !expanded }
            .padding(horizontal = 16.dp, vertical = 12.dp)) {
            Avatar(message.sender, vm.accent(message.accountId))
            Column(Modifier.weight(1f).padding(start = 16.dp)) {
                FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text(message.sender, Modifier.padding(end = 12.dp).alignByBaseline(), style = type.titleMedium)
                    Text(clock.sent(message.at, vm.now()), Modifier.alignByBaseline(), style = type.labelMedium, color = quiet)
                }
                if (expanded) {
                    if (message.senderName.isNotBlank()) Text(message.from, style = type.bodySmall, color = quiet)
                    Text("To ${message.to.joinToString()}", style = type.bodySmall, color = quiet)
                    if (message.cc.isNotEmpty()) Text("Cc ${message.cc.joinToString()}", style = type.bodySmall, color = quiet)
                    if (message.bcc.isNotEmpty()) Text("Bcc ${message.bcc.joinToString()}", style = type.bodySmall, color = quiet)
                } else Text(text.replace(Regex("\\s+"), " "), style = type.bodyMedium, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (expanded) {
            if ("spoke:body-unavailable" in message.labels) Problem("This message could not be read completely.", Modifier.padding(horizontal = 16.dp))
            SelectionContainer(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
                Text(if (quoted && quote.isNotEmpty()) "$text\n\n$quote" else text, style = type.bodyLarge)
            }
            if (quote.isNotEmpty()) TextButton(onClick = { quoted = !quoted }, Modifier.padding(horizontal = 4.dp)) {
                Text(if (quoted) "Hide quoted text" else "Show quoted text")
            }
            Files(vm, message)
        }
    }
}

@Composable private fun Files(vm: Mailbox, message: Message) {
    var saving by rememberSaveable { mutableStateOf<Int?>(null) }
    val destination = rememberLauncherForActivityResult(CreateDocument("application/octet-stream")) { uri ->
        saving?.let { if (uri != null) vm.export(message, it, uri) }
        saving = null
    }
    message.attachments.forEachIndexed { index, file ->
        val name = safeFileName(file.name)
        HStack(Modifier.fillMaxWidth().clickable(onClickLabel = "Save file") { saving = index; destination.launch(name) }
            .heightIn(min = 48.dp).padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Symbols.Attach, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(name, Modifier.weight(1f).padding(horizontal = 16.dp), style = MaterialTheme.typography.bodyLarge)
            Text("Save", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelLarge)
        }
    }
}

@Composable private fun Summary(vm: Mailbox, clock: Clock) {
    val summary = vm.summary
    if (vm.summarizing) HStack(verticalAlignment = Alignment.CenterVertically) {
        Text("Summarizing…", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        TextButton(onClick = vm::closeSummary) { Text("Cancel") }
    } else if (summary != null) Column(Modifier.padding(bottom = 16.dp)) {
        HStack(verticalAlignment = Alignment.CenterVertically) {
            Heading("Summary", Modifier.weight(1f))
            TextButton(onClick = vm::closeSummary) { Text("Close") }
        }
        SelectionContainer { Text(summary.text, style = MaterialTheme.typography.bodyLarge) }
        Sources(summary.sourceIds.mapNotNull { id -> vm.messages.find { it.id == id } }, clock, vm.now())
    }
}

/** The messages a suggestion came from, so it can be checked against them. */
@Composable internal fun Sources(sources: List<Message>, clock: Clock, now: Long) {
    var shown by remember { mutableStateOf<Message?>(null) }
    if (sources.isNotEmpty()) FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
        Text("Based on", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        sources.distinctBy { it.id }.forEach { source ->
            TextButton(onClick = { shown = source }) { Text("${source.sender}, ${clock.sent(source.at, now)}") }
        }
    }
    shown?.let { message ->
        AlertDialog(onDismissRequest = { shown = null }, title = { Text(message.sender) }, text = {
            SelectionContainer(Modifier.verticalScroll(rememberScrollState())) { Text("${clock.full(message.at)}\n\n${message.body.trim()}") }
        }, confirmButton = { TextButton(onClick = { shown = null }) { Text("Close") } })
    }
}

/** Suggestions stay off until someone turns them on for a mailbox. */
@Composable internal fun AllowSuggestions(vm: Mailbox, account: Account, dismiss: () -> Unit, then: () -> Unit) =
    Confirm("Turn on suggestions?", "Spoke will read the open thread and your draft for ${account.email} on this device. " +
        "Nothing is sent to an AI service. You can turn this off in Settings.", "Turn on", dismiss, "Not now") {
        vm.allowSuggestions(account.id, true).invokeOnCompletion { if (account.id in vm.assisted) then() }
    }
