package org.spoke.mail

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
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
import androidx.compose.material.icons.outlined.Email
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.isSensitiveData
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private fun TextFieldState.number() = text.toString().toIntOrNull()?.takeIf { it in 1..65535 }

private fun TextFieldState.serverName() = text.trim().toString().lowercase()
private fun Char.fitsServerName() = this in 'a'..'z' || this in '0'..'9' || this == '-' || this == '.'

/** Hosts where only a provider sign-in works. The engine never gives them an app password. */
private val SIGN_IN_HOSTS = listOf("gmail.com", "googlemail.com", "outlook.com", "office365.com", "microsoftonline.com", "google.com", "googleapis.com")

/** Why the engine would refuse this server, by the same rules as its validate_endpoint. Null for a blank [name]. */
internal fun serverNameIssue(name: String, protocol: String): String? {
    if (name.isEmpty()) return null
    val complete = name.length <= 253 && '.' in name && name.substringAfterLast('.').any { it in 'a'..'z' } &&
        name.all(Char::fitsServerName) && name.split('.').all { it.length in 1..63 && !it.startsWith('-') && !it.endsWith('-') }
    return when {
        !complete -> "Enter a full server name, such as ${protocol.lowercase()}.example.com."
        SIGN_IN_HOSTS.any { name == it || name.endsWith(".$it") } -> "This server requires Google or Microsoft sign-in."
        else -> null
    }
}

/** Mail servers while someone edits them. */
internal class ServerForm(initial: MailServerSettings, pop3Settings: MailServerSettings? = null) {
    val email = initial.email
    val startedWithoutServers = initial.incomingHost.isBlank() && initial.smtpHost.isBlank()
    var detailsExpanded by mutableStateOf(false)
    private class Incoming(val provider: Provider, email: String, settings: MailServerSettings?) {
        val host = TextFieldState(settings?.incomingHost.orEmpty())
        val port = TextFieldState((settings?.incomingPort ?: if (provider == Provider.pop3) 995 else 993).toString())
        val user = TextFieldState(settings?.username ?: email)
        var upgrade by mutableStateOf(settings?.incomingStartTls ?: false)
    }
    private val imap = Incoming(Provider.imap, email, initial.takeIf { it.provider == Provider.imap })
    private val pop3 = Incoming(Provider.pop3, email, initial.takeIf { it.provider == Provider.pop3 }
        ?: pop3Settings?.takeIf { it.provider == Provider.pop3 && it.email == email })
    private var incoming by mutableStateOf(if (initial.provider == Provider.pop3) pop3 else imap)
    val provider get() = incoming.provider
    val host get() = incoming.host
    val port get() = incoming.port
    val user get() = incoming.user
    fun choose(next: Provider) { incoming = if (next == Provider.pop3) pop3 else imap }

    val smtpHost = TextFieldState(initial.smtpHost)
    val smtpPort = TextFieldState(initial.smtpPort.toString())
    val smtpUser = TextFieldState(initial.smtpUsername)
    private var chosenSmtp by mutableStateOf(initial.startTls)

    private fun TextFieldState.value() = text.trim().toString()

    /** Only an explicit selection enables an upgrade, even on port 143 or 110. */
    val incomingStartTls get() = incoming.upgrade && port.number() !in setOf(993, 995)
    private val Provider.upgradePort get() = if (this == Provider.pop3) 110 else 143
    private val Provider.tlsPort get() = if (this == Provider.pop3) 995 else 993

    fun encryptIncoming(startTls: Boolean) {
        if (port.number() in setOf(null, 993, 995, provider.upgradePort)) {
            val standard = if (startTls) provider.upgradePort else provider.tlsPort
            port.setTextAndPlaceCursorAtEnd(standard.toString())
        }
        incoming.upgrade = startTls
    }

    /** The two usual SMTP ports each stand for one kind of encryption. Any other port allows both. */
    val startTls get() = when (smtpPort.number()) { 465 -> false; 587 -> true; else -> chosenSmtp }
    fun encrypt(startTls: Boolean) {
        chosenSmtp = startTls
        if (smtpPort.number() in setOf(null, 465, 587)) smtpPort.setTextAndPlaceCursorAtEnd(if (startTls) "587" else "465")
    }

    val hostIssue get() = serverNameIssue(host.serverName(), provider.protocol)
    val smtpHostIssue get() = serverNameIssue(smtpHost.serverName(), "SMTP")

    /** Null while something is missing or a server name can't work. The engine checks the rest before it connects. */
    val settings: MailServerSettings? get() {
        if (listOf(host, user, smtpHost, smtpUser).any { it.text.isBlank() }) return null
        if (hostIssue != null || smtpHostIssue != null) return null
        return MailServerSettings(provider, email, user.value(), host.serverName(), port.number() ?: return null,
            smtpUser.value(), smtpHost.serverName(), smtpPort.number() ?: return null,
            startTls = startTls, incomingStartTls = incomingStartTls)
    }
}

/**
 * Connects a mailbox at its mail servers, or takes a new app password for [expected].
 * It lives in memory only, because saved window state would put the app password on disk.
 */
