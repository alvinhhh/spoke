package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*

private const val fictional = "Use fictional text only. Don’t paste real mail or credentials."
private const val localService = "Use a service on this device with cloud forwarding off."
private const val localApproval = "I’ve checked that forwarding is off and accept the risk of cloud processing"

@Composable private fun Detail(text: String) =
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)

@Composable private fun Panel(content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(horizontal = Edge),
        verticalArrangement = Arrangement.spacedBy(12.dp), content = content)

@Composable private fun Destination(account: Account, endpoint: Endpoint, loopback: Boolean) {
    Heading(account.email)
    Text(listOf(endpoint.provider.title, endpoint.model).filter { it.isNotEmpty() }.joinToString(" · "))
    Text(endpoint.baseUrl, style = MaterialTheme.typography.bodyMedium)
    if (loopback) {
        Detail(localService)
        Detail("Spoke can’t verify whether this service forwards text or incurs charges.")
    } else Detail("This service processes requests off this device. Charges may apply.")
}

/** A new, unchecked approval for each operation. */
@Composable private fun Approval(
    processing: String, action: String, enabled: Boolean, needsNoTraining: Boolean = false,
    approve: (EndpointApproval) -> Unit,
) {
    var approval by remember(needsNoTraining) { mutableStateOf(EndpointApproval(false, false)) }
    ApprovalCheck(processing, approval.confirmCloud, enabled) {
        approval = approval.copy(confirmCloud = it)
    }
    ApprovalCheck("Accept any provider charges", approval.confirmBilling, enabled) {
        approval = approval.copy(confirmBilling = it)
    }
    if (needsNoTraining) {
        Detail("Use a private API account with data sharing for training off. Spoke can’t check that setting.")
        ApprovalCheck("This account keeps Gmail text out of training", approval.confirmNoTraining, enabled) {
            approval = approval.copy(confirmNoTraining = it)
        }
    }
    MainButton(action, enabled = enabled && approval.complete && (!needsNoTraining || approval.confirmNoTraining)) {
        val accepted = approval
        approval = EndpointApproval(false, false)
        approve(accepted)
    }
}

@Composable private fun ApprovalCheck(label: String, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    HStack(Modifier.fillMaxWidth().heightIn(min = 48.dp)
        .toggleable(checked, enabled, Role.Checkbox, onValueChange = change), verticalAlignment = Alignment.CenterVertically) {
        Checkbox(checked, null)
        Text(label, Modifier.padding(start = 12.dp))
    }
}

