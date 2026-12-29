package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal enum class PairingStep { Overview, Scanning, Connecting, Code, Approving }

/** What went wrong. [retry] tries it again. With [reset], turning pairing off is another way out. */
internal class PairingTrouble(val text: String, val reset: Boolean = false, val retry: (() -> Unit)? = null)

/**
 * Pairing as one window shows it. It lives with the window's mail, so a code is still there after the device was turned.
 * Nothing in here is stored, and leaving Spoke clears it.
 */
internal class PairingSetup(
    private val host: Host, private val client: Pairing, private val scope: CoroutineScope,
    private val sample: Boolean, private val accounts: () -> List<Account>,
) {
    var step by mutableStateOf(PairingStep.Overview); private set
    /** Null until it has been read. */
    var status by mutableStateOf<PairingStatus?>(null); private set
    /** The computer that wants to pair, and the code for it. */
    var prompt by mutableStateOf<DesktopPrompt?>(null); private set
    /** The mailboxes that may ask the computer for a reply. */
    var allowed by mutableStateOf(emptySet<String>()); private set
    /** Whether a change is being stored. */
    var busy by mutableStateOf(false); private set
    var trouble by mutableStateOf<PairingTrouble?>(null); private set
    val mailboxes get() = accounts().filter { it.sample == sample && it.canPair }
    val canPair get() = mailboxes.isNotEmpty()
    val reach = PairingReach(client, scope)
    val presence = PairingPresence(client, scope, ::left, ::watch)
    private var attempt: Job? = null

    // The last mailbox can be removed while the phone still trusts a computer.
    suspend fun needsRemovalControls(): Boolean {
        var enabled = false
        client.present {
            enabled = try { client.status().enabled } catch (_: MailError) {
                // Keep recovery available if the saved pairing can't be read.
                true
            }
        }
        return enabled
    }

    /** Runs while the page is on screen. */
    private suspend fun watch() {
        read()
        while (true) {
            delay(1000)
            if (busy) continue
            // Prompt polling misses mailbox changes made in another window.
            if (step == PairingStep.Overview && status != null) read()
            else if (status?.enabled == true) refresh()
        }
    }

    private var reads = 0
    /** Reads everything the page shows. A page that has closed meanwhile stays empty, and an answer never replaces a newer one. */
    private suspend fun read() = client.present {
        val turn = ++reads
        try {
            val now = client.status()
            val chosen = mutableSetOf<String>()
            if (now.enabled) for (account in mailboxes) {
                try { if (client.allowed(account)) chosen += account.id }
                catch (e: MailError) {
                    // A mailbox removed in another window must not hide the disconnect controls.
                    if (e.code != "wrongAccount") throw e
                }
            }
            if (presence.open && turn == reads) { allowed = chosen; show(now) }
        } catch (e: MailError) {
            if (presence.open && turn == reads) {
                cancel()
                status = null
                // What failed before says more than that this failed, too.
                trouble = PairingTrouble(trouble?.text ?: e.pairingProblem(), e.code != "locked", trouble?.retry ?: ::again)
            }
        }
    }
    private fun again() { trouble = null; scope.launch { read() } }

    private suspend fun refresh() {
        // A poll sent before a scan ended can answer after it. So only a code that was on screen before can have gone.
        val shown = prompt.takeIf { step == PairingStep.Code }
        val now = try { client.poll() } catch (e: MailError) {
            // Another window has turned pairing off.
            if (e.code == "unavailable" && !busy) read()
            return
        }
        if (busy) return
        show(now)
        if (shown != null && shown === prompt && step == PairingStep.Code && now.prompts.none { it.promptId == shown.promptId })
            end("Not paired. Your computer declined, or the two minutes ran out.")
    }

    private fun show(now: PairingStatus) {
        val known = status?.device?.id
        // An equal answer each second is no reason to draw the page again.
        if (now.enabled != status?.enabled || now.devices != status?.devices) status = now
        if (!now.enabled || !canPair) cancel()
        if (now.device?.id != known) { reach.know(null); if (now.device != null && canPair) reach.ask() }
    }

    // Pairing with a computer

    fun scan() {
        if (!canPair || step != PairingStep.Overview || busy || status?.enabled != true) return
        trouble = null
        step = PairingStep.Scanning
    }
    /** Takes what the camera read. It goes to the engine and nowhere else. */
    fun connect(invitation: String) {
        if (step != PairingStep.Scanning) return
        if (!canPair) { cancel(); return }
        step = PairingStep.Connecting
        attempt = scope.launch {
            try { prompt = client.scan(invitation); step = PairingStep.Code }
            catch (e: MailError) { end(e.pairingProblem()) }
        }
    }
    /** Agrees to the computer on screen, and to forgetting the one it replaces. The code stays in view until it was typed there. */
    fun approve(shown: DesktopPrompt) {
        if (step != PairingStep.Code || prompt !== shown) return
        if (!canPair) { cancel(); return }
        step = PairingStep.Approving
        attempt = scope.launch {
            val problem = try {
                val device = client.approve(shown)
                allowed = emptySet()
                status = PairingStatus(true, listOf(device))
                reach.know(Reachability.online) // It has just answered.
                null
            } catch (e: MailError) { e.pairingProblem() }
            end(problem)
            // Only the engine knows which computer is paired after a failure.
            if (problem != null) read()
        }
    }
    private fun end(problem: String? = null) {
        attempt = null
        prompt = null
        step = PairingStep.Overview
        trouble = problem?.let { PairingTrouble(it) }
    }
    /** Stops pairing with a new computer and tells that computer. Returns false if there was nothing to stop. */
    private fun cancel(): Boolean {
        if (step == PairingStep.Overview) return false
        val open = prompt
        attempt?.cancel()
        end()
        if (open != null) host.scope.launch { client.decline(open) }
        return true
    }

    /** Returns false if the page itself should close. */
    fun back(): Boolean {
        if (cancel()) return true
        trouble = null
        return false
    }
    /** The page has closed, or Spoke is in the background. */
    private fun left() {
        // Scanning goes on when someone comes back, such as from the camera permission. Until then no code was read.
        if (step != PairingStep.Scanning && cancel())
            trouble = PairingTrouble("Pairing stopped when you left Spoke. If your computer isn’t listed here, scan a new code.")
        status = null
        allowed = emptySet()
        reach.know(null)
    }

    // Changes

    fun turnOn() { change({ it.pairingProblem() }) { if (canPair) client.enable() } }
    /** Also works if the stored data cannot be read. */
    fun turnOff() { change({ "Some pairing data is still on this phone. Try again to delete it." }) { client.disable() } }
    /** Removes exactly the computer that someone confirmed. */
    fun remove(device: PairedDevice) {
        change({
            if (it.code == "conflict") "The paired computer has changed or is being replaced. Nothing was removed."
            else "The removal didn’t finish. Until it does, this computer can come back when Spoke restarts."
        }) { whileOn { client.remove(device) } }
    }
    fun allow(account: Account, on: Boolean) {
        val device = status?.device
        change({ "This choice wasn’t saved. Try again." }) {
            whileOn { if (!on || account in mailboxes) client.allow(account, on, device) }
        }
    }
    /** Another window can have turned pairing off just now. Then the computer and every choice are already gone. */
    private suspend fun whileOn(action: suspend () -> Unit) { if (client.status().enabled) action() }

    /** Stores a change, even if the page closes meanwhile. Then it reads what is true, whether this worked or not. */
    private fun change(problem: (MailError) -> String, action: suspend () -> Unit) {
        if (busy) return
        busy = true
        trouble = null
        host.scope.launch {
            try {
                client.present {
                    try { action() } catch (e: MailError) {
                        // The same change can never settle a conflict.
                        trouble = PairingTrouble(problem(e), retry = { change(problem, action) }.takeIf { e.code != "conflict" })
                    }
                    read()
                }
            } finally { busy = false }
        }
    }
}
