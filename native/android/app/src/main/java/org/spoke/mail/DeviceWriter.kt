package org.spoke.mail

import android.net.Uri
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*

/** Installed weights are shared. The engine keeps consent and each request inside its mailbox. */
internal interface DeviceRuntime {
    val modelVersion: StateFlow<Long>
    suspend fun current(): WriterModel?
    suspend fun install(uri: Uri): WriterModel
    suspend fun download(progress: (Long) -> Unit): WriterModel
    suspend fun remove(model: WriterModel)
    suspend fun write(model: WriterModel, request: DeviceRequest): String
}

internal class AndroidDeviceRuntime(private val files: WriterModels, private val inference: DeviceInference) : DeviceRuntime {
    override val modelVersion get() = files.version
    override suspend fun current() = files.current()
    override suspend fun install(uri: Uri) = files.install(uri)
    override suspend fun download(progress: (Long) -> Unit) = files.download(progress)
    override suspend fun remove(model: WriterModel) = files.remove(model)
    override suspend fun write(model: WriterModel, request: DeviceRequest): String =
        inference.write(model, request.instructions, request.prompt)
}

/** A window owns the transfer across rotations. Closing the sheet or window cancels it. */
internal class WriterInstallation(private val scope: CoroutineScope) {
    private val bytes = MutableStateFlow<Long?>(null)
    val progress: StateFlow<Long?> = bytes
    private var job by mutableStateOf<Job?>(null)
    val active get() = job != null
    var failure by mutableStateOf<WriterModelError?>(null)
        private set

    fun download(runtime: DeviceRuntime) = start {
        bytes.value = 0
        runtime.download { bytes.value = it }
    }
    fun install(runtime: DeviceRuntime, uri: Uri) = start { runtime.install(uri) }
    fun remove(runtime: DeviceRuntime, model: WriterModel) = start { runtime.remove(model) }
    fun cancel() { job?.cancel(); failure = null }

    private fun start(action: suspend () -> Unit) {
        if (active || !scope.isActive) return
        failure = null
        job = scope.launch(start = CoroutineStart.LAZY) {
            try { action() }
            catch (e: CancellationException) { throw e }
            catch (e: WriterModelError) { failure = e }
            catch (_: Exception) { failure = WriterModelError(WriterModelError.Reason.storage) }
            finally { bytes.value = null; job = null }
        }
        job?.start()
    }
}

internal class DevicePermissions(engine: Engine, val runtime: DeviceRuntime) {
    val client = DeviceWriting(engine)
    private val permissions = MutableStateFlow<Map<String, Long>>(emptyMap())
    fun revision(id: String) = permissions.value[id] ?: 0L
    fun changes(id: String) = combine(permissions, runtime.modelVersion) { values, version ->
        (values[id] ?: 0L) to version
    }.distinctUntilChanged()
    fun invalidate(id: String) { permissions.update { it + (id to ((it[id] ?: 0L) + 1)) } }
    // Finish a permission change even if its sheet has gone away. A lost result
    // is also cause to discard approvals and re-read the authoritative state.
    suspend fun set(id: String, enabled: Boolean) = withContext(NonCancellable) {
        if (!enabled) invalidate(id)
        try { client.consent(id, enabled) } finally { invalidate(id) }
    }
}

/** Warning previews are advisory and belong to one exact version of the review text. */
internal class DeviceReviewWarnings(
    private val scope: CoroutineScope, private val worker: CoroutineDispatcher = Dispatchers.Default,
) {
    private var work: Job? = null
    private var revision = 0L
    private var reviewed by mutableStateOf<String?>(null)
    private var values by mutableStateOf<List<DeviceWarning>>(emptyList())
    private var failure by mutableStateOf<String?>(null)
    private var busy by mutableStateOf(false)

    fun warnings(message: String) = if (reviewed == message) values else emptyList()
    fun problem(message: String) = if (reviewed == message) failure else null
    fun pending(message: String) = message.isNotBlank() && (reviewed != message || busy)

    fun begin(message: String, warnings: List<DeviceWarning>) {
        cancel()
        reviewed = message
        values = warnings
    }

    fun update(message: String, current: () -> Boolean, preview: suspend () -> List<DeviceWarning>) {
        cancel()
        val expected = revision
        reviewed = message
        if (message.isBlank()) return
        busy = true
        work = scope.launch {
            try {
                if (!current()) return@launch
                val result = withContext(worker) { delay(300); preview() }
                ensureActive()
                if (revision == expected && current()) values = result
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) {
                ensureActive()
                if (revision == expected && current()) failure = "Couldn’t refresh warnings. Check the edited message."
            } finally {
                if (revision == expected) busy = false
            }
        }
    }

    fun cancel() {
        revision++
        work?.cancel()
        work = null
        reviewed = null
        values = emptyList()
        failure = null
        busy = false
    }
}

