package org.spoke.mail

import androidx.activity.compose.LocalActivity
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Mail, drafts or the outbox, under the one heading that leads to all of them. [mail] keeps its position while a thread is open. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun ListPane(vm: Mailbox, mail: LazyListState, messages: SnackbarHostState, split: Boolean,
                                  modifier: Modifier, choose: (() -> Unit)?) {
    val clock = rememberClock()
    val selecting = vm.selected != null
    val starting = vm.searching && vm.terms.isEmpty()
    val list = if (vm.place == Place.Mail) mail else key(vm.place) { rememberLazyListState() }
    val filters = remember(vm) { Filters(vm) }
    var shown by rememberSaveable { mutableStateOf(vm.listing.toString()) }
    LaunchedEffect(vm.listing) {
        val current = vm.listing.toString()
        if (current != shown) { mail.scrollToItem(0); shown = current }
    }
    Scaffold(modifier, topBar = {
        Bar(list.canScrollBackward && !starting, 0.dp) {
            if (selecting) SelectionTitle(vm) else if (vm.searching) SearchField(vm, filters) else ListTitle(vm, choose)
        }
    }, bottomBar = {
        if (selecting) SelectionActions(vm)
        else if (!vm.searching) ListActions(vm, choose)
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        PullToRefreshBox(vm.sync.refreshing, vm::refresh,
            Modifier.padding(padding).consumeWindowInsets(padding).imePadding().fillMaxSize()) {
            if (starting) SearchStart(vm, filters)
            else if (vm.place == Place.Mail) Rows(vm, list, clock, split)
            else LazyColumn(Modifier.fillMaxSize(), list) { if (vm.place == Place.Drafts) drafts(vm, clock) else outbox(vm, clock) }
        }
    }
    filters.date?.let { filter ->
        DayDialog("Search", clock.at(vm.now()).toLocalDate(), dismiss = { filters.date = null }) { filters.date = null; vm.narrowSearch(filter + it) }
    }
    if (filters.label) LabelSearch(vm) { filters.label = false }
}

@Composable private fun Rows(vm: Mailbox, list: LazyListState, clock: Clock, split: Boolean) {
    val rows = vm.page?.rows.orEmpty()
    val now = vm.minute
    val sections = remember(rows, clock, now) { rows.groupBy { it.followUp?.section(now) ?: clock.place(it.at, now).first } }
    // Someone at the top sees new mail arrive. Someone further down keeps their place.
    val first = rows.firstOrNull()?.key
    val previous = remember { arrayOf(first) }
    SideEffect {
        if (previous[0] != first && !list.canScrollBackward) list.requestScrollToItem(0)
        previous[0] = first
    }
    val notes = vm.notes()
    LazyColumn(Modifier.fillMaxSize(), list) {
        if (notes.isNotEmpty()) item("notes") { Notes(notes) }
        if (vm.terms.isNotEmpty()) item("search") { SearchTools(vm) }
        // Keep keyed rows stable. Sliding neighbors would obscure a message restored by Undo.
        sections.entries.forEachIndexed { index, (title, group) ->
            item("section $title", "section") {
                Heading(title, Modifier.padding(horizontal = Edge).padding(top = if (index == 0) 4.dp else 16.dp, bottom = 4.dp))
            }
            items(group, { arrayListOf(it.accountId, it.threadId) }, { "row" }) { row ->
                MailRow(vm, row, clock, split && row.key == vm.opened, Modifier)
            }
        }
        end(vm)
    }
}

private fun LazyListScope.end(vm: Mailbox) {
    val page = vm.page
    val problem = vm.listProblem
    if (problem != null) item("problem") {
        Problem(MailError(problem).description, Modifier.padding(horizontal = Edge),
            if (problem == "search") null else "Try again") { vm.reload() }
    } else if (page == null) item("loading") { Waiting() }
    else if (page.rows.isEmpty()) item("empty") {
        Empty(when {
            vm.incompleteSearch -> "No matches on this device"
            vm.terms.isNotEmpty() -> "No matches for “${vm.terms}”"
            vm.folder == Folder.inbox -> (listOf("No mail in your inbox") + vm.clearedInboxes()).joinToString("\n")
            vm.folder == Folder.all -> "No mail"
            else -> "Nothing in ${vm.folder.title}"
        })
    } else if (page.more) item("more") {
        LaunchedEffect(page.rows.size) { vm.more() }
        Waiting()
    }
    if (problem == null && page != null && !page.more) {
        val note = when {
            vm.providerLimited -> "Some mail couldn’t be searched online."
            vm.providerPending || (page.rows.isEmpty() && vm.incompleteSearch) -> null
            page.incomplete || vm.incompleteSearch -> "Some mail has not been downloaded yet."
            else -> null
        }
        if (note != null) item("incomplete") {
            Text(note, Modifier.padding(horizontal = Edge, vertical = 16.dp),
                MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
@Composable internal fun Empty(text: String) =
    Text(text, Modifier.padding(Edge), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)

/** Local mail usually opens at once. Only a longer wait is worth showing. */
@Composable internal fun Waiting(label: String = "Loading") {
    var show by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { delay(300); show = true }
    Box(Modifier.fillMaxWidth().height(72.dp), contentAlignment = Alignment.Center) {
        if (show) CircularProgressIndicator(Modifier.size(32.dp).semantics { contentDescription = label })
    }
}

// Heading

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun ListTitle(vm: Mailbox, choose: (() -> Unit)?) {
    val mail = vm.place == Place.Mail
    var preview by remember { mutableStateOf(false) }
    if (mail && preview) PreviewChoice(vm) { preview = false }
    TopAppBar(expandedHeight = 56.dp, title = {
        val title = if (choose == null) Modifier else Modifier.clip(MaterialTheme.shapes.small)
            .clickable(onClickLabel = "Choose an account or mailbox", role = Role.Button, onClick = choose)
        HStack(title.semantics(mergeDescendants = true) { heading() }.heightIn(min = 48.dp).padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(if (mail) vm.folder.title else vm.place.name, Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.titleLarge.copy(fontSize = 20.sp, lineHeight = 1.25.em),
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (choose != null) Icon(Icons.Outlined.KeyboardArrowDown, null, Modifier.padding(start = 4.dp).size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }, actions = {
        if (mail) Action(Icons.Outlined.Search, "Search", onClick = vm::openSearch)
        Overflow(listOfNotNull(if (mail) Item("Select", action = vm::startSelecting) else null, Item("Refresh", action = vm::refresh),
            if (mail) Item("Message preview") { preview = true } else null,
            Item("Settings") { vm.show(Place.Settings) }))
    })
}

@Composable private fun AccountChoices(vm: Mailbox, leave: (() -> Unit) -> Unit) {
    Column(CellInset) {
        if (vm.accounts.size > 1) Cell("All accounts", vm.filter == null, account = true) { leave { vm.narrow(null) } }
        vm.accounts.forEach { account ->
            val name = vm.listAccountName(account.id)
            Cell(name, vm.accounts.size == 1 || vm.filter == account.id, detail = account.email.takeUnless { it == name }, account = true) {
                leave { if (vm.accounts.size > 1 && vm.account(account.id) != null) vm.narrow(account.id) }
            }
        }
    }
}

/** Accounts keep their full addresses. Folders and views share the selected account. */
@Composable internal fun Mailboxes(vm: Mailbox, dismiss: () -> Unit) = Sheet(dismiss) { leave ->
    if (vm.accounts.size > 1) {
        AccountChoices(vm, leave)
        HorizontalDivider(Modifier.padding(horizontal = Edge, vertical = 8.dp))
    }
    val counts = visibleInboxCounts(vm)
    @Composable fun Folders(vararg folders: Folder) = folders.forEach { folder ->
        Cell(folder.title, vm.place == Place.Mail && vm.folder == folder, unread = counts?.forFolder(folder)) {
            leave { vm.choose(vm.filter, folder) }
        }
    }
    val label = Modifier.padding(start = 12.dp, top = 8.dp, bottom = 4.dp)
    val divider = Modifier.padding(horizontal = 12.dp, vertical = 5.dp)
    Columns({
        Heading("Folders", label)
        Folders(Folder.inbox)
        Cell("Drafts", vm.place == Place.Drafts, vm.shownDrafts.size) { leave { vm.show(Place.Drafts) } }
        Cell("Outbox", vm.place == Place.Outbox, vm.shownOutbox.size) { leave { vm.show(Place.Outbox) } }
        Folders(Folder.sent)
        HorizontalDivider(divider)
        Folders(Folder.archive, Folder.all, Folder.spam, Folder.trash)
    }, {
        Heading("Views", label)
        Folders(Folder.important, Folder.needsReply, Folder.waiting, Folder.newsletters)
        HorizontalDivider(divider)
        Folders(Folder.unread, Folder.starred, Folder.snoozed, Folder.reminders)
    })
    InboxCountNote(counts)
}

@Composable private fun ListActions(vm: Mailbox, choose: (() -> Unit)?) = Surface {
    Column {
        HorizontalDivider()
        HStack(Modifier.navigationBarsPadding().fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically) {
            if (choose != null) Action(Icons.Outlined.Menu, "Mailboxes", onClick = choose)
            Box(Modifier.weight(1f).padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
                AccountSwitch(vm)
            }
            ComposeButton(vm)
        }
    }
}

@Composable private fun AccountSwitch(vm: Mailbox) {
    val only = vm.accounts.singleOrNull()
    if (vm.accounts.isEmpty()) return
    if (vm.sample && only != null) {
        AccountName(vm, only.id, style = MaterialTheme.typography.bodyMedium)
        return
    }
    // A successful connection changes the account list and returns to the new inbox.
    var choosing by rememberSaveable(vm.accounts.size) { mutableStateOf(false) }
    var adding by rememberSaveable(vm.accounts.size) { mutableStateOf(false) }
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val action = if (only == null) "Switch account" else "Accounts"
    HStack(Modifier.clip(MaterialTheme.shapes.small).clickable(onClickLabel = action, role = Role.Button) { choosing = true }
        .sizeIn(minWidth = 48.dp, minHeight = 48.dp).padding(horizontal = 8.dp),
        Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
        Text((only?.id ?: vm.filter)?.let(vm::listAccountName) ?: "All accounts", Modifier.weight(1f, fill = false),
            color = quiet, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Icon(Icons.Outlined.KeyboardArrowDown, null, Modifier.size(18.dp), tint = quiet)
    }
    if (choosing) Sheet({ choosing = false }) { leave ->
        AccountChoices(vm, leave)
        if (!vm.sample && vm.signingIn == null) {
            HorizontalDivider(Modifier.padding(horizontal = Edge, vertical = 8.dp))
            Column(CellInset) { Cell("Add account") { leave { adding = true; choosing = false } } }
        }
    }
    if (adding && !vm.sample) Sheet({
        if (vm.signingIn != null) vm.cancelSignIn()
        adding = false
    }, "Add account") { SignInOptions(vm, LocalActivity.current) }
}

@Composable private fun ComposeButton(vm: Mailbox) {
    var choosing by remember { mutableStateOf(false) }
    val only = vm.filter ?: vm.accounts.singleOrNull()?.id
    val colors = MaterialTheme.colorScheme
    Box {
        Action(Icons.Outlined.Edit, "Compose") { if (only != null) vm.compose(only, Mode.new) else choosing = true }
        DropdownMenu(choosing, { choosing = false }) {
            Heading("Send from", Modifier.padding(horizontal = 12.dp, vertical = 8.dp))
            vm.accounts.forEach { account ->
                DropdownMenuItem(text = {
                    Column(Modifier.padding(vertical = 8.dp)) {
                        Text(vm.listAccountName(account.id), style = MaterialTheme.typography.bodyLarge)
                        Text(account.email, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                    }
                }, onClick = { choosing = false; vm.compose(account.id, Mode.new) })
            }
        }
    }
}

// Notes above the list

private class Note(val text: String, val problem: Boolean = true, val action: String? = null, val perform: () -> Unit = {})
/** Sync problems name the mailbox they belong to and come with the action that fixes them. */
private fun Mailbox.notes(): List<Note> = buildList {
    problem?.let { add(Note(MailError(it).description)) }
    if (stuck > 0) add(Note(if (stuck == 1) "1 message in the outbox needs attention." else "$stuck messages in the outbox need attention.",
        action = "Open outbox", perform = ::showStuck))
    accounts.filter { filter == null || it.id == filter }.forEach { account ->
        val health = sync.health[account.id] ?: return@forEach
        val name = labels[account.id]
        when (val code = health.problem) {
            // The note about the outbox covers a delivery that is not confirmed.
            null, "offline", "uncertain" -> {}
            "unauthorized", "denied", "otherAccount", "addressChanged" -> add(Note("$name: ${MailError(code).description}", action = "Open settings") { show(Place.Settings) })
            "smtpLogin", "appPassword", "serverDenied", "certificate" -> add(Note("$name: ${MailError(code).description}", action = "Sign in again") { connectServers(account) })
            else -> add(Note("$name: ${MailError(code).description}"))
        }
        val missing = health.status?.lostEdits ?: 0
        if (missing > 0) add(Note(if (missing == 1) "$name: A change couldn’t be verified. The message moved or disappeared."
            else "$name: $missing changes couldn’t be verified. Messages moved or disappeared.",
            action = "Dismiss") { dismissLostEdits(account.id) })
        val failed = (health.status?.failed ?: 0) - missing
        if (failed > 0) add(Note("$name: ${if (failed == 1) "1 change was" else "$failed changes were"} not accepted by the provider.",
            action = "Try again") { retry(account.id) })
    }
    if (page?.offline == true || sync.health.values.any { it.problem == "offline" }) add(Note("Offline. Showing mail saved on this device.", problem = false))
}
@Composable private fun Notes(notes: List<Note>) = Column(Modifier.padding(horizontal = Edge)) {
    notes.forEach { note ->
        if (note.problem) Problem(note.text, action = note.action, perform = note.perform)
        else Text(note.text, Modifier.padding(vertical = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    }
}

// Rows

/** The engine gives UTF-16 offsets in plain text. Only add emphasis, never links. */
internal fun SearchMatch.preview(ink: Color) = buildAnnotatedString {
    val context = listOfNotNull(
        if (folder == "drafts") "Draft" else Folder.entries.find { it.name == folder && it != Folder.inbox }?.title,
        when (field) {
            "body" -> if (quoted) "Quoted text" else null
            "sender" -> "From"
            "recipients" -> "Recipient"
            "subject" -> "Subject"
            "filename" -> "File"
            else -> null
        },
    )
    if (context.isNotEmpty()) append(context.joinToString(" · ", postfix = " · "))
    val offset = length
    val excerpt = this@preview.text
    append(excerpt)
    if (field == "provider") return@buildAnnotatedString
    for (hit in highlights) {
        if (hit.fits(excerpt)) addStyle(SpanStyle(color = ink, fontWeight = FontWeight.SemiBold),
            offset + hit.start, offset + hit.start + hit.length)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun MailRow(vm: Mailbox, row: Row, clock: Clock, open: Boolean, modifier: Modifier) {
    val selecting = vm.selected != null
    val chosen = row.key in vm.selected.orEmpty()
    val toggleLabel = if (chosen) "Deselect" else "Select"
    val target = Target.One(row.key)
    val state = rememberSwipeToDismissBoxState(positionalThreshold = { it * 0.35f })
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(state.targetValue) {
        if (state.targetValue != SwipeToDismissBoxValue.Settled) haptics.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
    }
    val settings = vm.settings
    fun swipe(value: SwipeToDismissBoxValue) = when (value) {
        SwipeToDismissBoxValue.StartToEnd -> settings.right
        SwipeToDismissBoxValue.EndToStart -> settings.left
        SwipeToDismissBoxValue.Settled -> Swipe.Off
    }
    val colors = MaterialTheme.colorScheme
    val now = vm.minute
    val match = row.matchFor(vm.terms)
    val searchPreview = remember(match, colors.onSurface) { match?.preview(colors.onSurface) }
    val earlier = remember(match, clock, row.at, now) {
        match?.takeIf { it.earlier && it.folder != "drafts" }?.let { clock.earlier(it.at, row.at, now) }
    }
    val start by animateDpAsState(if (selecting) 56.dp else Edge, label = "text start")
    SwipeToDismissBox(state, enableDismissFromStartToEnd = settings.right != Swipe.Off, modifier = modifier,
        enableDismissFromEndToStart = settings.left != Swipe.Off, gesturesEnabled = !selecting,
        onDismiss = { value -> vm.swipe(row, swipe(value)); scope.launch { state.reset() } },
        backgroundContent = { SwipeHint(row, swipe(state.dismissDirection), state.dismissDirection == SwipeToDismissBoxValue.StartToEnd) }) {
        Box(Modifier.fillMaxWidth().background(if (chosen || open && !selecting) colors.secondaryContainer else colors.surface).combinedClickable(
            onClickLabel = if (selecting) toggleLabel else "Open", onLongClickLabel = toggleLabel, onLongClick = { vm.toggle(row.key) },
            onClick = { if (selecting) vm.toggle(row.key) else vm.open(row) }).semantics(mergeDescendants = true) {
                // This replaces the state a checkbox would announce, so it says that as well.
                val state = if (selecting) (if (chosen) "Selected" else "Not selected") else if (open) "Open" else null
                listOfNotNull(state, if (row.unread) "Unread" else null).let { if (it.isNotEmpty()) stateDescription = it.joinToString() }
                if (selecting) {
                    role = Role.Checkbox
                    toggleableState = ToggleableState(chosen)
                } else if (open) selected = true
                customActions = listOf(
                    CustomAccessibilityAction(toggleLabel) { vm.toggle(row.key); true },
                    CustomAccessibilityAction("Archive") { vm.act(target, Mutation.archive); true },
                    CustomAccessibilityAction("Move to Trash") { vm.act(target, Mutation.trash); true },
                    CustomAccessibilityAction(if (row.unread) "Mark read" else "Mark unread") { vm.act(target, Mutation.read(row.unread)); true },
                    CustomAccessibilityAction(if (row.starred) "Remove star" else "Star") { vm.act(target, Mutation.star(!row.starred)); true },
                )
            }) {
            // The box itself has a 2dp margin, so its edge meets the text edge.
            if (selecting) Checkbox(chosen, onCheckedChange = null, Modifier.padding(start = Edge - 2.dp, top = 6.dp))
            val item = row.followUp
            val sender = item?.recipient?.takeIf { it.isNotBlank() } ?: row.sender
            val time = if (item == null) clock.place(row.at, now).second else ""
            val fullTime = if (item == null) clock.full(row.at) else buildString {
                append("${item.section(now)}, ${clock.full(item.due)}")
                if (item.count > 1) append(", ${item.count} follow-ups")
            }
            Column(Modifier.padding(start = start, end = Edge)) {
                Entry(vm, row.accountId, sender, row.subject.ifBlank { "No subject" }, Modifier,
                    if (settings.preview == InboxPreview.None) null else row.previewFor(match), time, fullTime,
                    row.unread, row.count, row.hasAttachments, row.starred, dot = !selecting,
                    hasDraft = (row.hasDraft || row.folder == "drafts" && vm.terms.isNotBlank()) && match?.folder != "drafts",
                    searchPreview = searchPreview, previewLines = settings.preview.lines, earlierMatchTime = earlier,
                    latestTime = item == null && row.labelsLatest(match))
                if (item != null) FollowUpLine(vm, row.key, item, clock, inList = true)
            }
        }
    }
}

@Composable private fun SwipeHint(row: Row, swipe: Swipe, start: Boolean) {
    val (icon, text) = when (swipe) {
        Swipe.Archive -> Symbols.Archive to "Archive"
        Swipe.Trash -> Icons.Outlined.Delete to "Move to Trash"
        Swipe.Read -> if (row.unread) Symbols.Read to "Mark read" else Icons.Outlined.Email to "Mark unread"
        Swipe.Star -> Icons.Outlined.Star to if (row.starred) "Remove star" else "Star"
        Swipe.Off -> return
    }
    HStack(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surfaceContainerHighest).padding(horizontal = Edge), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp, if (start) Alignment.Start else Alignment.End)) {
        Icon(icon, null)
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}

// Search

/** Ways to narrow a search, for people who do not know what to type. */
private class Filters(vm: Mailbox) {
    /** The date filter that is waiting for a day. */
    var date by mutableStateOf<String?>(null)
    /** Whether the label filter is waiting for a name. */
    var label by mutableStateOf(false)
    val items = listOf("Sender" to "from:", "Recipient" to "to:", "Subject" to "subject:", "Has files" to "has:attachment",
        "Unread" to "is:unread", "Starred" to "is:starred").map { (name, text) -> Item(name) { vm.narrowSearch(text) } } +
        Item("Label") { label = true } + Item("After a date") { date = "after:" } + Item("Before a date") { date = "before:" }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SearchField(vm: Mailbox, filters: Filters) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    // Text can also come from a saved search or a filter. The cursor then belongs at its end.
    var typed by remember(vm) { mutableStateOf(TextFieldValue(vm.query, TextRange(vm.query.length))) }
    val value = if (typed.text == vm.query) typed else TextFieldValue(vm.query, TextRange(vm.query.length))
    // A saved search or a filter can replace the value independently of the keyboard.
    SideEffect { if (vm.query == value.text && typed.text != value.text) typed = value }
    LaunchedEffect(vm.query) { if (vm.query.isEmpty() || vm.query.endsWith(':')) focus.requestFocus() }
    TopAppBar(navigationIcon = {
        Action(Icons.AutoMirrored.Outlined.ArrowBack, "Close search", Modifier.padding(start = 4.dp), onClick = vm::closeSearch)
    }, title = {
        val colors = MaterialTheme.colorScheme
        val style = MaterialTheme.typography.bodyLarge
        BasicTextField(value, { if (vm.editSearch(typed.text, it.text)) typed = it }, Modifier.fillMaxWidth().focusRequester(focus),
            textStyle = style.copy(color = colors.onSurface), singleLine = true, cursorBrush = SolidColor(colors.primary),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { keyboard?.hide() }) { text ->
            Box(Modifier.heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) {
                if (vm.query.isEmpty()) Text("Search all mail", color = colors.onSurfaceVariant, style = style, maxLines = 1)
                text()
            }
        }
    }, actions = {
        if (vm.query.isNotEmpty()) {
            Action(Icons.Outlined.Close, "Clear search") { vm.search("", 0) }
            Overflow(filters.items, "Add a filter", Symbols.Filter)
        }
    })
}

@Composable private fun SearchStart(vm: Mailbox, filters: Filters) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        DescribeSearch(vm, vm.writing.search)
        val label = Modifier.padding(horizontal = Edge).padding(top = 16.dp, bottom = 4.dp)
        if (vm.searches.isNotEmpty()) Heading("Saved searches", label)
        vm.searches.forEach { search ->
            Line(search.name, detail = search.query.takeIf { it != search.name }, trailing = {
                Action(Icons.Outlined.Delete, "Delete ${search.name}", Modifier.offset(x = 12.dp)) { vm.deleteSearch(search) }
            }) { vm.run(search) }
        }
        Heading("Filters", label)
        val (left, right) = filters.items.chunked((filters.items.size + 1) / 2)
        Columns({ left.forEach { Cell(it.text, onClick = it.action) } }, { right.forEach { Cell(it.text, onClick = it.action) } })
    }
}

@Composable private fun SearchTools(vm: Mailbox) {
    var naming by remember { mutableStateOf(false) }
    FlowRow(CellInset, itemVerticalAlignment = Alignment.CenterVertically) {
        if (vm.listProblem == null && vm.searches.none { it.query == vm.terms }) TextButton(onClick = { naming = true }) { Text("Save search") }
        val busy = vm.searchingProvider
        val action = if (busy) "Searching online…" else vm.providerAction
        if (action != null) {
            // Keep the same focus target while waiting. searchProvider also
            // rejects repeat activation from a keyboard or accessibility service.
            TextButton(onClick = vm::searchProvider, modifier = Modifier.semantics {
                liveRegion = LiveRegionMode.Polite
                if (busy) disabled()
            }) { Text(action) }
        }
    }
    if (naming) TextPrompt("Save search", "Name", "Save", vm.terms, dismiss = { naming = false }) { vm.saveSearch(it) }
}

// Selection

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SelectionTitle(vm: Mailbox) {
    val count = vm.selected.orEmpty().size
    TopAppBar(navigationIcon = { Action(Icons.Outlined.Close, "Stop selecting", Modifier.padding(start = 4.dp), onClick = vm::stopSelecting) }, title = {
        Text(if (count == 0) "Select mail" else "$count selected", Modifier.semantics { heading(); liveRegion = LiveRegionMode.Polite })
    }, actions = { TextButton(onClick = vm::selectAll) { Text("Select all") } })
}

@Composable private fun SelectionActions(vm: Mailbox) {
    val rows = vm.rows(Target.Selection)
    val ready = rows.isNotEmpty()
    val unread = !ready || rows.any { it.unread }
    val more = remember { MoreState() }
    Surface {
        Column {
            HorizontalDivider()
            HStack(Modifier.navigationBarsPadding().fillMaxWidth().padding(8.dp), Arrangement.SpaceEvenly) {
                Action(Symbols.Archive, "Archive", enabled = ready) { vm.act(Target.Selection, Mutation.archive) }
                Action(Icons.Outlined.Delete, "Move to Trash", enabled = ready) { vm.act(Target.Selection, Mutation.trash) }
                Action(if (unread) Symbols.Read else Icons.Outlined.Email, if (unread) "Mark read" else "Mark unread", enabled = ready) {
                    vm.act(Target.Selection, Mutation.read(unread))
                }
                Action(Symbols.Snooze, "Snooze", enabled = ready) { more.snoozing = true }
                Overflow(listOf(Item("Star") { vm.act(Target.Selection, Mutation.star(true)) },
                    Item("Remove star") { vm.act(Target.Selection, Mutation.star(false)) }) +
                    moveItems(vm, Target.Selection) + labelItem(vm, rows.map { it.accountId }, more), enabled = ready)
            }
        }
    }
    MoreDialogs(vm, Target.Selection, more)
}

// Actions shared by the selection and an open thread

/** Which follow-up question is open. */
internal class MoreState {
    var snoozing by mutableStateOf(false)
    var labeling by mutableStateOf(false)
    var grouping by mutableStateOf(false)
}

internal fun moveItems(vm: Mailbox, target: Target) = listOf(Folder.inbox, Folder.archive, Folder.spam)
    .filter { it != vm.folder }.map { folder -> Item("Move to ${folder.title}") { vm.act(target, Mutation.move(folder.name)) } }

/** Gmail identifies labels by codes that the engine cannot look up, so names only work elsewhere. */
internal fun labelItem(vm: Mailbox, accounts: List<String>, more: MoreState) =
    if (accounts.mapNotNull(vm::account).any { it.provider == Provider.gmail && !it.sample }) emptyList()
    else listOf(Item("Labels") { more.labeling = true })

@Composable internal fun MoreDialogs(vm: Mailbox, target: Target, more: MoreState) {
    if (more.snoozing) {
        val clock = rememberClock()
        TimeSheet("Snooze until", laterTimes(clock.at(vm.now())), vm.now(), { more.snoozing = false },
            note = "Snoozed mail returns to the inbox on this device. Android can delay it.") { vm.snooze(target, it, clock.full(it)) }
    }
    if (more.labeling) Labels(vm, target) { more.labeling = false }
}

@Composable private fun Labels(vm: Mailbox, target: Target, dismiss: () -> Unit) {
    val open = (target as? Target.One)?.key == vm.opened && vm.opened != null
    val current = if (open) visibleLabels(vm.messages.flatMap { it.labels }) else emptyList()
    val accounts = if (target is Target.One) listOf(target.key.accountId) else vm.rows(target).map { it.accountId }.distinct()
    val imap = accounts.any { vm.account(it)?.provider == Provider.imap }
    val problem: (String) -> String? = if (imap) ::labelProblem else { _ -> null }
    // Only labels that every chosen account accepts.
    val others = (accounts.flatMap(vm::knownLabels).distinct() - current.toSet()).filter { problem(it) == null }
    TextPrompt("Labels", "Add a label", "Add", max = if (imap) IMAP_LABEL else 120, problem = problem, dismiss = dismiss, extra = {
        current.forEach { label ->
            Line(label, inset = 0.dp, trailing = {
                TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
        others.forEach { label ->
            Line(label, inset = 0.dp, trailing = {
                TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, true)) }) { Text("Add") }
                if (!open) TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
    }) { vm.act(target, Mutation.label(it, true)) }
}
