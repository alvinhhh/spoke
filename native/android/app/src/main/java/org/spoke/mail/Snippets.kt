package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.put

@Serializable internal data class Snippet(
    val id: String, val accountId: String, val revision: Long, val name: String, val text: String,
)

internal sealed class SnippetCommand(val original: Snippet?) {
    data object List : SnippetCommand(null)
    class Save(val name: String, val text: String, previous: Snippet? = null) : SnippetCommand(previous)
    class Delete(previous: Snippet) : SnippetCommand(previous)

    fun write(fields: JsonObjectBuilder, accountId: String): Unit = with(fields) {
        original?.let {
            if (it.accountId != accountId) throw MailError("wrongAccount")
            put("id", it.id)
            put("revision", it.revision)
        }
        when (val command = this@SnippetCommand) {
            List -> put("action", "list")
            is Delete -> put("action", "delete")
            is Save -> {
                put("action", "save")
                put("name", command.name)
                put("text", command.text)
            }
        }
    }
}

/** Only the open picker holds a copy. Keep the revision the user actually edited across reloads. */
internal class SnippetSession(private val engine: Engine, private val accountId: String) {
    var rows by mutableStateOf<List<Snippet>?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    private var failureMessage by mutableStateOf<String?>(null)
    private var rejectedName by mutableStateOf<String?>(null)
    val nameInUse get() = rejectedName != null && edit?.name == rejectedName
    val problem get() = if (nameInUse) "A snippet already has this name." else failureMessage

    class Edit(val original: Snippet?) {
        var name by mutableStateOf(original?.name.orEmpty())
        var text by mutableStateOf(original?.text.orEmpty())
    }
    var edit by mutableStateOf<Edit?>(null)
        private set
    fun show(form: Edit?) {
        if (busy) return
        edit = form
        rejectedName = null
        if (rows != null) failureMessage = null
    }

    val stale: String? get() {
        val original = edit?.original ?: return null
        val current = rows ?: return null
        val latest = current.find { it.id == original.id } ?: return "This snippet was deleted."
        return if (latest.revision != original.revision) "This snippet changed. Use a new name to keep both versions." else null
    }

    private fun failure(error: MailError) = when (error.code) {
        "wrongAccount" -> "Snippets are unavailable for this mailbox."
        "invalid" -> "Use up to 80 characters for the name and 10,000 for the text. Check for hidden characters."
        else -> error.description
    }

    suspend fun request(command: SnippetCommand) {
        if (busy) return
        busy = true
        failureMessage = null
        rejectedName = null
        try {
            rows = engine.snippets(accountId, command)
            if (command is SnippetCommand.Save) edit = null
        } catch (e: MailError) {
            if (command != SnippetCommand.List && e.code in setOf("conflict", "unavailable")) {
                // Refresh once, without replaying a write against the newer revision.
                try {
                    rows = engine.snippets(accountId, SnippetCommand.List)
                    if (command is SnippetCommand.Delete) {
                        failureMessage = "This snippet changed or was deleted. Check the updated list."
                    } else if (command is SnippetCommand.Save && (command.original == null || stale == null)) {
                        rejectedName = command.name
                    }
                } catch (reload: MailError) {
                    rows = null
                    failureMessage = failure(reload)
                }
            } else {
                if (command == SnippetCommand.List || e.code == "wrongAccount") rows = null
                failureMessage = failure(e)
            }
        } finally {
            busy = false
        }
    }
}

private fun findSnippets(rows: List<Snippet>, query: String): List<Snippet> {
    if (query.isEmpty()) return rows
    val names = mutableListOf<Snippet>()
    val bodies = mutableListOf<Snippet>()
    for (row in rows) {
        if (row.name.contains(query, ignoreCase = true)) names.add(row)
        else if (row.text.contains(query, ignoreCase = true)) bodies.add(row)
    }
    return names + bodies
}

private fun snippetIndex(rows: List<Snippet>, words: String, choice: String?): Int {
    val picked = if (choice == null) -1 else rows.indexOfFirst { it.id == choice }
    return if (picked < 0 && words.isNotEmpty() && rows.isNotEmpty()) 0 else picked
}

