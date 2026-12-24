package org.spoke.mail

import android.os.Bundle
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.outlined.Email
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val shell: Shell by viewModels { Shell.Factory }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        lifecycleScope.launch { repeatOnLifecycle(Lifecycle.State.STARTED) { shell.foreground() } }
        setContent { SpokeTheme { Home(shell) } }
    }

    override fun onStop() { shell.flush(); super.onStop() }
}

@Composable internal fun Home(shell: Shell) {
    val vm = shell.mailbox
    val problem = shell.problem
    Surface(Modifier.fillMaxSize()) {
        when {
            problem != null -> Box(Modifier.safeDrawingPadding().padding(16.dp)) { Problem(problem, action = "Try again") { shell.open() } }
            vm == null -> Box(Modifier.safeDrawingPadding(), contentAlignment = Alignment.Center) { Waiting("Opening mail") }
            else -> key(vm) { Window(vm) }
        }
    }
}

/** Narrow windows show one pane and a bottom bar, wider ones a rail, and the widest keep the list beside the thread. */
@Composable private fun Window(vm: Mailbox) {
    val messages = remember { SnackbarHostState() }
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val editor = vm.editor
    val opened = vm.opened
    BackHandler(editor != null || vm.selected != null || opened != null || vm.searching || vm.tab != Tab.Mail || vm.folder != Folder.inbox) {
        when {
            editor != null -> vm.closeEditor()
            vm.tab != Tab.Mail -> vm.show(Tab.Mail)
            vm.selected != null -> vm.stopSelecting()
            opened != null -> vm.closeThread()
            vm.searching -> vm.closeSearch()
            else -> vm.choose(vm.filter, Folder.inbox)
        }
    }
    fun go(tab: Tab) { if (tab == Tab.Mail && vm.tab == tab) scope.launch { list.animateScrollToItem(0) } else vm.show(tab) }
    BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))) {
        val rail = maxWidth >= 600.dp
        val split = maxWidth >= 840.dp
        val large = maxWidth >= 1200.dp
        val navigation: @Composable () -> Unit = { if (!rail) BottomTabs(vm, ::go) }
        when {
            vm.removing -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Waiting("Removing the account") }
            vm.accounts.isEmpty() -> Welcome(vm, messages)
            editor != null -> key(editor) { Composer(vm, editor, messages) }
            else -> HStack(Modifier.fillMaxSize()) {
                if (rail) RailTabs(vm, ::go)
                val fill = Modifier.weight(1f)
                when (vm.tab) {
                    Tab.Mail -> {
                        if (split || opened == null) MailList(vm, list, messages, !rail,
                            if (split) Modifier.width(if (large) 412.dp else 360.dp) else fill, navigation)
                        if (split) VerticalDivider()
                        if (opened != null) key(opened) {
                            Conversation(vm, opened, fill, if (split) null else messages, if (split) null else vm::closeThread)
                        } else if (split) Box(fill.fillMaxHeight(), contentAlignment = Alignment.Center) {
                            Text("Select a message to read it", color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    Tab.Drafts -> Plain("Drafts", messages, fill, navigation) { Drafts(vm) }
                    Tab.Outbox -> Plain("Outbox", messages, fill, navigation) { OutboxList(vm) }
                    Tab.Settings -> Plain("Settings", messages, fill, navigation) { SettingsList(vm) }
                }
            }
        }
    }
    Notices(vm, messages)
    Questions(vm)
    GoogleConsent(vm)
}

@Composable private fun TabIcon(vm: Mailbox, tab: Tab) {
    val icon = when (tab) {
        Tab.Mail -> Icons.Outlined.Email
        Tab.Drafts -> Symbols.Draft
        Tab.Outbox -> Icons.AutoMirrored.Outlined.Send
        Tab.Settings -> Icons.Outlined.Settings
    }
    val count = if (tab == Tab.Outbox) vm.stuck else 0
    if (count == 0) Icon(icon, null) else BadgedBox(badge = {
        Badge(Modifier.semantics { contentDescription = if (count == 1) "1 message needs attention" else "$count messages need attention" }) { Text("$count") }
    }) { Icon(icon, null) }
}
@Composable private fun BottomTabs(vm: Mailbox, go: (Tab) -> Unit) = NavigationBar {
    Tab.entries.forEach { tab -> NavigationBarItem(vm.tab == tab, { go(tab) }, { TabIcon(vm, tab) }, label = { Text(tab.title, maxLines = 1) }) }
}
@Composable private fun RailTabs(vm: Mailbox, go: (Tab) -> Unit) = NavigationRail(containerColor = MaterialTheme.colorScheme.surfaceContainer,
    header = { ComposeButton(vm, Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) }) {
    Tab.entries.forEach { tab -> NavigationRailItem(vm.tab == tab, { go(tab) }, { TabIcon(vm, tab) }, label = { Text(tab.title, maxLines = 1) }) }
}

@Composable private fun Notices(vm: Mailbox, messages: SnackbarHostState) {
    val notice = vm.notice
    LaunchedEffect(notice) {
        if (notice == null) return@LaunchedEffect
        val result = messages.showSnackbar(notice.text, notice.action,
            duration = if (notice.action == null) SnackbarDuration.Short else SnackbarDuration.Long)
        if (vm.notice === notice) vm.notice = null
        if (result == SnackbarResult.ActionPerformed) notice.perform()
    }
}

@Composable private fun Questions(vm: Mailbox) {
    vm.senderChoice?.let { choice ->
        Choice("Reply from", choice.options.map { it to it }, null, "This mail reached more than one of your addresses.",
            { vm.senderChoice = null }) { vm.compose(choice.account.id, choice.mode, it) }
    }
    vm.removal?.let { removal ->
        val email = removal.account.email
        if (removal.unsent) Confirm("Delete unsent mail?", "$email has drafts or mail waiting to send. Removing the account deletes them.",
            "Delete and remove", { vm.removal = null }) { vm.remove(removal.account, discardUnsent = true) }
        else Confirm("Remove $email?", "This deletes its mail and sign-in from this device. Mail at the provider stays.",
            "Remove", { vm.removal = null }) { vm.remove(removal.account) }
    }
}

/** Google shows its own window. The answer can arrive after this screen has been recreated. */
@Composable private fun GoogleConsent(vm: Mailbox) {
    val window = rememberLauncherForActivityResult(StartIntentSenderForResult()) { vm.answer(it.data) }
    LaunchedEffect(vm.consent) {
        val request = vm.takeConsent() ?: return@LaunchedEffect
        try { window.launch(IntentSenderRequest.Builder(request).build()) } catch (_: RuntimeException) { vm.answer(null) }
    }
}
