package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.*
import kotlinx.coroutines.*

internal fun Throwable.endpointProblem(account: Account) = when (code) {
    "invalid" -> if (account.sample) "Check the service address, model and input. Use fictional text only."
        else "Check the service address, model and input."
    "endpointOff" -> if (account.localEndpointsOnly) "Choose a local model in Settings first."
        else "Choose a model provider in Settings first."
    "endpointKey", "unauthorized" -> if (account.localEndpointsOnly) "Check the local service key in Settings."
        else "Check the API key in Settings under Model providers."
    "endpointVault" -> "Couldn’t replace the saved key. Reopen settings before trying again."
    "offline" -> if (account.localEndpointsOnly) "Check that the service is running on this device."
        else "Couldn’t reach the provider. Check the address and connection."
    "denied" -> when {
        account.sample -> "Access denied. Check the sample mailbox and provider permissions."
        account.localEndpointsOnly -> "Gmail requires a local model at a loopback address such as 127.0.0.1 or [::1]."
        else -> "Check the provider and permissions. A server on this device must run the model locally."
    }
    "rateLimited" -> "Provider limit reached. Try again later."
    "conflict", "unavailable" -> "The request expired, changed or is unavailable. Start a new preview."
    else -> "Check the model provider in Settings and try again."
}

internal enum class WriterStep { Task, Preparing, Preview, Requesting, Review, Checking }

/** Lives with the editor. A preview, request and proposal all refer to one immutable draft. */
internal class EndpointWriter(
    private val host: Host, private val scope: CoroutineScope, private val client: Endpoints, private val editor: Editor,
) {
    private val account = editor.account
    private var basis = editor.draft
    private var sender = editor.from
    private var selection: EndpointStatus? = null
    val currentEndpoint get() = client.selection(account)
    private val active get() = scope.isActive && editor.writer === this
    private var work: Job? = null
    var task by mutableStateOf(WritingTask.write)
    val instruction = TextFieldState()
    var step by mutableStateOf(WriterStep.Task); private set
    var preview by mutableStateOf<RequestPreview?>(null); private set
    var proposal by mutableStateOf<EndpointProposal?>(null); private set
    var message by mutableStateOf(TextFieldState()); private set
    var problem by mutableStateOf<String?>(null); private set

    val reviewPreview: RequestPreview? get() = preview?.takeIf {
        proposal != null && problem == null && editor.writer === this &&
            editor.draft === basis && editor.from == sender && currentEndpoint == selection
    }

    private fun run(next: WriterStep, block: suspend () -> Unit) {
        if (!active) return
        work?.cancel()
        step = next
        problem = null
        work = scope.launch {
            try { block() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { ensureActive(); invalidate(e.endpointProblem(account)) }
        }
    }

    fun prepare() {
        if (!active || step != WriterStep.Task || editor.busy || editor.importing > 0) return
        basis = editor.draft
        sender = editor.from
        val text = instruction.text.toString()
        run(WriterStep.Preparing) {
            val prepared = client.preview(account, basis, task, text)
            selection = client.selection(account)
            if (editor.from != sender || editor.draft !== basis || selection?.let { prepared.matches(it) } != true) {
                preview = prepared
                invalidate("The draft, sender or model provider changed. Review a new request.")
                return@run
            }
            preview = prepared
            step = WriterStep.Preview
            expire(prepared.expiresAt)
        }
    }

    private suspend fun expire(at: Long) {
        delay((at - host.now()).coerceAtLeast(0) * 1000)
        invalidate("Expired. Review a new request.")
    }

    private fun current(at: Long): Boolean {
        if (!active) return false
        if (editor.importing > 0) {
            invalidate("Wait for files to finish importing, then review a new request.")
            return false
        }
        if (editor.draft === basis && editor.from == sender && client.selection(account) == selection &&
            !editor.busy && host.now() < at) return true
        invalidate("The draft, sender or model provider changed, or the request expired. Review a new request.")
        return false
    }

    fun submit(approval: EndpointApproval) {
        val approved = preview ?: return
        if (step != WriterStep.Preview || !current(approved.expiresAt)) return
        run(WriterStep.Requesting) {
            val result = client.submit(account, approved, basis, approval)
            if (!current(result.expiresAt)) return@run
            proposal = result
            message = TextFieldState(result.message)
            step = WriterStep.Review
            expire(result.expiresAt)
        }
    }

    fun accept() {
        val result = proposal ?: return
        if (step != WriterStep.Review || problem != null || preview == null || editor.writer !== this ||
            !current(result.expiresAt)) return
        val edited = message.text.toString()
        if (edited.isBlank()) return
        run(WriterStep.Checking) {
            val checked = client.check(account, result, basis, edited)
            if (!current(result.expiresAt) || editor.writer !== this) return@run
            editor.finishWriting(checked.body)
        }
    }

    fun changed() {
        if (step != WriterStep.Task) invalidate("The draft or conversation changed. Review a new request.")
    }

    private fun invalidate(reason: String) {
        cancel()
        problem = reason
        // Keep edits to a stale suggestion readable and copyable. Never apply them.
        step = if (proposal == null) WriterStep.Task else WriterStep.Review
    }

    fun restart() {
        cancel()
        proposal = null
        problem = null
        step = WriterStep.Task
    }

    fun cancel() {
        work?.cancel()
        work = null
        val id = preview?.requestId ?: return
        preview = null
        // A request ID also revokes a response that raced this cancellation.
        host.scope.launch { try { client.cancel(account, id) } catch (_: MailError) {} }
    }
}
