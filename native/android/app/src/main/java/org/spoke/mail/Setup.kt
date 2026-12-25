package org.spoke.mail

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.maxLength
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.text.input.then
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Mail servers while someone edits them. */
internal class ServerForm(initial: MailServerSettings) {
    private val email = initial.email
    var provider by mutableStateOf(initial.provider); private set
    val host = TextFieldState(initial.incomingHost)
    val port = TextFieldState(initial.incomingPort.toString())
    val user = TextFieldState(initial.username)
    val smtpHost = TextFieldState(initial.smtpHost)
    val smtpPort = TextFieldState(initial.smtpPort.toString())
    val smtpUser = TextFieldState(initial.smtpUsername)
    private var chosen by mutableStateOf(initial.startTls)

    private fun TextFieldState.value() = text.trim().toString()
    private fun TextFieldState.number() = text.toString().toIntOrNull()?.takeIf { it in 1..65535 }
    private fun usual(provider: Provider) = if (provider == Provider.pop3) 995 else 993

    /** The two usual ports each stand for one kind of encryption. Any other port allows both. */
    val startTls get() = when (smtpPort.number()) { 465 -> false; 587 -> true; else -> chosen }
    fun encrypt(startTls: Boolean) {
        chosen = startTls
        if (smtpPort.number() in setOf(null, 465, 587)) smtpPort.setTextAndPlaceCursorAtEnd(if (startTls) "587" else "465")
    }
    fun choose(next: Provider) {
        if (port.number() in setOf(null, usual(provider))) port.setTextAndPlaceCursorAtEnd("${usual(next)}")
        provider = next
    }

    /** Null while something is missing. The engine checks the rest before it connects. */
    val settings: MailServerSettings? get() {
        if (listOf(host, user, smtpHost, smtpUser).any { it.text.isBlank() }) return null
        return MailServerSettings(provider, email, user.value(), host.value().lowercase(), port.number() ?: return null,
            smtpUser.value(), smtpHost.value().lowercase(), smtpPort.number() ?: return null, startTls)
    }
}

/**
 * Connects a mailbox at its mail servers, or takes a new app password for [expected].
 * It lives in memory only, because saved window state would put the app password on disk.
 */
internal class Setup(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    val expected: Account? = null, private val done: suspend (Account) -> Unit,
) {
    enum class Step { Address, Servers, Connect }
    var step by mutableStateOf(if (expected == null) Step.Address else Step.Connect); private set
    val address = TextFieldState()
    val password = TextFieldState()
    var form by mutableStateOf<ServerForm?>(null); private set
    /** Whether the servers were known, so that nobody had to type them. */
    var known by mutableStateOf(false); private set
    private var found by mutableStateOf<Pair<String, MailSettings>?>(null)
    /** Where the address leads if not to mail servers. Editing the address asks again. */
    val route get() = found?.takeIf { it.first == typed }?.second
    private val typed get() = address.text.trim().toString()
    var connecting by mutableStateOf(false); private set
    /** An error code. */
    var problem by mutableStateOf<String?>(null); private set
    private var job: Job? = null

    init {
        if (expected != null) work { form = ServerForm(engine.serverSettings(expected.id)) }
    }

    private fun work(action: suspend () -> Unit) {
        problem = null
        job = scope.launch {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.connecting().code }
        }
    }

    /** Looks up the servers for the address. This happens on the device. */
    fun find() {
        val email = typed
        work {
            val answer = try { engine.mailSettings(email) } catch (e: MailError) { throw if (e.code == "invalid") MailError("email") else e }
            val settings = answer.settings
            if (settings == null) { found = email to answer; return@work }
            form = ServerForm(settings)
            known = answer.provider != null
            step = if (known) Step.Connect else Step.Servers
        }
    }
    fun edit() { problem = null; step = Step.Servers }
    fun review() { if (form?.settings != null) { problem = null; step = Step.Connect } }

    val ready get() = form?.settings != null && (password.text.isNotBlank() || expected != null)
    /** Sends the app password to exactly the servers on screen. */
    fun connect() {
        val servers = form?.settings ?: return
        if (connecting || !ready) return
        connecting = true
        work {
            try {
                // Copying often adds a space or a line break, which is never part of an app password.
                val account = host.auth.connect(engine, servers, password.text.trim().toString().ifEmpty { null }, expected)
                done(account)
            } finally { connecting = false }
        }
    }
    fun stop() { job?.cancel() }

    /** Returns false when there is no step before this one. */
    fun back(): Boolean {
        problem = null
        when {
            connecting -> stop()
            step == Step.Servers -> step = Step.Address
            step == Step.Connect && expected == null -> step = if (known) Step.Address else Step.Servers
            else -> { stop(); return false }
        }
        return true
    }
}

