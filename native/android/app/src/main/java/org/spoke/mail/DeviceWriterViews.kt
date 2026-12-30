package org.spoke.mail

import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import androidx.compose.runtime.saveable.rememberSaveable

private fun WriterModelError.messageForWriter(): String = when (reason) {
    WriterModelError.Reason.access -> "File access was denied. Choose the model again."
    WriterModelError.Reason.unreadable -> "Can’t read the model. Save a copy to this device first."
    WriterModelError.Reason.notModel -> "Choose a LiteRT-LM model with the .litertlm format."
    WriterModelError.Reason.incomplete -> "The file is incomplete. Choose the full model."
    WriterModelError.Reason.tooLarge -> "Choose a model under 4 GiB."
    WriterModelError.Reason.space -> "Free up space for the model and at least 256 MiB more."
    WriterModelError.Reason.storage -> "Couldn’t update model storage. Check the available space."
    WriterModelError.Reason.changed -> "The model changed. Check the current model before continuing."
    WriterModelError.Reason.download -> "Download interrupted. Try again or choose a model file."
    WriterModelError.Reason.unexpectedHost -> "The model host changed. Choose a trusted model file instead."
    WriterModelError.Reason.checksum -> "This download didn’t match the verified model. It wasn’t installed."
    WriterModelError.Reason.damaged -> "The installed model is damaged. Replace it with a fresh copy."
}

@Composable private fun Explanation(text: String) =
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)

private const val QWEN = "Qwen3 0.6B"
private const val MIB = 1_048_576L
private val WriterModel.summary get() = if (this == ExampleModelDownload.model) "$QWEN · ${bytes / MIB} MiB"
    else "${bytes / MIB} MiB · SHA-256 ${sha256.take(12)}"

@Composable internal fun DeviceModelSettings(
    access: DevicePermissions, accounts: List<Account>, transfer: WriterInstallation,
) {
    val runtime = access.runtime
    val version by runtime.modelVersion.collectAsState()
    var model by remember(runtime) { mutableStateOf<WriterModel?>(null) }
    var loaded by remember(runtime) { mutableStateOf(false) }
    var manage by rememberSaveable { mutableStateOf(transfer.active) }
    var readError by remember { mutableStateOf<String?>(null) }
    val issue = transfer.failure?.messageForWriter() ?: readError
    var askDownload by rememberSaveable { mutableStateOf(false) }
    val downloaded by transfer.progress.collectAsState()
    val example = ExampleModelDownload.model
    val canDownload = Build.VERSION.SDK_INT >= 34
    var removing by remember { mutableStateOf<WriterModel?>(null) }
    LaunchedEffect(runtime, version) {
        try { model = runtime.current(); loaded = true; readError = null }
        catch (e: CancellationException) { throw e }
        catch (_: Exception) { loaded = false; readError = "Couldn’t read the installed model." }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) transfer.install(runtime, uri)
    }
    Line("On-device model", detail = when {
        transfer.active -> "Updating…"
        !loaded -> issue ?: "Checking…"
        else -> model?.summary ?: if (canDownload) "Download or import" else "Import from file"
    }) { manage = true }
    if (!manage) return
    fun close() {
        transfer.cancel()
        askDownload = false
        manage = false
    }
    Sheet(::close, "On-device model") {
        Column(Modifier.fillMaxWidth().padding(horizontal = Edge), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            model?.let { installed ->
                Heading(if (installed == example) QWEN else "Installed model")
                SelectionContainer {
                    Text("${installed.bytes / 1_048_576} MiB · SHA-256\n${installed.sha256}",
                        style = MaterialTheme.typography.bodyMedium)
                }
            }
            if (model == null) Explanation(if (canDownload)
                "Download a writing model or import a trusted .litertlm file. Allow each mailbox separately."
                else "Import a trusted .litertlm file. Allow each mailbox separately.")
            issue?.let { Problem(it) }
            if (transfer.active) {
                val bytes = downloaded
                if (bytes == null) LinearProgressIndicator(Modifier.fillMaxWidth())
                else {
                    LinearProgressIndicator(progress = { (bytes.toFloat() / example.bytes).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth())
                    Explanation(if (bytes == example.bytes) "Checking download…" else
                        "${bytes / MIB} of ${example.bytes / MIB} MiB")
                }
                TextButton(onClick = { transfer.cancel() }) { Text("Cancel") }
            } else {
                if (canDownload && model != example) {
                    MainButton("Download $QWEN · ${example.bytes / MIB} MiB", enabled = loaded) { askDownload = true }
                }
                TextButton(onClick = { picker.launch(arrayOf("*/*")) }) {
                    Text(if (model == null) "Choose model file" else "Replace from file")
                }
                model?.let { installed ->
                    TextButton(onClick = { removing = installed }) { Text("Remove model") }
                }
            }
            Heading("Allow writing in")
            accounts.forEach { account -> key(access, account.id) {
                DeviceConsent(access, account)
            } }
            if (!transfer.active) TextButton(onClick = ::close) { Text("Done") }
        }
    }
    if (canDownload && askDownload) {
        val replacing = if (model == null) "" else " This replaces the model for all mailboxes."
        Confirm("Download $QWEN?", "Hugging Face and its file host receive your IP address and the model request. " +
            "No mail is sent. The download uses ${example.bytes / MIB} MiB of data.$replacing",
            "Download", { askDownload = false }) {
            transfer.download(runtime)
        }
    }
    removing?.let { expected ->
        Confirm("Remove model?", "Writing with this model will stop in all mailboxes on this device. Drafts stay as they are.",
            "Remove", { removing = null }) { transfer.remove(runtime, expected) }
    }
}