internal class Setup(
    private val host: Host, private val engine: Engine, private val scope: CoroutineScope,
    val expected: Account? = null, private val onIncomplete: () -> Unit = {},
    private val done: suspend (Account) -> Unit,
) {
    enum class Step { Address, Servers, Connect }
    enum class Load { Idle, Loading, Failed }
    var load by mutableStateOf(Load.Idle); private set
    var step by mutableStateOf(if (expected == null) Step.Address else Step.Connect); private set
    val address = TextFieldState()
    var password by mutableStateOf(TextFieldState()); private set
    var outgoingPassword by mutableStateOf(TextFieldState()); private set
    var differentSmtpPassword by mutableStateOf(false); private set
    // Only the choice survives a trip back to the servers or address screen.
    private var separateForAddress: String? = null
    private var savedSeparate by mutableStateOf<Boolean?>(null)
    val canRetrySaved get() = savedSeparate == differentSmtpPassword
    var confirmation by mutableStateOf<MailServerSettings?>(null); private set
    /** What this device knows about [email]. [all] also offers the sign-in its domain does not suggest. */
    private data class Lookup(val email: String, val answer: MailSettings, val all: Boolean = false)
    /** The lookup that [form] was made from. */
    private var source by mutableStateOf<Lookup?>(null)
    private val formAddress get() = source?.email
    var form by mutableStateOf<ServerForm?>(null); private set
    /** Whether the address lookup supplied server defaults. */
    val known get() = source?.answer?.provider != null
    /** Whether the servers were typed in or edited here, not only looked up. */
    var visitedServers = false; private set
    private var found by mutableStateOf<Lookup?>(null)
    /** What to choose from for the address. Null before it is looked up. Editing the address asks again. */
    val route get() = found?.takeIf { it.email == typed }?.answer
    private val typed get() = address.text.trim().toString()

    private val signIns get() = listOf(Provider.gmail, Provider.graph).filter(host.auth::available)
    val supportedMail: String get() = buildString {
        val available = signIns
        if (Provider.gmail in available) append("Gmail, ")
        if (Provider.graph in available) append("Outlook, ")
        append("iCloud, IMAP or POP3")
    }
    /** Provider sign-ins to show for the address. The one its domain belongs to comes first. */
    val offers: List<Provider> get() {
        val lookup = found?.takeIf { it.email == typed } ?: return emptyList()
        val own = lookup.answer.provider?.takeUnless { it.standard }
        return when {
            own == null -> if (lookup.answer.settings == null) emptyList() else signIns
            own !in signIns -> emptyList()
            lookup.all -> listOf(own) + (signIns - own)
            else -> listOf(own)
        }
    }
    /** Whether [showAllOffers] has more to show. */
    val moreOffers get() = offers.size == 1 && route?.settings == null && signIns.size > 1
    fun showAllOffers() { found = found?.copy(all = true) }
    /** The address to suggest to [provider]. Null if a queued tap no longer belongs to what is shown. */
    fun addressFor(provider: Provider) = typed.takeIf { step == Step.Address && provider in offers }

    var connecting by mutableStateOf(false); private set
    private var failure by mutableStateOf<String?>(null)
    private var failedLookup by mutableStateOf<String?>(null)
    val problem get() = failure.takeIf { failedLookup == null || failedLookup == typed }
    private var job by mutableStateOf<Job?>(null)

    /** Only the picker that started this attempt can show its result. */
    fun signInProblem(provider: Provider, email: String?, code: String?): Boolean {
        if (email == null || addressFor(provider) != email) return false
        failedLookup = email
        failure = code
        return true
    }

    fun clearObsoleteLookup() {
        if (step != Step.Address) return
        if (failedLookup != null && failedLookup != typed) {
            failedLookup = null
            failure = null
        }
        if (found?.email != typed) found = null
        if (separateForAddress != typed) separateForAddress = null
    }

    init { if (expected != null) loadServers(expected) }

    fun retryLoad() {
        if (expected != null && load == Load.Failed) loadServers(expected)
    }

    private fun loadServers(account: Account) {
        load = Load.Loading
        work {
            val saved = engine.serverSettings(account.id)
            val separate = host.auth.savedSmtpMode(account.id)
            if (!current()) return@work
            form = ServerForm(saved)
            confirm(separate)
            load = if (confirmation == null) Load.Failed else Load.Idle
        }
    }

    // Each job owns one attempt, even when a retry uses the same address or account.
    private fun CoroutineScope.current() = isActive && coroutineContext[Job] === job

    private fun work(lookup: String? = null, action: suspend CoroutineScope.() -> Unit) {
        job?.cancel()
        failure = null
        val next = scope.launch(start = CoroutineStart.LAZY) {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (!current()) return@launch
                if (load == Load.Loading) load = Load.Failed
                else if (lookup == null || (step == Step.Address && lookup == typed)) {
                    failedLookup = lookup
                    failure = e.connecting().code
                }
            } finally {
                if (coroutineContext[Job] === job) job = null
            }
        }
        job = next
        next.start()
    }

    private fun discardForm() {
        clearConfirmation()
        form = null
        source = null
        visitedServers = false
    }

    /** Looks up what the address belongs to. This happens on the device. */
    fun find() {
        if (step != Step.Address || expected != null || route != null) return
        val email = typed
        found = null
        if (separateForAddress != email) separateForAddress = null
        if (formAddress != email) discardForm()
        if (visitedServers && known) {
            failure = null
            step = Step.Servers
            return
        }
        work(lookup = email) {
            if (email.isEmpty()) throw MailError(INCOMPLETE_ADDRESS)
            val answer = try { engine.mailSettings(email) } catch (e: MailError) {
                throw if (e.code == "invalid") MailError(INCOMPLETE_ADDRESS) else e
            }
            if (!current() || step != Step.Address || email != typed) return@work
            val lookup = Lookup(email, answer)
            // A custom domain can be hosted anywhere. Ask, unless mail servers are the only way in.
            if (answer.settings == null || (answer.provider == null && signIns.isNotEmpty())) found = lookup
            else openServers(lookup)
        }
    }

    /** Opens the servers for [lookup], with any earlier edits for the same address. */
    private fun openServers(lookup: Lookup) {
        val settings = lookup.answer.settings ?: return
        failure = null
        if (visitedServers && formAddress == lookup.email) { step = Step.Servers; return }
        discardForm()
        source = lookup
        form = ServerForm(settings, lookup.answer.pop3Settings)
        step = Step.Servers
        if (known) confirm()
        visitedServers = step == Step.Servers
    }

    /** Continues with IMAP or POP3 instead of a provider sign-in. */
    fun useServers() {
        if (step == Step.Address) found?.takeIf { it.email == typed }?.let(::openServers)
    }

    /** Whether an address with known servers can go to a provider sign-in instead. */
    val canChooseSignIn get() = expected == null && known && signIns.isNotEmpty()
    fun chooseSignIn() {
        val lookup = source ?: return
        if (step != Step.Connect || connecting || !canChooseSignIn || lookup.email != typed) return
        clearConfirmation()
        failure = null
        found = lookup
        step = Step.Address
    }

    /** Returns from the servers to an address that can be typed over. */
    fun editAddress() {
        if (step != Step.Servers) return
        failure = null
        found = null
        step = Step.Address
    }

    private fun clearPasswords() {
        password.setTextAndPlaceCursorAtEnd("")
        outgoingPassword.setTextAndPlaceCursorAtEnd("")
        password = TextFieldState()
        outgoingPassword = TextFieldState()
    }

    private fun clearConfirmation() {
        confirmation = null
        savedSeparate = null
        differentSmtpPassword = false
        clearPasswords()
    }

    fun useDifferentSmtpPassword(different: Boolean) {
        if (step != Step.Connect || connecting || different == differentSmtpPassword) return
        clearPasswords()
        differentSmtpPassword = different
        if (expected == null) separateForAddress = typed.takeIf { different }
        failure = null
    }

    private fun confirm(savedMode: Boolean? = null) {
        val servers = form?.settings ?: return
        if (expected == null && formAddress != typed) return
        clearConfirmation()
        savedSeparate = savedMode
        differentSmtpPassword = if (expected != null) savedMode != false else separateForAddress == typed
        confirmation = servers
        failure = null
        step = Step.Connect
    }

    fun edit() {
        if (step != Step.Connect || connecting || expected != null) return
        clearConfirmation()
        failure = null
        visitedServers = true
        form?.detailsExpanded = true
        step = Step.Servers
    }
    fun review() { if (step == Step.Servers) confirm() }

    private fun confirmed(field: TextFieldState, outgoingField: TextFieldState): MailServerSettings? {
        if (step != Step.Connect || field !== password || outgoingField !== outgoingPassword) return null
        val servers = confirmation ?: return null
        if ((expected == null && formAddress != typed) || servers != form?.settings) {
            clearConfirmation()
            return null
        }
        if (field.text.isEmpty() && outgoingField.text.isEmpty()) return servers.takeIf { canRetrySaved }
        if (field.text.isBlank()) return null
        if (differentSmtpPassword) {
            if (outgoingField.text.isBlank()) return null
        } else if (outgoingField.text.isNotEmpty()) return null
        return servers
    }

    val ready get() = !connecting && confirmed(password, outgoingPassword) != null
    /** A queued tap must still belong to the confirmation that displayed these servers. */
    fun connect(field: TextFieldState = password, outgoingField: TextFieldState = outgoingPassword) {
        if (connecting) return
        val servers = confirmed(field, outgoingField) ?: return
        val submitted = field.text
        val submittedOutgoing = outgoingField.text
        connecting = true
        work {
            try {
                if (confirmed(field, outgoingField) != servers) return@work
                // A late keyboard edit must not turn a replacement into a saved-password retry.
                if (!submitted.contentEquals(field.text) || !submittedOutgoing.contentEquals(outgoingField.text)) return@work
                // Copying often adds a space or a line break, which is never part of an app password.
                val incoming = submitted.trim().toString().ifEmpty { null }
                val account = host.auth.connect(engine, servers, incoming, expected,
                    outgoingPassword = if (differentSmtpPassword && incoming != null) submittedOutgoing.trim().toString() else null,
                    retrySeparate = savedSeparate, onIncomplete = onIncomplete)
                if (!current()) return@work
                clearConfirmation()
                // The account is saved. Cancel belongs to the server check, not the inbox reload.
                job = null
                connecting = false
                done(account)
            } finally { if (coroutineContext[Job] == job) connecting = false }
        }
    }
    val cancelConnection: () -> Unit get() {
        val attempt = job
        return { if (attempt != null && attempt === job && connecting) stop() }
    }

    fun stop() {
        val previous = job
        job = null
        previous?.cancel()
        load = Load.Idle
        connecting = false
        clearPasswords()
    }

    val incompleteAddress get() = step == Step.Address && problem == INCOMPLETE_ADDRESS

    /** Returns false when there is no step before this one. */
    fun back(): Boolean {
        failure = null
        val cancelling = connecting
        stop()
        if (cancelling) return true
        if (step == Step.Connect) {
            clearConfirmation()
            if (expected != null) return false
            if (visitedServers) { step = Step.Servers; return true }
            discardForm()
        } else if (step == Step.Address) {
            // Leave the choices first. The address stays.
            if (route == null) return false
            found = null
        }
        step = Step.Address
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

/** Waits for what was just added to be laid out, because it moves the end. */
private suspend fun ScrollState.toEnd() {
    withFrameNanos {}
    animateScrollTo(maxValue)
}

private val SetupWidth = 420.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun SetupPage(vm: Mailbox, setup: Setup, messages: SnackbarHostState, modifier: Modifier = Modifier) {
    val scroll = key(setup.step) { rememberScrollState() }
    val pane = when (setup.step) {
        Setup.Step.Address -> "Email address"
        Setup.Step.Servers -> "Mail servers"
        Setup.Step.Connect -> "Confirm mail servers"
    }
    RevealSetup(setup, scroll)
    BoxWithConstraints(modifier.widthIn(max = SetupWidth).imePadding().semantics { paneTitle = pane }) {
        // A wrapped action bar and the keyboard can otherwise leave no room for the focused field.
        val scrollActions = maxHeight < 320.dp
        val title = when {
            setup.expected != null -> "Sign in again"
            setup.step == Setup.Step.Servers -> "Mail servers"
            setup.step == Setup.Step.Connect -> "Connect account"
            else -> "Add account"
        }
        val barHeight = if (scrollActions && LocalDensity.current.fontScale < 1.3f) 48.dp else TopAppBarDefaults.TopAppBarExpandedHeight
        Scaffold(topBar = {
            Bar(scroll.canScrollBackward) {
                TopAppBar(title = { Text(title, Modifier.semantics { heading() }) }, navigationIcon = {
                    Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = vm::back)
                }, expandedHeight = barHeight)
            }
        }, bottomBar = { if (!scrollActions && setup.step != Setup.Step.Address) SetupActions(setup) }, snackbarHost = { SnackbarHost(messages) }) { padding ->
            Column(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).verticalScroll(scroll)) {
                SetupFields(vm, setup, scroll)
                if (scrollActions && setup.step != Setup.Step.Address) SetupActions(setup)
            }
        }
    }
}

