package org.spoke.mail

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** The widest comfortable column of text. Every page on a large window is this wide, bars included, so their edges agree. */
internal val ReadingWidth = 640.dp

/** One thread. [back] is null while the list stays visible beside it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Conversation(vm: Mailbox, key: ThreadKey, modifier: Modifier = Modifier,
                                      messages: SnackbarHostState? = null, back: (() -> Unit)?) {
    val clock = rememberClock()
    val target = Target.One(key)
    val account = vm.account(key.accountId) ?: return
    val row = vm.page?.rows?.find { it.key == key }
    // Kept here, because rows can still be on screen when the thread has just been closed.
    val thread = vm.messages
    val starred = row?.starred ?: thread.any { it.starred }
    val unread = row?.unread ?: thread.any { it.unread }
    val list = rememberLazyListState()
    val more = remember(key) { MoreState() }
    var allow by remember(key) { mutableStateOf(false) }
    val context = LocalContext.current
    PrepareReply(vm, vm.writing, account, key)
    Scaffold(modifier, topBar = {
        Bar(list.canScrollBackward) {
            // The mailbox stays named while a long thread scrolls.
            TopAppBar(title = {
                AccountName(vm, account.id, Modifier.padding(start = if (back == null) Edge - 16.dp else 0.dp), MaterialTheme.typography.titleSmall)
            }, navigationIcon = {
                if (back != null) Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = back)
            }, actions = {
                Action(Symbols.Archive, "Archive") { vm.act(target, Mutation.archive) }
                Action(Icons.Outlined.Delete, "Move to Trash") { vm.act(target, Mutation.trash) }
                Overflow(listOf(
                    Item(if (unread) "Mark read" else "Mark unread") { vm.act(target, Mutation.read(unread)) },
                    Item(if (starred) "Remove star" else "Star") { vm.act(target, Mutation.star(!starred)) },
                    Item("Snooze") { more.snoozing = true },
                ) + moveItems(vm, target) + labelItem(vm, listOf(account.id), more) + listOfNotNull(
                    Item(ORGANIZE) { vm.organize(account.id) },
                    row?.let { Item("Change group") { more.grouping = true } },
                    Item("Summarize", thread.isNotEmpty()) { if (account.id in vm.assisted) vm.summarize() else allow = true },
                    Item("Share text", thread.isNotEmpty()) {
                        val text = thread.joinToString("\n\n") { "${it.sender}, ${clock.full(it.at)}\n\n${it.body.trim()}" }
                        context.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain")
                            .putExtra(Intent.EXTRA_TEXT, text).putExtra(Intent.EXTRA_SUBJECT, thread.last().subject), null))
                    },
                ))
            })
        }
    }, bottomBar = { ReplyBar(vm, account) }, snackbarHost = { messages?.let { SnackbarHost(it) } }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding), list, PaddingValues(bottom = 24.dp)) {
            item("subject") {
                Column(Modifier.fillMaxWidth().padding(horizontal = Edge).padding(top = 8.dp, bottom = 8.dp)) {
                    HStack {
                        Rest(thread.lastOrNull()?.subject?.ifBlank { "No subject" }.orEmpty(), MaterialTheme.typography.headlineSmall,
                            Modifier.semantics(mergeDescendants = true) { heading() })
                        if (starred) Icon(Icons.Default.Star, "Starred", Modifier.padding(start = 12.dp, top = 4.dp).size(20.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    val local = vm.localLabels.byLabel().filter { it.on.isNotEmpty() }.map { it.name }
                    for ((kind, labels) in listOf("Labels" to visibleLabels(thread.flatMap { it.labels }), "Auto-labels" to local))
                        if (labels.isNotEmpty()) Text("$kind: ${labels.joinToString()}", Modifier.padding(top = 4.dp),
                            MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                    vm.reminders.forEach { reminder ->
                        HStack(verticalAlignment = Alignment.CenterVertically) {
                            Text("Reminder ${clock.full(reminder.due)} if no one replies", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                            TextButton(onClick = { vm.dismiss(reminder) }) { Text("Remove") }
                        }
                    }
                    vm.threadProblem?.let { Problem(MailError(it).description) }
                    if (thread.isEmpty() && vm.threadProblem == null) Waiting()
                    Summary(vm, clock)
                }
            }
            items(thread, key = { it.id }) { message ->
                if (message.id != thread.first().id) HorizontalDivider(Modifier.padding(horizontal = Edge))
                // A long thread opens at what is new. Earlier mail is one tap away.
                MessageView(vm, message, clock, open = message.unread || thread.size <= 3 || message.id == thread.last().id)
            }
            preparedReply(vm, vm.writing, key, clock)
        }
    }
    MoreDialogs(vm, target, more)
    if (more.grouping && row != null) Choice("Group", listOf<Pair<Group?, String>>(null to "Automatic") + Group.entries.map { it to it.title },
        Group.entries.find { it.name == row.category }, row.reason.ifBlank { null }?.let { "Now: $it" }, { more.grouping = false }) { vm.classify(key, it) }
    if (allow) AllowSuggestions(vm, account, { allow = false }) { vm.summarize() }
}

/** A plain bar at thumb height. Its content stays in the page's column, and wraps when the text is large. */
@Composable internal fun ActionBar(arrangement: Arrangement.Horizontal, content: @Composable FlowRowScope.() -> Unit) = Surface {
    Column {
        HorizontalDivider(Modifier.padding(horizontal = Edge))
        FlowRow(Modifier.navigationBarsPadding().fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), arrangement,
            itemVerticalAlignment = Alignment.CenterVertically, content = content)
    }
}

