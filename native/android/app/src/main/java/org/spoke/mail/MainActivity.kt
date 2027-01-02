package org.spoke.mail

import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts.StartIntentSenderForResult
import androidx.activity.viewModels
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    // The focused control gets first refusal. Compose only installs this handler while mail owns the window.
    internal val mailSequence = MailSequence()
    internal var mailKey: ((KeyEvent) -> Boolean)? = null

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        if (!hasFocus) mailSequence.invalidate()
        super.onWindowFocusChanged(hasFocus)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        mailKey?.invoke(event) == true || super.onKeyDown(keyCode, event)

    private var launchTap: ReminderTap? = null
    private var restoreUnavailable = false
    private val updates: AppUpdates by viewModels()
    private val shell: Shell by viewModels { Shell.factory(launchTap, restoreUnavailable) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) launchTap = ReminderTap.read(this, intent)
        else restoreUnavailable = savedInstanceState.getBoolean("reminderUnavailable")
        enableEdgeToEdge()
        lifecycleScope.launch { repeatOnLifecycle(Lifecycle.State.STARTED) { shell.foreground() } }
        lifecycleScope.launch { repeatOnLifecycle(Lifecycle.State.STARTED) { updates.foreground() } }
        setContent {
            SpokeTheme {
                CompositionLocalProvider(LocalUpdates provides updates) {
                    Home(shell)
                    if (updates.showing) UpdateDialog(updates)
                }
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        // A fresh shell can't finish a suspended lookup. Require a choice without replaying the intent.
        outState.putBoolean("reminderUnavailable", shell.requireMailChoiceOnRestore)
        super.onSaveInstanceState(outState)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        ReminderTap.read(this, intent)?.let(shell::openReminder)
    }

    override fun onResume() {
        super.onResume()
        shell.mailbox?.sync?.resume()
    }

    override fun onStop() { shell.flush(); super.onStop() }
}

@Composable internal fun Home(shell: Shell) {
    val vm = shell.mailbox
    val problem = shell.problem
    Surface(Modifier.fillMaxSize()) {
        when {
            problem != null -> Box(Modifier.safeDrawingPadding().padding(16.dp)) { Problem(problem, action = "Try again") { shell.open() } }
            shell.reminderUnavailable -> Box(Modifier.safeDrawingPadding().padding(16.dp)) {
                Problem("Follow-up unavailable", action = "Open mail") { shell.open() }
            }
            vm == null -> Box(Modifier.safeDrawingPadding(), contentAlignment = Alignment.Center) { Waiting("Opening mail") }
            else -> key(vm) { Window(vm) }
        }
    }
}

/** Keep one list and one reader call site as the window changes width. */
@Composable private fun Window(vm: Mailbox) {
    val messages = remember { SnackbarHostState() }
    val mail = rememberLazyListState()
    val held = remember(mail) { HeldPlace(mail) }
    // The editor replaces the list. Keep the position in Drafts or Outbox here until it closes.
    val boxes = key(vm.place) { rememberLazyListState() }
    val setup = vm.setup
    val editor = vm.editor
    val opened = vm.opened
    val labeling = vm.labeling
    BackHandler(vm.inside, vm::back)
    BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)),
        contentAlignment = Alignment.TopCenter) {
        val page = Modifier.widthIn(max = ReadingWidth)
        when {
            vm.removing -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Waiting("Removing the account") }
            vm.openingFirst -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Waiting("Opening mail") }
            setup != null -> key(setup) { SetupPage(vm, setup, messages, page) }
            vm.accounts.isEmpty() -> Welcome(vm, messages)
            editor != null -> key(editor) { Composer(vm, editor, messages, page) }
            vm.place == Place.Settings -> SettingsPage(vm, messages, page)
            labeling != null -> LabelsPage(vm, labeling, messages, page)
            else -> {
                val layout = mailLayout(maxWidth)
                val split = layout.list != null
                var choosingMailbox by rememberSaveable { mutableStateOf(false) }
                val choose = { choosingMailbox = true }
                val commands = mailCommandMenu(vm, messages)
                if (!split && opened != null) ReaderShortcuts(vm, messages, commands)
                HStack(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.Center) {
                    if (layout.navigation != null) {
                        MailboxSidebar(vm, layout.navigation, choose)
                        VerticalDivider()
                    }
                    if (split || opened == null) {
                        ListPane(vm, mail, boxes, held, messages, split, layout.list?.let { Modifier.width(it) } ?: page,
                            choose = if (layout.navigation == null) choose else null, commands = commands)
                    }
                    if (split) VerticalDivider()
                    if (split || opened != null) {
                        Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                            if (opened == null) {
                                Text("No message selected", color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    style = MaterialTheme.typography.bodyLarge)
                            } else key(vm.visit) {
                                CompositionLocalProvider(LocalContactPaneVisible provides (layout.contact != null)) {
                                    Conversation(vm, opened, page, messages = if (split) null else messages,
                                        back = if (split) null else vm::closeThread, commands = commands)
                                }
                            }
                        }
                    }
                    if (layout.contact != null && (opened != null || vm.recentOpens.enabled)) {
                        VerticalDivider()
                        ContactPane(vm, Modifier.width(layout.contact).fillMaxHeight())
                    }
                }
                if (choosingMailbox) Mailboxes(vm) { choosingMailbox = false }
            }
        }
    }
    Notices(vm, messages)
    Questions(vm)
    GoogleConsent(vm)
}

