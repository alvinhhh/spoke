package org.spoke.mail

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private val ListEdge = 16.dp
private val ComposeSize = 56.dp
private val InitialSize = 40.dp

internal val Row.listSender: String get() = followUp?.recipient?.takeIf { it.isNotBlank() } ?: sender

private val Row.itemKey: Any get() = arrayListOf(accountId, threadId)
private fun sectionKey(title: String): Any = "section $title"

// The timeline starts again after the last literal hit. Combining both
// "Today" groups would move some related results ahead of exact matches.
internal fun Clock.inboxSections(rows: List<Row>, now: Long) = rows.groupBy { row ->
    val date = row.followUp?.section(now) ?: place(row.at, now).first
    if (row.related) "Related · $date" else date
}

/** A mailbox's newest incoming second and the greatest arrival marker seen in it. Markers only break ties. */
internal data class SeenThrough(val at: Long, val arrival: Long) : Comparable<SeenThrough> {
    override fun compareTo(other: SeenThrough) = compareValuesBy(this, other, { it.at }, { it.arrival })
}

internal data class MailPosition(
    val key: Any?, val index: Int, val offset: Int, val listing: Any? = null,
    val seenThrough: Map<String, SeenThrough> = emptyMap(), val pending: Map<ThreadKey, Long> = emptyMap(),
    val oldestAt: Long? = null,
    val candidates: Map<ThreadKey, SeenThrough> = emptyMap(),
)

internal class MailItems(sections: Map<String, List<Row>>, inbox: Boolean) {
    val keys = sections.flatMap { (title, group) -> listOf(sectionKey(title)) + group.map { it.itemKey } }
    val inboxGroups = sections.values.takeIf { inbox }
}

/** Keep the reader's place across arrivals, opening a thread and Undo. */
internal class HeldPlace(private val list: LazyListState) {
    private data class Spot(val key: Any, val offset: Int)

    // Retain only the bordering keys per removal, never a copy of the entire mailbox per swipe.
    private class Gap(val spot: Spot, val previous: Any?, val following: Any?) {
        var settled: Spot? = null

        fun isFilled(places: Map<Any, Int>): Boolean {
            val place = places[spot.key] ?: return false
            // New mail in the same thread can bring it back in a different position.
            following?.let { places[it] }?.let { return it == place + 1 }
            return previous?.let { places[it] } == place - 1
        }
    }
    private var listing: Any? = null
    private var items = emptyList<Any>()
    private var seenThrough = emptyMap<String, SeenThrough>()
    private var oldestAt: Long? = null
    private class Arrival(val key: ThreadKey, val at: Long, val index: Int) {
        // Keep the heading above the first message.
        val target get() = if (index == 1) 0 else index
    }
    private val pending = mutableListOf<Arrival>()
    private class Candidate(val key: ThreadKey, val point: SeenThrough, val index: Int)
    private val candidates = mutableListOf<Candidate>()
    private fun candidateOrders() = if (candidates.isEmpty()) emptyMap() else candidates.associate { it.key to it.point }
    private var lead = 0
    private var hasNewMail by mutableStateOf(false)
    val jumpToNewMail: (() -> Unit)? get() = if (hasNewMail) ::jump else null

    private fun jump() {
        val nearest = pending.lastOrNull() ?: return
        val layout = list.layoutInfo
        val rows = layout.visibleItemsInfo.count {
            it.contentType == "row" && it.offset >= layout.viewportStartOffset &&
                it.offset + it.size <= layout.viewportEndOffset
        }
        // Visit the closest group first. Index distance includes headings between arrivals.
        val start = pending.firstOrNull { nearest.index - it.target < rows } ?: nearest
        list.requestScrollToItem(lead + start.target)
    }

    /** Oldest first. Each one settled where the next one was removed. */
    private val gaps = mutableListOf<Gap>()

    private fun spot() = list.layoutInfo.visibleItemsInfo.find { it.index == list.firstVisibleItemIndex }
        ?.let { Spot(it.key, list.firstVisibleItemScrollOffset) }

    private fun pendingTimes() = pending.associate { it.key to it.at }

    fun position() = MailPosition(spot()?.key, list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset,
        listing, seenThrough, pendingTimes(), oldestAt, candidateOrders())

    // The list keeps its first visible key when rows are inserted just above it.
    private fun firstAfterChange(next: List<Any>): Int {
        val first = list.firstVisibleItemIndex
        if (first == 0) return 0
        val key = spot()?.key ?: return first
        val index = next.indexOf(key)
        return if (index < 0) first else lead + index
    }

    private fun arrivals(page: MailItems, sameList: Boolean, origin: MailPosition?, target: Int?) {
        val groups = page.inboxGroups
        if (groups == null) {
            seenThrough = emptyMap()
            oldestAt = null
            candidates.clear()
            pending.clear()
            return
        }
        val seen = origin?.seenThrough ?: if (sameList) seenThrough else emptyMap()
        val waiting = origin?.pending ?: if (sameList) pendingTimes() else emptyMap()
        val unvisited = origin?.candidates ?: if (sameList) candidateOrders() else emptyMap()
        candidates.clear()
        val first = (target ?: firstAfterChange(page.keys)) - lead
        // No marker breaks a tie with the floor, which is not this mailbox's own mail.
        val floor = (if (origin != null) origin.oldestAt else oldestAt.takeIf { sameList })
            ?.let { SeenThrough(it, Long.MAX_VALUE) }
        val updated = seen.toMutableMap()
        var oldest: Row? = null
        pending.clear()
        var nextIndex = 0
        for (group in groups) {
            nextIndex++ // Section heading
            for (row in group) {
                val index = nextIndex++
                if (oldest == null || row.at < oldest.at) oldest = row
                // A reply we sent can be the latest message in an Inbox thread.
                if (row.folder != "inbox") continue
                val id = row.accountId
                // Keep each maximum across removal and Undo, even while an arrival is pending.
                val current = SeenThrough(row.at, row.inboxArrival ?: 0)
                // A Gmail search can return several ties together. Remember each unseen
                // one until we scroll past it or Gmail confirms that it was delivered.
                val candidate = row.inboxCandidate ?: 0L
                val latest = seen[id]
                val awaiting = if (unvisited.isEmpty()) null else unvisited[row.key]?.takeIf { it.at == row.at }?.arrival
                if (index < first && candidate > 0 &&
                    (candidate == awaiting || (latest?.at == row.at && candidate > latest.arrival))) {
                    candidates += Candidate(row.key, SeenThrough(row.at, candidate), index)
                }
                val through = SeenThrough(row.at, maxOf(current.arrival, row.inboxThrough ?: 0, candidate))
                if (updated[id].let { it == null || through > it }) updated[id] = through
                if (index < first) {
                    // A mailbox's first row can land inside the loaded range. An older page only extends it.
                    val previous = latest ?: floor
                    val arrived = (previous != null && current > previous) || current.arrival == awaiting
                    // A pending conversation may advance without overtaking the newest one.
                    val since = if (waiting.isEmpty()) null else waiting[row.key]
                    if (arrived || (since != null && row.at >= since))
                        pending += Arrival(row.key, row.at, index)
                }
            }
        }
        seenThrough = updated
        oldestAt = oldest?.at
    }

    /** Pending rows are in display order. Scrolling only consumes the ones just reached. */
    fun scrolled(first: Int) {
        while (candidates.isNotEmpty() && candidates.last().index + lead >= first)
            candidates.removeAt(candidates.lastIndex)
        if (pending.isEmpty()) return
        while (pending.isNotEmpty() && pending.last().index + lead >= first) pending.removeAt(pending.lastIndex)
        if (pending.isEmpty()) hasNewMail = false
    }

    private fun restore(position: MailPosition, items: List<Any>, lead: Int): Int {
        // New mail and sync notices can move the original row while searching.
        val index = items.indexOf(position.key)
        val target = if (index < 0 || (position.index == 0 && position.offset == 0)) position.index else lead + index
        list.requestScrollToItem(target, position.offset)
        return target
    }

    /** Call before the list lays out [page], which follows [lead] other items. Returns whether it went back to a row. */
    fun update(listing: Any, page: MailItems, lead: Int, returning: MailPosition? = null): Boolean {
        val before = items
        val next = page.keys
        val sameList = this.listing == listing
        this.listing = listing
        this.lead = lead
        items = next
        // Search results have their own scroll position. Compare arrivals with the Inbox we left.
        val target = returning?.let { restore(it, next, lead) }
        if (!sameList || before !== next || returning != null) {
            arrivals(page, sameList, returning?.takeIf { it.listing == listing }, target)
        }
        hasNewMail = pending.isNotEmpty()
        if (!sameList || next.isEmpty()) {
            gaps.clear()
            return target != null
        }
        if (target != null) return true
        if (before == next) return false
        val spot = spot() ?: return false
        if (gaps.lastOrNull()?.let { (it.settled ?: it.spot) != spot } == true) gaps.clear()
        if (gaps.isEmpty() && spot.key in next) return false
        val places = HashMap<Any, Int>(next.size * 2)
        next.forEachIndexed { index, key -> places[key] = index }
        val filled = gaps.indexOfFirst { it.isFilled(places) }
        if (filled >= 0) {
            val back = gaps[filled].spot
            gaps.subList(filled, gaps.size).clear()
            list.requestScrollToItem(lead + places.getValue(back.key), back.offset)
            return true
        }
        if (spot.key !in places) {
            val index = before.indexOf(spot.key)
            if (index < 0) return false
            val previous = (index - 1 downTo 0).firstOrNull { before[it] in places }
            val following = (index + 1..before.lastIndex).firstOrNull { before[it] in places }
            gaps += Gap(spot, previous?.let { before[it] }, following?.let { before[it] })
        }
        return false
    }

