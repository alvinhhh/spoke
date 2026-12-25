package org.spoke.mail

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp

private val live = Modifier.semantics { liveRegion = LiveRegionMode.Polite }

/**
 * Asks the paired computer for a reply: what it should say, the request to approve, and the answer to check.
 * It belongs on screen for as long as there is a [writer]. While the computer writes it shows nothing, but keeps the request open.
 */
@Composable internal fun PairingComposer(editor: Editor, writer: PairingWriter, clock: Clock, now: Long, close: () -> Unit) {
    PairingForeground(writer.presence)
    val step = writer.step
    if (step == WriterStep.Requesting) return // The draft stays in view meanwhile.
    val title = when (step) {
        WriterStep.Task, WriterStep.Preparing -> "Write with paired computer"
        WriterStep.Preview -> "Review request"
        else -> "Review suggestion"
    }
    // What happens once someone has agreed to lose their changes to a suggestion.
    var leaving by remember(writer) { mutableStateOf<(() -> Unit)?>(null) }
    var round by remember(writer) { mutableIntStateOf(0) }
    fun leave(action: () -> Unit) { if (writer.edited) leaving = action else action() }
    key(writer, title, round) {
        // A sheet that was swiped away does not come back, so a new one takes its place below the question.
        Sheet({ if (writer.edited) round++; leave(close) }, title) {
            Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(horizontal = Edge), Arrangement.spacedBy(12.dp)) {
                writer.problem?.let { Problem(it, live) }
                when (step) {
                    WriterStep.Task, WriterStep.Preparing -> AskStep(editor.account, writer)
                    WriterStep.Preview -> writer.request?.let { RequestStep(writer, it, clock) }
                    else -> writer.proposal?.let { SuggestionStep(editor, writer, it, clock, now) { leave(writer::restart) } }
                }
                TextButton(onClick = { leave(close) }, Flush) { Text(if (writer.consenting) "Not now" else "Dismiss") }
            }
        }
    }
    leaving?.let { Confirm("Discard your changes?", "Your changes to the suggested message are not saved.", "Discard", { leaving = null }, "Keep", it) }
}

/** First whether this mailbox may ask the computer at all, then what the reply should say. */
@Composable private fun AskStep(account: Account, writer: PairingWriter) {
    Heading(account.email)
    val status = writer.status
    if (status == null) {
        if (writer.unread) TextButton(onClick = writer::retry, Flush) { Text("Try again") } else Waiting("Reading pairing")
        return
    }
    val device = status.device
    if (device == null) { PairingNote("Open Settings and choose Paired computer to connect one."); return }
    Text(device.label)
    if (writer.consenting) {
        PairingNote("If you allow this, the mailbox can send your instructions and excerpts from the conversation to this computer. " +
            "You see and approve them each time. The draft, its subject and its files stay on this phone.")
        PairingNote("You can turn it off here or in Settings.")
        MainButton("Allow for this mailbox", enabled = !writer.busy) { writer.permit(true) }
        return
    }
    val ready = writer.step == WriterStep.Task && !writer.busy
    PairingConnection(writer.reach)
    OutlinedTextField(writer.instruction, Modifier.fillMaxWidth(), enabled = ready, label = { Text("What should the reply say?") },
        supportingText = { Text(if (writer.tooLong) "Too long. Shorten it." else "Leave it empty for a short reply.") }, isError = writer.tooLong,
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences))
    MainButton("Preview request", enabled = ready && !writer.tooLong, onClick = writer::prepare)
    TextButton(onClick = { writer.permit(false) }, Flush, ready) { Text("Turn off for this mailbox") }
}

/** Everything the computer would get, word for word. */
@Composable private fun RequestStep(writer: PairingWriter, request: PairedRequest, clock: Clock) {
    PairingNote("To ${request.device.label}")
    Heading("Instructions")
    SelectionContainer { Text(request.brief.instruction.ifEmpty { "None" }) }
    Heading("From the conversation")
    if (request.brief.excerpts.isEmpty()) Text("Nothing")
    request.brief.excerpts.forEach { excerpt ->
        Column {
            PairingNote(if (excerpt.mine) "You wrote" else "They wrote")
            SelectionContainer { Text(excerpt.text) }
        }
    }
    PairingNote("Only the text below goes to the computer. Approve the request there, too. It expires ${clock.full(request.expiresAt)}, " +
        "or when you change the draft or leave Spoke.")
    MainButton("Approve request") { writer.approve(request) }
    TextButton(onClick = writer::restart, Flush) { Text("Edit instructions") }
}

private val EndpointWarning.label get() = when (kind) {
    "amount" -> "Check amount"
    "link" -> "Check link or address"
    "attachment" -> "No attachment"
    "placeholder" -> "Fill in"
    "commitment" -> "Check commitment"
    else -> "Check detail"
}

/** The draft as it is and the message that would go into it. Nothing changes until someone uses the text. */
@Composable private fun SuggestionStep(
    editor: Editor, writer: PairingWriter, result: PairedProposal, clock: Clock, now: Long, restart: () -> Unit,
) {
    val usable = writer.problem == null
    val ready = usable && writer.step == WriterStep.Review
    Heading("Your draft now")
    SelectionContainer { Text(editor.draft.body.trim().ifEmpty { "Empty" }) }
    OutlinedTextField(writer.message, Modifier.fillMaxWidth(), readOnly = !ready, label = { Text("Suggested message") },
        supportingText = { Text("Replaces what you wrote. Signature and quoted text stay.") },
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences))
    result.warnings.forEach { Problem("${it.label}: ${it.text}") }
    PairingNote("Check details before using this text. Warnings can miss errors.")
    Sources(writer.sources, clock, now)
    if (usable) {
        PairingNote("Expires ${clock.full(result.expiresAt)}")
        MainButton("Use this text", enabled = ready && writer.message.text.isNotBlank(), onClick = writer::accept)
    } else MainButton("New request", onClick = restart)
}

/** Takes the place of the composer's buttons for as long as there is a [writer]. */
@Composable internal fun PairingBar(writer: PairingWriter, stop: () -> Unit) {
    val waiting = writer.step == WriterStep.Requesting
    ActionBar(Arrangement.SpaceBetween) {
        // A phone that goes to sleep leaves Spoke, and that ends the request.
        Text(if (waiting) "Approve the request on your computer" else "Writing with your computer",
            (if (waiting) live.keepScreenOn() else live).padding(horizontal = 12.dp), style = MaterialTheme.typography.bodyMedium)
        TextButton(onClick = stop) { Text("Stop") }
    }
}
