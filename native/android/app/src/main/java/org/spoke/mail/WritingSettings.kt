package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** A sent message to learn from. [text] leaves out signature and quotes. [person] is its only recipient, if it has just one. */
internal class SentExample(val message: Message, val text: String, val person: String?)

private fun address(entry: String) = entry.substringAfterLast('<').substringBefore('>').trim()
/** Null for mail that the engine would refuse, or in which it would find nothing. */
internal fun Message.example(account: Account): SentExample? {
    val sent = folder.lowercase() in setOf("sent", "sentitems") || "SENT" in labels
    val text = BodyParts(splitQuote(body).first).message.trim()
    if (accountId != account.id || !sent || account.addresses.none { it.equals(address(from), true) } || text.isEmpty() || text.startsWith('>')) return null
    return SentExample(this, text, to.singleOrNull()?.let(::address)?.takeIf { cc.isEmpty() && validAddress(it) }?.lowercase())
}

/** Sent messages to choose from, newest first. The engine learns nothing before someone has chosen. */
internal class ExamplePicker(private val engine: Engine, private val scope: CoroutineScope, private val account: Account) {
    companion object { const val LIMIT = 50 }
    var examples by mutableStateOf(emptyList<SentExample>()); private set
    /** Message IDs. */
    var selected by mutableStateOf(emptySet<String>()); private set
    var loading by mutableStateOf(false); private set
    /** Whether there can be older ones. */
    var more by mutableStateOf(true); private set
    var problem by mutableStateOf<String?>(null); private set
    private var threads = 0

    /** Adds the messages of the next few threads. */
    fun load() {
        if (loading) return
        loading = true; problem = null
        scope.launch {
            try {
                val page = engine.list(account.id, Folder.sent, limit = 20, offset = threads)
                // A thread can leave while its mail is read.
                val found = page.rows.flatMap { row -> try { engine.thread(row.key) } catch (_: MailError) { emptyList<Message>() } }.mapNotNull { it.example(account) }
                examples = (examples + found.sortedByDescending { it.message.at }).distinctBy { it.message.id }
                threads += page.rows.size
                more = page.more && page.rows.isNotEmpty()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.code }
            loading = false
        }
    }
    fun toggle(example: SentExample) {
        val id = example.message.id
        if (id in selected) selected -= id else if (selected.size < LIMIT) selected += id
    }
    /** The one person that all chosen messages went to. */
    val person get() = examples.filter { it.message.id in selected }.map { it.person }.distinct().singleOrNull()
}

/**
 * What one mailbox chose about writing. Changes run one after another, and each starts from what is stored,
 * so two quick ones both count. Afterwards the screen shows what is stored.
 */
internal class WritingPreferences(
    private val engine: Engine, private val scope: CoroutineScope, val account: Account, private val notify: (Notice) -> Unit,
) {
    var styles by mutableStateOf(emptyList<StyleProfile>()); private set
    /** Null until it has been read. */
    var preparation by mutableStateOf<Preparation?>(null); private set
    /** The error code of the last failed read. */
    var problem by mutableStateOf<String?>(null); private set
    /** Open while someone chooses messages to learn from. */
    var picker by mutableStateOf<ExamplePicker?>(null); private set
    private val turn = Mutex()

    private fun store(edit: suspend () -> Unit) {
        scope.launch {
            turn.withLock {
                try { edit() }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) { notify(Notice(e.writing())) }
                try { styles = engine.styles(account.id); preparation = engine.preparation(account.id); problem = null }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) { problem = e.code }
            }
        }
    }
    fun load() = store {}
    fun prepare(edit: Preparation.() -> Preparation) = store { engine.setPreparation(account.id, engine.preparation(account.id).edit()) }
    fun correct(profile: StyleProfile, greeting: Greeting, paragraphBreak: Boolean) =
        store { engine.editStyle(profile.copy(greeting = greeting, paragraphBreak = paragraphBreak)) }
    fun erase() = store { engine.eraseStyles(account.id) }

    fun choose() { picker = ExamplePicker(engine, scope, account).also { it.load() } }
    /** Learns from the chosen messages, for all mail or for mail to one person. They stay chosen if this fails. */
    fun learn(recipient: String?) {
        val chosen = picker ?: return
        store {
            engine.learnStyle(account.id, chosen.selected.toList(), recipient)
            if (picker === chosen) picker = null
            notify(Notice("Writing style saved"))
        }
    }
    /** Returns whether there was something to close here. */
    fun back() = (picker != null).also { picker = null }
}

// Settings

/** One line for each account in Settings. */
@Composable internal fun WritingSettings(vm: Mailbox, writing: Writing) = vm.accounts.forEach { account ->
    Line(vm.labels.getValue(account.id), detail = if (account.id in vm.assisted) "Turned on" else "Turned off") { writing.show(account) }
}