    /** Call after each layout. */
    fun laidOut() { gaps.lastOrNull()?.let { if (it.settled == null) it.settled = spot() } }
}

/** Mail, drafts or the outbox, under the one heading that leads to all of them. [mail] and [held] keep its position while a thread is open, [boxes] while the editor is. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun ListPane(vm: Mailbox, mail: LazyListState, boxes: LazyListState, held: HeldPlace,
                                  messages: SnackbarHostState, split: Boolean, modifier: Modifier, choose: (() -> Unit)?,
                                  commands: MailCommandMenu) {
    val clock = rememberClock()
    val selecting = vm.selected != null
    val starting = vm.searching && vm.terms.isEmpty()
    val list = if (vm.place == Place.Mail) mail else boxes
    if (vm.place == Place.Drafts) ShowReturnedDraft(vm, boxes)
    val filters = remember(vm) { Filters(vm) }
    var shown by rememberSaveable { mutableStateOf(vm.listing.toString()) }
    if (vm.searching) SideEffect { vm.rememberSearchPosition(held::position) }
    val returning = vm.returnPosition != null
    LaunchedEffect(vm.listing, vm.searching) {
        val current = vm.listing.toString()
        if (current != shown) {
            if (!returning) mail.scrollToItem(0)
            shown = current
        }
    }
    val showActions = !selecting && !vm.searching
    var choosingSender by remember(vm, showActions, vm.place) { mutableStateOf(false) }
    // Keep the tapped notice's order even if a sync changes or removes the footer.
    // The title opens the same sheet with no accounts promoted.
    var accountSheet by rememberSaveable(vm.accounts.size, vm.place, showActions) {
        mutableStateOf<List<String>?>(null)
    }
    val showAccounts = { accountSheet = emptyList() }
    if (vm.place != Place.Mail && !choosingSender)
        MailKeys(vm, messages, commands, chooseSender = { choosingSender = true }) { false }
    val floatingCompose = showActions && !split
    val inOutbox = vm.place == Place.Outbox
    val recovery = vm.inboxRecovery()
    val listPadding = PaddingValues(bottom = if (floatingCompose) ComposeSize + 32.dp else 0.dp)
    val listPane = if (split) modifier.semantics { paneTitle = "Message list" } else modifier
    Scaffold(listPane, topBar = {
        Bar(list.canScrollBackward && !starting, 0.dp) {
            if (selecting) SelectionTitle(vm)
            else Column(Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top)).padding(top = 8.dp)) {
                if (vm.searching) SearchField(vm, filters) else ListTitle(vm, choose, commands, held.jumpToNewMail, showAccounts) {
                    if (split) ComposeButton(vm, choosingSender, floating = false) { choosingSender = it }
                }
            }
        }
    }, bottomBar = {
        if (selecting) SelectionActions(vm)
        else if (recovery != null && !vm.searching) InboxRecovery(vm, recovery, clock)
        // A long warning must leave the Outbox's retry and cancel controls reachable.
        else if (inOutbox && messages.currentSnackbarData != null) SnackbarHost(messages, Modifier.navigationBarsPadding())
    }, floatingActionButton = {
        if (floatingCompose) ComposeButton(vm, choosingSender, floating = true) { choosingSender = it }
    }, snackbarHost = { if (!inOutbox) SnackbarHost(messages) }) { padding ->
        PullToRefreshBox(vm.sync.refreshing, vm::refresh,
            Modifier.padding(padding).consumeWindowInsets(padding).imePadding().fillMaxSize()) {
            if (starting) SearchStart(vm, filters)
            else if (vm.place == Place.Mail) Rows(vm, list, held, clock, split, listPadding, messages, commands,
                choosingSender, recovery, if (showActions) { ids -> accountSheet = ids } else null) { choosingSender = true }
            else Column(Modifier.fillMaxSize()) {
                // A failed refresh must stay reachable even hundreds of rows into a mailbox.
                vm.boxProblem?.let { code ->
                    Problem(MailError(code).description, Modifier.padding(horizontal = Edge), "Try again", perform = vm::loadBoxes)
                }
                LazyColumn(Modifier.fillMaxSize(), list, contentPadding = listPadding) {
                    if (vm.place == Place.Drafts) drafts(vm, clock) else outbox(vm, clock)
                }
            }
        }
    }
    if (showActions) accountSheet?.let { ids -> AccountSwitchSheet(vm, ids) { accountSheet = null } }
    filters.date?.let { filter ->
        DayDialog("Search", clock.at(vm.now()).toLocalDate(), dismiss = { filters.date = null }) { filters.date = null; vm.narrowSearch(filter + it) }
    }
    if (filters.label) LabelSearch(vm) { filters.label = false }
}

@Composable private fun Rows(vm: Mailbox, list: LazyListState, held: HeldPlace, clock: Clock, split: Boolean,
                             listPadding: PaddingValues, messages: SnackbarHostState, commands: MailCommandMenu,
                             choosingSender: Boolean, recovery: Account?, showAccounts: ((List<String>) -> Unit)?, chooseSender: () -> Unit) {
    val page = vm.page
    val rows = page?.rows.orEmpty()
    val now = vm.minute
    val sections = remember(rows, clock, now) { clock.inboxSections(rows, now) }
    val historyAt = if (page?.incomplete == true && !page.offline && !page.more && vm.terms.isEmpty()) {
        historyTime(vm) { at ->
            vm.accounts.asSequence().filter { vm.folderAccount == null || vm.folderAccount == it.id }
                .mapNotNull { vm.sync.health[it.id]?.historyStatus(at)?.nextFolderCheck(at) }.minOrNull()
        }
    } else vm.now()
    val inbox = vm.folder == Folder.inbox && !vm.searching
    val items = remember(sections, inbox) { MailItems(sections, inbox) }
    val notes = vm.notes(recovery)
    val lead = (if (notes.isNotEmpty()) 1 else 0) + if (vm.terms.isNotEmpty()) 1 else 0
    val listing = vm.listing
    // One pass over the queue serves every row. A row redraws only when its own answer changes.
    val queuedReplies by remember(vm) { derivedStateOf { vm.shownOutbox.queuedReplyKeys() } }
    LaunchedEffect(list, held) { snapshotFlow { list.firstVisibleItemIndex }.collect(held::scrolled) }
    val first = rows.firstOrNull()?.key
    val previous = remember { arrayOf(first) }
    SideEffect {
        // Loading placeholders cannot scroll to a row on a later page.
        val returning = if (page != null) vm.takeReturnPosition() else null
        val restored = held.update(listing, items, lead, returning)
        if (!restored && previous[0] != first && !list.canScrollBackward) list.requestScrollToItem(0)
        previous[0] = first
    }
    val focus = LocalFocusManager.current
    var cursor by remember(vm.listing, vm.opened, vm.selected != null) { mutableStateOf<ThreadKey?>(null) }
    // Only J/K selects a filing target. Ordinary focus can also move the highlight.
    var filingRow by remember(vm.listing, vm.opened, vm.selected != null) { mutableStateOf<Row?>(null) }
    if (!vm.searching && vm.selected == null && !choosingSender) {
        // Visible keys survive new arrivals, changing section headings and a sync warning above the list.
        fun visibleKeys() = list.layoutInfo.visibleItemsInfo.mapNotNull { item ->
            val key = item.key as? List<*> ?: return@mapNotNull null
            ThreadKey(key[0] as String, key[1] as String)
        }
        MailKeys(vm, messages, commands, chooseSender, filingRow = {
            filingRow?.takeIf { it.key == cursor && it.key in visibleKeys() }
        }, current = { allowFirst ->
            val visible = visibleKeys()
            val key = cursor?.takeIf { it in visible } ?: if (allowFirst) visible.firstOrNull() else null
            vm.page?.rows?.find { it.key == key }
        }) { direction ->
            val visible = visibleKeys()
            val current = vm.opened ?: cursor?.takeIf { it in visible }
            val next = adjacentMail(sections.values, lead, current, visible.firstOrNull(), direction)
                ?: return@MailKeys false
            focus.clearFocus()
            if (vm.opened == null) {
                cursor = next.value.key
                filingRow = next.value
            } else vm.open(next.value)
            val layout = list.layoutInfo
            val item = layout.visibleItemsInfo.find { it.index == next.index }
            if (item == null || item.offset < layout.viewportStartOffset || item.offset + item.size > layout.viewportEndOffset)
                list.requestScrollToItem(next.index)
            true
        }
    }
    val placed = Modifier.layout { measurable, constraints ->
        val placeable = measurable.measure(constraints)
        Snapshot.withoutReadObservation { held.laidOut() }
        layout(placeable.width, placeable.height) { placeable.place(0, 0) }
    }
    LazyColumn(placed.fillMaxSize(), list, contentPadding = listPadding) {
        if (notes.isNotEmpty()) item("notes") { Notes(notes) }
        if (vm.terms.isNotEmpty()) item("search") {
            // Share the filters' scroll position so a late failure stays visible above the keyboard.
            if (vm.searching && recovery != null) InboxRecovery(vm, recovery, clock)
            SearchTools(vm)
        }
        // Keep keyed rows stable. Sliding neighbors would obscure a message restored by Undo.
        sections.entries.forEachIndexed { index, (title, group) ->
            item(sectionKey(title), "section") {
                Text(title, Modifier.padding(horizontal = ListEdge).padding(top = if (index == 0) 4.dp else 16.dp, bottom = 4.dp)
                    .semantics { heading() }, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            items(group, { it.itemKey }, { "row" }) { row ->
                MailRow(vm, row, clock, split && row.key == vm.opened, Modifier,
                    highlighted = vm.opened == null && row.key == cursor, queuedReply = row.key in queuedReplies, onFocus = {
                        if (cursor != row.key) filingRow = null
                        cursor = row.key
                    })
            }
        }
        end(vm, recovery != null, clock, historyAt, showAccounts)
    }
}

/** The store checked this phrase against the local mail in this particular search. */
internal fun Mailbox.shorterSearch(source: Page): Item? {
    val words = source.shorterQuery ?: return null
    if (source.rows.isNotEmpty() || source.more || !searchTokens.canShortenTo(words)) return null
    val previous = query
    val account = filter
    fun current() = searching && place == Place.Mail && senderEdit == null && listProblem == null &&
        page === source && query == previous && filter == account
    if (!current()) return null
    return Item("Try “$words”") { if (current()) search(words, 0) }
}

