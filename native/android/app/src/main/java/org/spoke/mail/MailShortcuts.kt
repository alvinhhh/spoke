package org.spoke.mail

import android.content.res.Configuration
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.accessibility.AccessibilityManager
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

internal fun KeyEvent.isPhysicalKeyDown(): Boolean =
    action == KeyEvent.ACTION_DOWN && repeatCount == 0 && !isCanceled &&
        deviceId != KeyCharacterMap.VIRTUAL_KEYBOARD && isFromSource(InputDevice.SOURCE_KEYBOARD) &&
        flags and (KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_EDITOR_ACTION or KeyEvent.FLAG_FALLBACK) == 0

/** A second key completes navigation before any single-key action can run. */
internal class MailSequence {
    private var prefix: Long? = null
    private var cancelled = false

    // Keep the original deadline so a late E cannot file a newly opened conversation.
    fun invalidate() { cancelled = true }

    fun handle(event: KeyEvent, commands: () -> Unit, navigate: (MailCommand) -> Boolean,
               shortcut: (Int) -> Boolean): Boolean {
        if (!event.isPhysicalKeyDown()) return false
        val started = prefix
        prefix = null
        if (event.keyCode == KeyEvent.KEYCODE_K && (event.hasModifiers(KeyEvent.META_CTRL_ON) ||
                event.hasModifiers(KeyEvent.META_META_ON))) {
            commands()
            return true
        }
        if (!event.hasNoModifiers()) return false
        if (event.keyCode == KeyEvent.KEYCODE_G) {
            cancelled = false
            prefix = event.eventTime
            return true
        }
        if (started != null && event.eventTime - started in 0L..1500L) {
            val next = when (event.keyCode) {
                KeyEvent.KEYCODE_I -> MailCommand.Inbox
                KeyEvent.KEYCODE_E -> MailCommand.Archived
                KeyEvent.KEYCODE_D -> MailCommand.Drafts
                KeyEvent.KEYCODE_L -> MailCommand.Outbox
                KeyEvent.KEYCODE_A -> MailCommand.AllMail
                KeyEvent.KEYCODE_T -> MailCommand.Sent
                KeyEvent.KEYCODE_H -> MailCommand.FollowUps
                KeyEvent.KEYCODE_S -> MailCommand.Starred
                else -> return false
            }
            return cancelled || navigate(next)
        }
        return shortcut(event.keyCode)
    }
}

/** Let the focused control (including a row, button or link) handle activation first.
 * The listener belongs to the mail window only, never a popup, dialog or editor. */
@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun MailKeys(vm: Mailbox, messages: SnackbarHostState, commands: MailCommandMenu, chooseSender: () -> Unit,
                                  filingRow: () -> Row? = { null },
                                  current: (allowFirst: Boolean) -> Row? = { null }, navigate: (Int) -> Boolean) {
    val activity = LocalActivity.current as? MainActivity ?: return
    val view = LocalView.current
    if (WindowInsets.isImeVisible) return
    val visit = vm.visit
    val listing = vm.listing
    val place = vm.place
    val shown = vm.replyAnchor()
    val keys = activity.mailSequence
    val handle by rememberUpdatedState { event: KeyEvent ->
        if (commands.active) commands.consumeWhileOpening(event)
        else vm.visit === visit && vm.listing == listing && vm.place == place && vm.acceptsCommands() &&
            keys.handle(event, commands, vm::goTo) { code ->
                commands.filingShortcut(code, filingRow) || vm.mailShortcut(code, messages, chooseSender, current, navigate, shown)
            }
    }
    DisposableEffect(activity, view, vm, visit, listing, place) {
        val accessibility = view.context.getSystemService(AccessibilityManager::class.java)
        val listener: (KeyEvent) -> Boolean = { event ->
            view.hasWindowFocus() && accessibility?.isTouchExplorationEnabled != true &&
                view.findFocus()?.onCheckIsTextEditor() != true && handle(event)
        }
        activity.mailKey = listener
        onDispose {
            keys.invalidate()
            if (activity.mailKey === listener) activity.mailKey = null
        }
    }
}

internal fun Mailbox.newMessage(chooseSender: () -> Unit) {
    val only = filter ?: accounts.singleOrNull()?.id
    if (only == null) chooseSender() else compose(only)
}

/** The open conversation's flags, read as its own toolbar reads them. */
internal class ReaderFlags(val starred: Boolean, val unread: Boolean, val seen: Boolean)

