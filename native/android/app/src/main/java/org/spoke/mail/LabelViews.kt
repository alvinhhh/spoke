package org.spoke.mail

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.maxLength
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException

/** A page under one title, with a way back. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Frame(title: String, back: () -> Unit, scrolled: Boolean, messages: SnackbarHostState, modifier: Modifier = Modifier,
                               actions: @Composable RowScope.() -> Unit = {}, bottom: @Composable () -> Unit = {}, content: @Composable (PaddingValues) -> Unit) =
    Scaffold(modifier, topBar = {
        Bar(scrolled) {
            TopAppBar(title = { Text(title, Modifier.semantics { heading() }) }, navigationIcon = {
                Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = back)
            }, actions = actions)
        }
    }, bottomBar = bottom, snackbarHost = { SnackbarHost(messages) }, content = content)

@Composable internal fun Quiet(text: String, modifier: Modifier = Modifier) = Text(text, modifier.padding(horizontal = Edge, vertical = 4.dp),
    MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

internal const val ORGANIZE = "Auto-labels and cleanup"

/** One line for each account in Settings. */
@Composable internal fun LabelSettings(vm: Mailbox) = vm.accounts.forEach { account ->
    val state by produceState("", account.id) {
        value = try {
            val on = vm.organizer.index(account.id).rules.count { it.enabled }
            if (on == 0) "No rules on" else if (on == 1) "1 rule on" else "$on rules on"
        } catch (e: CancellationException) { throw e } catch (e: Exception) { e.description() }
    }
    Line(vm.labels.getValue(account.id), detail = state) { vm.organize(account.id) }
}

/** An overview, then a rule or a review on top of it. */
@Composable internal fun LabelsPage(vm: Mailbox, labeling: Labeling, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val form = labeling.form
    val review = labeling.review
    // These keep their places while something else is on top.
    val overview = rememberLazyListState()
    val writing = key(form) { rememberScrollState() }
    when {
        review != null -> key(review) { ReviewPage(vm, labeling, review, messages, modifier) }
        form != null -> key(form) { RulePage(vm, labeling, form, writing, messages, modifier) }
        else -> Overview(vm, labeling, overview, messages, modifier)
    }
    if (labeling.discarding) Confirm("Discard changes?", "The changes to this rule are not saved.", "Discard", { labeling.discarding = false },
        "Keep editing", labeling::discard)
}

@Composable private fun Overview(vm: Mailbox, labeling: Labeling, list: LazyListState, messages: SnackbarHostState, modifier: Modifier) {
    val clock = rememberClock()
    var asking by remember { mutableStateOf(false) }
    val index = labeling.index
    Frame(ORGANIZE, vm::back, list.canScrollBackward, messages, modifier) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding), list, PaddingValues(bottom = 24.dp)) {
            item("account") { Quiet(labeling.account.email) }
            if (labeling.thread != null && labeling.thread == vm.opened) thread(vm, labeling)
            item("rules") { Section("Rules"); Quiet("Labels from rules stay on this device.") }
            labeling.problem?.let { item("problem") { Problem(it, Modifier.padding(horizontal = Edge), "Try again", perform = labeling::load) } }
            if (index == null) { if (labeling.problem == null) item("loading") { Waiting() } }
            else {
                items(index.rules, { "rule ${it.id}" }) { rule ->
                    Line(rule.label, Modifier.animateItem(), rule.conditions, trailing = {
                        Switch(rule.enabled, { labeling.turn(rule, it) },
                            Modifier.padding(start = 16.dp).semantics { contentDescription = "Label new mail “${rule.label}”" })
                    }) { labeling.edit(rule) }
                }
                item("new") { Line("New rule", Modifier.animateItem(), icon = Icons.Outlined.Add) { labeling.edit(LabelRule()) } }
                val unused = index.suggestions.filter { idea -> index.rules.none { it.label.equals(idea.label, true) } }
                if (unused.isNotEmpty()) item("suggestions") { Section("Suggested rules") }
                items(unused, { "suggestion ${it.label}" }) { idea -> Line(idea.label, Modifier.animateItem(), idea.conditions) { labeling.edit(idea) } }
            }
            item("cleanup") { Section("Cleanup"); Line("Archive older mail from one sender", detail = "You choose what to archive.") { asking = true } }
            if (index != null && index.undo.isNotEmpty()) {
                item("changes") { Section("Labels added to existing mail") }
                items(index.undo, { "change ${it.receipt}" }) { batch ->
                    Line(batch.label, Modifier.animateItem(), "${messageCount(batch.count)}, ${clock.sent(batch.at, vm.minute)}", trailing = {
                        Side("Undo", "Undo “${batch.label}” on ${messageCount(batch.count)}") { labeling.undo(batch.receipt, batch.label) }
                    })
                }
            }
        }
    }
    if (asking) {
        var refused by remember { mutableStateOf(false) }
        TextPrompt("Archive older mail", "Sender’s address", "Show mail", max = 320, keyboard = ADDRESS.copy(imeAction = ImeAction.Done),
            problem = { if (refused && !validAddress(it)) "Enter a complete address." else null }, dismiss = { asking = false }) {
            // Asking again at once keeps the dialog and its text.
            if (validAddress(it)) labeling.cleanUp(it) else { refused = true; asking = true }
        }
    }
}

