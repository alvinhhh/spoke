package org.spoke.mail

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Star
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The mail list with its bars. [navigation] is the bottom bar, if the window is narrow enough to need one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun MailList(vm: Mailbox, list: LazyListState, messages: SnackbarHostState, narrow: Boolean,
                                  modifier: Modifier = Modifier, navigation: @Composable () -> Unit = {}) {
    val selecting = vm.selected != null
    var shown by rememberSaveable { mutableStateOf(vm.listing.toString()) }
    LaunchedEffect(vm.listing) {
        val current = vm.listing.toString()
        if (current != shown) { list.scrollToItem(0); shown = current }
    }
    Scaffold(modifier, topBar = {
        Column {
            when {
                selecting -> SelectionTitle(vm)
                vm.searching -> SearchField(vm)
                else -> ListTitle(vm)
            }
            if (vm.accounts.size > 1) AccountFilter(vm)
        }
    }, bottomBar = { if (selecting) SelectionActions(vm) else if (!vm.searching) navigation() },
        floatingActionButton = { if (narrow && !selecting && !vm.searching) ComposeButton(vm) },
        snackbarHost = { SnackbarHost(messages) }) { padding ->
        PullToRefreshBox(vm.sync.refreshing, vm::refresh, Modifier.padding(padding).consumeWindowInsets(padding).imePadding().fillMaxSize()) {
            if (vm.searching && vm.query.isBlank()) SearchStart(vm) else Rows(vm, list, narrow)
        }
    }
}

@Composable private fun Rows(vm: Mailbox, list: LazyListState, narrow: Boolean) {
    val clock = rememberClock()
    val rows = vm.page?.rows.orEmpty()
    // Someone at the top sees new mail arrive. Someone further down keeps their place.
    val first = rows.firstOrNull()?.key
    val previous = remember { arrayOf(first) }
    SideEffect {
        if (previous[0] != first && list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset == 0) list.requestScrollToItem(0)
        previous[0] = first
    }
    LazyColumn(Modifier.fillMaxSize(), list, PaddingValues(bottom = if (narrow) 88.dp else 16.dp)) {
        item("status") { Status(vm) }
        if (vm.query.isNotBlank()) item("search") { SearchTools(vm) }
        items(rows, key = { arrayListOf(it.accountId, it.threadId) }) { row ->
            MailRow(vm, row, clock, open = !narrow && row.key == vm.opened)
            HorizontalDivider(Modifier.padding(start = 72.dp))
        }
        end(vm)
    }
}

private fun LazyListScope.end(vm: Mailbox) {
    val page = vm.page
    val problem = vm.listProblem
    if (problem != null) item("problem") {
        Problem(MailError(problem).description, Modifier.padding(horizontal = 16.dp),
            if (problem == "search") null else "Try again") { vm.reload() }
    } else if (page == null) item("loading") { Waiting() }
    else if (page.rows.isEmpty()) item("empty") {
        Text(when {
            vm.query.isNotBlank() -> "No matches for “${vm.query.trim()}”"
            vm.folder == Folder.inbox -> "No mail in your inbox"
            vm.folder == Folder.all -> "No mail"
            else -> "Nothing in ${vm.folder.title}"
        }, Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge)
    } else if (page.more) item("more") {
        LaunchedEffect(page.rows.size) { vm.more() }
        Waiting()
    }
}

