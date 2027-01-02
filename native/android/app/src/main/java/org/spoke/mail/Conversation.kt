package org.spoke.mail

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerIcon
import androidx.compose.ui.input.pointer.pointerHoverIcon
import android.text.format.Formatter
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.withContext

/** The widest comfortable column of text. Every page on a large window is this wide, bars included, so their edges agree. */
internal val ReadingWidth = 640.dp

/** Where the newest mail is. Only drafts can follow it. */
internal fun latestIndex(thread: List<Message>) = thread.indexOfLast { it.folder != "drafts" }.let { if (it < 0) thread.lastIndex else it }
/** Keep the newest body above the fold, including on a small phone. */
internal fun foldSize(thread: List<Message>) = latestIndex(thread).let { if (it >= 3) it else 0 }

/** Hide Reply all only for a direct, unambiguous incoming message.
 * A longer address containing our address may belong to someone else.
 * Rust resolves recipients when the composer opens. */
internal fun Message.directTo(account: Account): Boolean {
    val own = account.addresses
    return from.isNotBlank() && own.none { it.equals(from, true) } &&
        to.size == 1 && own.any { it.equals(to.first(), true) } && cc.isEmpty() && bcc.isEmpty()
}

/** Share the same delivered text the reader opened, without drafts, headers or the rest of the thread. */
internal fun List<Message>.textForSharing(key: ThreadKey): String? {
    val latest = lastOrNull { it.folder != "drafts" } ?: return null
    if (latest.accountId != key.accountId || latest.threadId != key.threadId ||
        "spoke:body-unavailable" in latest.labels) return null
    return latest.body.takeIf { it.isNotEmpty() }
}

private enum class ReplyLabels(val reply: String, val replyAll: String, val forward: String) {
    Standard("Reply", "Reply all", "Forward"),
    Latest("Reply to latest", "Reply all to latest", "Forward latest"),
}

