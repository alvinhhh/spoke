package org.spoke.mail

import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp

/** Text that explains something, in the quiet color. */
@Composable internal fun PairingNote(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

/** Keeps this window out of screenshots and the list of recent apps. */
@Composable internal fun PairingShield() {
    val window = LocalActivity.current?.window
    DisposableEffect(window) {
        val open = window != null && (window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) == 0
        if (open) window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose { if (open) window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE) }
    }
}

/** Whether the paired computer answers, and a way to ask it again. */
@Composable internal fun PairingConnection(reach: PairingReach, modifier: Modifier = Modifier) = Column(modifier) {
    PairingNote(if (reach.asking) "Checking the connection…" else when (reach.answer) {
        Reachability.online -> "Connected"
        Reachability.offline -> "Not reachable. On the computer, open Paired phones and choose Start listening. Use the same network on both devices."
        Reachability.refused, Reachability.notPaired -> "This computer has removed this phone. Pair again to use it."
        Reachability.wrongDevice -> "Another device answered at this computer’s address. Check the network, or pair again."
        null -> "The connection could not be checked."
    }, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    if (!reach.asking && reach.answer != Reachability.online) TextButton(onClick = reach::ask, Flush) { Text("Check again") }
}

// Settings

/** Opens the page. It says nothing about the paired computer, because reading that would start a session. */
@Composable internal fun PairingLine(open: () -> Unit) =
    Line("Paired computer", detail = "A Mac or Windows PC can draft replies to sample mail.", onClick = open)

/** Turns pairing on, pairs with the computer whose code [scanner] reads, and shows what that computer may be asked. */
@Composable internal fun PairingPage(
    setup: PairingSetup, messages: SnackbarHostState, modifier: Modifier = Modifier,
    scanner: @Composable (Modifier, (String) -> Unit) -> Unit = { space, found -> PairingScanner(space, found) }, close: () -> Unit,
) {
    val scroll = rememberScrollState()
    var stopping by remember { mutableStateOf(false) }
    fun back() { if (!setup.back()) close() }
    PairingForeground(setup.presence)
    BackHandler(onBack = ::back)
    Frame("Paired computer", ::back, scroll.canScrollBackward, messages, modifier, bottom = { PairingActions(setup) }) { padding ->
        // The picture takes all the room that is left, so there is nothing to scroll.
        if (setup.step == PairingStep.Scanning) Column(Modifier.fillMaxSize().padding(padding).keepScreenOn()) {
            PairingShield()
            Quiet("Scan the pairing code in Spoke on your computer. Use only your own computer.")
            scanner(Modifier.weight(1f).fillMaxWidth().padding(horizontal = Edge, vertical = 12.dp), setup::connect)
        } else Column(Modifier.fillMaxSize().padding(padding).verticalScroll(scroll).padding(bottom = 24.dp)) {
            val prompt = setup.prompt
            setup.trouble?.let { trouble ->
                Problem(trouble.text, Modifier.padding(horizontal = Edge).semantics { liveRegion = LiveRegionMode.Polite }, trouble.retry?.let { "Try again" },
                    if (trouble.reset) "Turn off pairing" to { stopping = true } else null, trouble.retry ?: {})
            }
            when {
                prompt != null -> PairingCode(setup, prompt)
                setup.step == PairingStep.Overview -> PairingOverview(setup) { stopping = true }
                else -> Waiting("Connecting to your computer")
            }
        }
    }
    if (stopping) Confirm("Turn off pairing?", "This removes the paired computer and this phone’s pairing key, ends open requests and turns off pairing for every mailbox.",
        "Turn off", { stopping = false }) { setup.turnOff() }
}

/** One filled button: the next step. A paired computer needs none. */
@Composable private fun PairingActions(setup: PairingSetup) {
    val edge = Modifier.padding(horizontal = Edge - 12.dp)
    val status = setup.status
    val prompt = setup.prompt
    val cancel: () -> Unit = { setup.back() }
    if (setup.step == PairingStep.Overview) {
        if (status != null && status.device == null) ActionBar(Arrangement.End) {
            if (status.enabled) MainButton("Scan code", edge, !setup.busy, setup::scan)
            else MainButton("Turn on pairing", edge, !setup.busy, setup::turnOn)
        }
    } else ActionBar(Arrangement.SpaceBetween) {
        if (setup.step == PairingStep.Code && prompt != null) {
            TextButton(onClick = cancel) { Text("Cancel") }
            MainButton(if (prompt.replaces == null) "Pair" else "Replace and pair", edge) { setup.approve(prompt) }
        } else {
            Text(when (setup.step) {
                PairingStep.Scanning -> "Looking for a code…"
                PairingStep.Connecting -> "Connecting to your computer…"
                else -> "Waiting for your computer…"
            }, Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = cancel) { Text("Cancel") }
        }
    }
}

/** Who wants to pair, and the code for that computer. It stays in view until it was typed there. */
@Composable private fun PairingCode(setup: PairingSetup, prompt: DesktopPrompt) {
    PairingShield()
    Column(Modifier.keepScreenOn().fillMaxWidth().padding(horizontal = Edge, vertical = 8.dp), Arrangement.spacedBy(12.dp)) {
        Text("Pair with “\u2068${prompt.name}\u2069”?", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
        Text(if (setup.step == PairingStep.Approving) "Type this code in Spoke on that computer."
            else "Tap ${if (prompt.replaces == null) "Pair" else "Replace and pair"}, then type this code in Spoke on that computer. You have two minutes.")
        // Read out digit by digit. The digits keep their order in a right-to-left layout.
        Text(prompt.code.chunked(3).joinToString(" "), Modifier.semantics { contentDescription = prompt.code.toList().joinToString(" ") },
            style = MaterialTheme.typography.headlineMedium.copy(fontFeatureSettings = "tnum", textDirection = TextDirection.Ltr))
        prompt.replaces?.let {
            Problem("This replaces ${it.label}, which can no longer write for this phone." +
                if (setup.allowed.isEmpty()) "" else " Mailboxes that are turned on can then ask the new computer.")
        }
        PairingNote("Only pair a computer you control. It gets the instructions and conversation excerpts that you approve.")
    }
}

@Composable private fun PairingOverview(setup: PairingSetup, turnOff: () -> Unit) {
    val status = setup.status
    if (status == null) { if (setup.trouble == null) Waiting("Reading pairing"); return }
    val device = status.device
    if (!status.enabled) {
        Quiet("A Mac or Windows PC can draft replies to sample mail. Spoke has to be open on both devices, on the same network.")
        Quiet("You see and approve what the computer gets each time.")
        return
    }
    if (device == null) Quiet("Open pairing in Spoke on your computer to show its code. Then scan the code here.") else PairedComputer(setup, device)
    Line("Turn off pairing", onClick = turnOff)
}

@Composable private fun PairedComputer(setup: PairingSetup, device: PairedDevice) {
    val clock = rememberClock()
    // The computer that someone was asked about, even if another one takes its place meanwhile.
    var removing by remember { mutableStateOf<PairedDevice?>(null) }
    Line(device.label, detail = "Paired ${clock.full(device.pairedAt)}" + device.lastSeen?.let { "\nLast reached ${clock.full(it)}" }.orEmpty())
    PairingConnection(setup.reach, Modifier.padding(horizontal = Edge))
    Section("Mailboxes")
    Quiet("A mailbox that is turned on can ask this computer for a reply. The computer receives your instructions and excerpts from the conversation, " +
        "after you have seen and approved them each time.")
    setup.mailboxes.forEach { account -> Toggle(account.email, account.id in setup.allowed) { setup.allow(account, it) } }
    Section("Change")
    Line("Pair another computer", detail = "It replaces this one.", onClick = setup::scan)
    Line("Remove this computer", detail = "Also works while the computer is offline.") { removing = device }
    removing?.let { old ->
        Confirm("Remove this computer?", "${old.label} can no longer write for this phone, and open requests end." +
            if (setup.allowed.isEmpty()) "" else " Mailboxes stay turned on for the next computer you pair.",
            "Remove", { removing = null }) { setup.remove(old) }
    }
}