@Composable private fun Notices(vm: Mailbox, messages: SnackbarHostState) {
    val notice = vm.notice
    LaunchedEffect(notice) {
        if (notice == null) return@LaunchedEffect
        val sending = notice === vm.sendUndo
        val result = messages.showSnackbar(NoticeVisuals(notice, when {
            notice === vm.followUpUndo || sending -> SnackbarDuration.Indefinite
            notice.action == null -> SnackbarDuration.Short
            else -> SnackbarDuration.Long
        }, vm.mailActions, if (sending) vm::sendNoticeText else null))
        if (vm.notice !== notice) return@LaunchedEffect
        if (vm.finishSendNotice(notice, result == SnackbarResult.ActionPerformed)) return@LaunchedEffect
        if (vm.mailActions.finish(notice, result == SnackbarResult.ActionPerformed)) return@LaunchedEffect
        // A follow-up receipt is valid only while its original offer is still showing.
        if (notice !== vm.followUpUndo) vm.notice = null
        if (result == SnackbarResult.ActionPerformed) notice.perform()
        if (vm.notice === notice) vm.notice = null
    }
}

@Composable private fun ReplyDialog(
    title: String, message: String, action: String, confirm: () -> Unit, startNew: () -> Unit, cancel: () -> Unit,
) {
    AlertDialog(onDismissRequest = cancel, title = { Text(title) },
        text = { Text(message) },
        confirmButton = { TextButton(onClick = confirm) { Text(action) } },
        dismissButton = {
            FlowRow(horizontalArrangement = Arrangement.End) {
                TextButton(onClick = cancel) { Text("Cancel") }
                TextButton(onClick = startNew) { Text("New reply") }
            }
        })
}

@Composable private fun Questions(vm: Mailbox) {
    vm.senderChoice?.let { choice ->
        Choice("Send from", choice.options.map { it to it }, null, null,
            { vm.dismissSender(choice) }, choice.choose)
    }
    vm.savedReply?.let { choice ->
        ReplyDialog("Continue saved reply?", "The saved reply has different recipients. Check To, Cc and Bcc before sending.",
            "Continue draft", choice.resume, choice.startNew, choice.cancel)
    }
    vm.otherReply?.let { choice ->
        val message = when (choice.reason) {
            OtherReply.drafts -> "Another reply to this conversation is in Drafts."
            OtherReply.outbox -> "Another reply to this conversation is in Outbox."
            OtherReply.uncertain -> "A reply may already have been sent. Check Outbox first."
            OtherReply.withdrawn -> "A withdrawn reply may have been delivered. Check Drafts and Sent first."
        }
        ReplyDialog("Start another reply?", message,
            if (choice.reason.destination == Place.Drafts) "Open Drafts" else "Open Outbox",
            choice.open, choice.startNew, choice.cancel)
    }
    vm.removal?.let { removal ->
        val email = removal.account.email
        if (removal.unsent) Confirm("Delete unsent mail and changes?",
            "Drafts, waiting mail or changes in $email have not reached the provider. Removing the account deletes them.",
            "Delete and remove", { vm.removal = null }) { vm.remove(removal.account, discardUnsent = true) }
        else Confirm("Remove $email?", when (removal.account.provider) {
            Provider.pop3 -> "This deletes mail, local changes and the saved password from this device. It won’t delete server mail or revoke the app password."
            Provider.imap -> "This deletes mail and the saved password from this device. It won’t delete server mail or revoke the app password."
            Provider.gmail, Provider.graph -> "This deletes mail and sign-in data from this device. It won’t delete server mail or revoke Spoke’s access at ${removal.account.provider.company}."
        } + trackedImagesNote(vm, removal.account),
            "Remove", { vm.removal = null }) { vm.remove(removal.account) }
    }
}

/** Google shows its own window. The answer can arrive after this screen has been recreated. */
@Composable private fun GoogleConsent(vm: Mailbox) {
    val window = rememberLauncherForActivityResult(StartIntentSenderForResult()) {
        if (it.data?.hasExtra(StartIntentSenderForResult.EXTRA_SEND_INTENT_EXCEPTION) == true) vm.consentUnavailable()
        else vm.answer(it.data)
    }
    LaunchedEffect(vm.consent) {
        val request = vm.takeConsent() ?: return@LaunchedEffect
        try { window.launch(IntentSenderRequest.Builder(request).build()) } catch (_: RuntimeException) { vm.consentUnavailable() }
    }
}