@Composable private fun SetupFields(vm: Mailbox, setup: Setup, scroll: ScrollState) {
    val inset = if (LocalDensity.current.fontScale >= 1.3f) 16.dp else Edge
    Column(Modifier.fillMaxWidth().padding(horizontal = inset).padding(top = 8.dp, bottom = 24.dp)) {
        val form = setup.form
        when (setup.step) {
            Setup.Step.Address -> AddressEntry(vm, setup)
            Setup.Step.Servers -> if (form != null) ServersStep(form, setup.known, setup::editAddress, setup::review)
            Setup.Step.Connect -> when (setup.load) {
                Setup.Load.Loading -> Busy("Loading server settings…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                Setup.Load.Failed -> Problem("Couldn’t load saved server settings.", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                Setup.Load.Idle -> setup.confirmation?.let { ConnectStep(setup, it, scroll) }
            }
        }
        if (setup.step != Setup.Step.Address) SetupProblem(setup)
    }
}

@Composable private fun SetupProblem(setup: Setup) {
    setup.problem?.takeUnless { setup.incompleteAddress }?.let {
        SignInProblem(it)
    }
}

@Composable internal fun SignInProblem(code: String, modifier: Modifier = Modifier) {
    val activity = LocalActivity.current
    var unavailable by remember(code) { mutableStateOf(false) }
    val action = if (code == "googleAccount" && activity != null && !unavailable) "Add Google account" else null
    val text = if (unavailable) "Add a Google account in Android Settings, then try again." else MailError(code).description
    Problem(text, modifier.semantics { liveRegion = LiveRegionMode.Polite }, action) {
        try {
            activity?.startActivity(android.content.Intent(android.provider.Settings.ACTION_ADD_ACCOUNT)
                .putExtra(android.provider.Settings.EXTRA_ACCOUNT_TYPES, arrayOf("com.google")))
        } catch (_: android.content.ActivityNotFoundException) {
            unavailable = true
        } catch (_: SecurityException) {
            unavailable = true
        }
    }
}

/** Brings into view what the last action led to. */
@Composable internal fun RevealSetup(setup: Setup, scroll: ScrollState) {
    val keyboard = LocalSoftwareKeyboardController.current
    // A problem appears next to the button that led to it. The address step shows its own field instead.
    LaunchedEffect(setup.problem) { if (setup.problem != null && !setup.incompleteAddress) scroll.toEnd() }
    // The choices come with an explanation and their own buttons, which a keyboard would hide.
    LaunchedEffect(setup.route, setup.moreOffers) {
        if (setup.route == null) return@LaunchedEffect
        keyboard?.hide()
        scroll.toEnd()
    }
}

/** The address, then what it leads to. The first screen and Add account both start here. */
@Composable internal fun AddressEntry(vm: Mailbox, setup: Setup) = Column(Modifier.fillMaxWidth()) {
    val pending = vm.signingIn
    if (pending != null) {
        Text(setup.address.text.trim().toString(), style = MaterialTheme.typography.titleMedium)
        SignInProgress(vm, pending, inset = 0.dp)
        Note(MAIL_ACCESS)
    } else {
        // The sample never connects to a mailbox.
        val find: () -> Unit = { if (!vm.sample) setup.find() }
        AddressStep(setup, find)
        SetupProblem(setup)
        AddressAction(vm, setup, find)
    }
}

private const val INCOMPLETE_ADDRESS = "email"

/** Something that is under way, beside the words that say what. */
@Composable private fun Busy(text: String, modifier: Modifier = Modifier, color: Color = Color.Unspecified) =
    Row(modifier, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        CircularProgressIndicator(Modifier.size(20.dp).clearAndSetSemantics {}, strokeWidth = 2.dp)
        Text(text, Modifier.semantics { liveRegion = LiveRegionMode.Polite }, color, style = MaterialTheme.typography.bodyMedium)
    }

@Composable private fun AddressAction(vm: Mailbox, setup: Setup, find: () -> Unit) {
    val activity = LocalActivity.current
    val route = setup.route
    val below = Modifier.fillMaxWidth().padding(top = 16.dp)
    if (route == null) {
        SetupButton("Continue", below, setup.address.text.isNotBlank() && !setup.incompleteAddress, find)
        return
    }
    val offers = setup.offers
    if (offers.isEmpty()) return
    // Keep the provider marks and labels aligned when any of the choices wraps.
    Column(below.height(IntrinsicSize.Max), Arrangement.spacedBy(12.dp)) {
        offers.forEach { provider ->
            ProviderButton(provider, activity != null, Modifier.weight(1f)) {
                setup.addressFor(provider)?.let { vm.signIn(activity!!, provider, address = it) }
            }
        }
        if (route.settings != null) ConnectionButton("Use IMAP or POP3", Modifier.weight(1f),
            icon = { Icon(Icons.Outlined.Email, null, Modifier.size(20.dp)) }, onClick = setup::useServers)
    }
    if (setup.moreOffers) OtherSignIns(onClick = setup::showAllOffers)
}

@Composable private fun OtherSignIns(enabled: Boolean = true, onClick: () -> Unit) {
    TextButton(onClick, Modifier.fillMaxWidth().padding(top = 4.dp), enabled) {
        Text("Other sign-in options", textAlign = TextAlign.Center)
    }
}

@Composable private fun SetupButton(label: String, modifier: Modifier, enabled: Boolean, onClick: () -> Unit) {
    Button(onClick, modifier.heightIn(min = 50.dp), enabled, shape = MaterialTheme.shapes.medium,
        colors = ButtonDefaults.buttonColors(MaterialTheme.colorScheme.secondary, MaterialTheme.colorScheme.onSecondary)) {
        Text(label, style = MaterialTheme.typography.titleMedium)
    }
}

@Composable private fun SetupActions(setup: Setup) {
    if (setup.load == Setup.Load.Loading) return
    val primary = Modifier.fillMaxWidth().padding(horizontal = Edge - 12.dp)
    ActionBar(if (setup.connecting) Arrangement.SpaceBetween else Arrangement.End) {
        if (setup.load == Setup.Load.Failed) {
            SetupButton("Try again", primary, true, setup::retryLoad)
        } else if (setup.connecting) {
            Busy("Connecting…", Modifier.padding(horizontal = 12.dp))
            TextButton(onClick = setup.cancelConnection) { Text("Cancel") }
        } else {
            when (setup.step) {
                Setup.Step.Address -> Unit
                Setup.Step.Servers -> SetupButton("Continue", primary, setup.form?.settings != null, setup::review)
                Setup.Step.Connect -> {
                    val field = setup.password
                    val outgoingField = setup.outgoingPassword
                    SetupButton("Connect", primary, setup.ready) { setup.connect(field, outgoingField) }
                }
            }
        }
    }
}

internal val Provider.company get() = if (this == Provider.gmail) "Google" else "Microsoft"

private fun MailSettings.unavailableReason() = when {
    provider != null -> "This address requires ${provider.company} sign-in, which is unavailable."
    restriction == "bridge" -> "This provider requires a desktop bridge."
    restriction == "closed" -> "This provider only supports its own apps."
    else -> "Spoke doesn’t support this sign-in method."
}

@Composable private fun Note(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

@Composable private fun AddressStep(setup: Setup, find: () -> Unit) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(setup) {
        // Returning to the choices must not cover them with a keyboard.
        if (setup.route == null) focus.requestFocus()
        snapshotFlow { setup.address.text.toString() }.collect { setup.clearObsoleteLookup() }
    }
    val view = remember { BringIntoViewRequester() }
    val refused = setup.incompleteAddress
    LaunchedEffect(refused) {
        if (!refused) return@LaunchedEffect
        focus.requestFocus()
        // Let the field grow by its message first, so that both come into view.
        withFrameNanos {}
        view.bringIntoView()
    }
    Input(setup.address, "Email address", KeyboardType.Email,
        Modifier.fillMaxWidth().bringIntoViewRequester(view).focusRequester(focus), ImeAction.Go,
        refused = if (refused) MailError(INCOMPLETE_ADDRESS).description else null, perform = find)
    setup.route?.let { route ->
        val explanation = Modifier.padding(top = 16.dp).semantics { liveRegion = LiveRegionMode.Polite }
        if (setup.offers.isNotEmpty()) Note(MAIL_ACCESS, explanation)
        else {
            Text(route.unavailableReason(), explanation, style = MaterialTheme.typography.bodyLarge)
            TextButton({
                if (setup.route == route && setup.back()) {
                    focus.requestFocus()
                    keyboard?.show()
                }
            }, Modifier.fillMaxWidth().padding(top = 4.dp)) { Text("Edit address") }
        }
    }
}

/** [refused] says why the last attempt did not accept this field. */
@Composable private fun Input(state: TextFieldState, label: String, type: KeyboardType, modifier: Modifier = Modifier,
                              action: ImeAction = ImeAction.Next, digits: Boolean = false, hint: String? = null, example: String? = null, refused: String? = null,
                              perform: (() -> Unit)? = null) {
    val issue = refused ?: if (digits && state.number() == null) "Enter a port from 1 to 65535." else null
    val support = issue ?: hint
    OutlinedTextField(state, modifier.semantics { if (issue != null) error(issue) },
        shape = MaterialTheme.shapes.medium,
        label = { Text(label) }, lineLimits = TextFieldLineLimits.SingleLine, isError = issue != null,
        placeholder = if (example == null) null else { { Text(example) } },
        supportingText = if (support == null) null else { { Text(support, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) } },
        inputTransformation = if (!digits) InputTransformation.maxLength(512)
            else InputTransformation.maxLength(5).then { if (asCharSequence().any { it !in '0'..'9' }) revertAllChanges() },
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = type, imeAction = action),
        onKeyboardAction = perform?.let { { _ -> it() } })
}