/** One active review. No model call can save, queue or send mail. */
internal class DeviceWriter(
    private val host: Host, private val scope: CoroutineScope, private val access: DevicePermissions,
    private val editor: Editor,
) {
    private val id = editor.account.id
    private val runtime = access.runtime
    private val client = access.client
    private var basis = editor.draft
    private var original = ""
    private var requestInstruction = ""
    private var sender = editor.from
    private var work: Job? = null
    private var modelVersion = -1L
    private var permission = -1L
    private var closed = false
    private var reviewObserver: Job? = null
    private val reviewWarnings = DeviceReviewWarnings(scope)
    var task by mutableStateOf(WritingTask.write)
    val instruction = TextFieldState()
    var step by mutableStateOf(WriterStep.Task); private set
    var model by mutableStateOf<WriterModel?>(null); private set
    var approvedModel by mutableStateOf<WriterModel?>(null); private set
    var enabled by mutableStateOf<Boolean?>(null); private set
    var preview by mutableStateOf<DeviceRequest?>(null); private set
    var proposal by mutableStateOf<DeviceProposal?>(null); private set
    var message by mutableStateOf(TextFieldState()); private set
    var problem by mutableStateOf<String?>(null); private set
    val unchanged get() = message.text.isNotBlank() && message.text.toString().trim() == original
    val repeatsInstruction: Boolean get() {
        val answer = proposal?.message ?: return false
        if (message.text.toString() != answer) return false
        val text = answer.trim()
        if (text.isEmpty() || !requestInstruction.startsWith(text)) return false
        // A model may repeat the first sentence and leave out a length or tone instruction.
        return requestInstruction.length == text.length ||
            (text.last() in ".!?" && requestInstruction[text.length].isWhitespace())
    }
    val warnings get() = if (step == WriterStep.Review && preview != null && !closed)
        reviewWarnings.warnings(message.text.toString()) else emptyList()
    val warningProblem get() = if (step == WriterStep.Review && preview != null && !closed)
        reviewWarnings.problem(message.text.toString()) else null
    val warningsPending get() = step == WriterStep.Review && preview != null && !closed &&
        reviewWarnings.pending(message.text.toString())

    private var granting = false
    private val observe = scope.launch {
        access.changes(id).collectLatest { (next, version) ->
            if (permission >= 0L && step != WriterStep.Task && !granting && (permission != next || modelVersion != version)) {
                invalidate("Model or permission changed. Review a new request.")
            }
            permission = next
            modelVersion = version
            enabled = null
            try {
                model = runtime.current()
                enabled = client.enabled(id)
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { problem = "Couldn’t load writing settings. Reopen the writer." }
        }
    }

    private fun run(next: WriterStep, block: suspend () -> Unit) {
        if (closed || editor.deviceWriter !== this) return
        work?.cancel()
        step = next
        problem = null
        work = scope.launch {
            try { block() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                ensureActive()
                invalidate(when (e.code) {
                    "invalid" -> if (next == WriterStep.Requesting)
                        "The model returned no usable message. Try again or change the instructions."
                    else "Check the instructions and draft length."
                    "denied" -> "Allow on-device writing for this mailbox in Settings."
                    "conflict", "unavailable" -> "The draft or request changed. Review a new request."
                    else -> "Couldn’t finish on this device. Check the model or shorten the request."
                })
            }
        }
    }

    fun allow() {
        if (step != WriterStep.Task || enabled != false || model == null) return
        run(WriterStep.Preparing) {
            granting = true
            try {
                access.set(id, true)
                step = WriterStep.Task
            } finally { granting = false }
        }
    }

    private fun current(until: Long): Boolean {
        if (closed || editor.deviceWriter !== this) return false
        if (editor.draft === basis && editor.from == sender && !editor.busy && editor.importing == 0 &&
            enabled == true && access.revision(id) == permission && runtime.modelVersion.value == modelVersion &&
            host.now() < until) return true
        invalidate("The draft, model or request changed. Review a new request.")
        return false
    }

    fun prepare() {
        if (enabled != true || model == null || step != WriterStep.Task || editor.importing > 0 || editor.busy) return
        basis = editor.draft
        sender = editor.from
        val operation = task
        val expected = model
        val fingerprint = runtime.modelVersion.value
        val permissionAtPreview = access.revision(id)
        if (fingerprint != modelVersion || permissionAtPreview != permission) return
        val text = instruction.text.toString()
        run(WriterStep.Preparing) {
            val request = client.begin(id, basis, operation.name, text)
            if (!currentCoroutineContext().isActive || !current(request.expiresAt)) {
                forget(request.requestId)
                return@run
            }
            if (expected != model || fingerprint != modelVersion || permissionAtPreview != permission) {
                forget(request.requestId)
                throw MailError("conflict")
            }
            approvedModel = expected
            original = BodyParts(basis.body).message.trim()
            requestInstruction = text.trim()
            preview = request
            step = WriterStep.Preview
            expire(request.expiresAt)
        }
    }

    fun submit() {
        val approved = preview ?: return
        val weights = approvedModel ?: return
        if (step != WriterStep.Preview || !current(approved.expiresAt)) return
        run(WriterStep.Requesting) {
            if (!client.enabled(id) || !current(approved.expiresAt)) throw MailError("denied")
            val text = runtime.write(weights, approved)
            currentCoroutineContext().ensureActive()
            if (!current(approved.expiresAt)) return@run
            val result = client.finish(id, approved, basis, text)
            currentCoroutineContext().ensureActive()
            if (!current(result.expiresAt)) return@run
            proposal = result
            message = TextFieldState(result.message)
            step = WriterStep.Review
            observeWarnings(result, basis)
            expire(result.expiresAt)
        }
    }

    fun accept() {
        val answer = proposal ?: return
        val edited = message.text.toString()
        if (step != WriterStep.Review || problem != null || preview == null ||
            edited.isBlank() || unchanged || !current(answer.expiresAt)) return
        stopWarnings()
        run(WriterStep.Checking) {
            val checked = client.check(id, answer, basis, edited)
            currentCoroutineContext().ensureActive()
            if (current(answer.expiresAt)) editor.finishWriting(checked.body)
        }
    }

    private fun observeWarnings(answer: DeviceProposal, original: Draft) {
        stopWarnings()
        reviewWarnings.begin(answer.message, answer.warnings)
        reviewObserver = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            var previous = answer.message
            snapshotFlow { message.text.toString() }.collect { edited ->
                if (edited != previous) {
                    previous = edited
                    reviewWarnings.update(edited, current = {
                        proposal === answer && basis === original && step == WriterStep.Review &&
                            message.text.toString() == edited && preview != null && current(answer.expiresAt)
                    }) { client.preview(id, answer, original, edited).warnings }
                }
            }
        }
    }

    private fun stopWarnings() {
        reviewObserver?.cancel()
        reviewObserver = null
        reviewWarnings.cancel()
    }

    private suspend fun expire(at: Long) {
        delay((at - host.now()).coerceIn(0, 900) * 1000)
        invalidate("Expired. Review a new request.")
    }

    private fun forget(key: String) {
        host.scope.launch { try { client.cancel(id, key) } catch (_: MailError) {} }
    }

    private fun invalidate(reason: String?) {
        stopWarnings()
        work?.cancel()
        work = null
        preview?.let { forget(it.requestId) }
        preview = null
        requestInstruction = ""
        original = ""
        problem = reason
        step = if (proposal == null) WriterStep.Task else WriterStep.Review
    }

    fun changed() {
        if (step != WriterStep.Task) invalidate("The draft or conversation changed. Review a new request.")
    }

    fun restart() {
        proposal = null
        approvedModel = null
        message = TextFieldState()
        invalidate(null)
    }

    fun cancel() {
        closed = true
        observe.cancel()
        restart()
    }
}