/** One thread. [back] is null while the list stays visible beside it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Conversation(vm: Mailbox, key: ThreadKey, modifier: Modifier = Modifier,
                                      messages: SnackbarHostState? = null, back: (() -> Unit)?, commands: () -> Unit) {
    val clock = rememberClock()
    val target = Target.One(key)
    val account = vm.account(key.accountId) ?: return
    val row = vm.page?.rows?.find { it.key == key }
    // Kept here, because rows can still be on screen when the thread has just been closed.
    val thread = vm.messages
    val draftOnly = vm.draftOnlySubject
    val actions = ReaderActions(vm, key, account)
    val starred = actions.starred
    val latest = latestIndex(thread)
    val delivered = thread.getOrNull(latest)?.takeUnless { it.folder == "drafts" }
    val visit = vm.visit
    val matchId = visit?.matchId
    val match = if (matchId == null) -1 else thread.indexOfFirst { it.id == matchId }
    val earlier = delivered != null && match in 0 until latest
    val replyLabels = if (earlier) ReplyLabels.Latest else ReplyLabels.Standard
    val mailbox = vm.listAccountName(account.id)
    // Chosen once per visit, so new mail never folds away what someone is reading.
    val start = rememberSaveable(visit, thread.isEmpty()) { thread.getOrNull(foldSize(thread))?.id.orEmpty() }
    val fold = thread.indexOfFirst { it.id == start }.coerceAtLeast(0)
    var unfolded by rememberSaveable(visit, thread.isEmpty()) { mutableStateOf(earlier) }
    val hidden = if (unfolded) 0 else fold
    // The subject and optional disclosure precede the messages. Set the initial position
    // when the thread arrives, then let LazyColumn follow its stable keys through refreshes.
    val firstMessage = if (fold > 0) 2 else 1
    val list = key(visit, thread.isEmpty()) {
        rememberLazyListState(if (earlier && match >= hidden) firstMessage + match - hidden else 0)
    }
    LaunchedEffect(visit, list, thread) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.mapNotNull { item ->
            (item.key as? String)?.takeIf { it.startsWith("message:") }?.removePrefix("message:")
        }.toSet() }.collect { visible ->
            if (vm.visit === visit && vm.messages === thread) visit?.acknowledgeMessages(visible)
        }
    }
    val images = remember(vm, visit, account) { visit?.takeIf { it.key == key }?.let { vm.imagePreferences(account, it) } }
    var backToMatch by rememberSaveable(visit, matchId, earlier) { mutableStateOf(false) }
    var revealId by remember(visit, matchId, earlier) { mutableStateOf<String?>(null) }
    fun reveal(destination: Int) {
        val target = thread[destination]
        if (vm.visit !== visit || vm.messages.singleOrNull { it.id == target.id } != target) return
        if (visit != null && visit.openBody(target) == null) visit.openedBody(target)
        val unfold = destination < hidden
        if (unfold) unfolded = true
        // Only a tap requests a scroll. Keep the destination fixed across mail arrivals.
        revealId = target.id
        list.requestScrollToItem(firstMessage + destination - if (unfold) 0 else hidden)
    }
    // A refused reply was also a tap. Take it to the mail that has to be read first.
    if (visit?.showLatest == true && delivered != null) SideEffect {
        visit.showLatest = false
        reveal(latest)
        if (earlier) backToMatch = true
    }
    // An open menu keeps the message it was opened on.
    var menuAnchor by remember(visit) { mutableStateOf<ReplyAnchor?>(null) }
    val more = remember(key) { MoreState() }
    val docked = LocalContactPaneVisible.current
    var contact by remember(visit, docked) { mutableStateOf(false) }
    var allow by remember(visit, account) { mutableStateOf(false) }
    val context = LocalContext.current
    if (draftOnly == null) PrepareReply(vm, vm.writing, account, key)
    Scaffold(modifier.then(if (back == null) Modifier.semantics { paneTitle = "Conversation" } else Modifier), topBar = {
        Bar(list.canScrollBackward) {
            // The mailbox stays named while a long thread scrolls.
            TopAppBar(title = {
                Column(Modifier.padding(start = if (back == null) Edge - 16.dp else 0.dp)) {
                    Text(mailbox, color = LocalPalette.current.accountInk(account.provider),
                        style = MaterialTheme.typography.titleSmall, maxLines = 1,
                        overflow = if ('@' in mailbox) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis)
                    val pastSubject by remember(list) { derivedStateOf { list.firstVisibleItemIndex > 0 } }
                    if (earlier && pastSubject && LocalDensity.current.fontScale < 1.4f) {
                        Text(delivered?.subject.orEmpty().ifBlank { "No subject" }, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }, navigationIcon = {
                if (back != null) Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = back)
            }, actions = actions@{
                if (draftOnly != null) return@actions
                if (earlier) JumpToMessage(backToMatch) {
                    reveal(if (backToMatch) match else latest)
                    backToMatch = !backToMatch
                }
                ConversationRestore(vm, key, current = actions::current)
                if (!earlier) Action(Icons.Outlined.Delete, "Move to Trash") { actions.act(Mutation.trash) }
                Overflow((listOfNotNull(
                    if (earlier) Item("Move to Trash") { actions.act(Mutation.trash) } else null,
                    Item(if (actions.unread) "Mark read" else "Mark unread", action = actions::toggleRead),
                    Item(if (starred) "Remove star" else "Star", action = actions::toggleStar),
                    Item("Snooze") { more.snoozing = true },
                    if (!docked) Item("Contact") { if (vm.visit === visit) contact = true } else null,
                ) + moveItems(vm, target) + labelItem(vm, listOf(account.id), more) + listOfNotNull(
                    if (account.usesGmailSenders) Item("${replyLabels.reply} from another address…", delivered != null) { menuAnchor?.let { vm.chooseAddress(it, Mode.reply) } } else null,
                    if (account.usesGmailSenders && delivered?.hasAdditionalReplyRecipients(account) == true)
                        Item("${replyLabels.replyAll} from another address…") { menuAnchor?.let { vm.chooseAddress(it, Mode.replyAll) } } else null,
                    if (account.usesGmailSenders) Item("${replyLabels.forward} from another address…", delivered != null) { menuAnchor?.let { vm.chooseAddress(it, Mode.forward) } } else null,
                    Item("Commands", action = commands),
                    Item(ORGANIZE) { vm.organize(account.id) },
                    row?.let { Item("Change group") { more.grouping = true } },
                    Item("Summarize", thread.isNotEmpty()) { if (account.id in vm.assisted) vm.summarize() else allow = true },
                    Item("Share latest message", thread.textForSharing(key) != null) {
                        if (vm.opened != key) return@Item
                        val text = vm.messages.textForSharing(key) ?: return@Item
                        // Leave room in Android's transaction buffer for the chooser and its metadata.
                        if (text.length > 100_000) {
                            vm.notice = Notice("Message too long to share. Select the text to copy instead.")
                        } else try {
                            val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
                            context.startActivity(Intent.createChooser(send, null))
                        } catch (_: RuntimeException) {
                            vm.notice = Notice("Couldn’t open the share sheet. Select the text to copy instead.")
                        }
                    },
                )).map(actions::guard), opened = { menuAnchor = actions.anchor })
            })
        }
    }, bottomBar = {
        if (draftOnly == null) key(visit) {
            BoxWithConstraints {
                val draft = visit?.takeIf { it.key == key && (row?.hasDraft == true || it.savedDraftId != null) }
                // Keep the three secondary actions on one line under Continue draft.
                val tight = draft != null && delivered?.hasAdditionalReplyRecipients(account) == true &&
                    maxWidth < 330.dp * LocalDensity.current.fontScale
                ReplyBar(vm, account, delivered, replyLabels, actions,
                    draftVisit = draft,
                    name = if (vm.accounts.size > 1 && '@' !in mailbox) mailbox else "",
                    compact = maxHeight < 540.dp || tight,
                    modifier = Modifier.heightIn(max = maxHeight / 2).verticalScroll(rememberScrollState()))
            }
        }
    }, snackbarHost = { messages?.let { SnackbarHost(it) } }) { padding ->
        val done = remember(vm, key, visit, account) { actions::done }
        ConversationList(vm, list, padding, done.takeIf { draftOnly == null && vm.canDone(target) }) {
            item("subject") {
                Column(Modifier.fillMaxWidth().padding(horizontal = Edge).padding(top = 8.dp, bottom = 8.dp)) {
                    if (draftOnly != null) Heading("Draft")
                    HStack {
                        Rest((draftOnly ?: thread.getOrNull(latest)?.subject)?.ifBlank { "No subject" }.orEmpty(), MaterialTheme.typography.headlineSmall,
                            Modifier.semantics(mergeDescendants = true) { heading() })
                        if (starred) Icon(Icons.Default.Star, "Starred", Modifier.padding(start = 12.dp, top = 4.dp).size(20.dp),
                            tint = LocalPalette.current.star)
                    }
                    // The title can truncate a shared-domain address. Let the full one scroll with the subject.
                    if (vm.accounts.size > 1 && '@' in mailbox) Text("Account: $mailbox", Modifier.padding(top = 4.dp),
                        MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelLarge)
                    val local = vm.localLabels.byLabel().filter { it.on.isNotEmpty() }.map { it.name }
                    for ((kind, labels) in listOf("Labels" to visibleLabels(thread.flatMap { it.labels }), "Auto-labels" to local)) {
                        if (labels.isNotEmpty()) {
                            Text("$kind: ${labels.joinToString()}", Modifier.padding(top = 4.dp),
                                MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                    if (draftOnly == null) QueuedReplies(vm, key, clock)
                    vm.followUps.forEach { item ->
                        key(item.draftId) { FollowUpLine(vm, key, item, clock, inList = false) }
                    }
                    if (vm.followUpProblem) Problem("Couldn’t load follow-ups.", action = "Try again", perform = vm::loadFollowUps)
                    vm.threadProblem?.let {
                        Problem(MailError(it).description, action = "Try again", perform = { visit?.let(vm::retryThread) })
                    }
                    if (draftOnly != null) Text("No sent or received messages.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    else if (thread.isEmpty() && vm.threadProblem == null) Waiting()
                    Summary(vm, clock)
                }
            }
            if (fold > 0) item("earlier") { Earlier(fold, thread.take(fold).count { it.unread }, unfolded) { unfolded = !unfolded } }
            itemsIndexed(thread.drop(hidden), key = { _, message -> "message:" + message.id }) { index, message ->
                if (fold > 0 || index > 0) HorizontalDivider(Modifier.padding(horizontal = Edge))
                val matched = hidden + index == match
                val label = when {
                    matched -> if (earlier) "Earlier match" else "Search match"
                    earlier && hidden + index == latest -> "Latest"
                    else -> null
                }
                key(visit) {
                    val inView = remember(list, message.id) {
                        derivedStateOf { list.layoutInfo.visibleItemsInfo.any { it.key == "message:" + message.id } }
                    }
                    MessageView(vm, visit?.takeIf { it.key == key }, message, clock, open = matched || hidden + index >= latest, label = label,
                        hit = if (matched) visit?.hit?.bodyHit(key, message) else null,
                        reveal = revealId == message.id, onRevealed = { revealId = null },
                        account = account, images = images, inView = { inView.value })
                }
            }
            if (draftOnly == null) preparedReply(vm, vm.writing, key, clock)
        }
    }
    vm.threadDraftDialog?.takeIf { it.source.visit === visit && it.source.owner == account }?.let { dialog ->
        key(dialog) { ThreadDraftQuestion(vm, clock, dialog) }
    }
    MoreDialogs(vm, target, more, valid = actions::current)
    if (contact && !docked && visit?.key == key) ContactSheet(vm) { contact = false }
    vm.contactPreview?.let { preview -> key(preview) { ContactPreviewSheet(vm, preview, clock) } }
    if (more.grouping && row != null) Choice("Group", listOf<Pair<Group?, String>>(null to "Automatic") + Group.entries.map { it to it.title },
        Group.entries.find { it.name == row.category }, row.reason.ifBlank { null }?.let { "Now: $it" }, { more.grouping = false }) { if (actions.current()) vm.classify(key, it) }
    if (allow) AllowSuggestions(vm, account, { allow = false }, actions::current) { vm.summarize() }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun ContactPreviewSheet(vm: Mailbox, preview: ContactPreview, clock: Clock) {
    val close = { vm.closeContactPreview(preview) }
    if (preview.source != vm.contactSource()) {
        LaunchedEffect(preview) { close() }
        return
    }
    var result by remember { mutableStateOf<List<Message>?>(null) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(preview) {
        try { result = vm.readContactPreview(preview) ?: return@LaunchedEffect close() }
        catch (_: MailError) { failed = true }
    }
    val thread = result
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = close, sheetState = state, containerColor = MaterialTheme.colorScheme.surface) {
        HStack(Modifier.padding(start = Edge, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Heading(vm.listAccountName(preview.source.owner.id))
                Text(preview.message.subject.ifBlank { "No subject" }, Modifier.semantics { heading() },
                    style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            TextButton(onClick = close) { Text("Close") }
        }
        when {
            failed -> Problem("Couldn’t load conversation.", Modifier.padding(Edge))
            thread == null -> Waiting("Loading conversation")
            thread.isEmpty() -> Empty("Conversation unavailable")
            else -> LazyColumn(Modifier.fillMaxWidth(), contentPadding = PaddingValues(bottom = 16.dp)) {
                itemsIndexed(thread) { index, message ->
                    HorizontalDivider(Modifier.padding(horizontal = Edge))
                    MessageView(vm, null, message, clock, open = index == thread.lastIndex, label = null,
                        hit = null, reveal = false, onRevealed = {})
                }
            }
        }
    }
}

private class QueuedReplyLines(val recipient: String?, val sender: String?, val status: String) {
    val addresses = listOfNotNull(recipient, sender)
}

/** Only a single reply that is still queued can be changed here. Other sends open in Outbox. */
@Composable private fun QueuedReplies(vm: Mailbox, key: ThreadKey, clock: Clock) {
    val waiting = vm.shownOutbox.waitingReplies(key)
    if (waiting.isEmpty()) return
    val title = if (waiting.size == 1) "Reply in Outbox" else "${waiting.size} replies in Outbox"
    // The account's current address may differ from the sender queued with this reply.
    val preview = vm.settings.preview != InboxPreview.None
    val replies = waiting.map {
        QueuedReplyLines(if (preview) it.toLine else null, if (preview) it.fromLine else null,
            it.status(vm.minute, clock, vm.uncertain(it) != null))
    }
    val body = MaterialTheme.typography.bodyMedium
    Column(Modifier.fillMaxWidth().threadTarget(onClickLabel = "Open Outbox") { vm.show(Place.Outbox) }
        .semantics { contentDescription = (listOf(title) + replies.flatMap { it.addresses + it.status }).joinToString(", ") }
        .heightIn(min = 48.dp).padding(vertical = 6.dp), verticalArrangement = Arrangement.Center) {
        Text(title, color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelLarge)
        replies.forEachIndexed { index, reply ->
            Column(Modifier.padding(top = if (index > 0) 4.dp else 0.dp)) {
                reply.recipient?.let {
                    Text(it, maxLines = if (LocalDensity.current.fontScale >= 1.5f) 2 else 1, overflow = TextOverflow.Ellipsis, style = body)
                }
                reply.sender?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, style = body) }
                Text(reply.status, color = MaterialTheme.colorScheme.onSurfaceVariant, style = body)
            }
        }
    }
    val visit = vm.visit?.takeIf { it.key == key } ?: return
    val item = waiting.singleOrNull()?.takeIf { it.state == "queued" && vm.hasSendTicket(it) } ?: return
    // A new time keeps the controls in place. A new visit dismisses any old picker.
    key(visit, item.draftId) {
        QueuedActions(vm, item, clock, (listOf("Reply") + replies.single().addresses).joinToString(", "), "Cancel and edit") {
            vm.visit === visit && vm.uncertain(item) == null && vm.shownOutbox.waitingReplies(key).singleOrNull() == item
        }
    }
}