/** Local mail usually opens at once. Only a longer wait is worth showing. */
@Composable internal fun Waiting(label: String = "Loading") {
    var show by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { delay(300); show = true }
    Box(Modifier.fillMaxWidth().height(72.dp), contentAlignment = Alignment.Center) {
        if (show) CircularProgressIndicator(Modifier.size(32.dp).semantics { contentDescription = label })
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun ListTitle(vm: Mailbox) {
    var folders by remember { mutableStateOf(false) }
    TopAppBar(title = {
        HStack(Modifier.clip(MaterialTheme.shapes.small).clickable(onClickLabel = "Choose a view", role = Role.Button) { folders = true }
            .heightIn(min = 48.dp).padding(end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(vm.folder.title, Modifier.weight(1f, fill = false).semantics { heading() }, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.Default.ArrowDropDown, null)
        }
    }, actions = {
        IconButton(onClick = vm::openSearch) { Icon(Icons.Outlined.Search, "Search") }
        Overflow(listOf(Item("Select mail", action = vm::startSelecting), Item("Refresh", action = vm::refresh)))
    })
    if (folders) Sheet("Views", { folders = false }) {
        Folder.entries.forEach { folder ->
            if (folder == Folder.important) Heading("Groups", Modifier.padding(horizontal = 16.dp).padding(top = 16.dp, bottom = 4.dp))
            val current = folder == vm.folder
            Line(folder.title, Modifier.semantics { selected = current }.background(
                if (current) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent), trailing = {
                if (current) Icon(Icons.Outlined.Check, null)
            }) { folders = false; vm.choose(vm.filter, folder) }
        }
    }
}

@Composable private fun AccountFilter(vm: Mailbox) {
    HStack(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        @Composable fun chip(id: String?, name: @Composable () -> Unit) = FilterChip(vm.filter == id, { vm.narrow(id) }, name,
            Modifier.semantics { role = Role.RadioButton })
        chip(null) { Text("All accounts") }
        vm.accounts.forEach { account -> chip(account.id) { AccountName(vm, account.id) } }
    }
}

@Composable internal fun ComposeButton(vm: Mailbox, modifier: Modifier = Modifier) {
    var choosing by remember { mutableStateOf(false) }
    val only = vm.filter ?: vm.accounts.singleOrNull()?.id
    Box(modifier) {
        ExtendedFloatingActionButton(onClick = { if (only != null) vm.compose(only, Mode.new) else choosing = true },
            containerColor = MaterialTheme.colorScheme.primary, contentColor = MaterialTheme.colorScheme.onPrimary) {
            Icon(Icons.Outlined.Edit, null)
            Text("Compose", Modifier.padding(start = 12.dp))
        }
        DropdownMenu(choosing, { choosing = false }) {
            Heading("Send from", Modifier.padding(horizontal = 12.dp, vertical = 8.dp))
            vm.accounts.forEach { account ->
                DropdownMenuItem(text = {
                    Column(Modifier.padding(vertical = 8.dp)) {
                        AccountName(vm, account.id)
                        Text(account.email, style = MaterialTheme.typography.bodyMedium)
                    }
                }, onClick = { choosing = false; vm.compose(account.id, Mode.new) })
            }
        }
    }
}

/** Sync problems stay with the mailbox they belong to, next to the action that fixes them. */
@Composable private fun Status(vm: Mailbox) {
    Column(Modifier.padding(horizontal = 16.dp)) {
        vm.problem?.let { Problem(MailError(it).description) }
        vm.accounts.filter { vm.filter == null || it.id == vm.filter }.forEach { account ->
            val health = vm.sync.health[account.id] ?: return@forEach
            val name = vm.labels[account.id]
            when (val code = health.problem) {
                null, "offline" -> {}
                "unauthorized", "denied" -> Problem("$name: ${MailError(code).description}", action = "Open account settings") { vm.show(Tab.Settings) }
                else -> Problem("$name: ${MailError(code).description}")
            }
            val failed = health.status?.failed ?: 0
            if (failed > 0) Problem("$name: ${if (failed == 1) "1 change was" else "$failed changes were"} not accepted by the provider.",
                action = "Try again") { vm.retry(account.id) }
        }
        val page = vm.page
        val note = when {
            page?.offline == true || vm.sync.health.values.any { it.problem == "offline" } -> "Offline. Showing mail saved on this device."
            page?.incomplete == true -> "Older mail is still downloading. Some messages may be missing."
            else -> null
        }
        if (note != null) Text(note, Modifier.padding(vertical = 8.dp), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable private fun MailRow(vm: Mailbox, row: Row, clock: Clock, open: Boolean) {
    val selecting = vm.selected != null
    val chosen = row.key in vm.selected.orEmpty()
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
    val background = if (chosen) colors.secondaryContainer else if (open) colors.surfaceContainerHigh else colors.surface
    SwipeToDismissBox(state, enableDismissFromStartToEnd = settings.right != Swipe.Off,
        enableDismissFromEndToStart = settings.left != Swipe.Off, gesturesEnabled = !selecting,
        onDismiss = { value -> vm.swipe(row, swipe(value)); scope.launch { state.reset() } },
        backgroundContent = { SwipeHint(row, swipe(state.dismissDirection), state.dismissDirection == SwipeToDismissBoxValue.StartToEnd) }) {
        HStack(Modifier.fillMaxWidth().background(background).combinedClickable(
            onClickLabel = if (selecting) null else "Open", onLongClickLabel = "Select", onLongClick = { vm.toggle(row.key) },
            onClick = { if (selecting) vm.toggle(row.key) else vm.open(row.key) }).semantics(mergeDescendants = true) {
                if (row.unread) stateDescription = "Unread"
                if (selecting) { role = Role.Checkbox; toggleableState = ToggleableState(chosen) }
                customActions = listOf(
                    CustomAccessibilityAction(if (chosen) "Deselect" else "Select") { vm.toggle(row.key); true },
                    CustomAccessibilityAction("Archive") { vm.act(target, Mutation.archive); true },
                    CustomAccessibilityAction("Move to Trash") { vm.act(target, Mutation.trash); true },
                    CustomAccessibilityAction(if (row.unread) "Mark read" else "Mark unread") { vm.act(target, Mutation.read(row.unread)); true },
                    CustomAccessibilityAction(if (row.starred) "Remove star" else "Star") { vm.act(target, Mutation.star(!row.starred)); true },
                )
            }.padding(start = 12.dp, end = 16.dp, top = if (settings.compact) 8.dp else 12.dp, bottom = if (settings.compact) 8.dp else 12.dp)) {
            // The row offers the same action to accessibility services, so this does not need its own stop.
            Box(Modifier.size(48.dp).clip(MaterialTheme.shapes.extraLarge).clickable { vm.toggle(row.key) }.clearAndSetSemantics {},
                contentAlignment = Alignment.Center) { Avatar(row.sender, vm.accent(row.accountId), chosen) }
            MailText(vm, row, clock, Modifier.weight(1f).padding(start = 12.dp))
        }
    }
}

@Composable private fun MailText(vm: Mailbox, row: Row, clock: Clock, modifier: Modifier) {
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val large = LocalDensity.current.fontScale >= 1.5f
    @Composable fun time() = Text(clock.brief(row.at, vm.now()), Modifier.semantics { contentDescription = clock.full(row.at) },
        style = type.labelMedium.copy(fontFeatureSettings = "tnum"), color = quiet, maxLines = 1)
    Column(modifier) {
        HStack {
            Text(row.sender, Modifier.weight(1f).alignByBaseline(), style = type.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                fontWeight = if (row.unread) FontWeight.Bold else FontWeight.Normal)
            if (!large) Box(Modifier.padding(start = 12.dp).alignByBaseline()) { time() }
        }
        Text(row.subject.ifBlank { "No subject" }, style = type.titleMedium, overflow = TextOverflow.Ellipsis,
            maxLines = if (large || !vm.settings.compact) 2 else 1,
            fontWeight = if (row.unread) FontWeight.SemiBold else FontWeight.Normal)
        if (!vm.settings.compact) Text(row.preview, style = type.bodyMedium, color = quiet, maxLines = if (large) 2 else 1, overflow = TextOverflow.Ellipsis)
        // The reason explains the group, so it only helps in views that show one.
        if (vm.folder.name == row.category && row.reason.isNotBlank()) Text(row.reason, style = type.bodySmall, color = quiet)
        FlowRow(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
            itemVerticalAlignment = Alignment.CenterVertically) {
            if (vm.filter == null && vm.accounts.size > 1) AccountName(vm, row.accountId)
            if (large) time()
            if (row.count > 1) Text("${row.count} messages", style = type.labelMedium, color = quiet)
            if (row.hasAttachments) Icon(Symbols.Attach, "Has files", Modifier.size(18.dp), tint = quiet)
            if (row.starred) Icon(Icons.Default.Star, "Starred", Modifier.size(18.dp), tint = quiet)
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
    val colors = MaterialTheme.colorScheme
    val (fill, content) = if (swipe == Swipe.Trash) colors.errorContainer to colors.onErrorContainer
        else colors.secondaryContainer to colors.onSecondaryContainer
    HStack(Modifier.fillMaxSize().background(fill).padding(horizontal = 24.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp, if (start) Alignment.Start else Alignment.End)) {
        Icon(icon, null, tint = content)
        Text(text, color = content, style = MaterialTheme.typography.labelLarge)
    }
}

// Search

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SearchField(vm: Mailbox) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    // Text can also come from a saved search or a filter. The cursor then belongs at its end.
    var value by remember { mutableStateOf(TextFieldValue(vm.query, TextRange(vm.query.length))) }
    if (value.text != vm.query) value = TextFieldValue(vm.query, TextRange(vm.query.length))
    LaunchedEffect(Unit) { if (vm.query.isEmpty()) focus.requestFocus() }
    TopAppBar(navigationIcon = {
        IconButton(onClick = vm::closeSearch) { Icon(Icons.AutoMirrored.Outlined.ArrowBack, "Close search") }
    }, title = {
        val clear = Color.Transparent
        TextField(value, { value = it; if (it.text != vm.query) vm.search(it.text) }, Modifier.fillMaxWidth().focusRequester(focus),
            placeholder = { Text("Search all mail") }, singleLine = true, textStyle = MaterialTheme.typography.bodyLarge,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { keyboard?.hide() },
            colors = TextFieldDefaults.colors(focusedContainerColor = clear, unfocusedContainerColor = clear,
                focusedIndicatorColor = clear, unfocusedIndicatorColor = clear))
    }, actions = {
        if (vm.query.isNotEmpty()) IconButton(onClick = { vm.search("", 0); focus.requestFocus() }) { Icon(Icons.Outlined.Close, "Clear search") }
    })
}

@Composable private fun SearchStart(vm: Mailbox) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        if (vm.searches.isNotEmpty()) Heading("Saved searches", Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
        vm.searches.forEach { search ->
            Line(search.name, detail = search.query.takeIf { it != search.name }, trailing = {
                IconButton(onClick = { vm.deleteSearch(search) }) { Icon(Icons.Outlined.Delete, "Delete ${search.name}") }
            }) { vm.run(search) }
        }
        Heading("Narrow a search", Modifier.padding(horizontal = 16.dp).padding(top = 16.dp, bottom = 4.dp))
        FlowRow(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("Sender" to "from:", "Recipient" to "to:", "Subject" to "subject:", "Has files" to "has:attachment ",
                "Unread" to "is:unread ", "Starred" to "is:starred ", "After a date" to "after:", "Before a date" to "before:").forEach { (name, text) ->
                SuggestionChip(onClick = { vm.search(text) }, label = { Text(name) })
            }
        }
    }
}

@Composable private fun SearchTools(vm: Mailbox) {
    var naming by remember { mutableStateOf(false) }
    FlowRow(Modifier.padding(horizontal = 4.dp), itemVerticalAlignment = Alignment.CenterVertically) {
        val text = vm.query.trim()
        if (vm.listProblem == null && vm.searches.none { it.query == text }) TextButton(onClick = { naming = true }) { Text("Save search") }
        if (vm.accounts.any { !it.sample && (vm.filter == null || it.id == vm.filter) }) {
            if (vm.searchingProvider) Text("Searching the provider…", Modifier.padding(horizontal = 12.dp), style = MaterialTheme.typography.labelLarge)
            else TextButton(onClick = vm::searchProvider) { Text("Search mail not on this device") }
        }
    }
    if (naming) TextPrompt("Save search", "Name", "Save", vm.query.trim(), { naming = false }) { vm.saveSearch(it) }
}

// Selection

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SelectionTitle(vm: Mailbox) {
    val count = vm.selected.orEmpty().size
    TopAppBar(navigationIcon = {
        IconButton(onClick = vm::stopSelecting) { Icon(Icons.Outlined.Close, "Stop selecting") }
    }, title = {
        Text(if (count == 0) "Select mail" else "$count selected", Modifier.semantics { heading(); liveRegion = LiveRegionMode.Polite })
    }, actions = { TextButton(onClick = vm::selectAll) { Text("Select all") } })
}

@Composable internal fun BarAction(icon: ImageVector, text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    val color = LocalContentColor.current.let { if (enabled) it else it.copy(alpha = 0.38f) }
    Column(modifier.clip(MaterialTheme.shapes.small).clickable(enabled, role = Role.Button, onClick = onClick)
        .heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 10.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, null, tint = color)
        Text(text, Modifier.padding(top = 4.dp), color = color, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable private fun SelectionActions(vm: Mailbox) {
    val rows = vm.rows(Target.Selection)
    val unread = rows.any { it.unread }
    val ready = rows.isNotEmpty()
    val more = remember { MoreState() }
    var show by remember { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        HStack(Modifier.navigationBarsPadding().fillMaxWidth().padding(horizontal = 8.dp)) {
            val item = Modifier.weight(1f)
            BarAction(Symbols.Archive, "Archive", item, ready) { vm.act(Target.Selection, Mutation.archive) }
            BarAction(Icons.Outlined.Delete, "Trash", item, ready) { vm.act(Target.Selection, Mutation.trash) }
            if (unread || !ready) BarAction(Symbols.Read, "Read", item, ready) { vm.act(Target.Selection, Mutation.read(true)) }
            else BarAction(Icons.Outlined.Email, "Unread", item) { vm.act(Target.Selection, Mutation.read(false)) }
            BarAction(Symbols.Snooze, "Snooze", item, ready) { more.snoozing = true }
            Box(item) {
                BarAction(Icons.Outlined.MoreVert, "More", Modifier.fillMaxWidth(), ready) { show = true }
                Menu(show, { show = false }, listOf(
                    Item("Star") { vm.act(Target.Selection, Mutation.star(true)) },
                    Item("Remove star") { vm.act(Target.Selection, Mutation.star(false)) },
                ) + moveItems(vm, Target.Selection) + labelItem(vm, rows.map { it.accountId }, more))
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
    val others = accounts.flatMap(vm::knownLabels).distinct() - current.toSet()
    TextPrompt("Labels", "Add a label", "Add", dismiss = dismiss, extra = {
        current.forEach { label ->
            Line(label, trailing = {
                TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
        others.forEach { label ->
            Line(label, trailing = {
                TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, true)) }) { Text("Add") }
                if (!open) TextButton(onClick = { dismiss(); vm.act(target, Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
    }) { vm.act(target, Mutation.label(it, true)) }
}
