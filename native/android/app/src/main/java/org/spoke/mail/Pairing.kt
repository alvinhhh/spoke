package org.spoke.mail

import androidx.activity.compose.LocalActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Fictional mail stays available in the sample store, including its Gmail fixture. */
internal val Account.canPair get() = sample || when (provider) {
    Provider.graph, Provider.imap, Provider.pop3 -> true
    Provider.gmail -> false
}

/** The computer this phone trusts. It chose its own name, and names repeat, so screens show [label]. */
@Serializable internal data class PairedDevice(val id: String, val name: String, val pairedAt: Long, val lastSeen: Long? = null) {
    /** The marks keep a name in another script from pulling the rest apart. */
    val label get() = "\u2068$name\u2069 (${id.takeLast(6)})"
    // Names and IDs stay out of logs.
    override fun toString() = "PairedDevice"
}

/** What the engine knows without contacting anyone. [prompts] is filled only by [Pairing.poll]. */
@Serializable internal class PairingStatus(
    val enabled: Boolean, val devices: List<PairedDevice>, val prompts: List<DesktopPrompt> = emptyList(),
) { val device get() = devices.firstOrNull() }

/** A computer that wants to pair. Its owner types [code] there. [replaces] is the computer this phone would forget. */
@Serializable internal class DesktopPrompt(
    val promptId: String, val kind: String, val name: String, val code: String, val replaces: PairedDevice? = null,
)

@Serializable internal enum class Reachability { online, offline, notPaired, wrongDevice, refused }

/** Text from one message. [mine] if this mailbox sent it. */
@Serializable internal class PairedExcerpt(val mine: Boolean, val text: String)
/** All that the computer gets for one request. */
@Serializable internal class PairedBrief(val instruction: String, val excerpts: List<PairedExcerpt>)
/** A request as someone has to approve it. Nothing has left the phone yet. */
@Serializable internal class PairedRequest(val requestId: String, val device: PairedDevice, val brief: PairedBrief, val expiresAt: Long)
/** What the computer wrote. [text] is the draft's whole body with [message] in it. */
@Serializable internal class PairedProposal(
    val proposalId: String, val message: String, val text: String, val sourceIds: List<String>,
    val warnings: List<EndpointWarning>, val expiresAt: Long,
)
@Serializable private class RequestApproval(val approvalId: String)
@Serializable private class MailboxPermission(val enabled: Boolean)

/**
 * The engine's pairing commands, one object for all windows of a store. [engine] gives each command a thread of its own,
 * because an approval can take two minutes and a request fifteen. Cancelling a command stops that one and no other.
 */