/** What an engine code means while someone connects mail servers. */
internal fun Throwable.connecting() = MailError(when (code) {
    "unauthorized" -> "serverLogin"
    "denied" -> "serverDenied"
    // Without a person canceling, this means that the time ran out.
    "offline", "cancelled" -> "unreachable"
    "invalid" -> "servers"
    "unavailable" -> "unsupported"
    "wrongAccount" -> "addressTaken"
    "rateLimited" -> "tooManyLogins"
    "conflict" -> "internal"
    else -> code
})

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun SetupPage(vm: Mailbox, setup: Setup, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val scroll = key(setup.step) { rememberScrollState() }
    // A problem appears next to the button that led to it.
    LaunchedEffect(setup.problem) { if (setup.problem != null) scroll.animateScrollTo(scroll.maxValue) }
    Scaffold(modifier.imePadding(), topBar = {
        Bar(scroll.canScrollBackward) {
            TopAppBar(title = { Text(if (setup.expected == null) "Add account" else "Sign in again", Modifier.semantics { heading() }) }, navigationIcon = {
                Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = vm::back)
            })
        }
    }, bottomBar = { SetupActions(vm, setup) }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(horizontal = Edge).padding(top = 8.dp, bottom = 24.dp)) {
            val form = setup.form
            when (setup.step) {
                Setup.Step.Address -> AddressStep(vm, setup)
                Setup.Step.Servers -> if (form != null) ServersStep(form, setup.known)
                Setup.Step.Connect -> form?.settings?.let { ConnectStep(setup, it) }
            }
            setup.problem?.let { Problem(MailError(it).description, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
        }
    }
}

/** One filled button: the next step. */
@Composable private fun SetupActions(vm: Mailbox, setup: Setup) {
    val activity = LocalActivity.current
    val edge = Modifier.padding(horizontal = Edge - 12.dp)
    val editable = setup.step == Setup.Step.Connect && setup.expected == null
    ActionBar(if (editable || setup.connecting) Arrangement.SpaceBetween else Arrangement.End) {
        if (setup.connecting) {
            Text("Connecting…", Modifier.padding(horizontal = 12.dp), style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = setup::stop) { Text("Cancel") }
        } else {
            if (editable) TextButton(onClick = setup::edit) { Text("Edit servers") }
            val provider = setup.route?.provider?.takeIf(vm::available)
            when (setup.step) {
                Setup.Step.Address -> if (provider != null) MainButton("Sign in with ${provider.company}", edge, activity != null) {
                    vm.signIn(activity!!, provider, address = setup.address.text.trim().toString())
                } else MainButton("Continue", edge, setup.address.text.isNotBlank() && setup.route == null, setup::find)
                Setup.Step.Servers -> MainButton("Continue", edge, setup.form?.settings != null, setup::review)
                Setup.Step.Connect -> MainButton("Connect", edge, setup.ready, setup::connect)
            }
        }
    }
}

internal val Provider.company get() = if (this == Provider.gmail) "Google" else "Microsoft"

private fun MailSettings.explanation(available: Boolean) = when {
    provider != null -> if (available) "This address uses ${provider.company}’s own sign-in."
        else "This address needs ${provider.company}’s own sign-in, which is not set up in this build."
    restriction == "bridge" -> "This provider’s mail opens only through its own bridge app. Spoke cannot connect to it."
    restriction == "closed" -> "This provider’s mail opens only in its own apps. Spoke cannot connect to it."
    else -> "This provider needs a sign-in that Spoke does not have."
}

