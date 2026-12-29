package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/** The most that the engine takes, in bytes. */
private const val MAX_INSTRUCTION = 1024

/**
 * A reply that the paired computer writes for one open draft. A request and its answer belong to one version of that draft.
 * After any change they can still be read, but not used. Nothing in here is stored.
 *
 * [settle] saves the draft and returns whether everything is stored. [finish] puts an accepted text in the draft.
 */
internal class PairingWriter(
    private val host: Host, private val scope: CoroutineScope, private val client: Pairing, private val editor: Editor,
    private val settle: suspend () -> Boolean, private val thread: suspend (ThreadKey) -> List<Message>, private val finish: (String) -> Unit,
) {
    private val account = editor.account
    private var basis = editor.draft
    private var sender = editor.from
    private var conversation = emptyList<Message>()
    private var work: Job? = null

    var step by mutableStateOf(WriterStep.Task); private set
    /** Null until it has been read. */
    var status by mutableStateOf<PairingStatus?>(null); private set
    /** Whether reading it failed. */
    var unread by mutableStateOf(false); private set
    /** Whether this mailbox may ask the computer. Someone turns that on once, and still approves each request. */
    var allowed by mutableStateOf(false); private set
    val consenting get() = status?.device != null && !allowed
    /** Whether that choice is being stored. */
    var busy by mutableStateOf(false); private set
    val instruction = TextFieldState()
    val tooLong get() = instruction.text.toString().toByteArray().size > MAX_INSTRUCTION
    /** What the computer would get. */
    var request by mutableStateOf<PairedRequest?>(null); private set
    var proposal by mutableStateOf<PairedProposal?>(null); private set
    /** The messages that the text was written from. */
    var sources by mutableStateOf(emptyList<Message>()); private set
    var message by mutableStateOf(TextFieldState()); private set
    /** Whether someone changed the suggested message. Those changes exist only here. */
    val edited get() = proposal?.let { it.message != message.text.toString() } == true
    /** Next to a [proposal], this says why it can no longer be used. */
    var problem by mutableStateOf<String?>(null); private set
    val reach = PairingReach(client, scope)
    val presence = PairingPresence(client, scope, ::left, ::read)

    // The computer and this mailbox's consent

    private var reads = 0
    /** An answer never replaces a newer one, and nothing is kept once the sheet has gone. */
    private suspend fun read() {
        val turn = ++reads
        unread = false
        try {
            val now = client.status()
            val chosen = now.device != null && client.allowed(account)
            if (!presence.open || turn != reads) return
            status = now
            allowed = chosen
            if (chosen) reach.ask()
        } catch (e: MailError) {
            if (!presence.open || turn != reads) return
            status = null
            allowed = false
            unread = true
            problem = problem ?: e.pairedWritingProblem()
        }
    }
    private fun look() { if (presence.open) scope.launch { client.present { read() } } }
    fun retry() { problem = null; look() }

    /** Stores whether this mailbox may ask the computer, even if the sheet closes meanwhile. */
    fun permit(on: Boolean) {
        val device = status?.device
        if (busy || on && (!editor.canAskComputer || device == null)) return
        busy = true
        problem = null
        host.scope.launch {
            try {
                client.present {
                    try { client.allow(account, on, device) }
                    catch (_: MailError) { problem = if (on) "This choice wasn’t saved. Try again." else "This mailbox can still use your computer. Try again." }
                    read()
                }
            } finally { busy = false }
        }
    }

    // One request at a time

    private fun run(next: WriterStep, block: suspend () -> Unit) {
        work?.cancel()
        step = next
        problem = null
        work = scope.launch {
            try { block() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                ensureActive()
                end(e.pairedWritingProblem())
                // Another window can have removed the computer or turned this mailbox off.
                look()
            }
        }
    }

    /** Makes a request to look at. The computer learns nothing yet. */
    fun prepare() {
        if (step != WriterStep.Task || !editor.canAskComputer || !allowed || busy || editor.busy || tooLong) return
        val wish = instruction.text.toString()
        run(WriterStep.Preparing) {
            // The engine compares a request with the stored draft, so nothing may be left to save.
            if (!settle()) return@run end("This draft isn’t saved. Save it first, then try again.")
            basis = editor.draft
            sender = editor.from
            conversation = basis.key?.let { thread(it) }.orEmpty()
            val prepared = client.prepare(account, basis, wish)
            request = prepared
            if (!current(prepared.expiresAt)) return@run
            step = WriterStep.Preview
            expire(prepared.expiresAt)
        }
    }

    /** Sends the request that someone has just read, and waits until the computer's owner agrees and the text is there. */
    fun approve(shown: PairedRequest) {
        if (step != WriterStep.Preview || request !== shown || !current(shown.expiresAt)) return
        run(WriterStep.Requesting) {
            val result = client.submit(account, basis, shown)
            if (!current(result.expiresAt)) return@run
            // A suggestion must be checked against all of its sources.
            sources = result.sourceIds.distinct().map { id -> conversation.find { it.id == id } ?: throw MailError("conflict") }
            message = TextFieldState(result.message)
            proposal = result
            step = WriterStep.Review
            expire(result.expiresAt)
        }
    }

    /** Puts the reviewed text in the draft. It never sends anything. */
    fun accept() {
        val result = proposal ?: return
        if (step != WriterStep.Review || problem != null || !current(result.expiresAt)) return
        val text = message.text.toString()
        if (text.isBlank()) return
        run(WriterStep.Checking) {
            val checked = client.apply(account, basis, result, text.takeIf { it != result.message })
            if (current(result.expiresAt)) finish(checked.body)
        }
    }

    private fun current(until: Long): Boolean {
        if (editor.draft === basis && editor.from == sender && !editor.busy && host.now() < until) return true
        end("The draft changed or the time ran out. Review a new request.")
        return false
    }
    private suspend fun expire(at: Long) {
        delay((at - host.now()).coerceAtLeast(0) * 1000)
        end("The time ran out. Review a new request.")
    }

    /** The draft or its conversation is no longer what the request was made for. */
    fun changed() { if (step != WriterStep.Task) end("The draft or conversation changed. Review a new request.") }

    /** A suggestion that can no longer be used stays readable, along with what someone changed in it. */
    private fun end(reason: String) {
        drop()
        problem = reason
        step = if (proposal == null) WriterStep.Task else WriterStep.Review
    }
    private fun drop() {
        work?.cancel()
        work = null
        val open = request ?: return
        request = null
        // This also ends an answer that is on its way, or one that was not used.
        host.scope.launch { client.dismiss(account.id, open) }
    }

    /** Goes back to the instructions. */
    fun restart() {
        drop()
        proposal = null
        sources = emptyList()
        message = TextFieldState()
        problem = null
        step = WriterStep.Task
    }
    /** The sheet closes for good. */
    fun cancel() { drop(); presence.hide() }

    /** The sheet has closed, or Spoke is in the background, where no request may stay open. */
    private fun left() {
        if (step != WriterStep.Task) end("The request ended when you left Spoke. Review a new one.")
        status = null
        allowed = false
        reach.know(null)
    }
}