@Composable private fun JumpToMessage(backToMatch: Boolean, jump: () -> Unit) {
    val icon = if (backToMatch) Symbols.Earlier else Symbols.Latest
    val description = if (backToMatch) "Back to earlier match" else "Go to latest message"
    if (LocalDensity.current.fontScale >= 1.4f) {
        Action(icon, description, onClick = jump)
    } else {
        TextButton(onClick = jump, contentPadding = PaddingValues(horizontal = 8.dp),
            modifier = Modifier.semantics { contentDescription = description }) {
            Icon(icon, null, Modifier.size(16.dp))
            Spacer(Modifier.width(4.dp))
            Text(if (backToMatch) "Match" else "Latest", maxLines = 1)
        }
    }
}

/** Keep actions visible while reading a long list. In a short window let everything scroll together. */
@Composable private fun DraftDialog(
    title: String, dismiss: () -> Unit, primary: (@Composable (Modifier) -> Unit)? = null,
    actions: @Composable FlowRowScope.() -> Unit, content: LazyListScope.() -> Unit,
) {
    Dialog(onDismissRequest = dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.padding(16.dp).widthIn(max = 520.dp).fillMaxWidth(),
            shape = AlertDialogDefaults.shape, color = AlertDialogDefaults.containerColor) {
            BoxWithConstraints {
                val scale = LocalDensity.current.fontScale
                // Review can scroll a few addresses at a time while keeping Edit draft in view.
                val compact = maxHeight < (if (primary != null) 240.dp else 340.dp) * scale
                val stack = scale >= 1.3f || maxWidth < 340.dp
                val buttons = @Composable {
                    FlowRow(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End),
                        itemVerticalAlignment = Alignment.CenterVertically) {
                        if (stack) primary?.invoke(Modifier.fillMaxWidth())
                        actions()
                        if (!stack) primary?.invoke(Modifier)
                    }
                }
                Column {
                    LazyColumn(Modifier.weight(1f, fill = false)) {
                        item {
                            Text(title, Modifier.padding(horizontal = 20.dp).padding(top = 20.dp, bottom = 12.dp)
                                .semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
                        }
                        content()
                        if (compact) item { buttons() }
                    }
                    if (!compact) buttons()
                }
            }
        }
    }
}