private class ServerFocus {
    val host = FocusRequester()
    val port = FocusRequester()
    val user = FocusRequester()
    /** The server name that was refused last. Typing takes the refusal back. */
    var refused by mutableStateOf<String?>(null); private set
    fun correct(server: TextFieldState) {
        refused = server.text.toString()
        host.requestFocus()
    }
}

@Composable private fun ServersStep(form: ServerForm, known: Boolean, editAddress: () -> Unit, review: () -> Unit) {
    var typing by remember { mutableStateOf(false) }
    val expanded = form.detailsExpanded
    val incoming = remember { ServerFocus() }
    val outgoing = remember { ServerFocus() }
    fun invalidDetail() = when {
        form.port.number() == null -> incoming.port
        form.user.text.isBlank() -> incoming.user
        form.smtpPort.number() == null -> outgoing.port
        form.smtpUser.text.isBlank() -> outgoing.user
        else -> null
    }
    LaunchedEffect(form) {
        if (!expanded && form.host.text.isBlank()) incoming.host.requestFocus()
    }
    // Each protocol has its own fields, so a switch takes away the one that had the focus.
    var shown by remember(form) { mutableStateOf(form.provider) }
    LaunchedEffect(form.provider) {
        if (form.provider == shown) return@LaunchedEffect
        shown = form.provider
        // Let the new field and the closing dialog settle first.
        withFrameNanos {}
        incoming.host.requestFocus()
    }
    // A collapsed field has no focus target until the expanded form is composed.
    var pendingFocus by remember(form, form.provider) { mutableStateOf<FocusRequester?>(null) }
    pendingFocus?.let { target ->
        LaunchedEffect(target) {
            target.requestFocus()
            pendingFocus = null
        }
    }
    Line(form.email, inset = 0.dp, trailing = {
        Text("Edit", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
    }, onClick = editAddress)
    Line("Incoming protocol", detail = form.provider.protocol, inset = 0.dp, trailing = {
        Icon(Icons.Outlined.KeyboardArrowDown, null)
    }) { typing = true }
    Line("Ports and security", Modifier.semantics {
        role = Role.Button
        stateDescription = if (expanded) "Expanded" else "Collapsed"
    }, detail = if (expanded) null else form.portSummary(), inset = 0.dp, trailing = {
        Icon(if (expanded) Icons.Outlined.KeyboardArrowUp else Icons.Outlined.KeyboardArrowDown, null)
    }) { form.detailsExpanded = !expanded }
    if (!known && form.startedWithoutServers) {
        Note("Ask your email provider for the server names, ports, and encryption settings.", Modifier.padding(bottom = 8.dp))
    }
    if (!expanded && invalidDetail() != null) {
        Note("Open Ports and security to check ports and user names.", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    }
    if (expanded) Heading("Incoming mail", Modifier.padding(top = 8.dp, bottom = 4.dp))
    val showHints = known || form.provider == Provider.pop3 || form.host.text.isNotBlank() || form.smtpHost.text.isNotBlank()
    key(form.provider) {
        Server("Incoming", form.host, form.hostIssue, form.port, form.user, form.provider.protocol, showHints, expanded, incoming) {
            outgoing.host.requestFocus()
        }
    }
    if (expanded) {
        EncryptionChoice("Incoming encryption", form.incomingStartTls, form.provider, form::encryptIncoming)
        Heading("Outgoing mail", Modifier.padding(top = 24.dp, bottom = 4.dp))
    } else Spacer(Modifier.height(12.dp))
    Server("Outgoing", form.smtpHost, form.smtpHostIssue, form.smtpPort, form.smtpUser, "SMTP", showHints, expanded, outgoing) {
        val detail = invalidDetail()
        when {
            form.host.text.isBlank() -> incoming.host.requestFocus()
            form.hostIssue != null -> incoming.correct(form.host)
            form.smtpHost.text.isBlank() -> outgoing.host.requestFocus()
            form.smtpHostIssue != null -> outgoing.correct(form.smtpHost)
            detail != null -> {
                form.detailsExpanded = true
                pendingFocus = detail
            }
            else -> review()
        }
    }
    if (expanded) EncryptionChoice("Outgoing encryption", form.startTls, choose = form::encrypt)
    if (typing) Choice("Incoming protocol", listOf(Provider.imap, Provider.pop3).map { it to it.protocol }, form.provider,
        "IMAP keeps this device and the server in step. POP3 only downloads mail.", { typing = false }, form::choose)
}
private val Provider.protocol get() = if (this == Provider.pop3) "POP3" else "IMAP"
private fun ServerForm.portSummary() =
    "${provider.protocol} ${port.number() ?: "invalid port"} · ${encryption(incomingStartTls, provider)}\n" +
    "SMTP ${smtpPort.number() ?: "invalid port"} · ${encryption(startTls)}"

private fun encryption(startTls: Boolean, incoming: Provider? = null) = when {
    !startTls -> "TLS"
    incoming == Provider.pop3 -> "STARTTLS (STLS)"
    else -> "STARTTLS"
}

@Composable private fun EncryptionChoice(title: String, startTls: Boolean, incoming: Provider? = null, choose: (Boolean) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Line(title, detail = encryption(startTls, incoming), inset = 0.dp) { open = true }
    if (open) Choice(title, listOf(false, true).map { it to encryption(it, incoming) }, startTls,
        dismiss = { open = false }, choose = choose)
}

@Composable private fun Server(direction: String, host: TextFieldState, issue: String?, port: TextFieldState, user: TextFieldState,
                               protocol: String, showHints: Boolean, expanded: Boolean, focus: ServerFocus, next: () -> Unit) {
    val hint = if (showHints && host.text.isBlank()) "Enter your provider’s $protocol server." else null
    var typing by remember(host) { mutableStateOf(false) }
    // A name that is still being typed is not wrong yet, unless it has a character that no server name can have.
    val refused = issue.takeIf {
        !typing || focus.refused == host.text.toString() || !host.serverName().all(Char::fitsServerName)
    }
    Input(host, "$direction server", KeyboardType.Uri,
        Modifier.fillMaxWidth().focusRequester(focus.host).onFocusChanged { typing = it.hasFocus },
        hint = hint, example = if (showHints) null else "${protocol.lowercase()}.example.com", refused = refused) {
        if (issue != null) focus.correct(host) else if (expanded) focus.port.requestFocus() else next()
    }
    if (!expanded) return
    val below = Modifier.fillMaxWidth().padding(top = 8.dp)
    Input(port, "$direction port", KeyboardType.Number, below.focusRequester(focus.port), digits = true) {
        focus.user.requestFocus()
    }
    Input(user, "$direction user name", KeyboardType.Email, below.focusRequester(focus.user),
        hint = if (user.text.isBlank()) "Enter your user name." else null, perform = next)
}

/** Both servers in full, then their credentials. Nothing has been sent to them yet. */
@Composable private fun ConnectStep(setup: Setup, servers: MailServerSettings, scroll: ScrollState) {
    val field = setup.password
    val outgoingField = setup.outgoingPassword
    val separate = setup.differentSmtpPassword
    val passwordFocus = remember { FocusRequester() }
    val outgoingFocus = remember { FocusRequester() }
    if (setup.expected == null) LaunchedEffect(setup) {
        // Measure the page first. Servers that were only looked up must not scroll away before anyone has read them.
        withFrameNanos {}
        if (setup.visitedServers || scroll.maxValue == 0) passwordFocus.requestFocus()
    }
    @Composable fun Destination(title: String, host: String, how: String, user: String) {
        Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}) {
            Heading(title)
            Text(host, Modifier.fillMaxWidth(), style = MaterialTheme.typography.titleMedium)
            Note(how, Modifier.fillMaxWidth())
            if (user != servers.email) Note("User name $user")
        }
    }
    Text(servers.email, style = MaterialTheme.typography.titleMedium)
    Surface(Modifier.padding(top = 12.dp), shape = MaterialTheme.shapes.medium, color = MaterialTheme.colorScheme.surfaceContainerLow) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), Arrangement.spacedBy(10.dp)) {
            val incoming = encryption(servers.incomingStartTls, servers.provider)
            Destination("Incoming mail", servers.incomingHost, "${servers.provider.protocol}, port ${servers.incomingPort}, $incoming", servers.username)
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            Destination("Outgoing mail", servers.smtpHost, "SMTP, port ${servers.smtpPort}, ${encryption(servers.startTls)}", servers.smtpUsername)
            if (setup.expected == null) {
                TextButton(onClick = setup::edit, enabled = !setup.connecting, modifier = Modifier.fillMaxWidth()) {
                    Text("Edit servers", Modifier.fillMaxWidth(), textAlign = TextAlign.Center)
                }
            }
        }
    }
    if (setup.expected != null) Note("To change servers, remove this account and add it again.", Modifier.padding(top = 8.dp))
    else Note(if (servers.provider == Provider.pop3) "POP3 leaves mail on the server. Drafts, labels and Done stay on this device."
        else "Spoke can read, organize and send mail. Drafts stay on this device.", Modifier.padding(top = 12.dp))
    Row(Modifier.fillMaxWidth().padding(top = 8.dp).toggleable(separate, enabled = !setup.connecting, role = Role.Checkbox,
        onValueChange = setup::useDifferentSmtpPassword).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Checkbox(separate, onCheckedChange = null, enabled = !setup.connecting)
        Text("Use a different password for sending", Modifier.weight(1f).padding(start = 8.dp, top = 12.dp, bottom = 12.dp),
            style = MaterialTheme.typography.bodyMedium)
    }
    // Says where the passwords go before there is a field to type one in.
    Note((if (separate) "Each server receives only its own app password." else "Both servers receive this app password.") +
        " Do not use your normal password." +
        when {
            !setup.canRetrySaved -> ""
            separate -> " Leave both fields empty to retry the saved passwords."
            else -> " Leave this field empty to retry the saved password."
        }, Modifier.padding(top = 4.dp))
    key(field, outgoingField) {
        PasswordInput(field, if (separate) "Incoming app password" else "App password", !setup.connecting,
            if (separate) ImeAction.Next else ImeAction.Done, Modifier.focusRequester(passwordFocus), showKeyboard = false,
            next = if (separate) { { outgoingFocus.requestFocus() } } else null)
        if (separate) PasswordInput(outgoingField, "Outgoing app password", !setup.connecting, ImeAction.Done,
            Modifier.focusRequester(outgoingFocus))
    }
    if (setup.canChooseSignIn) OtherSignIns(!setup.connecting, setup::chooseSignIn)
}

