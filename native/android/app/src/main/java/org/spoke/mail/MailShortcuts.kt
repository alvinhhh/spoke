package org.spoke.mail

import android.content.res.Configuration
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.accessibility.AccessibilityManager
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalView

internal fun KeyEvent.isPhysicalKeyDown(): Boolean =
    action == KeyEvent.ACTION_DOWN && repeatCount == 0 && !isCanceled &&
        deviceId != KeyCharacterMap.VIRTUAL_KEYBOARD && isFromSource(InputDevice.SOURCE_KEYBOARD) &&
        flags and (KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_EDITOR_ACTION or KeyEvent.FLAG_FALLBACK) == 0

internal fun KeyEvent.isMailKey(): Boolean = isPhysicalKeyDown() && hasNoModifiers()

/** Let the focused control (including a row, button or link) handle activation first.
 * The listener belongs to the mail window only, never a popup, dialog or editor. */
@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun MailKeys(vm: Mailbox, messages: SnackbarHostState, chooseSender: () -> Unit,
                                  current: (allowFirst: Boolean) -> Row? = { null }, navigate: (Int) -> Boolean) {
    val view = LocalView.current
    if (WindowInsets.isImeVisible) return
    val visit = vm.visit
    val listing = vm.listing
    val handle by rememberUpdatedState { code: Int ->
        vm.visit === visit && vm.listing == listing && vm.mailShortcut(code, messages, chooseSender, current, navigate)
    }
    DisposableEffect(view) {
        val accessibility = view.context.getSystemService(AccessibilityManager::class.java)
        val listener = View.OnUnhandledKeyEventListener { _, event ->
            event.isMailKey() && view.hasWindowFocus() && accessibility?.isTouchExplorationEnabled != true &&
                view.findFocus()?.onCheckIsTextEditor() != true && handle(event.keyCode)
        }
        view.addOnUnhandledKeyEventListener(listener)
        onDispose { view.removeOnUnhandledKeyEventListener(listener) }
    }
}

internal fun Mailbox.newMessage(chooseSender: () -> Unit) {
    val only = filter ?: accounts.singleOrNull()?.id
    if (only == null) chooseSender() else compose(only, Mode.new)
}

internal fun Mailbox.mailShortcut(code: Int, host: SnackbarHostState, chooseSender: () -> Unit,
                                  current: (allowFirst: Boolean) -> Row?, navigate: (Int) -> Boolean): Boolean {
    if (place != Place.Mail || (searching && opened == null) || selected != null || editor != null || setup != null || labeling != null ||
        removing || removal != null || signingIn != null || senderChoice != null || savedReply != null ||
        otherReply != null || openingThreadDraft || threadDraftDialog != null || contactPreview != null) return false
    val key = opened
    when (code) {
        KeyEvent.KEYCODE_C -> newMessage(chooseSender)
        KeyEvent.KEYCODE_SLASH -> {
            if (key != null) closeThread()
            openSearch()
        }
        KeyEvent.KEYCODE_Z -> {
            val data = host.currentSnackbarData ?: return false
            val shown = (data.visuals as? NoticeVisuals)?.notice ?: return false
            if (shown !== notice || (shown !== sendUndo && shown.action != "Undo")) return false
            data.performAction()
        }
        KeyEvent.KEYCODE_J -> return navigate(1)
        KeyEvent.KEYCODE_K -> return navigate(-1)
        KeyEvent.KEYCODE_E -> {
            val target = Target.One(key ?: current(false)?.key ?: return false)
            if (draftOnlySubject != null || !canDone(target)) return false
            act(target, Mutation.archive)
        }
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_R,
        KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_F -> {
            if (key == null) {
                if (code != KeyEvent.KEYCODE_ENTER && code != KeyEvent.KEYCODE_NUMPAD_ENTER) return false
                open(current(true) ?: return false)
                return true
            }
            val owner = account(key.accountId) ?: return false
            val latest = messages.getOrNull(latestIndex(messages)) ?: return false
            if (draftOnlySubject != null || latest.folder == "drafts" ||
                latest.accountId != key.accountId || latest.threadId != key.threadId) return false
            val mode = when (code) {
                KeyEvent.KEYCODE_A -> if (latest.hasAdditionalReplyRecipients(owner)) Mode.replyAll else return false
                KeyEvent.KEYCODE_F -> Mode.forward
                else -> Mode.reply
            }
            compose(owner.id, mode)
        }
        else -> return false
    }
    return true
}

/** Compact windows remove ListPane while reading. Keep the same shortcuts there. */
@Composable internal fun ReaderShortcuts(vm: Mailbox, messages: SnackbarHostState) {
    var choosing by remember(vm) { mutableStateOf(false) }
    if (choosing) {
        Choice("Send from", vm.accounts.map { it.id to it.email }, null, dismiss = { choosing = false }) {
            vm.compose(it, Mode.new)
        }
    } else MailKeys(vm, messages, { choosing = true }) { direction ->
        val rows = vm.page?.rows.orEmpty()
        val index = rows.indexOfFirst { it.key == vm.opened }
        val next = if (index < 0) null else rows.getOrNull(index + direction)
        if (next != null) vm.open(next)
        next != null
    }
}

@Composable internal fun keyboardHelpItem(): Item? {
    if (LocalConfiguration.current.keyboard != Configuration.KEYBOARD_QWERTY) return null
    var showing by remember { mutableStateOf(false) }
    if (showing) AlertDialog(onDismissRequest = { showing = false }, title = { Text("Keyboard shortcuts") },
        text = {
            Text("J / K    Next / previous conversation\nEnter    Open conversation\nEnter or R    Reply in a conversation\n" +
                "A    Reply all\nF    Forward\nE    Done\nZ    Undo\nC    Compose\n/    Search\n\n" +
                "In a message draft\nCtrl+Shift+C    Focus Cc\nCtrl+Shift+B    Focus Bcc",
                Modifier.verticalScroll(rememberScrollState()))
        }, confirmButton = { TextButton(onClick = { showing = false }) { Text("Close") } })
    return Item("Keyboard shortcuts") { showing = true }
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