/** Suggestions for one mailbox: whether it allows them, how they open, and which replies are prepared. */
@Composable internal fun WritingPage(vm: Mailbox, writing: Writing, page: WritingPreferences, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val account = page.account
    val allowed = account.id in vm.assisted
    val scroll = rememberScrollState()
    var allowing by remember { mutableStateOf(false) }
    var stopping by remember { mutableStateOf(false) }
    LaunchedEffect(page, allowed) { page.load() }
    BackHandler(onBack = writing::back)
    page.picker?.let { Examples(vm, writing, page, it, messages, modifier); return }
    Frame("Suggestions", writing::back, scroll.canScrollBackward, messages, modifier) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(bottom = 24.dp)) {
            Quiet(account.email)
            page.problem?.let { Problem(MailError(it).description, Modifier.padding(horizontal = Edge), "Try again") { page.load() } }
            if (allowed) {
                Styles(page)
                PreparedReplies(page, vm.minute)
                Line("Turn off suggestions", Modifier.padding(top = 24.dp)) { stopping = true }
            } else {
                Quiet("Spoke can summarize mail and write replies for this mailbox. It works on this device and sends nothing to an AI service.")
                MainButton("Turn on suggestions", Modifier.padding(horizontal = Edge, vertical = 16.dp)) { allowing = true }
            }
        }
    }
    if (allowing) AllowSuggestions(vm, account, { allowing = false }) {}
    if (stopping) Confirm("Turn off suggestions?", "This erases the writing style for ${account.email} and discards replies that wait for review.",
        "Turn off", { stopping = false }) { vm.allowSuggestions(account.id, false) }
}

private fun opening(greeting: Greeting, paragraphBreak: Boolean) =
    if (greeting == Greeting.none) greeting.title else "${greeting.title}, ${if (paragraphBreak) "on its own line" else "on the same line"}"
/** How the chosen messages opened, so a style can be checked against them. */
private val StyleProfile.basis get() = "From ${messageCount(examples.size)}: " +
    examples.groupingBy { it }.eachCount().entries.sortedByDescending { it.value }
        .joinToString { (greeting, count) -> if (greeting == Greeting.none) "$count without a greeting" else "$count with ${greeting.title}" }

@Composable private fun Styles(page: WritingPreferences) {
    var editing by remember { mutableStateOf<StyleProfile?>(null) }
    var erasing by remember { mutableStateOf(false) }
    Section("Writing style")
    Quiet("Replies can open the way you do. Spoke learns this only from sent messages that you choose.")
    page.styles.forEach { profile ->
        Line(profile.recipient ?: "Everyone", detail = "${opening(profile.greeting, profile.paragraphBreak)}\n${profile.basis}") { editing = profile }
    }
    Line("Choose sent messages", icon = Icons.Outlined.Add) { page.choose() }
    if (page.styles.isNotEmpty()) Line("Erase writing style") { erasing = true }
    editing?.let { profile ->
        val options = Greeting.entries.flatMap { greeting ->
            (if (greeting == Greeting.none) listOf(profile.paragraphBreak) else listOf(true, false)).map { greeting to it }
        }
        Choice(profile.recipient?.let { "Greeting for $it" } ?: "Greeting", options.map { it to opening(it.first, it.second) },
            profile.greeting to profile.paragraphBreak, profile.basis, { editing = null }) { (greeting, apart) -> page.correct(profile, greeting, apart) }
    }
    if (erasing) Confirm("Erase writing style?", "Spoke forgets how you open mail from ${page.account.email}. Replies that wait for review are discarded.",
        "Erase", { erasing = false }) { page.erase() }
}

private fun Preparation.status(clock: Clock, now: Long): String {
    val count = usedToday(now)
    return if (paused) "Paused" else if (count < dailyLimit) "$count of $dailyLimit prepared today"
        else "$count of $dailyLimit prepared. The count starts again ${clock.sent(renews(now), now)}."
}
/** The engine leaves out one address, or everyone at a domain. */
private fun excludable(text: String) = validAddress(text) || text.removePrefix("@").let { '.' in it && validDomain(it) }