@Composable private fun ThreadDraftQuestion(vm: Mailbox, clock: Clock, dialog: ThreadDraftDialog) {
    val cancel = { vm.dismissThreadDraft(dialog) }
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val inset = Modifier.padding(horizontal = 20.dp)
    when (dialog) {
        is ThreadDraftDialog.Choice -> DraftDialog("Start another reply?", cancel, actions = {
            TextButton(onClick = cancel) { Text("Cancel") }
            TextButton(onClick = dialog.startNew) { Text("New reply") }
            FilledTonalButton(onClick = { vm.continueThreadDraft(dialog) }) { Text("Open saved reply") }
        }) {
            item { Text("This conversation has a saved reply.", inset, color = quiet, style = type.bodyMedium) }
        }
        is ThreadDraftDialog.Picker -> DraftDialog("Choose a draft", cancel, actions = {
            TextButton(onClick = cancel) { Text("Cancel") }
            if (dialog.offset > 0) TextButton(onClick = { vm.pageThreadDrafts(dialog, false) }) { Text("Previous") }
            if (dialog.page.more) TextButton(onClick = { vm.pageThreadDrafts(dialog, true) }) { Text("Next") }
        }) {
            val rows = dialog.page.rows
            val shared = rows.first().takeIf { first -> rows.all { it.subject == first.subject } }
            item {
                Column(inset.padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    if (shared != null) Text(shared.title, style = type.titleMedium)
                    val owner = dialog.source.owner
                    val name = vm.listAccountName(owner.id)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (name.isNotBlank() && !name.equals(owner.email, ignoreCase = true)) {
                            Text(name, Modifier.alignByBaseline(), LocalPalette.current.accountInk(owner.provider), style = type.labelLarge)
                        }
                        Text(owner.email, Modifier.alignByBaseline(), quiet, style = type.bodyMedium)
                    }
                }
            }
            itemsIndexed(rows, key = { _, row -> row.id }) { _, row ->
                HorizontalDivider(inset)
                ThreadDraftRow(row, shared == null, clock.brief(row.updated, vm.minute), clock.full(row.updated)) {
                    vm.pickThreadDraft(dialog, row)
                }
            }
        }
        is ThreadDraftDialog.Review -> {
            val back = if (dialog.pickerOffset == null) null else ({ vm.backToThreadDrafts(dialog) })
            DraftDialog("Check saved recipients", back ?: cancel, primary = { modifier ->
                FilledTonalButton(onClick = { vm.acceptThreadDraft(dialog) }, modifier = modifier) { Text("Edit draft") }
            }, actions = {
                TextButton(onClick = cancel) { Text("Cancel") }
                if (back != null) TextButton(onClick = back) { Text("Other drafts") }
            }) {
                val reply = dialog.reply
                val draft = reply.draft
                item {
                    Column(inset, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        val reason = when {
                            reply.replyContext?.parentVerified == false -> "Couldn’t compare these addresses with the latest message."
                            reply.recipientsChanged -> "The saved recipients differ from a new reply."
                            else -> null
                        }
                        if (reason != null) Text(reason, color = quiet, style = type.bodyMedium)
                        Text(draft.subject.ifBlank { "No subject" }, Modifier.padding(top = 4.dp), style = type.titleMedium)
                        Text("From: ${dialog.sender}", color = quiet, style = type.bodyMedium)
                        HorizontalDivider(Modifier.padding(vertical = 4.dp))
                        Text("To: ${draft.to.ifBlank { "None" }}", style = type.bodyMedium)
                        if (draft.cc.isNotBlank()) {
                            Text("Cc: ${draft.cc}", style = type.bodyMedium)
                        }
                        if (draft.bcc.isNotBlank()) {
                            Text("Bcc: ${draft.bcc}", style = type.bodyMedium)
                        }
                        HorizontalDivider(Modifier.padding(vertical = 4.dp))
                        reply.savedPreview()?.let { DraftBodyPreview(it) }
                        DraftTimestamp(clock.brief(dialog.row.updated, vm.minute), clock.full(dialog.row.updated),
                            draft.attachments.isNotEmpty())
                    }
                }
            }
        }
        is ThreadDraftDialog.Conflict -> DraftDialog("Couldn’t open this draft", cancel, actions = {
            TextButton(onClick = cancel) { Text("Cancel") }
            TextButton(onClick = { vm.checkThreadDraft(dialog, Place.Drafts) }) { Text("Open Drafts") }
            TextButton(onClick = { vm.checkThreadDraft(dialog, Place.Outbox) }) { Text("Open Outbox") }
        }) {
            item { Text("Check Drafts for changes or Outbox for delivery status.", inset, color = quiet, style = type.bodyMedium) }
        }
    }
}

@Composable private fun ThreadDraftRow(row: DraftRow, showSubject: Boolean, time: String, fullTime: String, open: () -> Unit) {
    val type = MaterialTheme.typography
    val to = "To: ${row.to.ifBlank { "None" }}"
    val cc = row.ccPreview?.let { "Cc: $it" } ?: "Cc recipients".takeIf { row.hasCc }
    val bcc = row.bccPreview?.let { "Bcc: $it" } ?: "Bcc recipients".takeIf { row.hasBcc }
    val subject = row.title.takeIf { showSubject }
    // Timestamp and attachment descriptions merge into this button separately.
    val spoken = listOfNotNull(subject, to, cc, bcc, row.preview)
    Column(Modifier.fillMaxWidth().threadTarget(onClickLabel = "Open draft", onClick = open)
        .semantics { contentDescription = spoken.joinToString(", ") }
        .heightIn(min = 48.dp).padding(horizontal = 20.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        if (subject != null) Text(subject, style = type.titleMedium)
        val stackTime = LocalDensity.current.fontScale >= 1.3f
        HStack(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(to, Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurfaceVariant, style = type.bodyMedium,
                maxLines = 3, overflow = TextOverflow.Ellipsis)
            if (!stackTime) DraftTimestamp(time, fullTime, row.hasAttachments)
        }
        for (line in listOfNotNull(cc, bcc))
            Text(line, color = MaterialTheme.colorScheme.primary, style = type.bodyMedium,
                maxLines = 3, overflow = TextOverflow.Ellipsis)
        row.preview?.let { DraftBodyPreview(it) }
        if (stackTime) DraftTimestamp(time, fullTime, row.hasAttachments)
    }
}

@Composable private fun DraftBodyPreview(text: String) {
    Text(text, Modifier.padding(top = 3.dp), style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurface, maxLines = 3, overflow = TextOverflow.Ellipsis)
}

@Composable private fun DraftTimestamp(time: String, fullTime: String, files: Boolean) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    HStack(Modifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (files) Icon(Symbols.Attach, "Has files", Modifier.size(16.dp), tint = quiet)
        Text(time, Modifier.clearAndSetSemantics { contentDescription = fullTime }, color = quiet,
            style = MaterialTheme.typography.labelMedium)
    }
}

