package org.spoke.mail

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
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

@Composable private fun RestoreInboxButton(subject: String? = null, onClick: () -> Unit) {
    val label = "Move to Inbox"
    val description = if (subject == null) label else "$label: ${subject.ifBlank { "No subject" }}"
    Hint(label) {
        // Sizing the tooltip alone leaves the clickable icon smaller than 48 dp.
        IconButton(onClick = onClick, modifier = Modifier.size(48.dp)) {
            Icon(Symbols.MoveToInbox, description, Modifier.size(22.dp))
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
    val anchor = vm.replyAnchor()

    private fun row() = vm.page?.rows?.find { it.key == key }
    private fun starredNow() = row()?.starred ?: vm.messages.any { it.starred }
    private fun unreadNow() = vm.readerUnread(row())
    private fun seenNow() = vm.readerFlags()?.seen

    /** Reopening the same conversation is a new visit, so a tap from the last one cannot reach it. */
    fun current() = visit != null && vm.visit === visit && visit.key == key && vm.account(owner.id) == owner &&
        vm.place != Place.Settings && vm.editor == null && vm.setup == null && vm.labeling == null && !vm.removing

    fun reply(mode: Mode) { if (current() && anchor != null) vm.reply(anchor, mode) }
    fun act(action: Mutation) { if (current()) vm.act(target, action) }
    fun done(): Boolean {
        if (!current() || !vm.canDone(target)) return false
        vm.act(target, Mutation.archive)
        return true
    }
    // The label named one direction. Refuse it once a refresh has changed the flag.
    fun toggleStar() { if (starredNow() == starred) act(Mutation.star(!starred)) }
    fun toggleRead() {
        // Mail that arrived after the label was drawn must not be marked read with the rest.
        if (unreadNow() != unread || unread && seen == true && seenNow() == false) return
        act(Mutation.read(unread))
    }
    fun guard(item: Item) = Item(item.text, item.enabled) { if (current()) item.action() }
}

@Composable internal fun ConversationRestore(vm: Mailbox, key: ThreadKey, current: () -> Boolean) {
    if (vm.canRestoreToInbox(key)) RestoreInboxButton {
        if (current() && vm.canRestoreToInbox(key)) vm.act(Target.One(key), Mutation.move("inbox"))
    }
}

/** Keep the text column steady while selecting in Done. Inbox rows need no trailing control. */
@Composable internal fun RestoreInboxRow(vm: Mailbox, row: Row, modifier: Modifier = Modifier) {
    Box(modifier.size(48.dp)) {
        if (vm.selected == null) RestoreInboxButton(subject = row.subject) {
            vm.rowAction(row, Mutation.move("inbox"))
        }
    }
}
