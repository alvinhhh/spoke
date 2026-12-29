package org.spoke.mail

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Email
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** Only show Reply all when it adds a visible recipient to an ordinary reply.
 * The core still resolves identity, address history and the final envelope. */
internal fun Message.hasAdditionalReplyRecipients(account: Account): Boolean {
    canReplyAll?.let { return it }
    fun String.same(other: String) = trim().equals(other.trim(), ignoreCase = true)
    fun String.own() = account.addresses.any { same(it) }
    val authored = folder == "sent" || from.own()
    val reply = if (authored) to.filterNot { it.own() }
        else replyTo.ifBlank { from }.split(',')
    // Bcc is never copied into a reply-all envelope.
    return (to + cc).any { address ->
        address.isNotBlank() && !address.own() && reply.none { address.same(it) }
    }
}

/** Two reply arrows; mirrors with the ordinary reply icon in right-to-left layouts. */
internal val ReplyAllIcon: ImageVector by lazy {
    ImageVector.Builder("Reply all", 24.dp, 24.dp, 24f, 24f, autoMirror = true)
        .addPath(PathParser().parsePathString(
            "M7,5L0,12l7,7v-3l-4,-4 4,-4zM14,5l-7,7 7,7v-4c4.5,0 7.1,1.5 10,5 -1,-5 -3.5,-9 -10,-9z"
        ).toNodes(), fill = SolidColor(Color.Black)).build()
}

@Composable private fun ThreadActionButton(restore: Boolean, modifier: Modifier = Modifier,
                                          subject: String? = null, enabled: Boolean = true, onClick: () -> Unit) {
    val label = if (restore) "Move to Inbox" else "Done"
    val description = if (subject == null) label else "$label: ${subject.ifBlank { "No subject" }}"
    Hint(label, modifier) {
        // Sizing the tooltip alone leaves the clickable icon smaller than 48 dp.
        IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(48.dp)) {
            Icon(if (restore) Icons.Outlined.Email else Icons.Outlined.Check, description, Modifier.size(22.dp))
        }
    }
}

/** The open conversation as its toolbar shows it. A late tap or an open menu can outlive what was on screen. */
internal class ReaderActions(private val vm: Mailbox, private val key: ThreadKey, private val owner: Account) {
    private val target = Target.One(key)
    private val visit = vm.visit
    val starred = starredNow()
    val unread = unreadNow()
    private val seen = seenNow()

    private fun row() = vm.page?.rows?.find { it.key == key }
    private fun starredNow() = row()?.starred ?: vm.messages.any { it.starred }
    private fun unreadNow() = vm.readerUnread(row())
    private fun seenNow() = vm.readerFlags()?.seen

    /** Reopening the same conversation is a new visit, so a tap from the last one cannot reach it. */
    fun current() = visit != null && vm.visit === visit && visit.key == key && vm.account(owner.id) == owner &&
        vm.place != Place.Settings && vm.editor == null && vm.setup == null && vm.labeling == null && !vm.removing

    fun act(action: Mutation) { if (current()) vm.act(target, action) }
    // The label named one direction. Refuse it once a refresh has changed the flag.
    fun toggleStar() { if (starredNow() == starred) act(Mutation.star(!starred)) }
    fun toggleRead() {
        // Mail that arrived after the label was drawn must not be marked read with the rest.
        if (unreadNow() != unread || unread && seen == true && seenNow() == false) return
        act(Mutation.read(unread))
    }
    fun guard(item: Item) = Item(item.text, item.enabled) { if (current()) item.action() }
}

@Composable internal fun ConversationDone(vm: Mailbox, key: ThreadKey, compact: Boolean, modifier: Modifier = Modifier,
                                          current: () -> Boolean) {
    val target = Target.One(key)
    if (vm.canDone(target)) {
        val done = {
            if (current() && vm.canDone(target)) vm.act(target, Mutation.archive)
        }
        if (compact || LocalDensity.current.fontScale >= 1.4f) {
            ThreadActionButton(restore = false, modifier = modifier, onClick = done)
        } else {
            TextButton(onClick = done, modifier = modifier.heightIn(min = 48.dp).semantics { contentDescription = "Done" },
                contentPadding = PaddingValues(horizontal = 8.dp)) {
                Icon(Icons.Outlined.Check, null, Modifier.size(18.dp))
                Spacer(Modifier.width(4.dp))
                Text("Done", maxLines = 1)
            }
        }
    } else if (vm.canRestoreToInbox(key)) ThreadActionButton(restore = true, modifier = modifier) {
        if (current() && vm.canRestoreToInbox(key)) vm.act(target, Mutation.move("inbox"))
    }
}

/** Keep the text column steady while selecting, with a separate target from opening the row. */
@Composable internal fun InboxRowDone(vm: Mailbox, row: Row, modifier: Modifier = Modifier) {
    val target = Target.One(row.key)
    val restore = vm.canRestoreToInbox(row.key)
    if (!row.isInInbox && !restore) return
    Box(modifier.size(48.dp)) {
        if (vm.selected == null) ThreadActionButton(restore, subject = row.subject, enabled = restore || vm.canDone(target)) {
            if (vm.selected == null) {
                if (restore) {
                    if (vm.canRestoreToInbox(row.key)) vm.act(target, Mutation.move("inbox"))
                } else vm.act(target, Mutation.archive)
            }
        }
    }
}