private fun Mailbox.shows(key: ThreadKey) = account(key.accountId) != null && (filter == null || filter == key.accountId)

/** Null wherever the reader offers neither Star nor Mark read: while loading, on a draft, or for another account. */
internal fun Mailbox.readerFlags(): ReaderFlags? {
    val source = visit ?: return null
    val key = source.key
    if (draftOnlySubject != null || messages.isEmpty() || !shows(key) ||
        messages.any { it.accountId != key.accountId || it.threadId != key.threadId }) return null
    val row = page?.rows?.find { it.key == key }
    // The list can already count mail that the reader has not shown yet.
    val seen = !source.hasNewMessage && (row == null || row.count <= source.loadedMessageCount &&
        (row.folder == "drafts" || row.at <= (messages.lastOrNull { it.folder != "drafts" }?.at ?: Long.MIN_VALUE)))
    return ReaderFlags(row?.starred ?: messages.any { it.starred }, readerUnread(row), seen)
}

internal fun Mailbox.mailShortcut(code: Int, host: SnackbarHostState, chooseSender: () -> Unit,
                                  current: (allowFirst: Boolean) -> Row?, navigate: (Int) -> Boolean,
                                  shown: ReplyAnchor? = replyAnchor()): Boolean {
    if (!acceptsCommands()) return false
    if (place != Place.Mail && code != KeyEvent.KEYCODE_C && code != KeyEvent.KEYCODE_Z) return false
    val key = opened
    when (code) {
        KeyEvent.KEYCODE_C -> newMessage(chooseSender)
        KeyEvent.KEYCODE_SLASH -> {
            if (key != null) closeThread()
            openSearch()
        }
        KeyEvent.KEYCODE_Z -> {
            val data = visibleUndo(host) ?: return false
            data.performAction()
        }
        KeyEvent.KEYCODE_J -> return navigate(1)
        KeyEvent.KEYCODE_K -> return navigate(-1)
        KeyEvent.KEYCODE_E -> {
            val target = Target.One(key ?: current(false)?.key ?: return false)
            if (draftOnlySubject != null || !canDone(target)) return false
            act(target, Mutation.archive)
        }
        KeyEvent.KEYCODE_S, KeyEvent.KEYCODE_U -> {
            val star = code == KeyEvent.KEYCODE_S
            if (key != null) {
                val flags = readerFlags() ?: return false
                // A key shows no label. It must not mark mail read that arrived unseen.
                if (!star && flags.unread && !flags.seen) return false
                act(Target.One(key), if (star) Mutation.star(!flags.starred) else Mutation.read(flags.unread))
            } else {
                // Like a swipe, follow the row as the list shows it now, never an older copy.
                val chosen = current(false)?.key ?: return false
                val row = page?.rows?.find { it.key == chosen }?.takeIf { shows(chosen) } ?: return false
                act(Target.One(chosen), if (star) Mutation.star(!row.starred) else Mutation.read(row.unread))
            }
        }
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_R,
        KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_F -> {
            if (key == null) {
                if (code != KeyEvent.KEYCODE_ENTER && code != KeyEvent.KEYCODE_NUMPAD_ENTER) return false
                open(current(true) ?: return false)
                return true
            }
            val anchor = shown?.takeIf { it.visit === visit } ?: return false
            // Once the mail has changed, every reply key leads to the latest message, even without Reply all.
            val latest = replyTarget()?.takeIf { anchor.answers(it) }
            val mode = when (code) {
                KeyEvent.KEYCODE_A -> if (latest?.hasAdditionalReplyRecipients(anchor.owner) != false) Mode.replyAll else return false
                KeyEvent.KEYCODE_F -> Mode.forward
                else -> Mode.reply
            }
            reply(anchor, mode)
        }
        else -> return false
    }
    return true
}

/** Compact windows remove ListPane while reading. Keep the same shortcuts there. */
@Composable internal fun ReaderShortcuts(vm: Mailbox, messages: SnackbarHostState, commands: MailCommandMenu) {
    var choosing by remember(vm) { mutableStateOf(false) }
    if (choosing) {
        Choice("Send from", vm.accounts.map { it.id to it.email }, null, dismiss = { choosing = false }) {
            vm.compose(it)
        }
    } else MailKeys(vm, messages, commands, { choosing = true }) { direction ->
        val rows = vm.page?.rows.orEmpty()
        val index = rows.indexOfFirst { it.key == vm.opened }
        val next = if (index < 0) null else rows.getOrNull(index + direction)
        if (next != null) vm.open(next)
        next != null
    }
}

