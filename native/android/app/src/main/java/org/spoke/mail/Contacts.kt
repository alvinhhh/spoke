package org.spoke.mail

import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.BreakIterator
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
internal data class ContactSource(
    val visit: ThreadVisit, val owner: Account, val version: Long?, val messageId: String, val email: String,
) {
    override fun toString() = "ContactSource(<redacted>)"
}

internal fun Message.inContactHistory(gmail: Boolean) =
    folder != "drafts" && folder != "spam" && folder != "trash" &&
        !(gmail && labels.any { it.equals("DRAFT", ignoreCase = true) })

// The list and contact lookup can see a sync before the reader does. Match the store's
// newest incoming correspondent, falling back to To only for a sent-only conversation.
internal fun List<Message>.contactSource(visit: ThreadVisit, owner: Account, version: Long?): ContactSource? {
    val gmail = owner.provider == Provider.gmail
    val own = owner.addresses
    fun externalAddress(entry: String): String? {
        if (!validRecipient(entry)) return null
        val email = entry.substringAfter('<').removeSuffix(">").trim()
        if (!validAddress(email) || email.startsWith('.') || ".." in email || ".@" in email) return null
        return email.takeUnless { own.any { address -> address.equals(email, ignoreCase = true) } }
    }
    var sentOnly = true
    var outgoing: ContactSource? = null
    for (message in asReversed()) {
        if (!message.inContactHistory(gmail)) continue
        if (message.folder == "sent" || gmail && "SENT" in message.labels) {
            if (sentOnly && outgoing == null) {
                val email = message.to.asSequence().flatMap { recipients(it) }.firstNotNullOfOrNull(::externalAddress)
                if (email != null) outgoing = ContactSource(visit, owner, version, message.id, email)
            }
        } else {
            sentOnly = false
            val sender = recipients(message.from).singleOrNull() ?: continue
            val email = externalAddress(sender) ?: continue
            return ContactSource(visit, owner, version, message.id, email)
        }
    }
    return if (sentOnly) outgoing else null
}

internal class ContactPreview(contact: ContactSelection, val message: ContactMessage) {
    val source = contact.source
    // The displayed sender may keep mixed case. Reuse the address returned by the store.
    val email = contact.info.email
}

internal class ContactSelection(val source: ContactSource, val info: ContactContext) {
    val canCompose = info.email.equals(source.email, ignoreCase = true) && validAddress(info.email) && validRecipient(info.email) &&
        source.owner.addresses.none { it.equals(info.email, ignoreCase = true) }
    val recent = info.recent.filter { it.threadId.isNotBlank() && it.threadId != source.visit.key.threadId }
        .distinctBy { it.threadId }

    fun open(vm: Mailbox, message: ContactMessage) = vm.openContactPreview(this, message)

    fun done(vm: Mailbox, item: FollowUp) {
        if (source != vm.contactSource() || item !in info.followUps || item !in vm.followUps) return
        vm.changeFollowUp(source.visit.key, item)
    }
}

@Composable internal fun ContactPane(vm: Mailbox, modifier: Modifier = Modifier) {
    var opens by remember(vm, vm.filter) { mutableStateOf(false) }
    val showingOpens = opens && vm.recentOpens.enabled
    key(vm, vm.filter) {
        Column(modifier.background(MaterialTheme.colorScheme.surfaceContainerLow)
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical))
            .semantics { paneTitle = if (showingOpens) "Recent opens" else "Contact" }
            .verticalScroll(rememberScrollState()).padding(vertical = 20.dp)) {
            if (vm.recentOpens.enabled) ContactTabs(showingOpens, contact = { opens = false }) {
                opens = true; vm.recentOpens.open()
            } else Heading("Contact", Modifier.padding(horizontal = Edge).padding(bottom = 16.dp))
            if (showingOpens) RecentOpensContent(vm, vm.recentOpens) else key(vm.visit) { ContactContent(vm) }
        }
    }
}