@Composable private fun ReplyBar(vm: Mailbox, account: Account) {
    val latest = vm.messages.lastOrNull { it.folder != "drafts" }
    val others = latest?.run { (listOf(from) + to + cc).filter { entry -> account.addresses.none { entry.contains(it, true) } }.distinct().size } ?: 0
    val quiet = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)
    ActionBar(Arrangement.spacedBy(8.dp)) {
        FilledTonalButton(enabled = latest != null, onClick = { vm.compose(account.id, Mode.reply) }, modifier = Modifier.padding(start = Edge - 12.dp)) {
            Icon(Symbols.Reply, null, Modifier.size(18.dp)); Text("Reply", Modifier.padding(start = 8.dp))
        }
        if (others > 1) TextButton(colors = quiet, onClick = { vm.compose(account.id, Mode.replyAll) }) { Text("Reply all") }
        TextButton(colors = quiet, enabled = latest != null, onClick = { vm.compose(account.id, Mode.forward) }) { Text("Forward") }
    }
}

/** Who wrote to whom, with every address in full. A name alone can be made up. */
internal fun Message.route() = buildString {
    append(if (senderName.isBlank()) "To " else "$from to ").append(to.ifEmpty { listOf("undisclosed recipients") }.joinToString())
    if (cc.isNotEmpty()) append(", cc ${cc.joinToString()}")
    if (bcc.isNotEmpty()) append(", bcc ${bcc.joinToString()}")
}

@Composable private fun MessageView(vm: Mailbox, message: Message, clock: Clock, open: Boolean) {
    var expanded by rememberSaveable(message.id) { mutableStateOf(open) }
    var quoted by rememberSaveable(message.id) { mutableStateOf(false) }
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    val (text, quote) = remember(message.body) { splitQuote(message.body) }
    Column(Modifier.fillMaxWidth().padding(bottom = if (expanded) 12.dp else 0.dp)) {
        Column(Modifier.fillMaxWidth().clickable(onClickLabel = if (expanded) "Collapse" else "Expand", role = Role.Button) { expanded = !expanded }
            .padding(horizontal = Edge, vertical = 12.dp)) {
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(message.sender, Modifier.padding(end = 12.dp).alignByBaseline(), style = type.titleMedium)
                Text(clock.sent(message.at, vm.minute), Modifier.alignByBaseline(), quiet, style = type.bodySmall)
            }
            if (expanded) Text(message.route(), color = quiet, style = type.bodyMedium)
            else Text(text.replace(Regex("\\s+"), " "), color = quiet, style = type.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (expanded) {
            if ("spoke:body-unavailable" in message.labels) Problem("This message could not be read completely.", Modifier.padding(horizontal = Edge))
            if (message.remoteImages > 0 || message.suspectedTrackers > 0) {
                Text(if (message.suspectedTrackers > 0) "Possible tracking image blocked" else "Remote images blocked",
                    Modifier.padding(horizontal = Edge, vertical = 3.dp), color = quiet, style = type.bodySmall)
            }
            if (message.receiptRequested) {
                Text("The sender requested a read receipt. No receipt was sent.",
                    Modifier.padding(horizontal = Edge, vertical = 3.dp), color = quiet, style = type.bodySmall)
            }
            val content = remember(message.body, message.bodyRuns, quoted) {
                val rendered = formattedBody(message.body, message.bodyRuns)
                when {
                    quoted && quote.isNotEmpty() -> rendered
                    message.body.startsWith(text) -> rendered.subSequence(0, text.length)
                    else -> formattedBody(text, emptyList())
                }
            }
            SelectionContainer(Modifier.padding(horizontal = Edge).padding(top = 4.dp, bottom = 12.dp)) {
                Text(content, Modifier.fillMaxWidth(), style = type.bodyLarge)
            }
            if (quote.isNotEmpty()) TextButton(onClick = { quoted = !quoted }, Modifier.padding(horizontal = Edge - 12.dp)) {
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
    val colors = MaterialTheme.colorScheme
    message.attachments.forEachIndexed { index, file ->
        val name = safeFileName(file.name)
        HStack(Modifier.padding(horizontal = Edge, vertical = 4.dp).fillMaxWidth().clip(MaterialTheme.shapes.medium)
            .border(1.dp, colors.outlineVariant, MaterialTheme.shapes.medium)
            .clickable(onClickLabel = "Save file") { saving = index; destination.launch(name) }
            .heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 8.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Icon(Symbols.Attach, null, Modifier.size(20.dp), tint = colors.onSurfaceVariant)
            Rest(name, MaterialTheme.typography.bodyMedium)
            Text("Save", color = colors.primary, style = MaterialTheme.typography.labelLarge)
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
        SelectionContainer { Text(summary.text, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodyLarge) }
        Sources(summary.sourceIds.mapNotNull { id -> vm.messages.find { it.id == id } }, clock, vm.now())
    }
}

/** The messages a suggestion came from, so it can be checked against them. */
@Composable internal fun Sources(sources: List<Message>, clock: Clock, now: Long) {
    var shown by remember { mutableStateOf<Message?>(null) }
    if (sources.isNotEmpty()) FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
        Text("Based on", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        sources.distinctBy { it.id }.forEach { source ->
            TextButton(onClick = { shown = source }) { Text(source.byline(clock, now)) }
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