@Composable internal fun keyboardHelpItem(): Item? {
    if (LocalConfiguration.current.keyboard != Configuration.KEYBOARD_QWERTY) return null
    var showing by rememberSaveable { mutableStateOf(false) }
    val title = "Keyboard shortcuts"
    if (showing) KeyboardHelp(title) { showing = false }
    return Item(title) { showing = true }
}

@Composable private fun KeyboardHelp(title: String, dismiss: () -> Unit) {
    val scroll = rememberScrollState()
    val scope = rememberCoroutineScope()
    val step = with(LocalDensity.current) { 40.dp.toPx() }
    val close = remember { FocusRequester() }
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, modifier = Modifier.onPreviewKeyEvent {
        val key = it.nativeKeyEvent
        if (key.action != KeyEvent.ACTION_DOWN || !key.hasNoModifiers()) return@onPreviewKeyEvent false
        val distance = when (key.keyCode) {
            KeyEvent.KEYCODE_DPAD_UP -> -step
            KeyEvent.KEYCODE_DPAD_DOWN -> step
            KeyEvent.KEYCODE_PAGE_UP -> -scroll.viewportSize.toFloat()
            KeyEvent.KEYCODE_PAGE_DOWN -> scroll.viewportSize.toFloat()
            KeyEvent.KEYCODE_ESCAPE -> { dismiss(); return@onPreviewKeyEvent true }
            else -> return@onPreviewKeyEvent false
        }
        scope.launch { scroll.scrollBy(distance) }
        true
    }, text = {
        Column(Modifier.verticalScroll(scroll), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Shortcut("Commands", "Ctrl+K / Meta+K")
            Shortcut(MailCommand.Compose)
            Shortcut(MailCommand.Search)
            Shortcut(MailCommand.Undo)

            Heading("Mail list", Modifier.padding(top = 8.dp))
            Shortcut("Select next or previous conversation", "J / K")
            Shortcut("Open conversation", "Enter / Return")

            Heading("Conversation actions", Modifier.padding(top = 8.dp))
            Text("Select a conversation with J or K, or open it first.", style = MaterialTheme.typography.bodySmall)
            Shortcut(MailCommand.Done)
            Shortcut(MailCommand.Star, "Star or remove star")
            Shortcut(MailCommand.MarkRead, "Mark read or unread")
            Shortcut(MailCommand.Snooze)
            Shortcut(MailCommand.Move)
            Shortcut(MailCommand.Labels)

            Heading("Reading", Modifier.padding(top = 8.dp))
            Shortcut(MailCommand.Reply.title, "Enter / Return / R")
            Shortcut(MailCommand.ReplyAll)
            Shortcut(MailCommand.Forward)

            Heading("Mailboxes", Modifier.padding(top = 8.dp))
            MailCommand.entries.filter { it.shortcut.startsWith("G ") }.forEach {
                Shortcut(it.title, it.shortcut.replace("G ", "G then "))
            }

            Heading("Writing", Modifier.padding(top = 8.dp))
            Shortcut("Focus Cc", "Ctrl+Shift+C")
            Shortcut("Focus Bcc", "Ctrl+Shift+B")
        }
    }, confirmButton = {
        TextButton(onClick = dismiss, modifier = Modifier.focusRequester(close).focusProperties { canFocus = true }) { Text("Close") }
        LaunchedEffect(close) { close.requestFocus() }
    })
}

@Composable private fun Shortcut(command: MailCommand, action: String = command.title) =
    Shortcut(action, command.shortcut)

@Composable private fun Shortcut(action: String, keys: String) {
    HStack(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(action, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Text(keys, Modifier.maxShare(0.5f), color = MaterialTheme.colorScheme.primary,
            style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.End)
    }
}

/** Include the notes and section headers in the scroll position, never in the conversation order. */
internal fun adjacentMail(sections: Collection<List<Row>>, notes: Boolean, current: ThreadKey?,
                          firstVisible: ThreadKey?, direction: Int): IndexedValue<Row>? {
    var index = if (notes) 1 else 0
    var previous: IndexedValue<Row>? = null
    for (section in sections) {
        index++
        for (row in section) {
            val item = IndexedValue(index++, row)
            if (current == null && row.key == firstVisible) return item
            if (current != null && previous?.value?.key == current && direction > 0) return item
            if (row.key == current && direction < 0) return previous
            previous = item
        }
    }
    return null
}