/** A plain bar at thumb height. Its content stays in the page's column, and wraps when the text is large. */
@Composable internal fun ActionBar(arrangement: Arrangement.Horizontal, modifier: Modifier = Modifier,
                                   content: @Composable FlowRowScope.() -> Unit) = Surface {
    Column {
        HorizontalDivider(Modifier.padding(horizontal = Edge))
        FlowRow(Modifier.navigationBarsPadding().fillMaxWidth().then(modifier).padding(horizontal = 12.dp, vertical = 8.dp), arrangement,
            itemVerticalAlignment = Alignment.CenterVertically, content = content)
    }
}

@Composable private fun ReplyBar(vm: Mailbox, account: Account, latest: Message?, labels: ReplyLabels,
                                  actions: ReaderActions, draftVisit: ThreadVisit?, name: String, compact: Boolean,
                                  modifier: Modifier) {
    val primary = if (draftVisit == null) labels.reply else "Continue draft"
    val enabled = latest != null && !vm.openingThreadDraft
    val inside = name.isNotEmpty() && primary.length + name.length <= 21 && LocalDensity.current.fontScale < 1.5f
    val layout = Arrangement.spacedBy(8.dp, if (compact) Alignment.CenterHorizontally else Alignment.Start)
    ActionBar(layout, modifier) {
        if (name.isNotEmpty() && !inside && !compact) Text("Account: $name", Modifier.fillMaxWidth().padding(horizontal = Edge - 12.dp),
            MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelLarge)
        FilledTonalButton(
            enabled = enabled,
            onClick = {
                if (draftVisit == null) actions.reply(Mode.reply)
                else if (actions.current()) vm.openThreadDraft(draftVisit)
            },
            modifier = Modifier.padding(start = if (compact) 0.dp else Edge - 12.dp).heightIn(min = 48.dp),
            contentPadding = PaddingValues(horizontal = 12.dp)) {
            Icon(if (draftVisit == null) Symbols.Reply else Icons.Outlined.Edit, null, Modifier.size(18.dp))
            Text(primary, Modifier.padding(start = 8.dp))
            if (inside) {
                Text("·", Modifier.padding(horizontal = 6.dp).clearAndSetSemantics {})
                Text(name)
            }
        }
        val others: @Composable () -> Unit = {
            if (draftVisit != null) ReplyAction(Symbols.Reply, labels.reply, compact, enabled) {
                actions.reply(Mode.reply)
            }
            if (latest?.hasAdditionalReplyRecipients(account) == true) ReplyAction(ReplyAllIcon, labels.replyAll, compact, enabled) {
                actions.reply(Mode.replyAll)
            }
            ReplyAction(Icons.AutoMirrored.Outlined.ArrowForward, labels.forward, compact, enabled) {
                actions.reply(Mode.forward)
            }
        }
        if (compact || draftVisit != null) FlowRow(horizontalArrangement = layout) { others() } else others()
    }
}

@Composable private fun ReplyAction(icon: ImageVector, title: String, compact: Boolean, enabled: Boolean,
                                     onClick: () -> Unit) {
    if (compact) {
        Hint(title) {
            IconButton(onClick, Modifier.size(48.dp), enabled = enabled) { Icon(icon, title, Modifier.size(22.dp)) }
        }
    } else {
        TextButton(enabled = enabled, modifier = Modifier.heightIn(min = 48.dp), onClick = onClick,
            colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
            Icon(icon, null, Modifier.size(18.dp))
            Text(title, Modifier.padding(start = 8.dp))
        }
    }
}

/** Who wrote to whom, with every address in full. A name alone can be made up. */
internal fun Message.route() = buildString {
    append(if (senderName.isBlank()) "To " else "$from to ").append(to.ifEmpty { listOf("undisclosed recipients") }.joinToString())
    if (cc.isNotEmpty()) append(", cc ${cc.joinToString()}")
    if (bcc.isNotEmpty()) append(", bcc ${bcc.joinToString()}")
}

