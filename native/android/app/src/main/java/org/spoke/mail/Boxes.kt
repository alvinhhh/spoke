package org.spoke.mail

import android.app.Activity
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** A top-level screen other than mail. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun Plain(title: String, messages: SnackbarHostState, modifier: Modifier = Modifier,
                               navigation: @Composable () -> Unit = {}, content: @Composable () -> Unit) {
    Scaffold(modifier, topBar = { TopAppBar(title = { Text(title, Modifier.semantics { heading() }) }) },
        bottomBar = navigation, snackbarHost = { SnackbarHost(messages) }) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
            Box(Modifier.widthIn(max = ReadingWidth)) { content() }
        }
    }
}

@Composable internal fun Drafts(vm: Mailbox) {
    LazyColumn(Modifier.fillMaxSize()) {
        if (vm.drafts.isEmpty()) item { Empty("No drafts") }
        items(vm.drafts, key = { it.id }) { draft ->
            Column(Modifier.fillMaxWidth().clickable(onClickLabel = "Edit draft") { vm.edit(draft) }.padding(horizontal = 16.dp, vertical = 12.dp)) {
                Text(draft.to.ifBlank { "No recipient" }, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(draft.subject.ifBlank { "No subject" }, style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val text = BodyParts(draft.body).message.trim()
                if (text.isNotEmpty()) Text(text.replace('\n', ' '), style = MaterialTheme.typography.bodyMedium, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
                AccountName(vm, draft.accountId, Modifier.padding(top = 4.dp))
                if (vm.conflicted(draft)) Problem("The provider has a different version of this draft.")
            }
            HorizontalDivider(Modifier.padding(horizontal = 16.dp))
        }
    }
}

@Composable internal fun OutboxList(vm: Mailbox) {
    val clock = rememberClock()
    LazyColumn(Modifier.fillMaxSize()) {
        if (vm.outbox.isEmpty()) item { Empty("Nothing waiting to send") }
        else item {
            Text("Mail leaves from this device while it is online. Android can delay it.", Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        items(vm.outbox, key = { it.draftId }) { item ->
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
                Text(item.subject.ifBlank { "No subject" }, style = MaterialTheme.typography.titleMedium)
                AccountName(vm, item.accountId)
                when (item.state) {
                    "queued" -> {
                        Text("Sends ${clock.full(item.due)}", style = MaterialTheme.typography.bodyMedium)
                        TextButton(onClick = { vm.recover(item) }) { Text("Stop and edit") }
                    }
                    "sending" -> Text("Sending now", style = MaterialTheme.typography.bodyMedium)
                    "failed" -> Problem("Not sent. The provider did not accept this message.", action = "Edit and send again") { vm.recover(item) }
                    // Sending it again could deliver it twice, so the only safe step is to look.
                    else -> Problem("Delivery not confirmed. It may have been sent. Look in Sent before writing it again.", action = "Open Sent") {
                        vm.choose(item.accountId, Folder.sent)
                    }
                }
            }
            HorizontalDivider(Modifier.padding(horizontal = 16.dp))
        }
    }
}
/** Messages that need a decision. */
internal val Mailbox.stuck get() = outbox.count { it.state == "failed" || it.state == "uncertain" }

@Composable private fun Empty(text: String) = Text(text, Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge)

@Composable private fun Toggle(title: String, checked: Boolean, detail: String? = null, change: (Boolean) -> Unit) =
    Line(title, Modifier.toggleable(checked, role = Role.Switch, onValueChange = change), detail, trailing = {
        Switch(checked, onCheckedChange = null, Modifier.padding(start = 16.dp))
    })

@Composable internal fun SettingsList(vm: Mailbox) {
    val activity = LocalActivity.current
    val settings = vm.settings
    var left by remember { mutableStateOf(false) }
    var right by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
        Section("Accounts")
        vm.accounts.forEach { AccountSettings(vm, it, activity) }
        if (!vm.sample) SignInOptions(vm, activity, first = false)
        Section("Mail list")
        Toggle("Compact rows", settings.compact, "Hides message previews") { vm.change(settings.copy(compact = it)) }
        Line("Swipe right", detail = settings.right.title) { right = true }
        Line("Swipe left", detail = settings.left.title) { left = true }
        Section("Sample mail")
        if (vm.sample) Line("Close sample mail", detail = "You are using made-up mail. Nothing is sent.") { vm.leaveSample() }
        else Line("Open sample mail", detail = "Made-up mail, kept apart from your accounts") { vm.openSample() }
    }
    val swipes = Swipe.entries.map { it to it.title }
    if (left) Choice("Swipe left", swipes, settings.left, dismiss = { left = false }) { vm.change(settings.copy(left = it)) }
    if (right) Choice("Swipe right", swipes, settings.right, dismiss = { right = false }) { vm.change(settings.copy(right = it)) }
}

@Composable private fun Section(title: String) = Heading(title, Modifier.padding(horizontal = 16.dp).padding(top = 24.dp, bottom = 4.dp))

@Composable private fun AccountSettings(vm: Mailbox, account: Account, activity: Activity?) {
    val problem = vm.sync.health[account.id]?.problem
    Column(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp)) {
        AccountName(vm, account.id)
        Text(account.email, style = MaterialTheme.typography.bodyLarge)
        if (problem != null) Problem(MailError(problem).description)
    }
    Toggle("Suggestions", account.id in vm.assisted, "Summaries and reply drafts, written on this device") { vm.allowSuggestions(account.id, it) }
    if (!account.sample) FlowRow(Modifier.padding(horizontal = 4.dp)) {
        val ready = vm.signingIn == null
        if (vm.available(account.provider)) TextButton(enabled = ready && activity != null, onClick = {
            vm.signIn(activity!!, account.provider, account)
        }) { Text("Sign in again") }
        TextButton(enabled = ready, onClick = { vm.removal = Removal(account, unsent = false) }) { Text("Remove account") }
    }
}

/** On first use the first option is the one filled button. In Settings these are ordinary actions. */
@Composable private fun SignInOptions(vm: Mailbox, activity: Activity?, first: Boolean) {
    val providers = listOf(Provider.gmail to "Google", Provider.graph to "Microsoft").filter { vm.available(it.first) }
    val pending = vm.signingIn
    Column(Modifier.fillMaxWidth().padding(horizontal = if (first) 0.dp else 4.dp)) {
        if (pending != null) HStack(Modifier.padding(start = if (first) 0.dp else 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Waiting for ${if (pending == Provider.gmail) "Google" else "Microsoft"}…", Modifier.weight(1f))
            TextButton(onClick = vm::cancelSignIn) { Text("Cancel") }
        } else providers.forEachIndexed { index, (provider, name) ->
            val go = { if (activity != null) vm.signIn(activity, provider) }
            val label = @Composable { Text("Connect a $name account") }
            if (!first) TextButton(onClick = go) { label() }
            else if (index == 0) Button(onClick = go, Modifier.fillMaxWidth()) { label() }
            else OutlinedButton(onClick = go, Modifier.fillMaxWidth()) { label() }
        }
        if (providers.isEmpty()) Text("Google and Microsoft sign-in are not set up in this build.",
            Modifier.padding(horizontal = if (first) 0.dp else 12.dp, vertical = 8.dp), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable internal fun Welcome(vm: Mailbox, messages: SnackbarHostState) {
    val activity = LocalActivity.current
    val ready = Provider.entries.any(vm::available)
    Scaffold(snackbarHost = { SnackbarHost(messages) }) { padding ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 420.dp).verticalScroll(rememberScrollState()).heightIn(min = maxHeight).padding(24.dp)) {
                Image(painterResource(R.drawable.spoke), null, Modifier.padding(top = 24.dp).size(56.dp).clip(MaterialTheme.shapes.medium))
                Text("Spoke", Modifier.padding(top = 16.dp).semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
                Text("Connect a mailbox to read, organize and send its mail. Mail is stored on this device and syncs directly with your provider.",
                    Modifier.padding(top = 8.dp, bottom = 24.dp), style = MaterialTheme.typography.bodyLarge)
                Spacer(Modifier.weight(1f))
                SignInOptions(vm, activity, first = true)
                if (ready) TextButton(onClick = vm::openSample, Modifier.fillMaxWidth()) { Text("Open sample mail") }
                else Button(onClick = vm::openSample, Modifier.fillMaxWidth()) { Text("Open sample mail") }
            }
        }
    }
}
