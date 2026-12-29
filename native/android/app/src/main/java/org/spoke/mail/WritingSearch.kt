package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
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
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** Punctuation after a word. The engine would take it for a part of the word. */
private val STOPS = Regex("""[,;.?!]+(?=\s|$)""")

/** A search in plain words. It becomes filters that a person sees and corrects before anything is searched. */
internal class SearchDescription(
    private val scope: CoroutineScope,
    private val parse: suspend (String, String) -> SearchFilters,
) {
    var words by mutableStateOf(""); private set
    var filters by mutableStateOf<SearchFilters?>(null); private set
    var problem by mutableStateOf<String?>(null); private set
    var revision by mutableLongStateOf(0L); private set
    private var owner: String? = null
    private var reader: Job? = null

    // Consent may still be pending before there is a job to cancel.
    private fun invalidate() {
        revision++
        reader?.cancel()
        reader = null
        problem = null
    }

    fun describe(text: String) {
        if (text == words || text.length > 300) return
        clear()
        words = text
    }

    fun clear() {
        invalidate()
        owner = null
        filters = null
        words = ""
    }

    fun disabled(id: String) {
        if (owner == id) clear()
    }

    fun read(accountId: String) {
        val text = words.replace(STOPS, "").trim()
        if (text.isEmpty()) return
        invalidate()
        if (accountId != owner) filters = null
        owner = accountId
        val request = revision
        reader = scope.launch {
            try {
                val result = parse(accountId, text)
                if (isActive && request == revision) filters = result
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (isActive && request == revision) {
                    filters = null
                    problem = e.writing()
                }
            }
        }
    }

    fun correct(edit: SearchFilters.() -> SearchFilters) {
        invalidate()
        filters = filters?.edit()
    }

    fun take(): String {
        val query = filters?.query.orEmpty()
        clear()
        return query
    }
}

/** Describes a search, then shows its filters for correction. Closed at first, because most searches are a word or two. */
@Composable internal fun DescribeSearch(vm: Mailbox, search: SearchDescription) {
    var open by rememberSaveable { mutableStateOf(false) }
    if (!open) { Line("Describe a search", detail = "Such as “unread from Maya with attachments”") { open = true }; return }
    val revision = search.revision
    var choosing by remember(revision) { mutableStateOf(false) }
    var asking by remember(revision) { mutableStateOf<Account?>(null) }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    LaunchedEffect(Unit) { focus.requestFocus() }
    // One mailbox has to allow suggestions. The search still covers every mailbox in view.
    val shown = vm.accounts.filter { vm.filter == null || it.id == vm.filter }
    fun read() {
        if (search.revision != revision || search.words.isBlank()) return
        focusManager.clearFocus()
        val ready = shown.find { it.id in vm.assisted }
        if (ready != null) search.read(ready.id) else if (shown.size == 1) asking = shown.single() else choosing = true
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge, vertical = 8.dp)) {
        OutlinedTextField(search.words, search::describe, Modifier.fillMaxWidth().focusRequester(focus), label = { Text("Describe a search") },
            singleLine = true, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { read() }))
        TextButton(enabled = search.words.isNotBlank(), modifier = Flush, onClick = ::read) { Text("Show filters") }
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
    asking?.let { account ->
        AllowSuggestions(vm, account, { asking = null }, current = {
            revision == search.revision && vm.account(account.id) == account && (vm.filter == null || vm.filter == account.id)
        }) { search.read(account.id) }
    }
}

@Composable internal fun FilterOption(name: String, on: Boolean, modifier: Modifier = Modifier, choose: () -> Unit) =
    FilterChip(on, choose, { Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis) }, modifier, leadingIcon = if (!on) null else { { Icon(Icons.Outlined.Check, null, Modifier.size(FilterChipDefaults.IconSize)) } })