@Composable private fun PreparedReplies(page: WritingPreferences, now: Long) {
    val current = page.preparation ?: return
    var starting by remember { mutableStateOf(false) }
    var limiting by remember { mutableStateOf(false) }
    var excluding by remember { mutableStateOf(false) }
    Section("Prepared replies")
    if (!current.enabled) {
        Quiet("Spoke can have a reply ready when you open unread mail that needs one.")
        Line("Turn on prepared replies") { starting = true }
    } else {
        Quiet(current.status(rememberClock(), now))
        FlowRow(CellInset) {
            TextButton(onClick = { page.prepare { copy(paused = !current.paused) } }) { Text(if (current.paused) "Resume" else "Pause") }
            TextButton(onClick = { page.prepare { copy(enabled = false) } }) { Text("Turn off") }
        }
        Line("Daily limit", detail = "${current.dailyLimit}") { limiting = true }
        current.excludedSenders.forEach { entry ->
            Line(entry, detail = "No prepared replies", trailing = {
                TextButton(onClick = { page.prepare { copy(excludedSenders = excludedSenders - entry) } },
                    Modifier.offset(x = 12.dp).semantics { contentDescription = "Remove $entry" }) { Text("Remove") }
            })
        }
        Line("Leave out a sender", icon = Icons.Outlined.Add) { excluding = true }
    }
    if (starting) Confirm("Prepare replies?", "When you open unread mail to ${page.account.email} that needs a reply, Spoke writes one on this device and shows it " +
        "below the mail. It becomes a draft only if you use it, and nothing is sent.", "Turn on", { starting = false }) {
        page.prepare { copy(enabled = true, paused = false, dailyLimit = if (dailyLimit == 0) 10 else dailyLimit) }
    }
    if (limiting) Choice("Prepared replies a day", (listOf(5, 10, 25, 50, 100) + current.dailyLimit).distinct().sorted().map { it to "$it" }, current.dailyLimit,
        "Each message counts once.", { limiting = false }) { page.prepare { copy(dailyLimit = it) } }
    if (excluding) {
        var refused by remember { mutableStateOf(false) }
        TextPrompt("Leave out a sender", "Address or domain", "Add", max = 320,
            keyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Email, imeAction = ImeAction.Done),
            problem = { if (refused && !excludable(it)) "Enter an address, or a domain such as example.org." else null }, dismiss = { excluding = false }) { entry ->
            // Asking again at once keeps the dialog and its text.
            if (!excludable(entry)) { refused = true; excluding = true }
            else page.prepare { copy(excludedSenders = excludedSenders.filterNot { it.equals(entry, true) } + entry) }
        }
    }
}

// Examples

@Composable private fun Examples(vm: Mailbox, writing: Writing, page: WritingPreferences, picker: ExamplePicker, messages: SnackbarHostState, modifier: Modifier) {
    val clock = rememberClock()
    val list = rememberLazyListState()
    var asking by remember { mutableStateOf(false) }
    val count = picker.selected.size
    val person = picker.person
    Frame("Choose sent messages", writing::back, list.canScrollBackward, messages, modifier, bottom = {
        ActionBar(Arrangement.SpaceBetween) {
            Text("$count selected", Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodyMedium)
            MainButton("Learn from these", Modifier.padding(horizontal = Edge - 12.dp), count > 0) { if (person == null) page.learn(null) else asking = true }
        }
    }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding), list, PaddingValues(bottom = 24.dp)) {
            item("about") {
                Quiet(page.account.email)
                Quiet("Spoke reads only the messages you choose, on this device. It keeps how they open, not their text." +
                    if (page.styles.isEmpty()) "" else " The new style replaces the one for the same people, with your corrections.")
            }
            items(picker.examples, { it.message.id }) { example ->
                val chosen = example.message.id in picker.selected
                Example(example, "To ${example.message.to.joinToString()}, ${clock.sent(example.message.at, vm.minute)}", chosen,
                    chosen || count < ExamplePicker.LIMIT) { picker.toggle(example) }
            }
            item("end") {
                val problem = picker.problem
                if (problem != null) Problem(MailError(problem).description, Modifier.padding(horizontal = Edge), "Try again") { picker.load() }
                else if (picker.loading) Waiting()
                else if (picker.more) Line("Show older messages") { picker.load() }
                else if (picker.examples.isEmpty()) Empty("No sent mail to learn from")
            }
        }
    }
    if (asking) Choice("Use this style for", listOf<Pair<String?, String>>(null to "Everyone", person to "Only $person"), "", dismiss = { asking = false }) { page.learn(it) }
}

/** Shows the start of a message, which is what the engine learns from, and all of it on request. */
@Composable private fun Example(example: SentExample, detail: String, chosen: Boolean, enabled: Boolean, toggle: () -> Unit) {
    var open by rememberSaveable { mutableStateOf(false) }
    var cut by remember { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    val type = MaterialTheme.typography
    Column(Modifier.fillMaxWidth()) {
        HStack(Modifier.fillMaxWidth().background(if (chosen) colors.secondaryContainer else Color.Transparent)
            .toggleable(chosen, enabled, Role.Checkbox) { toggle() }.heightIn(min = 56.dp).padding(horizontal = Edge, vertical = 8.dp)) {
            // The box itself has a 2dp margin, so its edge meets the text edge.
            Checkbox(chosen, null, Modifier.offset(x = (-2).dp).padding(end = 14.dp), enabled)
            Column(Modifier.weight(1f)) {
                Text(example.message.subject.ifBlank { "No subject" }, style = type.bodyLarge)
                Text(detail, color = colors.onSurfaceVariant, style = type.bodyMedium)
                Text(example.text, Modifier.padding(top = 4.dp), maxLines = if (open) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis,
                    onTextLayout = { if (!open) cut = it.hasVisualOverflow }, style = type.bodyMedium)
            }
        }
        if (cut) TextButton(onClick = { open = !open }, Modifier.padding(start = Edge + 26.dp)) { Text(if (open) "Show less" else "Show whole message") }
    }
}
