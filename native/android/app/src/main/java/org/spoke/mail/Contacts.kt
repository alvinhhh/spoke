package org.spoke.mail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable internal class ContactMessage(val threadId: String, val subject: String, val at: Long, val unread: Boolean)
@Serializable internal class ContactContext(
    val name: String, val email: String, val recent: List<ContactMessage>, val followUps: List<FollowUp>,
)

private val contactCodec = Json { ignoreUnknownKeys = true }
internal suspend fun Engine.contactContext(key: ThreadKey): ContactContext? {
    val answer = organize("contactContext", key.accountId, change = false) { put("threadId", key.threadId) }
    return withContext(Dispatchers.Default) {
        try { contactCodec.decodeFromJsonElement<ContactContext?>(answer) }
        catch (_: IllegalArgumentException) { throw MailError("internal") }
    }
}

// Thread IDs are local to a mailbox. Even a second visit to the same key retires old actions.
internal data class ContactSource(val visit: ThreadVisit, val owner: Account, val version: Long?) {
    override fun toString() = "ContactSource(<redacted>)"
}

internal fun Mailbox.contactSource(): ContactSource? {
    val source = visit ?: return null
    val owner = account(source.key.accountId) ?: return null
    if (place != Place.Mail || editor != null || setup != null || labeling != null || removing ||
        filter != null && filter != owner.id) return null
    return ContactSource(source, owner, page?.version)
}

internal class ContactSelection(val source: ContactSource, val info: ContactContext) {
    val canCompose = validAddress(info.email) && validRecipient(info.email) &&
        source.owner.addresses.none { it.equals(info.email, ignoreCase = true) }
    val recent = info.recent.filter { it.threadId.isNotBlank() && it.threadId != source.visit.key.threadId }
        .distinctBy { it.threadId }

    fun open(vm: Mailbox, message: ContactMessage) {
        if (source != vm.contactSource() || message !in recent) return
        vm.open(ThreadKey(source.owner.id, message.threadId))
    }

    fun done(vm: Mailbox, item: FollowUp) {
        if (source != vm.contactSource() || item !in info.followUps || item !in vm.followUps) return
        vm.changeFollowUp(source.visit.key, item)
    }
}

@Composable internal fun ContactPane(vm: Mailbox, modifier: Modifier = Modifier) {
    key(vm, vm.visit) {
        Column(modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical))
            .semantics { paneTitle = "Contact" }.verticalScroll(rememberScrollState()).padding(vertical = 20.dp)) {
            Heading("Contact", Modifier.padding(horizontal = Edge).padding(bottom = 16.dp))
            ContactContent(vm)
        }
    }
}

@Composable internal fun ContactSheet(vm: Mailbox, dismiss: () -> Unit) {
    Sheet(dismiss, "Contact") { leave ->
        ContactContent(vm, leave)
        TextButton(onClick = dismiss, modifier = Modifier.align(Alignment.End).padding(end = 12.dp)) { Text("Close") }
    }
}

@Composable private fun ContactContent(vm: Mailbox, leave: (() -> Unit) -> Unit = { it() }) {
    val source = vm.contactSource()
    val inset = Modifier.padding(horizontal = Edge)
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    if (source == null) {
        Text("No contact selected", inset, quiet, style = type.bodyMedium)
        return
    }
    // Replace the state holder as well as cancelling the read. A previous visit must
    // never be drawn for a frame while the next request starts.
    var retry by remember(vm, source) { mutableIntStateOf(0) }
    var result by remember(vm, source, retry) { mutableStateOf<Result<ContactSelection?>?>(null) }
    LaunchedEffect(vm, source, retry) {
        result = try { Result.success(vm.readContact(source)) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { Result.failure(e) }
    }
    val loaded = result
    val contact = loaded?.getOrNull()
    when {
        loaded == null -> Waiting("Loading contact")
        loaded.isFailure -> Problem("Couldn’t load contact.", inset, "Try again") { retry++ }
        contact == null -> Text("No contact in this conversation", inset, quiet, style = type.bodyMedium)
        else -> {
            val info = contact.info
            val clock = rememberClock()
            val now = vm.minute
            Column(inset.fillMaxWidth()) {
                val name = info.name.trim().takeUnless { it.isBlank() || it.equals(info.email, ignoreCase = true) }
                SelectionContainer {
                    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(name ?: info.email, Modifier.semantics { heading() }, style = type.titleMedium)
                        if (name != null) Text(info.email, style = type.bodyMedium, color = quiet)
                    }
                }
                if (contact.canCompose) {
                    FilledTonalButton(onClick = { leave { vm.composeContact(contact) } },
                        modifier = Modifier.padding(top = 12.dp), shape = MaterialTheme.shapes.small) {
                        Icon(Icons.Outlined.Edit, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Compose")
                    }
                }
                if (info.followUps.isNotEmpty()) {
                    Heading("Follow-ups", Modifier.padding(top = 20.dp, bottom = 4.dp))
                    for (item in info.followUps) {
                        val due = clock.full(item.due)
                        FlowRow(Modifier.fillMaxWidth(), itemVerticalAlignment = Alignment.CenterVertically) {
                            Text("${item.section(now)} · $due", Modifier.padding(vertical = 6.dp),
                                style = type.bodyMedium, color = if (item.due <= now) MaterialTheme.colorScheme.error else quiet)
                            if (item in vm.followUps) {
                                TextButton(onClick = { leave { contact.done(vm, item) } },
                                    enabled = vm.canChangeFollowUp(source.visit.key, inList = false),
                                    modifier = Modifier.semantics { contentDescription = "Mark follow-up done, $due" }) {
                                    Text("Done")
                                }
                            }
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 16.dp))
                Heading("Recent conversations", Modifier.padding(bottom = 4.dp))
                if (contact.recent.isEmpty()) Text("No other conversations", Modifier.padding(top = 8.dp), quiet, style = type.bodyMedium)
            }
            for (message in contact.recent) {
                ContactRow(message, clock, now) { leave { contact.open(vm, message) } }
            }
        }
    }
}

@Composable private fun ContactRow(message: ContactMessage, clock: Clock, now: Long, open: () -> Unit) {
    val subject = message.subject.ifBlank { "No subject" }
    HStack(Modifier.fillMaxWidth().clickable(role = Role.Button, onClickLabel = "Open conversation", onClick = open)
        .semantics {
            contentDescription = "$subject, ${clock.full(message.at)}"
            if (message.unread) stateDescription = "Unread"
        }.heightIn(min = 48.dp).padding(start = 9.dp, end = Edge, top = 8.dp, bottom = 8.dp)) {
        Box(Modifier.width(15.dp).padding(top = 7.dp)) {
            if (message.unread) Box(Modifier.size(7.dp).background(LocalPalette.current.unread, CircleShape))
        }
        Text(subject, Modifier.weight(1f).alignByBaseline(), maxLines = 2, overflow = TextOverflow.Ellipsis,
            style = if (message.unread) MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyMedium)
        Text(clock.brief(message.at, now), Modifier.maxShare(0.4f).padding(start = 8.dp).alignByBaseline(),
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
    }
}