/** A button at the end of a line. Its label meets the text edge, and [full] tells it from the others for screen readers. */
@Composable private fun Side(text: String, full: String, perform: () -> Unit) =
    TextButton(onClick = perform, Modifier.offset(x = 12.dp).semantics { contentDescription = full }) { Text(text) }

/** What to know about a label that is not simply on the whole thread. */
private fun ThreadLabel.detail(total: Int): String? {
    fun part(count: Int) = if (count == total) null else "$count of $total messages"
    return listOfNotNull(if (on.isEmpty()) null else part(on.size)?.let { "On $it." },
        if (off.isEmpty()) null else (part(off.size)?.let { "Removed from $it." } ?: "Removed.") + " Rules do not add it again.").joinToString(" ").ifEmpty { null }
}

private fun LazyListScope.thread(vm: Mailbox, labeling: Labeling) {
    item("thread") { Section("This conversation") }
    items(vm.localLabels.byLabel(), { "label ${it.name}" }) { label ->
        Line(label.name, Modifier.animateItem(), label.detail(vm.localLabels.size), trailing = {
            if (label.on.isNotEmpty()) Side("Remove", "Remove “${label.name}”") { labeling.remove(label) }
            if (label.off.isNotEmpty()) Side("Restore", "Restore “${label.name}”") { labeling.restore(label) }
        })
    }
    val sender = vm.messages.lastOrNull { mail -> mail.folder !in setOf("drafts", "sent") && labeling.account.addresses.none { it.equals(mail.from, true) } }?.from
    if (sender != null && validAddress(sender)) item("sender") {
        Line("Label mail from $sender") { labeling.edit(LabelRule(sender = sender)) }
        Line("Archive older mail from $sender") { labeling.cleanUp(sender) }
    }
}

// Rules

private val ADDRESS = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Email, imeAction = ImeAction.Next)
private fun files(value: Boolean?) = when (value) { null -> "Any"; true -> "Only with files"; false -> "Only without files" }

@Composable private fun RulePage(vm: Mailbox, labeling: Labeling, form: RuleForm, scroll: ScrollState, messages: SnackbarHostState, modifier: Modifier) {
    var choosing by remember { mutableStateOf(false) }
    val tried = form.refused > 0
    val saved = form.initial.id != null
    val label = remember { FocusRequester() }
    val from = remember { FocusRequester() }
    val to = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (form.label.text.isEmpty()) label.requestFocus() }
    // The first mistake gets the cursor, so nobody has to look for it.
    LaunchedEffect(form.refused) {
        when {
            !tried -> {}
            form.labelProblem != null -> label.requestFocus()
            form.fromProblem != null || form.conditionProblem != null -> from.requestFocus()
            form.toProblem != null -> to.requestFocus()
        }
    }
    Frame(if (saved) "Edit rule" else "New rule", vm::back, scroll.canScrollBackward, messages, modifier.imePadding(), actions = {
        if (saved) Overflow(listOf(Item("Show labeled mail", !form.changed) { vm.showLabel(labeling.account.id, form.initial.label) },
            Item("Delete rule", !labeling.busy, labeling::delete)))
    }, bottom = {
        ActionBar(Arrangement.SpaceBetween) {
            TextButton(enabled = !labeling.busy, onClick = labeling::preview) { Text("Preview matches") }
            MainButton("Save", Modifier.padding(horizontal = Edge - 12.dp), !labeling.busy, labeling::save)
        }
    }) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(bottom = 24.dp)) {
            Quiet(labeling.account.email)
            Field(form.label, "Label", if (tried) form.labelProblem else null, Modifier.focusRequester(label), 80)
            Section("Conditions")
            Quiet("A message has to meet all of them.")
            Field(form.from, "From", if (tried) form.fromProblem else null, Modifier.focusRequester(from), 320, ADDRESS, "An address, or a domain such as example.org")
            Field(form.to, "To or Cc", if (tried) form.toProblem else null, Modifier.focusRequester(to), 320, ADDRESS, "An address")
            // The engine accepts 512 bytes.
            Field(form.subject, "Subject contains", null, max = 170)
            Line("Files", detail = files(form.files)) { choosing = true }
            if (tried) form.conditionProblem?.let { Problem(it, Modifier.padding(horizontal = Edge).semantics { liveRegion = LiveRegionMode.Polite }) }
            Toggle("Label new mail", form.enabled, Modifier.padding(top = 16.dp)) { form.enabled = it }
            Quiet("For mail that is already here, preview the matches and choose.")
        }
    }
    if (choosing) Choice("Files", listOf(null, true, false).map { it to files(it) }, form.files, dismiss = { choosing = false }) { form.files = it }
}

