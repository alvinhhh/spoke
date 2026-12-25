package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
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
    var problem by mutableStateOf<String?>(null)
        private set

    class Edit(val original: Snippet?) {
        var name by mutableStateOf(original?.name.orEmpty())
        var text by mutableStateOf(original?.text.orEmpty())
    }
    var edit by mutableStateOf<Edit?>(null)
        private set
    fun show(form: Edit?) {
        if (busy) return
        edit = form
        if (rows != null) problem = null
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
        problem = null
        try {
            rows = engine.snippets(accountId, command)
            if (command is SnippetCommand.Save) edit = null
        } catch (e: MailError) {
            if (command != SnippetCommand.List && e.code in setOf("conflict", "unavailable")) {
                // Refresh once, without replaying a write against the newer revision.
                try {
                    rows = engine.snippets(accountId, SnippetCommand.List)
                    problem = when {
                        command is SnippetCommand.Delete -> "This snippet changed or was deleted. Check the updated list."
                        command.original == null || stale == null -> "A snippet already has this name."
                        else -> null
                    }
                } catch (reload: MailError) {
                    rows = null
                    problem = failure(reload)
                }
            } else {
                if (command == SnippetCommand.List || e.code == "wrongAccount") rows = null
                problem = failure(e)
            }
        } finally {
            busy = false
        }
    }
}

@Composable internal fun Snippets(engine: Engine, accountId: String, modifier: Modifier, dismiss: () -> Unit, insert: (String) -> Unit) {
    key(engine, accountId) {
        val session = remember { SnippetSession(engine, accountId) }
        val scope = rememberCoroutineScope()
        fun run(command: SnippetCommand) { scope.launch { session.request(command) } }
        LaunchedEffect(session) { session.request(SnippetCommand.List) }

        val rows = session.rows
        val ready = !session.busy && rows != null
        val form = session.edit
        val stale = session.stale
        val creating = form?.original == null || stale != null
        val full = creating && rows != null && rows.size >= 100
        val title = when {
            form == null -> "Insert snippet"
            form.original == null -> "New snippet"
            else -> "Edit snippet"
        }
        fun close() {
            if (form == null) dismiss() else session.show(null)
        }

        BackHandler(onBack = ::close)
        Scaffold(modifier.imePadding()) { insets ->
            Column(Modifier.fillMaxSize().padding(insets).padding(horizontal = Edge)) {
                HStack(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = ::close, enabled = form == null || !session.busy, modifier = Flush) {
                        Text(if (form == null) "Close" else "Cancel")
                    }
                    Spacer(Modifier.weight(1f))
                    if (form == null) {
                        TextButton(onClick = { session.show(SnippetSession.Edit(null)) }, enabled = ready && !full) { Text("New snippet") }
                    } else {
                        TextButton(onClick = { run(SnippetCommand.Save(form.name, form.text, if (creating) null else form.original)) },
                            enabled = ready && !full && form.name.isNotBlank() && form.text.isNotBlank()) {
                            Text(if (stale == null) "Save" else "Save as new")
                        }
                    }
                }
                Text(title, Modifier.padding(bottom = 16.dp).semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
                if (session.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                val notice = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
                val warning = session.problem ?: if (full) "Delete a snippet to add another. Each mailbox holds 100." else stale
                if (warning != null) Problem(warning, notice, if (rows == null) "Try again" else null) { run(SnippetCommand.List) }
                if (form != null) {
                    Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextField(form.name, { form.name = it }, Modifier.fillMaxWidth(), enabled = !session.busy,
                            label = { Text("Name") }, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next), singleLine = true)
                        TextField(form.text, { form.text = it }, Modifier.fillMaxWidth(), enabled = !session.busy,
                            label = { Text("Text") }, keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences),
                            minLines = 3, maxLines = 8)
                    }
                } else if (rows != null) {
                    if (rows.isEmpty()) Text("No snippets")
                    else LazyColumn {
                        items(rows, key = { it.id }) { row ->
                            SnippetRow(row, ready, insert = { insert(row.text); dismiss() },
                                edit = { session.show(SnippetSession.Edit(row)) }, delete = { run(SnippetCommand.Delete(row)) })
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun SnippetRow(row: Snippet, enabled: Boolean, insert: () -> Unit, edit: () -> Unit, delete: () -> Unit) {
    var deleting by remember { mutableStateOf(false) }
    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).clickable(enabled, onClickLabel = "Insert snippet", role = Role.Button, onClick = insert)
            .heightIn(min = 48.dp).padding(vertical = 8.dp)) {
            Text(row.name, style = MaterialTheme.typography.titleSmall)
            Text(row.text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Action(Icons.Outlined.Edit, "Edit “${row.name}”", enabled = enabled, onClick = edit)
        Action(Icons.Outlined.Delete, "Delete “${row.name}”", enabled = enabled) { deleting = true }
    }
    if (deleting) Confirm("Delete “${row.name}”?", "This cannot be undone.", "Delete", { deleting = false }, confirm = delete)
}