// Accessibility reads EditableText even when the secure field is visually masked.
// Preserve the field's editing actions and the separate InputText used by Autofill.
internal fun Modifier.maskCredential(state: TextFieldState) = semantics {
    isSensitiveData = true
    editableText = AnnotatedString("•".repeat(state.text.length))
}

@Composable private fun PasswordInput(state: TextFieldState, label: String, enabled: Boolean,
                                     action: ImeAction, modifier: Modifier = Modifier, showKeyboard: Boolean = true,
                                     next: (() -> Unit)? = null) {
    var visible by remember(state, enabled) { mutableStateOf(false) }
    val whitespaceOnly = state.text.isNotEmpty() && state.text.isBlank()
    OutlinedSecureTextField(state, modifier.fillMaxWidth().padding(top = 16.dp).maskCredential(state),
        enabled = enabled, label = { Text(label) },
        shape = MaterialTheme.shapes.medium,
        isError = whitespaceOnly,
        supportingText = if (whitespaceOnly) { { Text("A password can’t contain only spaces.") } } else null,
        trailingIcon = {
            val action = if (visible) "Hide" else "Show"
            TextButton(onClick = { visible = !visible }, Modifier.padding(end = 4.dp).semantics {
                contentDescription = "$action ${label.lowercase()}"
            }, enabled = enabled) { Text(action) }
        },
        textObfuscationMode = if (visible) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        // Without [showKeyboard] the field can have the focus while the keyboard waits for a tap.
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = action,
            showKeyboardOnFocus = showKeyboard),
        onKeyboardAction = next?.let { { _ -> it() } })
}