@Composable private fun Disclosure(expanded: Boolean) {
    Icon(if (expanded) Icons.Outlined.KeyboardArrowUp else Icons.Outlined.KeyboardArrowDown,
        null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** Show the active target without adding permanent decoration to the thread. */
@Composable private fun Modifier.threadTarget(
    enabled: Boolean = true, onClickLabel: String? = null, role: Role? = Role.Button, onClick: () -> Unit,
): Modifier {
    val interactions = remember { MutableInteractionSource() }
    val focused = interactions.collectIsFocusedAsState()
    val focusInk = MaterialTheme.colorScheme.primary
    return then(if (enabled) Modifier.pointerHoverIcon(PointerIcon.Hand).rowHover(interactions).drawBehind {
        if (focused.value) {
            val stroke = 2.dp.toPx()
            drawRect(focusInk, Offset(stroke / 2, stroke / 2),
                Size((size.width - stroke).coerceAtLeast(0f), (size.height - stroke).coerceAtLeast(0f)),
                style = Stroke(stroke))
        }
    } else Modifier).clickable(interactionSource = interactions, indication = LocalIndication.current,
        enabled = enabled, onClickLabel = onClickLabel, role = role, onClick = onClick)
}

/** Stands for the oldest messages of a long thread, in their place above the others. */
@Composable private fun Earlier(count: Int, unread: Int, shown: Boolean, toggle: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    FlowRow(Modifier.fillMaxWidth().threadTarget(onClick = toggle).heightIn(min = 48.dp)
        .padding(horizontal = Edge, vertical = 12.dp), Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
        HStack(Modifier.padding(end = 12.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
            Text("${if (shown) "Hide" else "Show"} $count earlier messages", Modifier.weight(1f, fill = false), colors.primary, style = MaterialTheme.typography.labelLarge)
            Disclosure(shown)
        }
        if (unread > 0) Text("$unread unread", color = LocalPalette.current.unread, style = MaterialTheme.typography.labelMedium)
    }
}

/** splitQuote normalizes CRLF. Keep search and formatting offsets in the original body. */
internal fun String.beforeQuote(prefix: String): Int {
    if (startsWith(prefix)) return prefix.length
    var end = 0
    repeat(prefix.length) {
        if (this[end++] == '\r' && getOrNull(end) == '\n') end++
    }
    return end
}

internal fun Color.matchBackground() = if (luminance() > 0.5f) Color(0xffffda80) else Color(0xff684407)

internal fun Message.visibleBody(visibleEnd: Int, hit: SearchHighlight?, tint: Color): AnnotatedString {
    val visible = formattedBody(body, bodyRuns).subSequence(0, visibleEnd)
    if (hit == null || !hit.fits(visible.text)) return visible
    return AnnotatedString.Builder(visible).apply {
        addStyle(SpanStyle(background = tint), hit.start, hit.start + hit.length)
    }.toAnnotatedString()
}

@Composable private fun SenderLine(message: Message, label: String?, time: String, expanded: Boolean, modifier: Modifier = Modifier) {
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    FlowRow(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(message.sender, Modifier.padding(end = 12.dp).alignByBaseline(), style = type.titleMedium,
            fontWeight = if (message.unread) FontWeight.SemiBold else FontWeight.Medium)
        FlowRow(Modifier.alignByBaseline(), horizontalArrangement = Arrangement.spacedBy(8.dp),
            itemVerticalAlignment = Alignment.CenterVertically) {
            if (label != null) Text(label, Modifier.alignByBaseline(), MaterialTheme.colorScheme.primary, style = type.labelMedium)
            else if (message.unread) Text("Unread", Modifier.alignByBaseline(), LocalPalette.current.unread, style = type.labelMedium)
            HStack(Modifier.alignByBaseline(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                Text(time, Modifier.weight(1f, fill = false), quiet, style = type.bodySmall.copy(fontFeatureSettings = "tnum"))
                Disclosure(expanded)
            }
        }
    }
}

// A null document is a completed parse that needs the illustrated text fallback.
private class ReaderParse(val document: ReaderDocument?)

@Composable private fun MessageView(vm: Mailbox, visit: ThreadVisit?, message: Message, clock: Clock, open: Boolean, label: String?, hit: SearchHighlight?,
                                    reveal: Boolean, onRevealed: () -> Unit, account: Account? = null, images: ImagePreferences? = null,
                                    inView: () -> Boolean = { false }) {
    var showBody by rememberSaveable(message.id) { mutableStateOf(open) }
    val partial = "spoke:body-unavailable" in message.labels
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    val (text, quote) = remember(message.body) { splitQuote(message.body) }
    val boundary = remember(message.body) { message.body.beforeQuote(text) }
    val hitInQuote = hit != null && quote.isNotEmpty() && hit.start + hit.length > boundary
    var showQuote by rememberSaveable(message.id) {
        mutableStateOf(hitInQuote || (hit != null && quote.isNotEmpty() && (message.readerHtml != null || message.wantsReaderHtml())))
    }
    // Measure the destination open even if LazyColumn restores a collapsed, offscreen row.
    val expanded = reveal || showBody
    val body = visit?.openBody(message)
    val quoted = showQuote || (reveal && hitInQuote)
    if (reveal) SideEffect {
        showBody = true
        if (hitInQuote) showQuote = true
        onRevealed()
    }
    val folded = quote.isNotEmpty() && !quoted
    val canFormat = expanded && images != null && visit != null && !partial && !message.isUnsent && !folded
    val html = message.readerHtml?.takeIf { canFormat }
    val source = message.readerContent()
    val tint = MaterialTheme.colorScheme.surface.matchBackground()
    val visibleEnd = if (quoted && quote.isNotEmpty()) message.body.length else boundary
    val highlighted = if (expanded) remember(message.body, message.bodyRuns, visibleEnd, hit, tint) {
        message.visibleBody(visibleEnd, hit, tint)
    } else null
    val parsed = if (html == null || highlighted == null) null else key(source) {
        val result by produceState<ReaderParse?>(null) {
            value = withContext(Dispatchers.Default) {
                val indices = message.visiblePictures(highlighted, false).mapTo(mutableSetOf()) { it.index }
                ReaderParse(parseReaderHtml(html, indices))
            }
        }
        result
    }
    var showPlain by rememberSaveable(message.id, message.at) { mutableStateOf(false) }
    val plain = showPlain
    val issue = message.formattingProblem()
    val load = vm.messageLoad
    val refreshing = load?.automatic == true && load.sameBody(message)
    val canLoad = expanded && visit != null && vm.canLoadMessage(visit, message)
    val manualFormat = canFormat && canLoad && !refreshing && message.wantsReaderHtml() &&
        (visit?.canAutoRefresh(message) == false || load?.problem != null)
    val requestInDetails = manualFormat && !message.needsHtmlRefresh &&
        (html != null || issue == null && !message.needsImageRefresh())
    val displayDetails = requestInDetails || (parsed?.document != null && hit == null) || message.suspectedTrackers > 0
    var showDetails by rememberSaveable(message.id, message.at) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(bottom = if (expanded) 12.dp else 0.dp)) {
        BoxWithConstraints(Modifier.fillMaxWidth().threadTarget(onClickLabel = if (expanded) "Collapse" else "Expand") {
            if (visit == null || vm.visit === visit && vm.messages.singleOrNull { it.id == message.id } == message &&
                visit.openBody(message) === body) {
                if (expanded) visit?.closedBody(message) else visit?.openedBody(message)
                showBody = !expanded
            }
        }
            .semantics {
                val state = if (expanded) "Expanded" else "Collapsed"
                stateDescription = if (message.unread && label != null) "Unread, $state" else state
            }
            .heightIn(min = 48.dp).padding(horizontal = Edge, vertical = 14.dp)) {
            val scale = LocalDensity.current.fontScale
            // Keep the full text width for addresses on narrow panes and at larger sizes.
            val narrow = maxWidth < 312.dp * scale
            val showInitial = scale < 1.3f && !narrow
            HStack(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (showInitial) SenderInitial(message.sender, Modifier.padding(top = 2.dp).size(40.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    val time = clock.sent(message.at, vm.minute)
                    // Keep the sender's full address in view even when the recipient list is folded.
                    val foldRecipients = expanded && scale >= 1.5f && narrow &&
                        account != null && !message.isUnsent && message.folder != "sent" &&
                        message.from.isNotBlank() && account.addresses.none { it.equals(message.from, true) }
                    if (foldRecipients || displayDetails) {
                        HStack {
                            SenderLine(message, label, time, expanded, Modifier.weight(1f))
                            val action = if (displayDetails) {
                                if (showDetails) "Hide message details" else "Show message details"
                            } else if (showDetails) "Hide recipients" else "Show recipients"
                            Action(Icons.Outlined.Info, action) { showDetails = !showDetails }
                        }
                    } else SenderLine(message, label, time, expanded)
                    if (foldRecipients && !showDetails) {
                        if (message.senderName.isNotBlank()) Text(message.from, color = quiet, style = type.bodyMedium)
                    } else if (expanded) {
                        val style = if (showInitial) type.bodyMedium.copy(fontSize = 13.sp, lineHeight = 18.sp) else type.bodyMedium
                        Text(message.route(), color = quiet, style = style)
                    }
                    if (expanded) {
                        message.reportedMailApp?.let { Text("Reported mail app · $it", Modifier.fillMaxWidth(), color = quiet, style = type.bodySmall) }
                        if (message.autoSubmitted == true) Text("Automated message", Modifier.fillMaxWidth(), color = quiet, style = type.bodySmall)
                    } else HStack(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        val preview = remember(text) { text.take(400).replace(Regex("\\s+"), " ").trim() }
                        Rest(if (partial) "This message could not be read completely." else preview, type.bodyMedium, color = quiet,
                            lines = if (scale >= 1.5f) 2 else 1)
                        if (message.attachments.isNotEmpty()) Icon(Symbols.Attach, "Has files", Modifier.size(16.dp), tint = quiet)
                    }
                }
            }
        }
        if (expanded && highlighted != null) {
            if (canFormat && canLoad && body != null && message.autoRefreshHtml() && !plain &&
                images.current() && inView() && showBody) {
                // Restart only for recovery. Claiming the retry must not cancel its own effect.
                val recovered = body.htmlRetry?.let { it.claimed || it.ready() } == true
                val lifecycle = LocalLifecycleOwner.current.lifecycle
                LaunchedEffect(visit, images, source, body, lifecycle, recovered) {
                    val reading = {
                        images.current() && inView() && showBody && !showPlain && showQuote == quoted &&
                            visit.openBody(message) === body
                    }
                    lifecycle.readerRequest(reading) { vm.refreshReaderHtml(visit, message, reading) }
                }
            }
            val reading = { images != null && images.current() && inView() && showBody && showQuote == quoted }
            if (parsed?.document != null && (hit != null || showDetails)) {
                TextButton(onClick = { showPlain = !plain }, Modifier.padding(horizontal = Edge - 12.dp)) {
                    Text(when {
                        plain -> "Show formatted email"
                        hit != null -> "Show plain text to see match"
                        else -> "Show plain text"
                    })
                }
            }
            val offerFormat = manualFormat && (!requestInDetails || showDetails)
            val visibleIssue = issue.takeUnless { requestInDetails && !showDetails }
            if (partial || canLoad && !refreshing && (visibleIssue != null || message.needsImageRefresh() || offerFormat)) {
                LoadMessage(vm, visit, message, partial, visibleIssue, offerFormat, reading)
            }
            val sender = message.formattingOffer()
            if (sender != null && body != null && images != null && !images.owner.sample && !folded) {
                TextButton(enabled = !images.busy && images.current(), onClick = {
                    if (reading()) vm.allowFormattedSender(images, message, body, reading)
                }, modifier = Modifier.padding(horizontal = Edge - 12.dp)) {
                    Text("Always format mail from $sender", style = type.labelMedium)
                }
            }
            if (showDetails && message.suspectedTrackers > 0) {
                Text("Possible tracking image blocked", Modifier.padding(horizontal = Edge, vertical = 3.dp),
                    color = quiet, style = type.bodySmall)
            }
            if (message.remoteImages > message.suspectedTrackers && !refreshing && html == null &&
                (images == null || partial || message.pictures?.items?.none { it.remote } != false)) {
                Text("Remote images blocked",
                    Modifier.padding(horizontal = Edge, vertical = 3.dp), color = quiet, style = type.bodySmall)
            }
            if (message.receiptRequested) {
                Text("The sender requested a read receipt. No receipt was sent.",
                    Modifier.padding(horizontal = Edge, vertical = 3.dp), color = quiet, style = type.bodySmall)
            }
            val document = parsed?.document?.takeUnless { plain }
            val review = if (visit != null && !partial && (message.webLinks.isNotEmpty() ||
                    document != null && message.formattedLinks.isNotEmpty())) {
                // Recheck visibility on tap, even before a pending collapse or mode change recomposes.
                rememberMessageLinkReview(vm, visit, message, visibleEnd, document) {
                    showBody && showQuote == quoted && showPlain == plain
                }
            } else null
            val linkColor = MaterialTheme.colorScheme.primary
            val layout = remember(document, review, linkColor) {
                review?.receipt(linkColor) { review.show(vm.visit, vm.messages, it) } ?: document
            }
            val content = remember(highlighted, review, linkColor, layout) {
                if (layout != null || review == null) highlighted else review.annotate(highlighted, linkColor) {
                    review.show(vm.visit, vm.messages, it)
                }
            }
            val parsing = html != null && parsed == null
            val plainPictures = message.pictures != null && (!parsing || plain)
            if (images == null || partial || message.isUnsent || layout == null && !plainPictures) {
                MessageText(content, Modifier.padding(horizontal = Edge).padding(top = 4.dp, bottom = 12.dp))
            } else key(images, source, document, body) {
                IllustratedBody(vm, images, message, content, folded, layout) {
                    inView() && showBody && showQuote == quoted && showPlain == plain && visit?.openBody(message) === body &&
                        vm.messages.singleOrNull { it.id == message.id }?.readerContent() == source
                }
            }
            if (quote.isNotEmpty()) TextButton(onClick = { showQuote = !quoted }, Modifier.padding(horizontal = Edge - 12.dp)) {
                Text(if (quoted) "Hide quoted text" else "Show quoted text", Modifier.weight(1f, fill = false).padding(end = 4.dp))
                Disclosure(quoted)
            }
            if (review != null) MessageLinks(vm, review)
            if (visit != null) MessageFiles(vm, message)
        }
    }
}

@Composable private fun LoadMessage(vm: Mailbox, visit: ThreadVisit?, message: Message, partial: Boolean,
                                    issue: String?, manualFormat: Boolean, reading: () -> Boolean) {
    if (visit == null || !vm.canLoadMessage(visit, message)) {
        Problem("This message could not be read completely.", Modifier.padding(horizontal = Edge))
        return
    }
    val load = vm.messageLoad
    val busy = load != null && load.problem == null
    val target = load?.takeIf { it.matches(message) }
    val problem = target?.problem
    Column(Modifier.padding(horizontal = Edge).semantics { liveRegion = LiveRegionMode.Polite }) {
        if (problem != null) Problem(problem)
        else if (issue != null) Text(issue, color = MaterialTheme.colorScheme.onSurfaceVariant,
            style = MaterialTheme.typography.bodyMedium)
        FlowRow(verticalArrangement = Arrangement.Center, itemVerticalAlignment = Alignment.CenterVertically) {
            if (partial && problem == null) Text("Message incomplete", color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = { vm.loadMessage(visit, message, reading) }, enabled = !busy) {
                Text(when {
                    busy && target != null -> "Loading message…"
                    partial -> "Load message"
                    issue != null || manualFormat && visit.triedHtml(message) -> "Retry formatting"
                    manualFormat && message.readerHtml != null -> "Refresh formatting"
                    manualFormat -> "Load formatted email"
                    else -> "Refresh message for images"
                })
            }
        }
    }
}

@Composable internal fun MessageFiles(vm: Mailbox, message: Message, inset: Dp = Edge) {
    if (message.attachments.isEmpty()) return
    // The reader and the reply composer can show different versions of the same message.
    val account = vm.account(message.accountId)?.takeUnless { vm.removing }
    var preview by remember(vm, vm.filter, vm.opened, vm.editor, account, message.id, message.threadId,
        message.attachments, message.attachmentInfo) { mutableStateOf<Int?>(null) }
    var saving by rememberSaveable { mutableStateOf<String?>(null) }
    val destination = rememberLauncherForActivityResult(CreateDocument("application/octet-stream")) { uri ->
        vm.export(saving, message, uri)
        saving = null
    }
    val colors = MaterialTheme.colorScheme
    message.attachments.forEachIndexed { index, file ->
        val name = safeFileName(file.name)
        val info = message.fileAt(index)
        val previewable = info?.canPreviewText == true && account != null
        val canSave = info != null && saving == null
        fun save() {
            val request = vm.chooseFile(message, index) ?: return
            saving = request
            try { destination.launch(name) }
            catch (_: android.content.ActivityNotFoundException) {
                vm.export(request, message, null)
                saving = null
                vm.notice = Notice("No file picker is available.")
            }
        }
        HStack(Modifier.padding(horizontal = inset, vertical = 4.dp).fillMaxWidth().clip(MaterialTheme.shapes.medium)
            .border(1.dp, colors.outlineVariant, MaterialTheme.shapes.medium)
            .then(if (previewable) Modifier else Modifier.threadTarget(enabled = canSave, onClickLabel = "Save file", role = null, onClick = ::save))
            .padding(end = 8.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            val tap = if (!previewable) Modifier else Modifier
                .threadTarget(enabled = saving == null) { preview = index }
                .semantics { contentDescription = "Preview $name" }
            HStack(Modifier.weight(1f).then(tap).heightIn(min = 48.dp).padding(start = 12.dp, top = 8.dp, bottom = 8.dp),
                Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
                Icon(Symbols.Attach, null, Modifier.size(20.dp), tint = colors.onSurfaceVariant)
                Column(Modifier.weight(1f)) {
                    Text(name, style = MaterialTheme.typography.bodyMedium)
                    info?.let {
                        val size = Formatter.formatShortFileSize(LocalContext.current, it.bytes)
                        Text(if (previewable) "Preview · $size" else size,
                            color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
            if (previewable) TextButton(onClick = ::save, enabled = canSave,
                modifier = Modifier.semantics { contentDescription = "Save $name" }) { Text("Save") }
            if (!previewable) Text(if (info == null) "Unavailable" else "Save",
                color = if (info == null) colors.onSurfaceVariant else colors.primary,
                style = MaterialTheme.typography.labelLarge)
        }
    }
    preview?.let { index ->
        key(index) { TextPreview(vm, message, index) { preview = null } }
    }
}

@Composable private fun TextPreview(vm: Mailbox, message: Message, index: Int, close: () -> Unit) {
    // Closing the dialog cancels its read. Never restore file contents from saved state.
    var result by remember { mutableStateOf<AttachmentPreview?>(null) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        try { result = vm.previewAttachment(message, index) }
        catch (_: MailError) { failed = true }
    }
    AlertDialog(onDismissRequest = close,
        title = { Text(safeFileName(message.attachments[index].name), maxLines = 2, overflow = TextOverflow.Ellipsis) },
        text = {
            val text = result?.text
            when {
                failed -> Problem("Couldn’t preview this file. Reopen the message or save the file.")
                text == null -> Waiting()
                text.isEmpty() -> Text("Empty file")
                else -> ScrollingText(text, MaterialTheme.typography.bodyMedium)
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("Close") } })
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
        MessageText(AnnotatedString(summary.text.ifEmpty { "There’s no text to summarize." }))
        Sources(summary.sourceIds.mapNotNull { id -> vm.messages.find { it.id == id } }, clock, vm.now())
    }
}

@Composable internal fun DraftWarnings(warnings: List<DraftWarning>) {
    if (warnings.isEmpty()) return
    Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
        for (warning in warnings) {
            val detail = "“${warning.text}”"
            Problem(when (warning.kind) {
                "amount" -> "Check the amount $detail against the latest message."
                "link" -> "Check the address or file $detail."
                "attachment" -> "The reply mentions a file, but none is attached."
                "placeholder" -> "Replace $detail before sending."
                "commitment" -> "Check the commitment $detail."
                "originalDetail" -> "Check that the suggestion keeps $detail from the draft."
                "detail" -> "$detail isn’t in the draft or its sources."
                else -> "Check $detail before using this text."
            })
        }
    }
}

/** The messages a suggestion came from, so it can be checked against them. */
@Composable internal fun Sources(
    sources: List<Message>,
    clock: Clock,
    now: Long,
    conversation: (() -> Unit)? = null,
    preview: (@Composable (Message) -> Unit)? = null,
) {
    var shown by remember(sources) { mutableStateOf<Message?>(null) }
    val colors = MaterialTheme.colorScheme
    if (sources.isNotEmpty()) FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
        Text("Based on", style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
        sources.distinctBy { it.id }.forEach { source ->
            TextButton(onClick = { shown = source }) {
                Text(source.byline(clock, now), Modifier.weight(1f, fill = false))
                Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, contentDescription = "View message", modifier = Modifier.size(18.dp))
            }
        }
    }
    shown?.let { message ->
        AlertDialog(onDismissRequest = { shown = null }, title = { Text(message.sender) }, text = {
            Column {
                if (preview != null) {
                    // Keep the message reachable when large text leaves little room in the dialog.
                    BoxWithConstraints {
                        Box(Modifier.heightIn(max = maxHeight / 2)) { preview(message) }
                    }
                }
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(clock.full(message.at), style = MaterialTheme.typography.bodySmall)
                    MessageText(AnnotatedString(message.body.trim()))
                    message.attachments.forEach { Text(safeFileName(it.name), style = MaterialTheme.typography.bodyMedium) }
                }
            }
        }, dismissButton = {
            if (conversation != null) TextButton(onClick = { shown = null; conversation() }) { Text("Conversation") }
        }, confirmButton = {
            TextButton(onClick = { shown = null }) { Text(if (preview != null) "Back to suggestion" else "Close") }
        })
    }
}

/** Suggestions stay off until someone turns them on for a mailbox. */
@Composable internal fun AllowSuggestions(vm: Mailbox, account: Account, dismiss: () -> Unit,
                                         current: () -> Boolean = { true }, then: () -> Unit) =
    Confirm("Turn on suggestions?", "Spoke will read the open thread and your draft for ${account.email} on this device. " +
        "Nothing is sent to an AI service. You can turn this off in Settings.", "Turn on", dismiss, "Not now") {
        vm.allowSuggestions(account.id, true, current, then)
    }
