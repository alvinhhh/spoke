package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.maxLength
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Punctuation after a word. The engine would take it for a part of the word. */
private val STOPS = Regex("""[,;.?!]+(?=\s|$)""")

/** A search in plain words. It becomes filters that a person sees and corrects before anything is searched. */
internal class SearchDescription(private val engine: Engine, private val scope: CoroutineScope) {
    val words = TextFieldState()
    /** What the engine understood, with any corrections. Null until it has read something. */
    var filters by mutableStateOf<SearchFilters?>(null); private set
    var problem by mutableStateOf<String?>(null); private set
    private var reader: Job? = null

    /** Reads [words] with the consent that was given for this account. */
    fun read(accountId: String) {
        val text = words.text.replace(STOPS, "").trim()
        if (text.isEmpty()) return
        reader?.cancel(); problem = null
        reader = scope.launch {
            try { filters = engine.readSearch(accountId, text) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.writing() }
        }
    }
    /** An answer that is still on its way does not replace a correction. */
    fun correct(edit: SearchFilters.() -> SearchFilters) { reader?.cancel(); filters = filters?.edit() }
    /** Hands the query to the search field, which shows it from then on. */
    fun take(): String {
        val query = filters?.query.orEmpty()
        reader?.cancel(); filters = null; words.clearText()
        return query
    }
}

/** Describes a search, then shows its filters for correction. Closed at first, because most searches are a word or two. */
@Composable internal fun DescribeSearch(vm: Mailbox, search: SearchDescription) {
    var open by rememberSaveable { mutableStateOf(false) }
    if (!open) { Line("Describe a search", detail = "Such as “unread from Maya with attachments”") { open = true }; return }
    var choosing by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf<Account?>(null) }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    LaunchedEffect(Unit) { focus.requestFocus() }
    // One mailbox has to allow suggestions. The search still covers every mailbox in view.
    val shown = vm.accounts.filter { vm.filter == null || it.id == vm.filter }
    fun read() {
        if (search.words.text.isBlank()) return
        focusManager.clearFocus()
        val ready = shown.find { it.id in vm.assisted }
        if (ready != null) search.read(ready.id) else if (shown.size == 1) asking = shown.single() else choosing = true
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 8.dp)) {
        OutlinedTextField(search.words, Modifier.fillMaxWidth().focusRequester(focus), label = { Text("Describe a search") },
            lineLimits = TextFieldLineLimits.SingleLine, inputTransformation = InputTransformation.maxLength(300),
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Done), onKeyboardAction = { read() })
        TextButton(enabled = search.words.text.isNotBlank(), modifier = Flush, onClick = ::read) { Text("Show filters") }
        search.problem?.let { Problem(it) }
        search.filters?.let { filters ->
            fun submit() {
                if (search.filters?.query.isNullOrEmpty()) return
                focusManager.clearFocus()
                vm.search(search.take(), 0)
            }
            OutlinedTextField(filters.from.orEmpty(), { search.correct { copy(from = it) } }, Modifier.fillMaxWidth(), label = { Text("From") },
                singleLine = true, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next))
            OutlinedTextField(filters.text, { search.correct { copy(text = it) } }, Modifier.fillMaxWidth().padding(top = 8.dp), label = { Text("Words") },
                supportingText = { Text("Mail has to contain all of them.") }, singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions(onSearch = { submit() }))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterOption("Unread", filters.unread) { search.correct { copy(unread = !unread) } }
                FilterOption("Starred", filters.starred) { search.correct { copy(starred = !starred) } }
                FilterOption("Has files", filters.hasAttachment) { search.correct { copy(hasAttachment = !hasAttachment) } }
            }
            MainButton("Search", Modifier.padding(top = 8.dp), filters.query.isNotEmpty()) { submit() }
        }
    }
    if (choosing) Choice("Turn on suggestions for", shown.map { it to it.email }, null, dismiss = { choosing = false }) { asking = it }
    asking?.let { account -> AllowSuggestions(vm, account, { asking = null }) { search.read(account.id) } }
}

@Composable internal fun FilterOption(name: String, on: Boolean, modifier: Modifier = Modifier, choose: () -> Unit) =
    FilterChip(on, choose, { Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis) }, modifier, leadingIcon = if (!on) null else { { Icon(Icons.Outlined.Check, null, Modifier.size(FilterChipDefaults.IconSize)) } })