@Composable private fun Note(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

@Composable private fun AddressStep(vm: Mailbox, setup: Setup) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Input(setup.address, "Email address", KeyboardType.Email, Modifier.fillMaxWidth().focusRequester(focus), ImeAction.Go) { setup.find() }
    setup.route?.let { route ->
        Text(route.explanation(route.provider?.let(vm::available) == true),
            Modifier.padding(top = 16.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable private fun Input(state: TextFieldState, label: String, type: KeyboardType, modifier: Modifier = Modifier,
                              action: ImeAction = ImeAction.Next, digits: Boolean = false, perform: (() -> Unit)? = null) =
    OutlinedTextField(state, modifier, label = { Text(label) }, lineLimits = TextFieldLineLimits.SingleLine,
        inputTransformation = if (!digits) InputTransformation.maxLength(512)
            else InputTransformation.maxLength(5).then { if (asCharSequence().any { it !in '0'..'9' }) revertAllChanges() },
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = type, imeAction = action),
        onKeyboardAction = perform?.let { { _ -> it() } })

@Composable private fun ServersStep(form: ServerForm, known: Boolean) {
    var typing by remember { mutableStateOf(false) }
    var encrypting by remember { mutableStateOf(false) }
    if (!known) Note("Spoke does not know the servers for this address. Your provider lists them in its help pages.", Modifier.padding(bottom = 16.dp))
    Heading("Incoming mail")
    Line("Type", detail = form.provider.protocol, inset = 0.dp) { typing = true }
    Server(form.host, form.port, form.user, ImeAction.Next)
    Heading("Outgoing mail", Modifier.padding(top = 24.dp, bottom = 4.dp))
    Server(form.smtpHost, form.smtpPort, form.smtpUser, ImeAction.Done)
    Line("Encryption", detail = encryption(form.startTls), inset = 0.dp) { encrypting = true }
    if (typing) Choice("Type", listOf(Provider.imap, Provider.pop3).map { it to it.protocol }, form.provider,
        "IMAP keeps this device and the server in step. POP3 only downloads mail.", { typing = false }, form::choose)
    if (encrypting) Choice("Encryption", listOf(false, true).map { it to encryption(it) }, form.startTls, dismiss = { encrypting = false }, choose = form::encrypt)
}
private val Provider.protocol get() = if (this == Provider.pop3) "POP3" else "IMAP"
private fun encryption(startTls: Boolean) = if (startTls) "STARTTLS" else "TLS"

@Composable private fun Server(host: TextFieldState, port: TextFieldState, user: TextFieldState, last: ImeAction) {
    @Composable fun Port(modifier: Modifier) = Input(port, "Port", KeyboardType.Number, modifier, digits = true)
    if (LocalDensity.current.fontScale >= 1.3f) {
        Input(host, "Server", KeyboardType.Uri, Modifier.fillMaxWidth()); Port(Modifier.fillMaxWidth().padding(top = 8.dp))
    } else HStack(horizontalArrangement = Arrangement.spacedBy(12.dp)) { Input(host, "Server", KeyboardType.Uri, Modifier.weight(1f)); Port(Modifier.width(96.dp)) }
    Input(user, "User name", KeyboardType.Email, Modifier.fillMaxWidth().padding(top = 8.dp), last)
}

/** Both servers in full, then the password. Nothing has been sent to them yet. */
@Composable private fun ConnectStep(setup: Setup, servers: MailServerSettings) {
    var visible by remember { mutableStateOf(false) }
    @Composable fun Destination(title: String, host: String, how: String, user: String) {
        Heading(title, Modifier.padding(top = 16.dp))
        Line(host, detail = if (user == servers.email) how else "$how\nUser name $user", inset = 0.dp)
    }
    Text(servers.email, style = MaterialTheme.typography.titleMedium)
    Note("Check these servers. Your app password goes to them and nowhere else." +
        if (setup.expected == null) "" else " To change the servers, remove this account and add it again.")
    Destination("Incoming mail", servers.incomingHost, "${servers.provider.protocol}, port ${servers.incomingPort}, TLS", servers.username)
    Destination("Outgoing mail", servers.smtpHost, "SMTP, port ${servers.smtpPort}, ${encryption(servers.startTls)}", servers.smtpUsername)
    if (setup.expected == null) Note(if (servers.provider == Provider.pop3) "Drafts, archiving, labels and other changes stay on this device." else "Drafts stay on this device.",
        Modifier.padding(top = 8.dp))
    OutlinedSecureTextField(setup.password, Modifier.fillMaxWidth().padding(top = 16.dp), enabled = !setup.connecting, label = { Text("App password") },
        supportingText = {
            Text("Create one in your provider’s security settings. Do not use your normal password." +
                if (setup.expected == null) "" else " Leave this empty to try the saved one again.")
        }, trailingIcon = { TextButton(onClick = { visible = !visible }, Modifier.padding(end = 4.dp)) { Text(if (visible) "Hide" else "Show") } },
        textObfuscationMode = if (visible) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Done))
}