internal class Pairing(
    private val accounts: suspend () -> List<Account>, private val engine: suspend (JsonObject) -> JsonElement,
) {
    private val codec = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
    private val access = Mutex()
    private var windows = 0
    private val prompting = Mutex()
    /** The prompt that a window shows. */
    private var shown: String? = null

    private suspend fun tell(action: String, fields: JsonObjectBuilder.() -> Unit = {}) =
        engine(buildJsonObject { put("op", "pairing"); put("action", action); fields() })
    private suspend inline fun <reified T> ask(action: String, noinline fields: JsonObjectBuilder.() -> Unit = {}): T {
        val answer = tell(action, fields)
        return try { codec.decodeFromJsonElement<T>(answer) } catch (_: IllegalArgumentException) { throw MailError("internal") }
    }

    /**
     * Holds the session while [block] runs. The last window to leave ends it, with every code and request that is still open.
     * Until then, a window that leaves never ends what another one waits for.
     */
    suspend fun present(block: suspend () -> Unit) {
        access.withLock { windows++ }
        try { block() }
        finally {
            withContext(NonCancellable) {
                access.withLock { if (--windows == 0) try { tell("pause") } catch (_: MailError) {} }
            }
        }
    }

    // Trust

    /** A phone has one computer at most, and none while pairing is off. */
    private fun PairingStatus.checked(): PairingStatus =
        if (devices.size > (if (enabled) 1 else 0)) throw MailError("internal") else this
    /** Opens the session if pairing is on. */
    suspend fun status() = ask<PairingStatus>("status").checked()
    suspend fun enable() = ask<PairingStatus>("enable").checked().also { if (!it.enabled) throw MailError("internal") }
    /** Forgets the computer, this phone's key and what mailboxes were allowed. After an error something is still stored, so call it again. */
    suspend fun disable() { tell("disable") }
    /** The status and the open prompt. Call it once a second while pairing is on screen. */
    suspend fun poll() = ask<PairingStatus>("poll").checked()
    /** Works while the computer is offline. After an error the computer can come back when the app restarts, so call it again. */
    suspend fun remove(device: PairedDevice) = ask<PairingStatus>("remove") { put("deviceId", device.id) }.checked()
    /** Asks the computer, which takes ten seconds at most and tells it nothing about mail. */
    suspend fun reachability() = ask<Reachability>("reachability")

    /** Connects to the computer that shows [invitation], which is passed on exactly as it was read. Nothing is paired yet. */
    suspend fun scan(invitation: String): DesktopPrompt = prompting.withLock {
        try {
            ask<DesktopPrompt>("scan") { put("invitation", invitation) }
                .also { if (it.kind != "desktop") throw MailError("internal"); shown = it.promptId }
        } catch (e: CancellationException) {
            // The computer may have answered in the meantime. Its prompt would keep the next code from opening.
            withContext(NonCancellable) {
                try { poll().prompts.filter { it.promptId != shown }.forEach { refuse(it) } } catch (_: MailError) {}
            }
            throw e
        }
    }
    /** Waits until the code was typed on the computer. Call it only after someone agreed to exactly this [prompt]. */
    suspend fun approve(prompt: DesktopPrompt) = ask<PairedDevice>("approveDesktop") { put("promptId", prompt.promptId) }
    /** Closes the prompt on the computer, too, unless it is already gone. The next [scan] waits for that. */
    suspend fun decline(prompt: DesktopPrompt) { prompting.withLock { try { refuse(prompt) } catch (_: MailError) {} } }
    private suspend fun refuse(prompt: DesktopPrompt) { tell("decline") { put("promptId", prompt.promptId) } }

    // The editor can outlive a change to the account in another window.
    private suspend fun checkMailbox(account: Account, draft: Draft? = null) {
        if (!account.canPair || draft != null && (draft.accountId != account.id || draft.threadId.isNullOrBlank()))
            throw MailError("denied")
        val active = accounts()
        if (active.any { it.sample != account.sample } || active.singleOrNull { it.id == account.id } != account)
            throw MailError("wrongAccount")
    }

    // Consent belongs to one mailbox. It does not replace the approval of each request.

    suspend fun allowed(account: Account) = permission(account, null)
    /** Turning it off also ends the mailbox's open requests. Turning it on needs pairing. */
    suspend fun allow(account: Account, on: Boolean, device: PairedDevice? = null) { if (permission(account, on, device) != on) throw MailError("internal") }
    private suspend fun permission(account: Account, on: Boolean?, device: PairedDevice? = null): Boolean {
        if (on != false) checkMailbox(account)
        if (on == true && !account.sample && device == null) throw MailError("notPaired")
        return ask<MailboxPermission>("permission") {
            put("accountId", account.id)
            if (on != null) put("enabled", on)
            if (on == true && device != null) put("deviceId", device.id)
        }.enabled
    }

    // Writing. The engine compares every step with the stored draft and the thread, so each one gets the same whole draft.

    private fun JsonObjectBuilder.reply(draft: Draft) { put("accountId", draft.accountId); put("draft", codec.encodeToJsonElement(draft)) }
    /** Makes a request on this phone. The computer learns nothing about it yet. */
    suspend fun prepare(account: Account, draft: Draft, instruction: String): PairedRequest {
        checkMailbox(account, draft)
        return ask("prepare") { reply(draft); put("instruction", instruction) }
    }
    /** Sends what [request] shows and waits for the text. Call it only after someone approved exactly that. It works once. */
    suspend fun submit(account: Account, draft: Draft, request: PairedRequest): PairedProposal {
        checkMailbox(account, draft)
        val approval = ask<RequestApproval>("approveRequest") { reply(draft); put("requestId", request.requestId) }
        checkMailbox(account, draft)
        return ask("sendRequest") { reply(draft); put("approvalId", approval.approvalId) }
    }
    /** Returns [draft] with the reviewed text, or with [message] if someone changed it. The result is not stored. */
    suspend fun apply(account: Account, draft: Draft, proposal: PairedProposal, message: String?): Draft {
        checkMailbox(account, draft)
        return ask<Draft>("apply") {
            reply(draft); put("proposalId", proposal.proposalId)
            if (message != null) put("message", message)
        }.also { if (it != draft.copy(body = it.body, revision = draft.revision + 1)) throw MailError("conflict") }
    }
    /** Ends a request at any stage, also one that waits for the computer. One that is already gone is fine. */
    suspend fun dismiss(accountId: String, request: PairedRequest) {
        try { tell("dismiss") { put("accountId", accountId); put("handle", request.requestId) } } catch (_: MailError) {}
    }
}