@Composable private fun Field(state: TextFieldState, name: String, problem: String?, modifier: Modifier = Modifier, max: Int,
                              keyboard: KeyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Next), hint: String? = null) =
    OutlinedTextField(state, modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 4.dp), label = { Text(name) }, isError = problem != null,
        supportingText = (problem ?: hint)?.let { { Text(it, if (problem == null) Modifier else Modifier.semantics { liveRegion = LiveRegionMode.Polite }) } },
        lineLimits = TextFieldLineLimits.SingleLine, inputTransformation = InputTransformation.maxLength(max), keyboardOptions = keyboard)

// Reviews

@Composable private fun ReviewPage(vm: Mailbox, labeling: Labeling, review: LabelReview, messages: SnackbarHostState, modifier: Modifier) {
    val clock = rememberClock()
    val list = rememberLazyListState()
    var confirming by remember { mutableStateOf(false) }
    val rule = review.rule
    val matches = review.matches
    val count = review.selected.size
    Frame(if (rule == null) "Archive older mail" else "Matching mail", vm::back, list.canScrollBackward, messages, modifier, actions = {
        if (matches.isNotEmpty()) TextButton(enabled = !labeling.busy, onClick = review::toggleAll) { Text(if (review.all) "Select none" else "Select all") }
    }, bottom = {
        if (matches.isNotEmpty()) ActionBar(Arrangement.SpaceBetween) {
            Text("$count of ${matches.size} selected", Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium)
            MainButton(if (rule == null) "Archive" else "Add label", Modifier.padding(horizontal = Edge - 12.dp), count > 0 && !labeling.busy) {
                if (rule == null) confirming = true else labeling.confirm()
            }
        }
    }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding), list, PaddingValues(bottom = 24.dp)) {
            item("about") {
                Quiet(labeling.account.email)
                Text(rule?.label ?: review.sender, Modifier.padding(horizontal = Edge).padding(top = 8.dp), style = MaterialTheme.typography.titleMedium)
                Quiet(rule?.conditions ?: ("Inbox threads with mail from this sender only, all of it at least 7 days old. " +
                    "Threads with a star, snooze, draft or reminder are left out."), Modifier.padding(bottom = 8.dp))
                review.problem?.let { problem ->
                    Problem(problem, Modifier.padding(horizontal = Edge).semantics { liveRegion = LiveRegionMode.Polite },
                        if (review.found == null) "Try again" else null) { labeling.find() }
                }
            }
            if (review.found == null) { if (review.problem == null) item("loading") { Waiting() } }
            else if (matches.isEmpty()) item("empty") { Empty(if (rule == null) "Nothing to archive" else "No matches without this label") }
            items(matches, { it.messageId }) { match ->
                val sent = clock.sent(match.at, vm.minute)
                Match(match.subject.ifBlank { "No subject" }, if (rule == null) sent else "${match.sender}, $sent", match.messageId in review.selected,
                    !labeling.busy, Modifier.animateItem()) { review.toggle(match) }
            }
            if (review.found?.hasMore == true) item("more") {
                val done = if (rule == null) "archived" else "labeled"
                Quiet("Only the newest ${matches.size} are listed. The next ones follow once some of these are $done.", Modifier.padding(top = 8.dp))
            }
        }
    }
    if (confirming) Confirm(if (count == 1) "Archive 1 thread?" else "Archive $count threads?", (if (count == 1) "It moves" else "They move") + " from the inbox to Archive" +
        if (labeling.account.sample || labeling.account.provider == Provider.pop3) " on this device only." else ", here and at the provider.",
        "Archive", { confirming = false }) { labeling.confirm() }
}

@Composable private fun Match(subject: String, detail: String, chosen: Boolean, enabled: Boolean, modifier: Modifier, toggle: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    HStack(modifier.fillMaxWidth().background(if (chosen) colors.secondaryContainer else Color.Transparent)
        .toggleable(chosen, enabled, Role.Checkbox) { toggle() }.heightIn(min = 56.dp).padding(horizontal = Edge, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        // The box itself has a 2dp margin, so its edge meets the text edge.
        Checkbox(chosen, null, Modifier.offset(x = (-2).dp).padding(end = 14.dp))
        Column(Modifier.weight(1f)) {
            Text(subject, style = MaterialTheme.typography.bodyLarge)
            Text(detail, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

// Search

/** Finds mail by a label, whether the provider or a rule put it there. */
@Composable internal fun LabelSearch(vm: Mailbox, dismiss: () -> Unit) {
    val names by produceState(emptyList<String>()) { value = vm.labelNames() }
    TextPrompt("Search by label", "Label", "Search", problem = { if ('"' in it) "Leave out quotation marks." else null }, dismiss = dismiss, extra = {
        names.forEach { name -> Line(name, inset = 0.dp) { dismiss(); vm.narrowSearch(labelQuery(name)) } }
    }) { vm.narrowSearch(labelQuery(it)) }
}