@Composable internal fun ContactSheet(vm: Mailbox, dismiss: () -> Unit) {
    var opens by remember(vm, vm.filter) { mutableStateOf(false) }
    val showingOpens = opens && vm.recentOpens.enabled
    Sheet(dismiss) { leave ->
        Box(Modifier.fillMaxWidth().semantics { paneTitle = if (showingOpens) "Recent opens" else "Contact" }) {
            Column(Modifier.fillMaxWidth()) {
                if (vm.recentOpens.enabled) ContactTabs(showingOpens, Modifier.padding(end = 48.dp), contact = { opens = false }) {
                    opens = true; vm.recentOpens.open()
                }
                if (showingOpens) RecentOpensContent(vm, vm.recentOpens, opened = dismiss) else ContactContent(vm, leave, dismiss)
            }
            Box(Modifier.align(Alignment.TopEnd).padding(end = 8.dp)) {
                Hint("Close contact") {
                    IconButton(onClick = dismiss, modifier = Modifier.size(48.dp)) {
                        Icon(Icons.Outlined.Close, "Close contact", Modifier.size(22.dp))
                    }
                }
            }
        }
    }
}

@Composable private fun ContactTabs(opens: Boolean, modifier: Modifier = Modifier, contact: () -> Unit, activity: () -> Unit) {
    Column(modifier.fillMaxWidth().padding(bottom = 12.dp)) {
        HStack(Modifier.selectableGroup()) {
            Tab(selected = !opens, onClick = contact, modifier = Modifier.weight(1f), text = {
                Text("Contact", Modifier.semantics { heading() })
            })
            Tab(selected = opens, onClick = activity, modifier = Modifier.weight(1f), text = { Text("Opens") })
        }
        Box(Modifier.fillMaxWidth().height(2.dp)) {
            HorizontalDivider(Modifier.fillMaxWidth(0.5f).align(if (opens) Alignment.CenterEnd else Alignment.CenterStart),
                thickness = 2.dp, color = MaterialTheme.colorScheme.primary)
        }
    }
}

internal fun contactInitials(label: String): String {
    val characters = BreakIterator.getCharacterInstance()
    return label.trim().split(Regex("""\s+"""), limit = 3).take(2).filter(String::isNotEmpty).joinToString("") {
        characters.setText(it)
        it.substring(0, characters.next()).uppercase()
    }
}