@Composable internal fun EndpointSettings(client: Endpoints, account: Account) = key(client, account) {
    var saved by remember { mutableStateOf<EndpointStatus?>(null) }
    var open by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    fun reload() {
        open = false
        saved = null
        failure = null
        refresh++
    }
    LaunchedEffect(refresh) {
        try { saved = client.status(account) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { failure = e.endpointProblem(account) }
    }
    val status = saved
    val label = when {
        status == null -> "Checking…"
        !status.eligible -> "Blocked. Replace or disconnect."
        !status.enabled || status.endpoint == null -> "Off"
        else -> "${status.endpoint.provider.title} · ${status.endpoint.model}"
    }
    Line(account.email, detail = failure ?: label, trailing = {
        if (failure != null) TextButton(onClick = ::reload) { Text("Retry") }
    }, onClick = if (status == null) null else ({ open = true }))
    if (open && status != null) EndpointForm(client, account, status, ::reload)
}

@Composable private fun EndpointForm(client: Endpoints, account: Account, saved: EndpointStatus, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    val providers = ModelProvider.entries.filter { !account.gmailDirectOnly || it.supportsLocal || it.gmailApiBase != null }
    val selected = saved.endpoint.takeIf { saved.enabled }
    var provider by remember { mutableStateOf(selected?.provider ?: ModelProvider.openai) }
    var choosing by remember { mutableStateOf(false) }
    var base by remember { mutableStateOf(TextFieldState(selected?.baseUrl.orEmpty())) }
    var model by remember { mutableStateOf(TextFieldState(selected?.model.orEmpty())) }
    val url = base.text.toString()
    var candidate by remember(provider, url) { mutableStateOf<EndpointStatus?>(null) }
    var models by remember(provider, url) { mutableStateOf<List<String>?>(null) }
    var error by remember(provider, url) { mutableStateOf<String?>(null) }
    var removing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    // Never use a saveable field for credentials. Changing destinations drops the pending key.
    val secret = remember(candidate?.endpointId, candidate?.endpoint?.provider, candidate?.endpoint?.baseUrl) { TextFieldState() }
    DisposableEffect(secret) { onDispose { secret.clearText() } }

    fun work(onFailure: () -> Unit = {}, block: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            try { block() }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { onFailure(); error = e.endpointProblem(account) }
            finally { busy = false }
        }
    }
    fun inspect() {
        val input = Endpoint(provider, model.text.trim().toString(), if (provider.custom) base.text.trim().toString() else "")
        // A failed model selection should retry inspection, never repeat the lookup.
        work(onFailure = { candidate = null }) { candidate = client.inspect(account, input) }
    }

    val route = candidate
    val endpoint = route?.endpoint
    val lookup = endpoint?.model?.isEmpty() == true
    key(account, route, client.selection(account)) {
        Sheet(close, if (route == null) "Model provider" else if (lookup) "Review model lookup" else "Review setup") {
            val focus = LocalFocusManager.current
            Panel {
                if (route == null || endpoint == null) {
                    val urlFocus = remember { FocusRequester() }
                    fun review() {
                        if (busy) return
                        if (provider.custom && base.text.isBlank()) {
                            urlFocus.requestFocus()
                            return
                        }
                        focus.clearFocus()
                        inspect()
                    }
                    Heading(account.email)
                    if (!saved.eligible) saved.endpoint?.let {
                        Detail("Blocked · ${it.provider.title} · ${it.model}")
                        Detail(it.baseUrl)
                    }
                    if (account.gmailDirectOnly) Detail("For Gmail, use OpenAI or Anthropic with training off, or a local model with forwarding off.")
                    Line("Provider", inset = 0.dp, detail = provider.title, onClick = if (busy) null else ({
                        focus.clearFocus()
                        choosing = true
                    }))
                    if (provider.custom) OutlinedTextField(base, Modifier.fillMaxWidth().focusRequester(urlFocus), enabled = !busy,
                        label = { Text("API base URL") }, supportingText = {
                            Text(if (account.gmailDirectOnly) "Use loopback, such as http://127.0.0.1:8080/v1. Leave credentials out."
                                else "Use HTTPS outside loopback. Leave credentials out.")
                        },
                        lineLimits = TextFieldLineLimits.SingleLine, keyboardOptions = KeyboardOptions(
                            autoCorrectEnabled = false, keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next))
                    OutlinedTextField(model, Modifier.fillMaxWidth(), enabled = !busy,
                        label = { Text("Model ID") }, placeholder = { Text("Leave blank to list models") },
                        lineLimits = TextFieldLineLimits.SingleLine,
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
                        onKeyboardAction = { review() })
                    MainButton(if (model.text.isBlank()) "Review model lookup" else "Review setup",
                        enabled = !busy && (!provider.custom || base.text.isNotBlank()), onClick = ::review)
                    if (saved.endpoint != null) TextButton(onClick = { focus.clearFocus(); removing = true }, enabled = !busy) { Text("Disconnect") }
                } else {
                    Destination(account, endpoint, route.loopback)
                    Detail(if (lookup) "Requests the model list once. No mail is included. A listed model may still deny access."
                        else "Saving sends no mail. You approve each request separately.")
                    if (account.sample) Detail(fictional)
                    val reuse = saved.canReuseKeyFor(route)
                    OutlinedSecureTextField(secret, Modifier.fillMaxWidth().maskCredential(secret), enabled = !busy,
                        label = { Text(if (route.loopback) "Local service key (optional)" else "API key") },
                        textObfuscationMode = TextObfuscationMode.Hidden,
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                        onKeyboardAction = { focus.clearFocus() },
                        supportingText = { Text(when {
                            reuse -> "Leave blank to keep the saved key, if any."
                            route.loopback -> "Don’t enter a cloud provider key."
                            else -> "Required for cloud providers."
                        }) })
                    val processing = when {
                        route.loopback -> localApproval
                        lookup -> "Allow this cloud service to receive the model list request"
                        else -> "Allow cloud processing of text I approve for this mailbox"
                    }
                    Approval(processing, if (lookup) "Request models" else "Save provider",
                        !busy && (reuse || route.loopback || secret.text.isNotBlank())) { approval ->
                        focus.clearFocus()
                        work {
                            val key = secret.text.trim().toString().ifEmpty { null }
                            if (lookup) {
                                val items = client.discover(account, route, key, approval)
                                if (items.isEmpty()) error = "No models returned. Enter a model ID manually."
                                else models = items
                            } else { client.setup(account, saved, route, key, approval); close() }
                        }
                    }
                    if (!busy) TextButton(onClick = { focus.clearFocus(); candidate = null; error = null }) { Text("Edit provider") }
                }
                error?.let { Problem(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                TextButton(onClick = close) { Text("Cancel") }
            }
        }
    }
    if (choosing) Choice("Provider", providers.map { it to it.title }, provider, dismiss = { choosing = false }) {
        if (provider != it) { provider = it; model = TextFieldState(); base = TextFieldState() }
    }
    models?.let { items ->
        Choice("Model", items.map { it to it }, null, dismiss = { models = null }) {
            model = TextFieldState(it)
            inspect()
        }
    }
    if (removing) Confirm("Disconnect provider?", "Remove the saved key for ${account.email} and cancel pending suggestions. Charges may still apply.",
        "Disconnect", { removing = false }) { work { client.disconnect(account, saved); close() } }
}

@Composable internal fun EndpointComposer(editor: Editor, writer: EndpointWriter, clock: Clock) {
    val step = writer.step
    if (step == WriterStep.Requesting) return // The draft stays editable while the provider works.
    val title = when (step) {
        WriterStep.Task, WriterStep.Preparing -> "Ask a model"
        WriterStep.Preview -> "Review request"
        else -> "Review suggestion"
    }
    key(writer, title) {
        Sheet(editor::stopWriting, title) {
            Panel {
                writer.problem?.let { Problem(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
                when (step) {
                    WriterStep.Task, WriterStep.Preparing -> WritingOptions(editor, writer)
                    WriterStep.Preview -> writer.preview?.let { preview ->
                        Destination(editor.account, preview.endpoint, preview.loopback)
                        if (editor.account.sample) Detail(fictional)
                        Heading("Instructions")
                        SelectionContainer { Text(preview.instructions) }
                        Heading("Prompt")
                        SelectionContainer { Text(preview.prompt) }
                        SourceCounts(preview)
                        Detail("Expires ${clock.full(preview.expiresAt)}. Stopping after submission can’t reverse transmission or charges.")
                        key(preview.requestId, editor.account, editor.from, editor.draft, writer.currentEndpoint) {
                            val processing = if (preview.loopback) localApproval
                                else "Share these instructions and prompt with this cloud service"
                            Approval(processing, "Request suggestion", true,
                                needsNoTraining = editor.account.gmailDirectOnly && !preview.loopback, approve = writer::submit)
                        }
                        TextButton(onClick = writer::restart) { Text("Edit instructions") }
                    }
                    WriterStep.Review, WriterStep.Checking -> ProposedChange(editor, writer, clock)
                    WriterStep.Requesting -> Unit
                }
                TextButton(onClick = editor::stopWriting) { Text("Dismiss") }
            }
        }
    }
}

@Composable private fun WritingOptions(editor: Editor, writer: EndpointWriter) {
    var choosing by remember { mutableStateOf(false) }
    val task = writer.task
    val ready = writer.step == WriterStep.Task
    Heading(editor.account.email)
    if (editor.account.sample) Detail(fictional)
    else if (writer.currentEndpoint?.loopback == true) Detail(localService)
    Line("Task", inset = 0.dp, detail = task.title) { if (ready) choosing = true }
    if (choosing) Choice("Task", WritingTask.entries.map { it to it.title }, task, dismiss = { choosing = false }) { writer.task = it }
    val required = task == WritingTask.changeTone || task == WritingTask.translate
    OutlinedTextField(writer.instruction, Modifier.fillMaxWidth(), enabled = ready,
        label = { Text(when (task) {
            WritingTask.translate -> "Target language"
            WritingTask.changeTone -> "Tone"
            else -> "Instructions (optional)"
        }) })
    Detail(if (task == WritingTask.write) "Writing can include the subject and conversation excerpts." else "Uses the draft text and instructions.")
    MainButton("Preview request", enabled = ready && (!required || writer.instruction.text.isNotBlank()), onClick = writer::prepare)
}

@Composable private fun SourceCounts(preview: RequestPreview) {
    val count = preview.sources.size
    Detail("$count ${if (count == 1) "message" else "messages"} included · ${preview.omitted} omitted · " +
        "${preview.withheld} ${if (preview.withheld == 1) "line" else "lines"} withheld" +
        if (preview.shortened) " · Latest message shortened" else "")
}

@Composable private fun ApprovedSources(preview: RequestPreview) {
    if (preview.sources.isEmpty() && preview.omitted == 0 && preview.withheld == 0) return
    Heading("Conversation excerpts sent")
    SourceCounts(preview)
    Column(Modifier.fillMaxWidth()) {
        preview.sources.forEachIndexed { index, source ->
            var expanded by remember(preview, index) { mutableStateOf(index == preview.sources.lastIndex) }
            val title = "Message ${index + 1} · ${if (source.own) "You" else "Correspondent"}"
            TextButton(onClick = { expanded = !expanded }, modifier = Modifier.fillMaxWidth().semantics {
                stateDescription = if (expanded) "Expanded" else "Collapsed"
            }) {
                Text(title, Modifier.weight(1f))
                Text(if (expanded) "Hide" else "Show")
            }
            if (expanded) SelectionContainer {
                Text(source.text, Modifier.fillMaxWidth().padding(bottom = 8.dp), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

@Composable private fun ProposedChange(editor: Editor, writer: EndpointWriter, clock: Clock) {
    val result = writer.proposal ?: return
    val preview = writer.reviewPreview
    val ready = preview != null && writer.step == WriterStep.Review
    Heading("Current draft")
    SelectionContainer { Text(editor.draft.body.ifEmpty { "Empty draft" }) }
    Heading("Suggested draft")
    SelectionContainer { Text(result.text) }
    Detail(writingReviewNote(writer.message.text.toString() != result.message))
    result.warnings.forEach {
        Problem("${writingWarningLabel(it.kind)} — ${it.text}")
    }
    if (preview != null) ApprovedSources(preview)
    else if (writer.problem == null) Problem("The draft or model provider changed. Review a new request.")
    OutlinedTextField(writer.message, Modifier.fillMaxWidth(), readOnly = !ready,
        label = { Text("Edit suggested message") }, supportingText = { Text("Signature and quoted text stay in the draft.") })
    if (preview != null) {
        Detail("Expires ${clock.full(result.expiresAt)}")
        MainButton("Use this text", enabled = ready && writer.message.text.isNotBlank(), onClick = writer::accept)
    } else MainButton("New preview", onClick = writer::restart)
}