@Composable private fun DeviceConsent(access: DevicePermissions, account: Account) {
    var enabled by remember { mutableStateOf<Boolean?>(null) }
    var failed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(access, account.id) {
        access.changes(account.id).collect {
            try { enabled = access.client.enabled(account.id); failed = false }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { failed = true }
        }
    }
    Line(account.email, inset = 0.dp, trailing = {
        Switch(enabled == true, enabled = !busy && enabled != null, onCheckedChange = { value ->
            if (!busy) {
                busy = true
                scope.launch(start = CoroutineStart.UNDISPATCHED) {
                    try { access.set(account.id, value); enabled = value; failed = false }
                    catch (e: CancellationException) { throw e }
                    catch (_: Exception) { failed = true }
                    finally { busy = false }
                }
            }
        }, modifier = Modifier.semantics { contentDescription = "Allow on-device writing for ${account.email}" })
    })
    if (failed) Problem("Couldn’t read or update this permission. Reopen model settings.")
}

@Composable internal fun DeviceComposer(editor: Editor, writer: DeviceWriter, clock: Clock) {
    val step = writer.step
    if (step == WriterStep.Requesting) return
    val title = when (step) {
        WriterStep.Task, WriterStep.Preparing -> "Write on this device"
        WriterStep.Preview -> "Review request"
        else -> "Review suggestion"
    }
    key(writer, title) {
        Sheet(editor::stopWriting, title) {
            Column(Modifier.widthIn(max = 460.dp).fillMaxWidth().padding(horizontal = Edge),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Heading(editor.from)
                writer.problem?.let { Problem(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
                when (step) {
                    WriterStep.Task, WriterStep.Preparing -> DeviceTask(editor, writer)
                    WriterStep.Preview -> writer.preview?.let { request ->
                        Explanation("On this device · ${writer.model?.summary.orEmpty()}")
                        Heading("Instructions")
                        SelectionContainer { Text(request.instructions) }
                        Heading("Prompt")
                        SelectionContainer { Text(request.prompt) }
                        Limits(request)
                        Explanation("Expires ${clock.full(request.expiresAt)}")
                        MainButton("Generate on device", onClick = writer::submit)
                        TextButton(onClick = writer::restart) { Text("Edit instructions") }
                    }
                    WriterStep.Review, WriterStep.Checking -> DeviceReview(editor, writer, clock)
                    WriterStep.Requesting -> Unit
                }
                TextButton(onClick = editor::stopWriting) { Text("Dismiss") }
            }
        }
    }
}

@Composable private fun DeviceTask(editor: Editor, writer: DeviceWriter) {
    val ready = writer.step == WriterStep.Task
    val model = writer.model
    when {
        writer.enabled == null -> if (writer.problem == null) LinearProgressIndicator(Modifier.fillMaxWidth())
        model == null -> Explanation("Download or import a model in Settings → On-device model.")
        writer.enabled == false -> {
            Explanation("Allow writing for ${editor.account.email}? The model runs on this device. You’ll review the draft text and conversation excerpts before each request.")
            MainButton("Allow for this mailbox", enabled = ready, onClick = writer::allow)
        }
        else -> {
            var choosing by remember { mutableStateOf(false) }
            val task = writer.task
            Line("Task", inset = 0.dp, detail = task.title) { if (ready) choosing = true }
            if (choosing) Choice("Task", WritingTask.entries.map { it to it.title }, task, dismiss = { choosing = false }) {
                writer.task = it
            }
            val required = task == WritingTask.changeTone || task == WritingTask.translate
            OutlinedTextField(writer.instruction, Modifier.fillMaxWidth(), enabled = ready,
                label = { Text(when (task) {
                    WritingTask.translate -> "Target language"
                    WritingTask.changeTone -> "Tone"
                    else -> "Instructions (optional)"
                }) })
            MainButton("Preview request", enabled = ready && (!required || writer.instruction.text.isNotBlank()),
                onClick = writer::prepare)
        }
    }
}

@Composable private fun Limits(request: DeviceRequest) {
    val limits = listOfNotNull(
        if (request.omitted > 0) "Messages omitted: ${request.omitted}" else null,
        if (request.withheld > 0) "Sensitive lines removed: ${request.withheld}" else null,
        if (request.shortened) "Latest message shortened" else null,
    )
    if (limits.isNotEmpty()) Explanation(limits.joinToString(" · "))
}

@Composable private fun DeviceReview(editor: Editor, writer: DeviceWriter, clock: Clock) {
    val result = writer.proposal ?: return
    val request = writer.preview
    val ready = request != null && writer.step == WriterStep.Review && writer.problem == null
    Explanation("On this device · ${writer.approvedModel?.summary.orEmpty()}")
    Heading("Current draft")
    SelectionContainer { Text(editor.draft.body.ifEmpty { "Empty draft" }) }
    Heading("Suggested message")
    OutlinedTextField(writer.message, Modifier.fillMaxWidth().testTag("device-review-text"), readOnly = !ready,
        label = { Text("Edit suggestion") }, lineLimits = androidx.compose.foundation.text.input.TextFieldLineLimits.MultiLine(3, 12))
    val tail = result.text.removePrefix(result.message)
    if (tail.isNotBlank()) Explanation(tail.trimStart())
    Column(Modifier.testTag("device-review-warnings").semantics { liveRegion = LiveRegionMode.Polite }) {
        if (ready && writer.unchanged) Problem("The text matches the draft. Edit it or start over.")
        else if (ready && writer.repeatsInstruction) Problem("The suggestion repeats the instructions. Check the wording.")
        if (writer.warningsPending) Explanation("Checking edited message…")
        writer.warningProblem?.let { Explanation(it) }
        writer.warnings.forEach {
            Problem("${writingWarningLabel(it.kind)} — ${it.text}")
        }
    }
    if (request != null) {
        Limits(request)
        if (request.sources.isNotEmpty()) Heading("Excerpts used")
        request.sources.forEachIndexed { index, source ->
            var expanded by remember(request, source.id) { mutableStateOf(index == request.sources.lastIndex) }
            Line("Message ${index + 1} · ${if (source.own) "You" else "Correspondent"}", inset = 0.dp,
                detail = if (expanded) "Hide" else "Show") { expanded = !expanded }
            if (expanded) SelectionContainer { Text(source.text, style = MaterialTheme.typography.bodyMedium) }
        }
    }
    if (ready) {
        val review = if (writer.task == WritingTask.translate)
            "Check for untranslated words and changes in meaning."
        else "Check names, dates and who will do what."
        Explanation("$review Expires ${clock.full(result.expiresAt)}.")
    }
    Box(Modifier.testTag("device-review-accept").semantics(mergeDescendants = true) {}) {
        MainButton("Replace message", enabled = ready && writer.message.text.isNotBlank() && !writer.unchanged, onClick = writer::accept)
    }
    TextButton(enabled = writer.step != WriterStep.Checking, onClick = writer::restart) { Text("Start over") }
}