@Composable private fun ColumnScope.ContactContent(vm: Mailbox, leave: (() -> Unit) -> Unit = { it() }, dismiss: (() -> Unit)? = null) {
    val source = vm.contactSource()
    val inset = Modifier.padding(horizontal = Edge)
    val header = if (dismiss == null) Modifier else Modifier.heightIn(min = 48.dp).padding(end = 40.dp)
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    if (source == null) {
        Text("No contact selected", inset.then(header), quiet, style = type.bodyMedium)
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
        loaded == null -> Box(header) { Waiting("Loading contact") }
        loaded.isFailure -> Problem("Couldn’t load contact.", inset.then(header), "Try again") { retry++ }
        contact == null -> Text("No contact in this conversation", inset.then(header), quiet, style = type.bodyMedium)
        else -> {
            val info = contact.info
            val account = vm.listAccountName(source.owner.id)
            val clock = rememberClock()
            val now = vm.minute
            Column(inset.fillMaxWidth()) {
                val name = info.name.trim().takeUnless { it.isBlank() || it.equals(info.email, ignoreCase = true) }
                HStack(header.fillMaxWidth(), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                    if (dismiss != null && LocalDensity.current.fontScale < 1.3f) {
                        val tone = LocalPalette.current.senderTint(name ?: info.email)
                        Box(Modifier.size(40.dp).background(tone.fill, CircleShape).clearAndSetSemantics {},
                            contentAlignment = Alignment.Center) {
                            Text(remember(name, info.email) { contactInitials(name ?: info.email) }, color = tone.ink,
                                style = type.titleSmall, maxLines = 1)
                        }
                    }
                    SelectionContainer(Modifier.weight(1f)) {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(name ?: info.email, Modifier.semantics { heading() },
                                style = if (dismiss == null) type.titleMedium else type.titleLarge)
                            if (name != null) Text(info.email, style = type.bodyMedium, color = quiet)
                        }
                    }
                }
                if (contact.canCompose) {
                    FilledTonalButton(onClick = { leave { vm.composeContact(contact) } },
                        modifier = Modifier.padding(top = 12.dp).semantics {
                            onClick(label = "Start a new conversation in $account", action = null)
                        }, shape = MaterialTheme.shapes.small) {
                        Icon(Icons.Outlined.Edit, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Compose from $account", Modifier.weight(1f, fill = false))
                    }
                }
                if (info.followUps.isNotEmpty()) {
                    Heading("Follow-ups", Modifier.padding(top = 20.dp, bottom = 4.dp))
                    for (item in info.followUps) {
                        val due = clock.full(item.due)
                        FlowRow(Modifier.fillMaxWidth(), itemVerticalAlignment = Alignment.CenterVertically) {
                            Text(item.deadlineLabel(now, due, inList = false), Modifier.padding(vertical = 6.dp),
                                style = type.bodyMedium, color = if (item.due <= now) MaterialTheme.colorScheme.error else quiet)
                            if (item in vm.followUps) {
                                TextButton(onClick = { leave { contact.done(vm, item) } },
                                    enabled = vm.canChangeFollowUp(source.visit.key, inList = false),
                                    modifier = Modifier.semantics { contentDescription = "Stop reminder, $due" }) {
                                    Text("Stop reminder")
                                }
                            }
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 16.dp))
                Heading("Recent conversations in $account", Modifier.padding(bottom = 4.dp))
                if (contact.recent.isEmpty()) Text("No other conversations", Modifier.padding(top = 8.dp), quiet, style = type.bodyMedium)
            }
            for (message in contact.recent) {
                ContactRow(message, account, clock, now) {
                    if (contact.open(vm, message)) dismiss?.invoke()
                }
            }
        }
    }
}

@Composable internal fun ContactRow(message: ContactMessage, account: String, clock: Clock, now: Long, open: () -> Unit) {
    val subject = message.subject.ifBlank { "No subject" }
    val interactions = remember { MutableInteractionSource() }
    val focused = interactions.collectIsFocusedAsState()
    val focusInk = MaterialTheme.colorScheme.primary
    val target = Modifier.fillMaxWidth().rowHover(interactions).drawBehind {
        if (focused.value) {
            val stroke = 2.dp.toPx()
            drawRect(focusInk, Offset(stroke / 2, stroke / 2),
                Size((size.width - stroke).coerceAtLeast(0f), (size.height - stroke).coerceAtLeast(0f)),
                style = Stroke(stroke))
        }
    }.clickable(interactionSource = interactions, indication = LocalIndication.current,
        role = Role.Button, onClickLabel = "Open conversation in $account", onClick = open)
        .clearAndSetSemantics {
            contentDescription = "$subject, ${clock.full(message.at)}"
            role = Role.Button
            if (message.unread) stateDescription = "Unread"
        }.heightIn(min = 48.dp).padding(horizontal = Edge, vertical = 8.dp)
    val type = MaterialTheme.typography
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val largeText = LocalDensity.current.fontScale >= 1.3f
    BoxWithConstraints(target) {
        if (largeText || maxWidth < 208.dp) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(subject, style = if (message.unread) type.titleSmall else type.bodyMedium)
                Text(clock.brief(message.at, now), color = quiet, style = type.bodySmall)
            }
        } else {
            HStack(Modifier.fillMaxWidth()) {
                Text(subject, Modifier.weight(1f).alignByBaseline(), maxLines = 2, overflow = TextOverflow.Ellipsis,
                    style = if (message.unread) type.titleSmall else type.bodyMedium)
                Text(clock.brief(message.at, now), Modifier.maxShare(0.4f).padding(start = 8.dp).alignByBaseline(),
                    color = quiet, style = type.bodySmall)
            }
        }
    }
}