/** What an engine code means while someone pairs a computer. */
internal fun Throwable.pairingProblem() = when (code) {
    "invitation", "invalid", "tooLarge", "address", "wrongDevice" -> "This code no longer works. Show a new one on your computer."
    "unsupported", "protocol" -> "Your computer has a different version of Spoke. Update both apps."
    "offline" -> "Couldn’t reach your computer. Keep Spoke open there, and connect both devices to the same network."
    "declined" -> "Not paired. Your computer declined."
    "expired" -> "Not paired. The time ran out."
    "failed" -> "Not paired. Your computer couldn’t save this phone."
    "busy" -> "Your computer has too many devices or connections. Remove one there, then try again."
    "stale" -> "The paired computer has changed. Scan the code again."
    "conflict" -> "Another pairing is still open. Finish or cancel it first."
    "cancelled", "unavailable" -> "Pairing was interrupted. Try again."
    "locked" -> "Unlock this phone, then try again."
    "storage" -> "Couldn’t open the pairing data on this phone."
    else -> "Pairing failed. Try again."
}

/** What an engine code means while a paired computer writes. */
internal fun Throwable.pairedWritingProblem() = when (code) {
    "wrongAccount" -> "This mailbox changed. Reopen the draft."
    "denied" -> "This mailbox may not use your computer. Allow it first."
    "invalid" -> "There is no usable text for this reply. Change the instructions, then try again."
    "tooLarge" -> "This is too much text for one request. Shorten the instructions."
    "notPaired" -> "Your computer no longer works with this phone. Pair it again in Settings."
    "wrongDevice" -> "Another device answered at your computer’s address. Check the network, or pair again in Settings."
    "declined" -> "Your computer declined this request."
    "failed" -> "Your computer couldn’t write this reply."
    "busy" -> "Your computer is busy. Try again later."
    "expired" -> "The time ran out. Review a new request."
    "conflict", "stale", "scope", "replayed", "cancelled", "unavailable" -> "The request ended, or the conversation changed. Review a new request."
    "unsupported", "protocol", "offline", "locked", "storage" -> pairingProblem()
    else -> "Couldn’t complete the request. Try again."
}

/** Whether the computer answers. It is asked only while someone looks at pairing or is about to use it. */
internal class PairingReach(private val client: Pairing, private val scope: CoroutineScope) {
    /** Null until the computer was asked, and if nothing could be learned about it. */
    var answer by mutableStateOf<Reachability?>(null); private set
    var asking by mutableStateOf(false); private set
    private var question: Job? = null

    fun ask() {
        if (asking) return
        know(null)
        asking = true
        question = scope.launch {
            val reply = try { client.reachability() } catch (_: MailError) { null }
            asking = false; answer = reply
        }
    }
    /** Replaces the last answer, and one that is still on its way. */
    fun know(reply: Reachability?) { question?.cancel(); question = null; asking = false; answer = reply }
}

/** How long a panel can be gone while the device turns. */
private const val TURNING = 5000L

/**
 * Keeps the session open while one panel is on screen. [visible] runs each time it appears, and [left] once it is gone.
 * Leaving Spoke ends the session at once. Turning the device takes the panel away only for a moment, so a code or a request
 * that waits is still there afterwards.
 */
internal class PairingPresence(
    private val client: Pairing, private val scope: CoroutineScope, private val left: () -> Unit, private val visible: suspend () -> Unit,
) {
    /** Whether the panel is on screen, or gone only while the device turns. */
    var open = false; private set
    private var session: Job? = null
    private var leaving: Job? = null

    fun show() {
        leaving?.cancel()
        if (open) return
        open = true
        session = scope.launch { client.present { visible(); awaitCancellation() } }
    }
    fun hide(turning: Boolean = false) {
        leaving?.cancel()
        if (!open) return
        // Nothing may stay open if the panel does not come back.
        if (turning) leaving = scope.launch { delay(TURNING); end() } else end()
    }
    private fun end() { open = false; session?.cancel(); session = null; left() }
}

/** Ties a panel to the foreground, for as long as it is part of the screen. */
@Composable internal fun PairingForeground(presence: PairingPresence) {
    val activity = LocalActivity.current
    LifecycleStartEffect(presence) {
        presence.show()
        onStopOrDispose { presence.hide(turning = activity?.isChangingConfigurations == true) }
    }
}