@Composable internal fun Snippets(engine: Engine, accountId: String, modifier: Modifier, dismiss: () -> Unit, insert: (String) -> Unit) {
    key(engine, accountId) {
        val session = remember { SnippetSession(engine, accountId) }
        val scope = rememberCoroutineScope()
        var search by remember { mutableStateOf(TextFieldValue()) }
        var explicitSelection by remember(session.rows) { mutableStateOf<String?>(null) }
        var inserted by remember { mutableStateOf(false) }
        val listState = rememberLazyListState()
        fun run(command: SnippetCommand) { scope.launch { session.request(command) } }
        LaunchedEffect(session) { session.request(SnippetCommand.List) }
        val rows = session.rows
        val query = search.text.trim()
        val matches = remember(rows, query) { findSnippets(rows.orEmpty(), query) }
        val selectedIndex = snippetIndex(matches, query, explicitSelection)
        val selected = matches.getOrNull(selectedIndex)
        var displayedQuery by remember { mutableStateOf<String?>(null) }
        LaunchedEffect(query, selectedIndex, selected?.id, session.edit) {
            if (session.edit != null || matches.isEmpty()) return@LaunchedEffect
            val layout = listState.layoutInfo
            val item = layout.visibleItemsInfo.firstOrNull { it.key == selected?.id }
            if (query != displayedQuery || item == null || item.offset < layout.viewportStartOffset ||
                item.offset + item.size > layout.viewportEndOffset) {
                listState.scrollToItem(selectedIndex.coerceAtLeast(0))
            }
            displayedQuery = query
        }
        val ready = !session.busy && rows != null
        val form = session.edit
        val stale = session.stale
        val creating = form?.original == null || stale != null
        val full = creating && rows != null && rows.size >= 100
        val canSave = form != null && ready && !full && form.name.isNotBlank() && form.text.isNotBlank()
        val warning = session.problem ?: if (full) "Delete a snippet to add another. Each mailbox holds 100." else stale
        val title = when {
            form == null -> "Insert snippet"
            form.original == null -> "New snippet"
            else -> "Edit snippet"
        }
        fun close() {
            if (form == null) dismiss() else session.show(null)
        }
        fun save() {
            if (form != null && canSave) run(SnippetCommand.Save(form.name, form.text, if (creating) null else form.original))
        }
        fun updateSearch(value: TextFieldValue) {
            search = value
            val picked = explicitSelection ?: return
            val row = session.rows?.find { it.id == picked }
            val words = value.text.trim()
            if (row == null || (!row.name.contains(words, ignoreCase = true) &&
                    !row.text.contains(words, ignoreCase = true))) explicitSelection = null
        }
        fun moveSelection(direction: Int) {
            val current = session.rows ?: return
            val words = search.text.trim()
            val found = findSnippets(current, words)
            if (found.isEmpty()) return
            val index = snippetIndex(found, words, explicitSelection)
            val next = if (index < 0) {
                if (direction > 0) 0 else found.lastIndex
            } else (index + direction).coerceIn(0, found.lastIndex)
            explicitSelection = found[next].id
        }
        fun insertRow(row: Snippet) {
            if (inserted || session.edit != null || session.busy || session.rows?.contains(row) != true) return
            inserted = true
            insert(row.text)
            dismiss()
        }
        fun insertSelection() {
            // The keyboard can commit new text and submit before the next composition.
            if (search.composition != null) return
            val current = session.rows ?: return
            val words = search.text.trim()
            if (current !== rows || session.edit != null || session.busy) return
            val found = if (words == query) matches else findSnippets(current, words)
            val index = snippetIndex(found, words, explicitSelection)
            val row = found.getOrNull(index) ?: return
            // After browsing further down, show what Search will insert first.
            // A keyboard can commit a new query and submit it in the same frame.
            if (words == query && listState.layoutInfo.visibleItemsInfo.none { it.key == row.id }) {
                scope.launch { listState.scrollToItem(index) }
                return
            }
            insertRow(row)
        }

        BackHandler(onBack = ::close)
        Scaffold(modifier.imePadding().onPreviewKeyEvent { event ->
            when {
                event.key == Key.Escape -> {
                    if (event.type == KeyEventType.KeyUp) close()
                    true
                }
                form != null && (event.isCtrlPressed || event.isMetaPressed) &&
                    (event.key == Key.Enter || event.key == Key.NumPadEnter) -> {
                    if (event.type == KeyEventType.KeyUp) save()
                    true
                }
                else -> false
            }
        }) { insets ->
            val initialFocus = remember(form) { FocusRequester() }
            LaunchedEffect(form) { initialFocus.requestFocus() }
            Column(Modifier.fillMaxSize().padding(insets).padding(horizontal = Edge)) {
                HStack(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = ::close, enabled = form == null || !session.busy,
                        modifier = if (form == null) Flush.focusRequester(initialFocus) else Flush) {
                        Text(if (form == null) "Close" else "Cancel")
                    }
                    Spacer(Modifier.weight(1f))
                    if (form == null) {
                        TextButton(onClick = { session.show(SnippetSession.Edit(null)) }, enabled = ready && !full) { Text("New snippet") }
                    } else {
                        TextButton(onClick = ::save, enabled = canSave) {
                            Text(if (stale == null) "Save" else "Save as new")
                        }
                    }
                }
                val content = if (form != null || rows == null) {
                    val scroll = rememberScrollState()
                    LaunchedEffect(warning) {
                        if (warning != null) {
                            if (session.nameInUse) initialFocus.requestFocus()
                            scroll.scrollTo(0)
                        }
                    }
                    Modifier.verticalScroll(scroll)
                } else Modifier
                Column(Modifier.weight(1f).then(content)) {
                    Text(title, Modifier.padding(bottom = 16.dp).semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
                    if (session.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                    val notice = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
                    if (warning != null) Problem(warning, notice, if (rows == null) "Try again" else null) { run(SnippetCommand.List) }
                    if (form != null) {
                        val textFocus = remember { FocusRequester() }
                        TextField(form.name, { form.name = it }, Modifier.fillMaxWidth().focusRequester(initialFocus),
                            readOnly = session.busy, isError = session.nameInUse, label = { Text("Name") }, singleLine = true,
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                            keyboardActions = KeyboardActions(onNext = { textFocus.requestFocus() }))
                        Spacer(Modifier.height(8.dp))
                        TextField(form.text, { form.text = it }, Modifier.fillMaxWidth().focusRequester(textFocus), readOnly = session.busy,
                            label = { Text("Text") }, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences),
                            minLines = 3, maxLines = 8)
                    } else if (rows != null) {
                        if (rows.size > 1 || search.text.isNotEmpty()) {
                            val searchFocus = remember { FocusRequester() }
                            var searchFocused by remember { mutableStateOf(false) }
                            var accepting by remember { mutableStateOf(false) }
                            TextField(search, ::updateSearch, Modifier.fillMaxWidth().focusRequester(searchFocus)
                                .onFocusChanged {
                                    searchFocused = it.isFocused
                                    if (!searchFocused) accepting = false
                                }
                                .onPreviewKeyEvent { event ->
                                    val unmodified = !event.isCtrlPressed && !event.isMetaPressed &&
                                        !event.isAltPressed && !event.isShiftPressed
                                    if (searchFocused && unmodified && search.composition == null &&
                                        !session.busy && (event.key == Key.DirectionDown || event.key == Key.DirectionUp)) {
                                        if (event.type == KeyEventType.KeyDown) {
                                            moveSelection(if (event.key == Key.DirectionDown) 1 else -1)
                                        }
                                        true
                                    } else if (searchFocused && unmodified &&
                                        (event.key == Key.Enter || event.key == Key.NumPadEnter)) {
                                        if (event.type == KeyEventType.KeyDown) {
                                            accepting = search.composition == null
                                            accepting
                                        } else if (event.type == KeyEventType.KeyUp && accepting) {
                                            accepting = false
                                            if (search.composition == null) insertSelection()
                                            true
                                        } else false
                                    } else false
                                },
                                label = { Text("Find a snippet") }, singleLine = true,
                                trailingIcon = if (search.text.isNotEmpty()) {
                                    {
                                        IconButton(onClick = { updateSearch(TextFieldValue()); searchFocus.requestFocus() }) {
                                            Icon(Icons.Outlined.Close, contentDescription = "Clear search")
                                        }
                                    }
                                } else null,
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                                keyboardActions = KeyboardActions(onSearch = { insertSelection() }))
                            Spacer(Modifier.height(8.dp))
                        }
                        if (rows.isEmpty()) Text("No snippets")
                        else if (matches.isEmpty()) Text("No matches.", notice)
                        else LazyColumn(state = listState) {
                            items(matches, key = { it.id }) { row ->
                                SnippetRow(row, ready, highlighted = row.id == selected?.id,
                                    insert = { insertRow(row) },
                                    edit = { session.show(SnippetSession.Edit(row)) }, delete = { run(SnippetCommand.Delete(row)) })
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun SnippetRow(
    row: Snippet, enabled: Boolean, highlighted: Boolean, insert: () -> Unit, edit: () -> Unit, delete: () -> Unit,
) {
    var deleting by remember { mutableStateOf(false) }
    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        val mark = if (highlighted) Modifier.background(MaterialTheme.colorScheme.secondaryContainer,
            MaterialTheme.shapes.small).semantics { selected = true } else Modifier
        Column(Modifier.weight(1f).then(mark)
            .clickable(enabled, onClickLabel = "Insert snippet", role = Role.Button, onClick = insert)
            .heightIn(min = 48.dp).padding(8.dp)) {
            Text(row.name, style = MaterialTheme.typography.titleSmall)
            Text(row.text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Action(Icons.Outlined.Edit, "Edit “${row.name}”", enabled = enabled, onClick = edit)
        Action(Icons.Outlined.Delete, "Delete “${row.name}”", enabled = enabled) { deleting = true }
    }
    if (deleting) Confirm("Delete “${row.name}”?", "This cannot be undone.", "Delete", { deleting = false }, confirm = delete)
}