private fun LazyListScope.end(vm: Mailbox, hasRecovery: Boolean, clock: Clock, historyAt: Long,
                              showAccounts: ((List<String>) -> Unit)?) {
    val page = vm.page
    val problem = vm.listProblem
    if (problem != null) item("problem") {
        Problem(MailError(problem).description, Modifier.padding(horizontal = Edge),
            if (problem == "search") null else "Try again") { vm.reload() }
    } else if (page == null) item("loading") { Waiting() }
    else if (page.rows.isEmpty()) item("empty") {
        when {
            vm.terms.isNotEmpty() -> {
                val query = vm.query
                val filtered = vm.searchTokens.hasFlags
                val title = when {
                    vm.incompleteSearch -> "No matches on this device"
                    filtered -> "No matches"
                    else -> "No matches for “${vm.terms}”"
                }
                EmptyResult(title) {
                    val shorter = vm.shorterSearch(page)
                    if (shorter != null) {
                        EmptyAction(shorter.text, onClick = shorter.action)
                    } else {
                        if (page.canTryRelated && !vm.searchTokens.openQuote && !vm.searchTokens.pending) {
                            EmptyAction("Try related results") {
                                if (vm.query == query && vm.page?.canTryRelated == true) vm.toggleSearch(SearchFlag.Related)
                            }
                        }
                        if (filtered) EmptyAction("Clear filters") { vm.clearSearchFlags(query) }
                    }
                }
            }
            vm.unreadOnly -> {
                val title = if (page.incomplete || page.offline) "No downloaded unread mail in Inbox" else "No unread mail in Inbox"
                EmptyResult(title) {
                    EmptyAction("Show Inbox") { if (vm.unreadOnly) vm.toggleUnread() }
                }
            }
            vm.folder == Folder.inbox -> EmptyInbox(vm, hasRecovery)
            vm.folder == Folder.all -> Empty("No mail")
            else -> Empty("Nothing in ${vm.folder.title}")
        }
    } else if (page.more) item("more") {
        LaunchedEffect(page.rows.size) { vm.more() }
        Waiting()
    }
    if (problem == null && page != null && !page.more) {
        val note = when {
            vm.providerLimited -> MailNote("Some mail couldn’t be searched online.")
            vm.providerPending || (page.rows.isEmpty() && vm.incompleteSearch) -> null
            page.incomplete && !page.offline && vm.terms.isEmpty() ->
                incompleteMailNote(vm.accounts, vm.folderAccount, vm.sync.health, historyAt, clock, page.offlineAccounts)
            vm.terms.isNotEmpty() && page.offlineAccounts.isNotEmpty() -> MailNote("Search results may be incomplete.")
            page.incomplete || vm.incompleteSearch -> MailNote("Some mail has not been downloaded yet.")
            else -> null
        }
        if (note != null) item("incomplete") {
            val ink = MaterialTheme.colorScheme.onSurfaceVariant
            val style = MaterialTheme.typography.bodyMedium
            val inset = Modifier.padding(horizontal = Edge, vertical = 16.dp)
            if (note.historyAccounts.isNotEmpty()) {
                val link = if (showAccounts == null) Modifier else Modifier.clickable(
                    onClickLabel = "Show account status", role = Role.Button, onClick = { showAccounts(note.historyAccounts) },
                )
                HStack(Modifier.fillMaxWidth().then(link).heightIn(min = 48.dp).then(inset)
                    .semantics(mergeDescendants = true) { note.progress?.let { stateDescription = it } },
                    horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(note.text, color = ink, style = style)
                        note.progress?.let {
                            // The row's state description already speaks this count.
                            Text(it, Modifier.clearAndSetSemantics {}, color = ink, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                    if (showAccounts != null) {
                        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.size(18.dp), ink)
                    }
                }
            } else Text(note.text, inset, color = ink, style = style)
        }
    }
}

@Composable private fun EmptyInbox(vm: Mailbox, hasRecovery: Boolean) {
    val state = vm.emptyInboxState()
    EmptyResult(state.title, state.detail, confirmed = state == InboxEmptyState.Clear) {
        when (state) {
            InboxEmptyState.Clear -> {
                EmptyAction("Go to Done") { vm.choose(vm.filter, Folder.archive) }
                vm.clearedInboxes().forEach {
                    Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                }
            }
            InboxEmptyState.HiddenMail -> EmptyAction("View Snoozed") { vm.choose(vm.filter, Folder.snoozed) }
            InboxEmptyState.Unavailable, InboxEmptyState.Partial -> {
                // An offline page may have no error for an individual mailbox.
                val retry = state == InboxEmptyState.Unavailable || (!vm.sample && vm.page?.offline == true)
                if (retry && !hasRecovery && !vm.sync.refreshing && vm.accounts.none {
                    (vm.filter == null || it.id == vm.filter) &&
                        vm.sync.health[it.id]?.refreshProblem in setOf("unregistered", "rateLimited")
                }) EmptyAction("Refresh", onClick = vm::refresh)
            }
            else -> Unit
        }
    }
}

@Composable internal fun EmptyResult(title: String, detail: String? = null, confirmed: Boolean = false,
                                    announce: Boolean = true, content: @Composable () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val type = MaterialTheme.typography
    Column(Modifier.fillMaxWidth().padding(horizontal = ListEdge, vertical = Edge).semantics { if (announce) liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (confirmed) Icon(Icons.Outlined.CheckCircle, null, Modifier.size(32.dp), colors.primary)
        Text(title, Modifier.semantics { heading() }, color = colors.onSurface,
            style = if (LocalDensity.current.fontScale >= 1.3f) type.titleMedium else type.titleLarge)
        detail?.let { Text(it, color = colors.onSurfaceVariant, style = type.bodyMedium) }
        content()
    }
}

@Composable internal fun EmptyAction(label: String, enabled: Boolean = true, onClick: () -> Unit) {
    val width = if (LocalDensity.current.fontScale >= 1.3f) Modifier.fillMaxWidth() else Modifier
    FilledTonalButton(onClick, width.heightIn(min = 48.dp), enabled = enabled) {
        Text(label, width, textAlign = TextAlign.Center)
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

@Composable private fun MailSearchBar(inset: Dp = ListEdge, content: @Composable RowScope.() -> Unit) =
    HStack(Modifier.fillMaxWidth().padding(horizontal = inset).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceContainerHigh)
        .heightIn(min = 52.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically, content = content)

// Search can temporarily select a different mailbox. An unfiltered list has an address only with one account.
private val Mailbox.headerAccount get() = (filter ?: accounts.singleOrNull()?.id)?.let(::account)

@Composable private fun ListTitle(vm: Mailbox, choose: (() -> Unit)?, commands: MailCommandMenu,
                                  newMail: (() -> Unit)?, showAccounts: () -> Unit, compose: @Composable () -> Unit) {
    val mail = vm.place == Place.Mail
    val colors = MaterialTheme.colorScheme
    val current = vm.headerAccount
    val name = current?.email ?: "All accounts"
    var preview by remember { mutableStateOf(false) }
    var opens by remember(vm, vm.filter) { mutableStateOf(false) }
    val largeText = LocalDensity.current.fontScale >= 1.3f
    val filterable = mail && vm.folder == Folder.inbox
    if (mail && preview) PreviewChoice(vm) { preview = false }
    if (opens) RecentOpensSheet(vm) { opens = false }
    if (mail) {
        MailSearchBar {
            if (choose != null) Action(Icons.Outlined.Menu, "Mailboxes", onClick = choose)
            Box(Modifier.weight(1f).clickable(role = Role.Button, onClick = vm::openSearch)
                .semantics { contentDescription = "Search" }.heightIn(min = 52.dp), contentAlignment = Alignment.CenterStart) {
                HStack(verticalAlignment = Alignment.CenterVertically) {
                    if (choose == null) Icon(Icons.Outlined.Search, null, Modifier.padding(horizontal = 12.dp).size(22.dp), colors.onSurfaceVariant)
                    Text("Search mail", Modifier.padding(horizontal = 4.dp), colors.onSurfaceVariant,
                        style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (filterable && !largeText && newMail != null) NewMail(newMail)
            AccountSwitch(vm, current, name, showAccounts)
        }
    }
    HStack(Modifier.fillMaxWidth().padding(start = if (mail || choose == null) ListEdge else 8.dp, end = 8.dp)
        .heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        if (!mail && choose != null) Action(Icons.Outlined.Menu, "Mailboxes", onClick = choose)
        val title = if (choose == null) Modifier else Modifier.clip(MaterialTheme.shapes.small)
            .clickable(onClickLabel = "Choose an account or mailbox", role = Role.Button, onClick = choose)
        Column(Modifier.weight(1f).then(title).heightIn(min = 48.dp).semantics(mergeDescendants = true) { heading() },
            verticalArrangement = Arrangement.Center) {
            val folder = if (mail) vm.folder.title else vm.place.name
            Text(folder, style = MaterialTheme.typography.titleLarge,
                maxLines = if (largeText) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis)
            Text(name, Modifier.padding(end = 8.dp), color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
                maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
        }
        if (!mail) AccountSwitch(vm, current, name, showAccounts)
        if (filterable && !largeText) UnreadFilter(vm)
        compose()
        Overflow(listOfNotNull(if (mail) Item("Select", action = vm::startSelecting) else null, Item("Refresh", action = vm::refresh),
            if (mail) Item("Message preview") { preview = true } else null,
            Item("Commands", action = commands),
            keyboardHelpItem(),
            if (vm.recentOpens.enabled) Item("Recent opens") { opens = true } else null,
            Item("Settings") { vm.show(Place.Settings) }))
    }
    if (filterable && choose != null) UpdateNotice()
    // Large text needs the whole line for the mailbox and account.
    if (filterable && largeText) HStack(Modifier.fillMaxWidth().padding(horizontal = ListEdge),
        horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
        UnreadFilter(vm)
        if (newMail != null) NewMail(newMail, compact = true)
    }
}

@Composable private fun NewMail(jump: () -> Unit, compact: Boolean = false) {
    FilledTonalButton(jump, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        contentPadding = PaddingValues(horizontal = if (compact) 8.dp else 12.dp)) {
        if (!compact) {
            Icon(Symbols.Earlier, null, Modifier.size(18.dp))
            Spacer(Modifier.width(4.dp))
        }
        Text("New mail", maxLines = 1)
    }
}

@Composable private fun UnreadFilter(vm: Mailbox, modifier: Modifier = Modifier) {
    val label = if (vm.unreadOnly) "Show all inbox mail" else "Show unread mail"
    FilterOption("Unread", vm.unreadOnly, modifier.semantics { onClick(label, null) }, vm::toggleUnread)
}

private fun Mailbox.canRenewSignIn(account: Account) =
    place == Place.Mail && !account.sample && !account.provider.standard &&
        sync.health[account.id]?.refreshProblem == "unauthorized" &&
        signingIn == null && account.id !in sync.refreshingAccounts && available(account.provider)

/** Shared domains use the whole address as the name. Avoid repeating the provider in either form. */
private fun Account.switcherProvider(name: String): String? {
    if (sample) return null
    val label = when (provider) {
        Provider.gmail -> "Gmail"
        Provider.graph -> "Outlook"
        Provider.imap, Provider.pop3 -> return null
    }
    val visible = name.substringAfterLast('@').substringBefore('.')
    return label.takeUnless { it.equals(visible, ignoreCase = true) }
}

private fun Mailbox.canRetryFolders(account: Account): Boolean {
    if (account.sample) return false
    val health = sync.health[account.id] ?: return false
    val status = health.status
    if (status?.addressChange?.matches(account) == true) return false
    val now = now()
    if ((status?.retryAfter ?: 0) > now || status?.historyResumeDeadline(now) != null) return false
    val failed = status?.hasFolderFailure(now) == true
    if (status?.historyStalled == true && !failed && (status.historyRetryAfter ?: 0) > now) return false

    // A failed refresh can also mark the next list page offline. Keep the
    // open sheet's retry while that page replaces the old folder warning.
    return when (health.refreshProblem) {
        null -> failed && page?.offline != true && account.id !in page?.offlineAccounts.orEmpty()
        "offline", "unavailable", "cancelled" -> true
        else -> false
    }
}

@Composable internal fun AccountChoices(vm: Mailbox, forSearch: Boolean = false, historyAccounts: List<String> = emptyList(),
                                        leave: (() -> Unit) -> Unit) {
    val clock = rememberClock()
    val activity = LocalActivity.current
    val selected = if (forSearch) vm.filter else vm.folderAccount
    val choices = if (historyAccounts.isEmpty()) vm.accounts else {
        val remaining = vm.accounts.associateByTo(linkedMapOf()) { it.id }
        historyAccounts.mapNotNull { remaining.remove(it) } + remaining.values
    }
    Column(CellInset) {
        if (vm.accounts.size > 1) Cell("All accounts", selected == null, account = true) { leave { vm.narrow(null, forSearch) } }
        choices.forEach { account ->
            key(account.id) {
                val name = vm.listAccountName(account.id)
                val provider = account.switcherProvider(name)
                @Composable fun Choice() = Cell(name, vm.accounts.size == 1 || selected == account.id,
                    detail = account.email.takeUnless { it == name }, account = true,
                    status = { AccountInboxStatus(vm, account, clock, provider) }) {
                    leave { if (vm.accounts.size > 1 && vm.account(account.id) === account) vm.narrow(account.id, forSearch) }
                }
                val refresh = if (forSearch) !account.sample && vm.sync.health[account.id]?.refreshProblem != "unauthorized"
                    else account.id in historyAccounts && vm.canRetryFolders(account)
                if (refresh) {
                    HStack(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                        Box(Modifier.weight(1f)) { Choice() }
                        RefreshSheetAccount(vm, account, name, forSearch)
                    }
                } else Choice()
                // Keep the row for switching. Renewing another mailbox leaves the current Inbox selected.
                if (activity != null && vm.canRenewSignIn(account)) {
                    val showName = vm.accounts.size > 1 && name.isNotBlank() && name != account.email
                    TextButton(onClick = {
                        leave {
                            if (vm.account(account.id) === account && vm.canRenewSignIn(account))
                                vm.signIn(activity, account.provider, account)
                        }
                    }, modifier = Modifier.semantics {
                        contentDescription = "Sign in again to $name"
                        if (provider != null) stateDescription = provider
                    }) {
                        Text(if (showName) "Sign in to $name" else "Sign in again")
                    }
                }
            }
        }
    }
}

/** Checking another Inbox leaves the sheet open and preserves the current scope. */
@Composable private fun RefreshSheetAccount(vm: Mailbox, account: Account, name: String, forSearch: Boolean) {
    val refreshing = account.id in vm.sync.refreshingAccounts
    val label = if (refreshing) "Refreshing $name" else "Refresh $name"
    fun ready() = vm.signingIn == null && !vm.removing && !vm.changingAddress && vm.sync.canRefresh(account) &&
        (forSearch || vm.canRetryFolders(account))
    Hint(label) {
        IconButton(onClick = {
            if (vm.account(account.id) === account && ready()) vm.sync.refreshAccount(account)
        }, enabled = ready(), modifier = Modifier.semantics { contentDescription = label }) {
            if (refreshing) CircularProgressIndicator(Modifier.size(20.dp).clearAndSetSemantics {}, strokeWidth = 2.dp)
            else Icon(Icons.Outlined.Refresh, null, Modifier.size(22.dp))
        }
    }
}

// Redraw at the next visible deadline, even when a check brings in no new rows.
@Composable private fun historyTime(vm: Mailbox, next: (Long) -> Long?): Long {
    var reached by remember(vm, vm.minute) { mutableLongStateOf(0L) }
    val now = maxOf(vm.now(), reached)
    val deadline = next(now)
    if (deadline != null) LaunchedEffect(deadline) {
        delay((deadline - now) * 1_000L)
        reached = deadline
    }
    return now
}

@Composable internal fun Status.historyDetail(vm: Mailbox, clock: Clock): String? {
    val now = historyTime(vm) { at ->
        listOfNotNull(historyResumeDeadline(at), nextFolderCheck(at)).minOrNull()
    }
    return historyNote(now, clock)
}

@Composable private fun AccountInboxStatus(vm: Mailbox, account: Account, clock: Clock, provider: String?) {
    if (account.sample) return
    val health = vm.sync.health[account.id]
    // A slow first sign-in can still be waiting when the sheet opens. Read only the local store.
    if (health?.status == null && !account.provider.standard) LaunchedEffect(vm, account) {
        try { vm.sync.readMissingStatus(account) } catch (_: MailError) { /* No saved check to show. */ }
    }
    val checked = health?.status?.inboxCheckedAt
    val stamp = remember(clock, checked, vm.minute) {
        clock.lastSync(lastSyncedAt = null, now = vm.now(), inboxCheckedAt = checked)
    }
    val warning = if (health?.status?.addressChange?.matches(account) == true) "Review address in Settings"
    else when (health?.refreshProblem) {
        null -> null
        "unauthorized" -> "Sign-in expired"
        "offline" -> "Offline"
        "rateLimited" -> "Provider limit reached"
        else -> "Couldn’t refresh Inbox"
    }
    val refreshing = account.id in vm.sync.refreshingAccounts || account.id in vm.sync.checkingOnOpen
    val history = if (warning == null) health?.status?.historyDetail(vm, clock) else null
    if (provider == null && stamp == null && warning == null && !refreshing && history == null) return
    val style = MaterialTheme.typography.bodySmall
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (provider != null) Text(provider, Modifier.clearAndSetSemantics { stateDescription = provider },
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = style)
        if (warning != null) Text(warning, color = MaterialTheme.colorScheme.error, style = style)
        if (history != null) Text(history, color = MaterialTheme.colorScheme.onSurfaceVariant, style = style)
        if (refreshing) Text("Refreshing…", color = MaterialTheme.colorScheme.onSurfaceVariant, style = style)
        if (stamp != null) Text(stamp, color = MaterialTheme.colorScheme.onSurfaceVariant, style = style)
    }
}

/** Accounts keep their full addresses. Folders and views share the selected account. */
@Composable internal fun Mailboxes(vm: Mailbox, dismiss: () -> Unit) = Sheet(dismiss) { leave ->
    if (vm.accounts.size > 1) {
        AccountChoices(vm, leave = leave)
        HorizontalDivider(Modifier.padding(horizontal = Edge, vertical = 8.dp))
    }
    val counts = visibleInboxCounts(vm)
    @Composable fun Folders(vararg folders: Folder) = folders.forEach { folder ->
        Cell(folder.title, vm.place == Place.Mail && vm.folder == folder, unread = counts?.forFolder(folder)) {
            leave { vm.chooseFolder(folder) }
        }
    }
    val label = Modifier.padding(start = 12.dp, top = 8.dp, bottom = 4.dp)
    val divider = Modifier.padding(horizontal = 12.dp, vertical = 5.dp)
    Columns({
        Heading("Folders", label)
        Folders(Folder.inbox)
        Cell("Drafts", vm.place == Place.Drafts, vm.draftCount) { leave { vm.showBox(Place.Drafts) } }
        Cell("Outbox", vm.place == Place.Outbox, vm.outboxCount) { leave { vm.showBox(Place.Outbox) } }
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

@Composable private fun AccountSwitch(vm: Mailbox, current: Account?, name: String, showAccounts: () -> Unit) {
    val action = if (vm.accounts.size > 1) "Switch account" else "Accounts"
    val provider = current?.switcherProvider(name)
    val colors = MaterialTheme.colorScheme
    val hint = when {
        current == null -> action
        provider == null -> name
        else -> "$provider · $name"
    }
    Hint(hint) {
        IconButton(onClick = showAccounts, modifier = Modifier.semantics {
            contentDescription = action
            stateDescription = name
        }) {
            if (current == null) Icon(Icons.Outlined.AccountCircle, null, Modifier.size(30.dp), colors.onSurfaceVariant)
            else Box(Modifier.size(30.dp).background(colors.secondary, CircleShape)
                .semantics { if (provider != null) contentDescription = provider }, contentAlignment = Alignment.Center) {
                Initial(vm.listAccountName(current.id), colors.onSecondary)
            }
        }
    }
}

@Composable private fun AccountSwitchSheet(vm: Mailbox, historyAccounts: List<String>, dismiss: () -> Unit) = Sheet(dismiss) { leave ->
    AccountChoices(vm, historyAccounts = historyAccounts, leave = leave)
    if (!vm.sample && vm.signingIn == null) {
        HorizontalDivider(Modifier.padding(horizontal = Edge, vertical = 8.dp))
        Column(CellInset) { Cell("Add account") { leave { dismiss(); vm.connectServers() } } }
    }
}

@Composable private fun ComposeButton(vm: Mailbox, choosing: Boolean, floating: Boolean, setChoosing: (Boolean) -> Unit) {
    val colors = MaterialTheme.colorScheme
    val create = { vm.newMessage { setChoosing(true) } }
    Box {
        if (floating) {
            FloatingActionButton(
                onClick = create,
                modifier = Modifier.size(ComposeSize), containerColor = colors.secondary, contentColor = colors.onSecondary,
                elevation = FloatingActionButtonDefaults.elevation(defaultElevation = 3.dp),
            ) { Icon(Icons.Outlined.Edit, "Compose") }
        } else Hint("Compose") {
            IconButton(onClick = create, modifier = Modifier.size(48.dp)) {
                Box(Modifier.size(36.dp).background(colors.secondary, MaterialTheme.shapes.medium),
                    contentAlignment = Alignment.Center) {
                    Icon(Icons.Outlined.Edit, "Compose", Modifier.size(20.dp), tint = colors.onSecondary)
                }
            }
        }
        DropdownMenu(choosing, { setChoosing(false) }) {
            Heading("Send from", Modifier.padding(horizontal = 12.dp, vertical = 8.dp))
            vm.accounts.forEach { account ->
                DropdownMenuItem(text = {
                    Column(Modifier.padding(vertical = 8.dp)) {
                        Text(vm.listAccountName(account.id), style = MaterialTheme.typography.bodyLarge)
                        Text(account.email, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                    }
                }, onClick = { setChoosing(false); vm.compose(account.id) })
            }
        }
    }
}

// Keep one recovery action in reach without moving the first visible message.
private fun Mailbox.inboxRecovery(): Account? {
    if (place != Place.Mail || folder != Folder.inbox || selected != null) return null
    if (searching) {
        if (terms.isEmpty()) return null
    } else {
        val empty = page?.rows?.isEmpty() ?: return null
        if (empty && (unreadOnly || terms.isNotEmpty() || listProblem != null)) return null
    }
    var retry: Account? = null
    for (account in accounts) {
        if (account.sample || filter != null && filter != account.id) continue
        when (sync.health[account.id]?.refreshProblem) {
            "unauthorized" -> if (!account.provider.standard && available(account.provider)) return account
            "offline", "unavailable" -> if (retry == null) retry = account
        }
    }
    return retry
}

@Composable private fun InboxRecovery(vm: Mailbox, account: Account, clock: Clock) {
    val health = vm.sync.health[account.id] ?: return
    val status = health.status
    val previous = remember(clock, status, vm.minute) { clock.lastSync(status?.lastSyncedAt, vm.now(), status?.inboxCheckedAt) }
    val name = if (vm.searching) account.email else vm.listAccountName(account.id)
    val activity = LocalActivity.current
    val refreshing = account.id in vm.sync.refreshingAccounts
    val expired = health.refreshProblem == "unauthorized"
    val action = if (refreshing) "Refreshing…" else if (expired) "Sign in again" else "Refresh"
    fun ready() = vm.signingIn == null && vm.sync.canRefresh(account) && (!expired || activity != null)
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        Box(if (vm.searching) Modifier else Modifier.navigationBarsPadding()) {
            val pending = vm.signingIn
            if (pending != null) SignInProgress(vm, pending)
            else Line(when {
                refreshing -> name
                expired -> "$name: Sign-in expired."
                else -> "$name: Couldn’t refresh Inbox."
            }, Modifier.semantics { liveRegion = LiveRegionMode.Polite }, detail = previous, inset = ListEdge, trailing = {
                TextButton(onClick = {
                    if (!ready() || vm.inboxRecovery() !== account ||
                        vm.sync.health[account.id]?.refreshProblem != health.refreshProblem) return@TextButton
                    if (expired) activity?.let { vm.signIn(it, account.provider, account) } else vm.sync.refreshAccount(account)
                }, enabled = ready(),
                    modifier = Modifier.maxShare(0.42f).semantics {
                        contentDescription = if (expired && !refreshing) "Sign in again to $name" else "$action $name"
                    }) { Text(action) }
            })
        }
    }
}

// Notes above the list

private class Note(val text: String, val accountId: String? = null, val problem: Boolean = true,
                   val action: String? = null, val perform: () -> Unit = {})
/** Sync problems name the mailbox they belong to and come with the action that fixes them. */
private fun Mailbox.notes(recovery: Account?): List<Note> = buildList {
    problem?.let { add(Note(MailError(it).description)) }
    if (stuck > 0) add(Note(if (stuck == 1) "1 message in the outbox needs attention." else "$stuck messages in the outbox need attention.",
        action = "Open outbox", perform = ::showStuck))
    accounts.filter { filter == null || it.id == filter }.forEach { account ->
        val health = sync.health[account.id] ?: return@forEach
        val name = labels[account.id]
        if (account != recovery) when (val code = health.problem) {
            // The note about the outbox covers a delivery that is not confirmed.
            null, "uncertain" -> {}
            "offline" -> Unit // Group disconnected mailboxes below.
            "unauthorized", "denied", "otherAccount", "addressChanged" -> add(Note("$name: ${MailError(code).description}", account.id, action = "Open settings") { show(Place.Settings) })
            "smtpLogin", "appPassword", "serverDenied", "certificate" -> add(Note("$name: ${MailError(code).description}", account.id, action = "Sign in again") { connectServers(account) })
            else -> add(Note("$name: ${MailError(code).description}", account.id))
        }
        val missing = health.status?.lostEdits ?: 0
        if (missing > 0) add(Note(if (missing == 1) "$name: A change couldn’t be verified. The message moved or disappeared."
            else "$name: $missing changes couldn’t be verified. Messages moved or disappeared.",
            account.id, action = "Dismiss") { dismissLostEdits(account.id) })
        val failed = (health.status?.failed ?: 0) - missing
        if (failed > 0) add(Note("$name: ${if (failed == 1) "1 change was" else "$failed changes were"} not accepted by the provider.",
            account.id, action = "Try again") { retry(account.id) })
    }
    offlineNotice(accounts, filter, sync.health, page, recovery)?.let { add(Note(it, problem = false)) }
}
@Composable private fun Notes(notes: List<Note>) = Column(Modifier.padding(horizontal = Edge)) {
    notes.forEach { note ->
        key(note.accountId, note.action, note.problem) {
            if (note.problem) Problem(note.text, action = note.action, perform = note.perform)
            else Text(note.text, Modifier.padding(vertical = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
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
@Composable private fun MailRow(vm: Mailbox, row: Row, clock: Clock, open: Boolean, modifier: Modifier,
                               highlighted: Boolean, queuedReply: Boolean, onFocus: () -> Unit) {
    val selecting = vm.selected != null
    val chosen = row.key in vm.selected.orEmpty()
    val interactions = remember { MutableInteractionSource() }
    val focus = LocalFocusManager.current
    var focused by remember { mutableStateOf(false) }
    val toggleLabel = if (chosen) "Deselect" else "Select"
    val target = Target.One(row.key)
    // Removing the row can cancel reset(). Undo must not restore a completed swipe.
    val state = remember(row.key) {
        SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, positionalThreshold = { it * 0.35f })
    }
    val scope = rememberCoroutineScope()
    var resetting by remember(row.key) { mutableStateOf(false) }
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(state.targetValue) {
        if (state.targetValue != SwipeToDismissBoxValue.Settled) haptics.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
    }
    val settings = vm.settings
    val canDone = vm.canDone(target)
    val canRestore = vm.canRestoreToInbox(row.key)
    // Keep recognizing drags during selection. Otherwise a sideways drag can end as a tap
    // and deselect the row. With no enabled direction it never moves or acts on mail.
    fun allowed(swipe: Swipe) = if (selecting || swipe == Swipe.Archive && !canDone) Swipe.Off else swipe
    fun swipe(value: SwipeToDismissBoxValue) = when (value) {
        SwipeToDismissBoxValue.StartToEnd -> allowed(settings.right)
        SwipeToDismissBoxValue.EndToStart -> allowed(settings.left)
        SwipeToDismissBoxValue.Settled -> Swipe.Off
    }
    val colors = MaterialTheme.colorScheme
    val now = vm.minute
    val match = row.matchFor(vm.terms)
    val searchPreview = remember(match, colors.onSurface) { match?.preview(colors.onSurface) }
    val earlier = remember(match, clock, row.at, now) {
        match?.takeIf { it.earlier && it.folder != "drafts" }?.let { clock.earlier(it.at, row.at, now) }
    }
    SwipeToDismissBox(state, enableDismissFromStartToEnd = allowed(settings.right) != Swipe.Off, modifier = modifier,
        enableDismissFromEndToStart = allowed(settings.left) != Swipe.Off,
        onDismiss = { value ->
            if (!resetting) {
                resetting = true
                vm.swipe(row, swipe(value))
                scope.launch { try { state.reset() } finally { resetting = false } }
            }
        },
        backgroundContent = { SwipeHint(row, swipe(state.dismissDirection), state.dismissDirection == SwipeToDismissBoxValue.StartToEnd) }) {
        val fill = if (chosen || (open || highlighted) && !selecting) colors.secondaryContainer else colors.surface
        HStack(Modifier.fillMaxWidth().background(fill)
            .onFocusChanged { focused = it.isFocused; if (focused) onFocus() }
            .rowHover(interactions).combinedClickable(interactionSource = interactions, indication = LocalIndication.current,
            onClickLabel = if (selecting) toggleLabel else "Open", onLongClickLabel = toggleLabel, onLongClick = { vm.toggleRow(row) },
            onClick = {
                if (selecting) vm.toggleRow(row) else {
                    // A split window keeps the row mounted. A second Enter belongs to the reader.
                    if (focused) focus.clearFocus()
                    vm.open(row)
                }
            }).semantics(mergeDescendants = true) {
                // This replaces the state a checkbox would announce, so it says that as well.
                val state = if (selecting) (if (chosen) "Selected" else "Not selected") else if (open) "Open" else null
                listOfNotNull(state, if (row.unread) "Unread" else null).let { if (it.isNotEmpty()) stateDescription = it.joinToString() }
                if (selecting) {
                    role = Role.Checkbox
                    toggleableState = ToggleableState(chosen)
                } else if (open) selected = true
                customActions = listOfNotNull(
                    CustomAccessibilityAction(toggleLabel) { vm.toggleRow(row) },
                    if (!selecting && canDone) CustomAccessibilityAction("Done") {
                        vm.rowAction(row, Mutation.archive)
                    } else null,
                    if (!selecting && canRestore) CustomAccessibilityAction("Move to Inbox") {
                        vm.rowAction(row, Mutation.move("inbox"))
                    } else null,
                    if (!selecting) CustomAccessibilityAction("Move to Trash") { vm.rowAction(row, Mutation.trash) } else null,
                    if (!selecting) CustomAccessibilityAction(if (row.unread) "Mark read" else "Mark unread") {
                        vm.rowAction(row, Mutation.read(row.unread))
                    } else null,
                    if (!selecting) CustomAccessibilityAction(if (row.starred) "Remove star" else "Star") {
                        vm.rowAction(row, Mutation.star(!row.starred))
                    } else null,
                )
            }.padding(start = ListEdge, end = if (canRestore) 8.dp else ListEdge)) {
            val item = row.followUp
            val sender = row.listSender
            Box(Modifier.padding(top = 12.dp, end = 12.dp).size(InitialSize), contentAlignment = Alignment.Center) {
                if (selecting) Checkbox(chosen, onCheckedChange = null)
                else {
                    SenderInitial(sender, Modifier.fillMaxSize())
                    if (row.unread) {
                        Spacer(Modifier.align(Alignment.TopEnd).size(12.dp).background(fill, CircleShape)
                            .padding(2.dp).background(LocalPalette.current.unreadMarker, CircleShape))
                    }
                }
            }
            val time = if (item == null) clock.place(row.at, now).second else ""
            val fullTime = if (item == null) clock.full(row.at) else buildString {
                append("${item.section(now)}, ${clock.full(item.due)}")
                if (item.count > 1) append(", ${item.count} follow-ups")
            }
            Column(Modifier.weight(1f)) {
                Entry(vm, row.accountId, sender, row.subject.ifBlank { "No subject" }, Modifier,
                    if (settings.preview == InboxPreview.None) null else row.previewFor(match), time, fullTime,
                    row.unread, row.count, row.hasAttachments, row.starred,
                    hasDraft = (row.hasDraft || row.folder == "drafts" && vm.terms.isNotBlank()) && match?.folder != "drafts",
                    searchPreview = searchPreview, previewLines = settings.preview.lines, earlierMatchTime = earlier,
                    latestTime = item == null && row.labelsLatest(match), queuedReply = queuedReply, related = row.related)
                if (item != null) FollowUpLine(vm, row.key, item, clock, inList = true)
            }
            if (canRestore) CompositionLocalProvider(LocalContentColor provides colors.onSurfaceVariant) {
                RestoreInboxRow(vm, row, Modifier.align(Alignment.CenterVertically).padding(start = 4.dp))
            }
        }
    }
}

@Composable internal fun SenderInitial(name: String, modifier: Modifier) {
    val tone = LocalPalette.current.senderTint(name)
    Box(modifier.background(tone.fill, CircleShape), contentAlignment = Alignment.Center) {
        Initial(name, tone.ink)
    }
}

/** Decorative only. The enclosing control already announces the full name. */
@Composable private fun Initial(name: String, color: Color) {
    val initial = remember(name) {
        var index = 0
        while (index < name.length && !Character.isLetterOrDigit(name.codePointAt(index))) {
            index += Character.charCount(name.codePointAt(index))
        }
        if (index == name.length) "?" else String(Character.toChars(Character.toUpperCase(name.codePointAt(index))))
    }
    Text(initial, Modifier.clearAndSetSemantics {}, color, maxLines = 1, style = MaterialTheme.typography.titleMedium,
        fontSize = with(LocalDensity.current) { 16.dp.toSp() }, lineHeight = with(LocalDensity.current) { 20.dp.toSp() })
}

@Composable private fun SwipeHint(row: Row, swipe: Swipe, start: Boolean) {
    val (icon, text) = when (swipe) {
        Swipe.Archive -> Icons.Outlined.Check to "Done"
        Swipe.Trash -> Icons.Outlined.Delete to "Move to Trash"
        Swipe.Read -> if (row.unread) Symbols.Read to "Mark read" else Icons.Outlined.Email to "Mark unread"
        Swipe.Star -> Icons.Outlined.Star to if (row.starred) "Remove star" else "Star"
        Swipe.Off -> return
    }
    HStack(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surfaceContainerHighest).padding(horizontal = ListEdge), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp, if (start) Alignment.Start else Alignment.End)) {
        // Keep the whole word visible before a right swipe commits at large text sizes.
        if (swipe != Swipe.Archive || LocalDensity.current.fontScale < 1.3f) Icon(icon, null)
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
    private val fields = listOf("Sender" to "from:", "Recipient" to "to:", "Subject" to "subject:")
        .map { (name, text) -> Item(name) { vm.narrowSearch(text) } }
    private val choices = listOf(Item("Label") { label = true }, Item("After a date") { date = "after:" },
        Item("Before a date") { date = "before:" })
    val items = fields + choices
    val initial = fields + SearchFlag.entries.map { flag -> Item(flag.title) { vm.toggleSearch(flag) } } + choices
}

@Composable private fun SearchAccounts(vm: Mailbox, scope: String, modifier: Modifier = Modifier) {
    var choosing by rememberSaveable(vm.accounts.size) { mutableStateOf(false) }
    val target = modifier.padding(start = 4.dp).semantics {
        contentDescription = "Search accounts"
        stateDescription = scope
    }
    val ink = MaterialTheme.colorScheme.primary
    HStack(target.clip(MaterialTheme.shapes.small).clickable(role = Role.Button) { choosing = true }
        .sizeIn(minWidth = 48.dp, minHeight = 48.dp),
        verticalAlignment = Alignment.CenterVertically) {
        key(scope) {
            val scroll = rememberScrollState()
            BoxWithConstraints(Modifier.weight(1f, fill = false)) {
                val available = constraints.maxWidth
                // Show both ends at rest. Keep the full width scrollable so a swipe reveals the middle.
                Text(scope, Modifier.horizontalScroll(scroll).layout { measurable, bounds ->
                    val width = measurable.maxIntrinsicWidth(bounds.maxHeight)
                    val line = measurable.measure(if (scroll.value == 0) bounds.copy(maxWidth = available) else bounds)
                    layout(maxOf(width, line.width), line.height) { line.placeRelative(0, 0) }
                }, color = ink, style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            }
        }
        Icon(Icons.Outlined.KeyboardArrowDown, null, Modifier.size(16.dp), ink)
    }
    if (choosing) Sheet({ choosing = false }) { leave -> AccountChoices(vm, forSearch = true, leave = leave) }
}

@Composable private fun SearchField(vm: Mailbox, filters: Filters) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    val value = vm.searchInput
    // One sample account has neither another mailbox to choose nor a provider to refresh.
    val scope = if (vm.accounts.singleOrNull()?.sample == true) null else vm.headerAccount?.email ?: "All accounts"
    val scale = LocalDensity.current.fontScale
    val inset = if (scope != null) 8.dp else ListEdge
    LaunchedEffect(vm.query) { if (vm.query.isEmpty() || vm.query.endsWith(':')) focus.requestFocus() }
    MailSearchBar(inset) {
        Action(Icons.AutoMirrored.Outlined.ArrowBack, "Close search", onClick = vm::closeSearch)
        val colors = MaterialTheme.colorScheme
        val style = MaterialTheme.typography.bodyLarge
        // The keyboard can send several edits before the next frame.
        var previous = value.text
        @Composable fun RowScope.Query() = BasicTextField(value, { if (vm.editSearch(previous, it)) previous = it.text },
            Modifier.weight(1f).padding(horizontal = 4.dp).focusRequester(focus).semantics {
                if (scope != null) stateDescription = scope
            },
            textStyle = style.copy(color = colors.onSurface), singleLine = true, cursorBrush = SolidColor(colors.primary),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { keyboard?.hide() }) { text ->
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) {
                if (vm.query.isEmpty()) Text("Search all mail", color = colors.onSurfaceVariant, style = style, maxLines = 1)
                text()
            }
        }
        @Composable fun Clear() {
            if (vm.query.isNotEmpty()) Action(Icons.Outlined.Close, "Clear search") { vm.search("", 0) }
        }
        @Composable fun AddFilter() {
            if (vm.query.isNotEmpty()) Overflow(filters.items, "Add a filter", Symbols.Filter)
        }
        BoxWithConstraints(Modifier.weight(1f)) {
            // Reserve both actions and the field before typing so changing accounts never moves the caret.
            val scopeWidth = (maxWidth - 96.dp - 72.dp).coerceAtMost(192.dp)
            if (scope != null && (scale >= 1.3f || scopeWidth < 20.dp + 144.dp * scale)) {
                Column {
                    HStack(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.weight(1f)) { SearchAccounts(vm, scope) }
                        if (vm.query.isEmpty()) Spacer(Modifier.width(48.dp)) else AddFilter()
                    }
                    HStack(verticalAlignment = Alignment.CenterVertically) {
                        Query()
                        Clear()
                    }
                }
            } else {
                HStack(verticalAlignment = Alignment.CenterVertically) {
                    if (scope != null) SearchAccounts(vm, scope, Modifier.width(scopeWidth))
                    Query()
                    Clear()
                    AddFilter()
                }
            }
        }
    }
    // Keep the active field above the keyboard even when the filters scroll away.
    vm.senderEdit?.let { SenderField(vm, it, inset) }
    Spacer(Modifier.height(8.dp))
}

@Composable private fun QuickFilters(vm: Mailbox) {
    val senders = vm.searchTokens.senders
    if (senders.isEmpty()) SenderFilter(vm, null)
    senders.forEach { SenderFilter(vm, it) }
    for (flag in SearchFlag.entries) {
        val active = flag in vm.searchTokens
        val action = when {
            active -> "Remove filter"
            flag == SearchFlag.Related -> "Include similar wording from mail on this device"
            else -> "Apply filter"
        }
        FilterOption(flag.title, active, Modifier.semantics { onClick(action, null) }) { vm.toggleSearch(flag) }
    }
}

/** Opens the From field. It is a button, because one tap neither applies nor removes the filter. */
@Composable private fun SenderFilter(vm: Mailbox, sender: SearchSender?) {
    val value = senderValue(sender?.value.orEmpty())
    val action = if (value.isEmpty()) "Add sender" else "Edit sender"
    FilterOption(if (value.isEmpty()) "From" else "From: $value", value.isNotEmpty(), Modifier.widthIn(max = 200.dp).semantics {
        role = Role.Button
        onClick(action, null)
        if (sender != null && value.isNotEmpty())
            customActions = listOf(CustomAccessibilityAction("Remove filter") { vm.removeSender(sender) })
    }) { vm.editSender(sender) }
}

@Composable private fun SenderField(vm: Mailbox, edit: SenderEdit, inset: Dp) {
    val focus = remember { FocusRequester() }
    val manager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(edit, edit.focusing) {
        if (edit.focusing) { focus.requestFocus(); keyboard?.show(); edit.focusing = false }
    }
    fun submit() { if (vm.applySender(edit)) manager.clearFocus() }
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodyLarge
    val empty = edit.text.text.isEmpty()
    MailSearchBar(inset) {
        BasicTextField(edit.text, Modifier.weight(1f).padding(start = 12.dp, end = 4.dp).focusRequester(focus).semantics {
            contentDescription = "From"
            if (empty) stateDescription = "Name or email"
        }, textStyle = style.copy(color = colors.onSurface), cursorBrush = SolidColor(colors.primary),
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Search),
            onKeyboardAction = { submit() }, lineLimits = TextFieldLineLimits.SingleLine,
            decorator = { text ->
                Column(Modifier.heightIn(min = 52.dp).padding(vertical = 4.dp), Arrangement.Center) {
                    Text("From", Modifier.clearAndSetSemantics {}, colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall)
                    Box(Modifier.fillMaxWidth()) {
                        if (empty) Text("Name or email", Modifier.clearAndSetSemantics {}, colors.onSurfaceVariant, style = style,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        text()
                    }
                }
            })
        Action(Icons.Outlined.Close, "Cancel") { manager.clearFocus(); vm.cancelSender(edit) }
        // An unchanged or cleared sender leaves nothing to apply, so its place offers removal.
        val sender = edit.editing?.takeIf { senderValue(it.value).isNotEmpty() && (!edit.changed || edit.value.isEmpty()) }
        if (sender != null) Action(Icons.Outlined.Delete, "Remove sender filter") { if (vm.removeSender(sender)) manager.clearFocus() }
        else Action(Icons.Outlined.Check, "Apply sender filter", enabled = edit.ready, onClick = ::submit)
    }
}

@Composable private fun SearchStart(vm: Mailbox, filters: Filters) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        DescribeSearch(vm, vm.writing.search)
        val label = Modifier.padding(horizontal = Edge).padding(top = 16.dp, bottom = 4.dp)
        if (vm.searches.isNotEmpty()) Heading("Saved searches", label)
        vm.searches.forEach { search ->
            val scope = vm.savedScope(search)
            val detail = if (search.query == search.name) scope else "$scope · ${search.query}"
            Line(search.name, detail = detail, trailing = {
                Action(Icons.Outlined.Delete, "Delete ${search.name} from $scope", Modifier.offset(x = 12.dp)) { vm.deleteSearch(search) }
            }) { vm.run(search) }
        }
        Heading("Filters", label)
        val (left, right) = filters.initial.chunked((filters.initial.size + 1) / 2)
        Columns({ left.forEach { Cell(it.text, onClick = it.action) } }, { right.forEach { Cell(it.text, onClick = it.action) } })
    }
}

@Composable private fun SearchTools(vm: Mailbox) {
    var naming by remember { mutableStateOf(false) }
    val colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)
    // Wrap whole filters and scroll them with the results. A fixed, multi-line header can
    // leave no room for mail when the keyboard is up or text is enlarged.
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = ListEdge), horizontalArrangement = Arrangement.spacedBy(8.dp),
        itemVerticalAlignment = Alignment.CenterVertically) {
        if (vm.searching && vm.selected == null && vm.senderEdit == null) QuickFilters(vm)
        if (vm.listProblem == null && !vm.searchSavedHere) {
            TextButton(onClick = { naming = true }, colors = colors) {
                Icon(Icons.Outlined.Add, null, Modifier.size(18.dp))
                Spacer(Modifier.width(4.dp))
                Text("Save search")
            }
        }
        val busy = vm.searchingProvider
        val action = if (busy) "Searching online…" else vm.providerAction
        if (action != null) {
            // Keep the same focus target while waiting. searchProvider also
            // rejects repeat activation from a keyboard or accessibility service.
            TextButton(onClick = vm::searchProvider, colors = colors, modifier = Modifier.semantics {
                liveRegion = LiveRegionMode.Polite
                if (busy) disabled()
            }) { Text(action) }
        }
    }
    if (naming) TextPrompt("Save search", "Name", "Save", vm.terms, problem = vm::savedSearchNameProblem,
        dismiss = { naming = false }) { vm.saveSearch(it) }
}

// Selection

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SelectionTitle(vm: Mailbox) {
    val count = vm.selected.orEmpty().size
    val all = vm.selectAllLabel
    Column {
        TopAppBar(navigationIcon = { Action(Icons.Outlined.Close, "Stop selecting", Modifier.padding(start = 4.dp), onClick = vm::stopSelecting) }, title = {
            Text(if (count == 0) "Select mail" else "$count selected", Modifier.semantics { heading(); liveRegion = LiveRegionMode.Polite })
        })
        // On its own line, a label that names its reach never squeezes the count.
        TextButton(enabled = all != null || count > 0, onClick = { if (all != null) vm.selectAll() else vm.clearSelection() },
            modifier = Modifier.padding(horizontal = ListEdge).then(Flush)) { Text(all ?: "Clear selection") }
    }
}

@Composable private fun SelectionActions(vm: Mailbox) {
    val rows = vm.rows(Target.Selection)
    val ready = rows.isNotEmpty()
    val unread = !ready || rows.any { it.unread }
    val more = remember { MoreState() }
    Surface {
        Column {
            HorizontalDivider()
            // Large text can need a second line.
            FlowRow(Modifier.navigationBarsPadding().fillMaxWidth().padding(8.dp), Arrangement.SpaceEvenly,
                itemVerticalAlignment = Alignment.CenterVertically) {
                if (rows.all { it.isInInbox }) TextButton(enabled = vm.canDone(Target.Selection),
                    onClick = { vm.act(Target.Selection, Mutation.archive) }, contentPadding = PaddingValues(horizontal = 8.dp),
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Done" }) {
                    Icon(Icons.Outlined.Check, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Done", maxLines = 1)
                }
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
    var moving by mutableStateOf(false)
    var grouping by mutableStateOf(false)
    val filing get() = snoozing || labeling || moving
}

internal fun moveItems(vm: Mailbox, target: Target): List<Item> {
    // Search spans folders. Keep a destination when some selected threads still need the move.
    val searching = vm.terms.isNotEmpty()
    val rows = if (searching) vm.rows(target) else emptyList()
    val thread = if (searching && rows.isEmpty() && target is Target.One && vm.opened == target.key)
        vm.messages else emptyList()
    return listOf(Folder.inbox, Folder.archive, Folder.spam).filter { folder ->
        when {
            !searching && folder == vm.folder -> false
            folder == Folder.archive -> vm.canDone(target)
            !searching -> true
            folder == Folder.inbox -> rows.any { !it.isInInbox } ||
                (thread.isNotEmpty() && thread.none { it.folder == "inbox" })
            else -> rows.any { it.folder != folder.name } || (thread.isNotEmpty() && thread.last().folder != folder.name)
        }
    }.map { folder -> Item("Move to ${folder.title}") { vm.act(target, Mutation.move(folder.name)) } }
}

/** Gmail identifies labels by codes that the engine cannot look up, so names only work elsewhere. */
internal fun labelItem(vm: Mailbox, accounts: List<String>, more: MoreState) =
    if (accounts.mapNotNull(vm::account).any { it.provider == Provider.gmail && !it.sample }) emptyList()
    else listOf(Item("Labels") { more.labeling = true })

@Composable internal fun MoreDialogs(vm: Mailbox, target: Target, more: MoreState, valid: () -> Boolean = { true }) {
    if (more.moving) {
        Choice("Move to", moveItems(vm, target).map { it to it.text }, null, dismiss = { more.moving = false }) {
            if (valid()) it.action()
        }
    }
    if (more.snoozing) {
        val clock = rememberClock()
        TimeSheet("Snooze until", laterTimes(clock.at(vm.now())), vm.now(), { more.snoozing = false },
            note = "Snoozed mail returns to the inbox on this device. Android can delay it.") {
            if (valid()) vm.snooze(target, it, clock.full(it))
        }
    }
    if (more.labeling) Labels(vm, target, dismiss = { more.labeling = false }) {
        if (valid()) vm.act(target, it)
    }
}

@Composable private fun Labels(vm: Mailbox, target: Target, dismiss: () -> Unit, applyLabel: (Mutation) -> Unit) {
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
                TextButton(onClick = { dismiss(); applyLabel(Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
        others.forEach { label ->
            Line(label, inset = 0.dp, trailing = {
                TextButton(onClick = { dismiss(); applyLabel(Mutation.label(label, true)) }) { Text("Add") }
                if (!open) TextButton(onClick = { dismiss(); applyLabel(Mutation.label(label, false)) }) { Text("Remove") }
            })
        }
    }) { applyLabel(Mutation.label(it, true)) }
}
