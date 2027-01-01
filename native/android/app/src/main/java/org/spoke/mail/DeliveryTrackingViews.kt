package org.spoke.mail

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

private const val SCHEME = "https://"
private const val FOOTER = "“Sent with Spoke” footer"
/** What a person recognizes an image service by. */
private fun serviceName(origin: String) = origin.removePrefix(SCHEME)

/** The exact choices in the review are also checked when queuing. */
@Composable internal fun SeparateDelivery(options: TrackingSettings) {
    val image = when {
        !options.pixel -> "Image tracking off"
        options.sample -> "Simulated image loads"
        else -> "Each copy has its own tracking image" +
            options.origin?.let { " from ${serviceName(it)}" }.orEmpty() + ". Mail apps and scanners can load it."
    }
    val receipt = if (options.receipt) "Read receipts on" else "Read receipts off"
    val footer = if (options.spokeFooter) "$FOOTER on" else "$FOOTER off"
    Column {
        Text(image)
        Text(receipt)
        Text(footer)
    }
}

@Composable private fun TrackingNote(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

@Composable private fun TrackingSwitch(title: String, on: Boolean, enabled: Boolean, detail: String? = null, inset: Dp = Edge, change: (Boolean) -> Unit) =
    Line(title, Modifier.toggleable(on, enabled, Role.Switch, onValueChange = change), detail, inset = inset, trailing = {
        Switch(on, onCheckedChange = null, Modifier.padding(start = 16.dp), enabled = enabled)
    })

// Settings

/** One mailbox in the list of settings. */
@Composable internal fun TrackingLine(vm: Mailbox, account: Account, open: () -> Unit) {
    val state = vm.tracking.of(account)
    LaunchedEffect(state) { state.load() }
    val settings = state.shown
    Line(vm.labels.getValue(account.id), detail = when {
        state.saving != null -> "Saving…"
        settings == null -> state.unread?.let { MailError(it).description }
        settings.pixel && settings.receipt -> "Image loads and read receipts"
        settings.pixel -> "Image loads"
        settings.receipt -> "Read receipts"
        else -> "Nothing tracked"
    }, onClick = open)
}

/** What new mail from one mailbox asks for, and what was recorded for mail it has sent. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun TrackingPage(vm: Mailbox, account: Account, messages: SnackbarHostState, modifier: Modifier = Modifier, close: () -> Unit) {
    val state = vm.tracking.of(account)
    val opens = vm.opens.of(account)
    val clock = rememberClock()
    val list = rememberLazyListState()
    var connecting by rememberSaveable { mutableStateOf(false) }
    var showingOpens by remember(account.id) { mutableStateOf(false) }
    var leaving by remember(state) { mutableStateOf(false) }
    val saving = state.saving != null
    val leave: () -> Unit = {
        if (!leaving) {
            if (state.saving == null) close() else leaving = true
        }
    }
    // Back should not hide a failed opt-out. A successful save completes the requested navigation.
    if (leaving) LaunchedEffect(saving) {
        if (!saving) {
            leaving = false
            if (state.unsaved == null) { close(); return@LaunchedEffect }
        }
        list.scrollToItem(0)
    }
    LaunchedEffect(state) { state.load() }
    LaunchedEffect(opens, vm.accounts) { opens.select(account.id, vm.accounts, force = true) }
    BackHandler(onBack = leave)
    Scaffold(modifier, topBar = {
        Bar(list.canScrollBackward) {
            TopAppBar(title = { Text("Delivery options", Modifier.semantics { heading() }) }, navigationIcon = {
                Action(Icons.AutoMirrored.Outlined.ArrowBack, "Back", Modifier.padding(start = 4.dp), onClick = leave)
            })
            state.missedStop?.let { image ->
                key(state, image) {
                    val more = state.missedStopCount - 1
                    Column(Modifier.padding(horizontal = Edge).semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }) {
                        Text(image.copyLabel ?: image.subject.ifBlank { "No subject" }, maxLines = 1,
                            overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall)
                        Problem(if (more == 0) "Couldn’t stop tracking for this message."
                            else "Couldn’t stop tracking for this message and $more more.", action = "Dismiss") {
                            state.dismissMissedStop(image)
                        }
                    }
                }
            }
        }
    }, snackbarHost = { SnackbarHost(messages) }) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding()), list, PaddingValues(bottom = padding.calculateBottomPadding() + 24.dp)) {
            item("defaults") {
                TrackingDefaults(state, account, sheet = connecting, leaving = leaving) {
                    if (state.canEditService) { state.forgetProblem(); connecting = true }
                }
            }
            if (opens.enabled) item("opens") { Line("Recent opens", onClick = if (saving) null else ({ showingOpens = true })) }
            if (!account.sample) {
                item("about") {
                    Column(Modifier.fillMaxWidth().padding(horizontal = Edge).padding(top = 24.dp), Arrangement.spacedBy(4.dp)) {
                        Heading("Tracked messages")
                        TrackingNote("A load does not prove that someone read the message. Scanners, privacy proxies and forwarded copies can load the image. " +
                            "Mail apps can block or cache it.")
                        TrackingNote("Results change only when you check them.")
                    }
                }
                val images = state.images
                if (images?.isEmpty() == true) item("empty") { Empty("No tracked messages") }
                items(images.orEmpty(), { it.eventId }) { image ->
                    // A focused action must never be rebound to a new check result or a deletion retry.
                    key(state, image) { ImageRow(state, image, clock, vm.minute) }
                }
                // One problem at a time. If the settings could not be read either, the top of the page says so.
                val problem = state.unlisted.takeIf { state.unread == null }
                if (problem != null) item("problem") {
                    Problem("The list may be out of date. ${MailError(problem).description}", Modifier.padding(horizontal = Edge), "Try again", perform = state::load)
                } else if (state.more) item("more") {
                    TextButton(state::loadMore, Modifier.padding(horizontal = Edge - 12.dp, vertical = 8.dp), !state.reading) {
                        Text(if (state.reading) "Loading…" else "Load more")
                    }
                }
            }
        }
    }
    if (connecting && !account.sample) ServiceSheet(state) {
        // Address validation belongs to this sheet. A failed write still matters after dismissal.
        if (state.unsaved == "invalid") state.forgetProblem()
        connecting = false
    }
    if (showingOpens) RecentOpensSheet(vm, opens) { showingOpens = false }
    DisposableEffect(state) { onDispose { state.cancelStop() } }
    state.confirming?.let { image ->
        key(state, image.eventId, image.origin, image.recipient, image.recipientCount) {
            Confirm(if (image.recipientCount > 1) "Stop tracking for everyone?" else "Stop tracking this message?",
                "The service is asked to delete the image. " +
                    (if (image.state.sent) "A load recorded here is deleted too. The message itself does not change."
                    else "If the message has not been sent yet, it goes out without an image.") + " This cannot be undone.",
                "Stop tracking", state::cancelStop, actionDetail = image.copyLabel) { state.stop(image) }
        }
    }
}

@Composable private fun TrackingDefaults(state: MailboxTracking, account: Account, sheet: Boolean, leaving: Boolean, service: () -> Unit) {
    val edge = Modifier.padding(horizontal = Edge)
    Column(Modifier.fillMaxWidth()) {
        // The address stays complete here, because these settings belong to this mailbox only.
        Heading("New messages from ${account.email}", edge.padding(top = 8.dp, bottom = 4.dp))
        state.unread?.let { Problem(MailError(it).description, edge, "Try again", perform = state::load) }
        val shown = state.shown
        if (shown != null) {
            val origin = shown.origin
            if (account.sample) {
                TrackingSwitch("Show sample opens", shown.pixel, state.canToggle,
                    "Simulated image loads; no service is contacted", change = state::showSampleOpens)
            } else {
                Line("Image service", detail = origin?.let(::serviceName) ?: "Not set up", onClick = if (state.canEditService) service else null)
                if (origin != null) TrackingSwitch("Track image loads", shown.pixel, state.canToggle, "Adds an invisible image to each message", change = state::trackImages)
            }
            TrackingSwitch("Request read receipts", shown.receipt, state.canToggle, "Recipients or their mail apps can decline", change = state::requestReceipts)
            TrackingSwitch(FOOTER, shown.spokeFooter, state.canToggle, "Links to the Spoke website", change = state::includeFooter)
        }
        val live = edge.semantics { liveRegion = LiveRegionMode.Polite }
        if (state.slow || leaving && state.saving != null) TrackingNote("Saving…", live)
        // The sheet shows it while it is open.
        if (!sheet) state.unsaved?.let { Problem("Not saved. ${settingsTrouble(it)}", live) }
        if (!account.sample) TrackingNote("You can change these options while writing a message.", edge.padding(top = 4.dp))
    }
}

/** Nothing is stored before the main button is pressed. Storing does not contact the service. */
@Composable private fun ServiceSheet(state: MailboxTracking, close: () -> Unit) {
    val current = state.settings ?: return
    val known = current.origin
    val hosted = state.hostedOrigin.takeIf { state.unread == null }
    val address = rememberTextFieldState(known ?: SCHEME)
    // What the switch was set to, with the address that was shown then.
    var choice by rememberSaveable { mutableStateOf<Pair<String, Boolean>?>(null) }
    var leaving by remember { mutableStateOf(false) }
    val typed = address.text.trim().toString()
    val usingSpoke = typed == hosted
    val ready = state.canEditService
    val filled = typed.isNotEmpty() && typed != SCHEME
    // Off unless it was chosen for exactly this address. Only the saved service starts with what it has.
    val pixel = choice?.takeIf { it.first == typed }?.second ?: (typed == known && current.pixel)
    Sheet(close, "Image service") {
        Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(horizontal = Edge), Arrangement.spacedBy(12.dp)) {
            Heading(state.account.email)
            if (hosted != null && !usingSpoke) {
                val focus = LocalFocusManager.current
                TextButton(onClick = {
                    focus.clearFocus()
                    address.setTextAndPlaceCursorAtEnd(hosted)
                    choice = hosted to false
                    state.forgetProblem()
                }, Flush.heightIn(min = 48.dp), ready) { Text("Use Spoke") }
            }
            OutlinedTextField(address, Modifier.fillMaxWidth(), enabled = ready, label = { Text("Service address") },
                supportingText = if (usingSpoke) null else ({ Text("HTTPS, without a path") }),
                lineLimits = if (usingSpoke) TextFieldLineLimits.MultiLine(maxHeightInLines = 4) else TextFieldLineLimits.SingleLine,
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done))
            TrackingSwitch("Track image loads in new messages", pixel, ready && filled, inset = 0.dp) { choice = typed to it }
            if (usingSpoke) {
                TrackingNote("Spoke’s image service receives a random ID, load times and a client type such as phone or proxy. " +
                    "It sees each request’s network address. New image links last up to 365 days. " +
                    "Cloudflare may keep recovery copies for up to 7 extra days.")
            } else {
                TrackingNote("The service can see when an image is requested and from which network address, including requests from this device. " +
                    "Spoke sends it no account, message text or recipient address.")
            }
            if (known != null) TrackingNote("A changed address starts with tracking off, and messages waiting to be sent go out without an image.")
            val live = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
            if (state.slow) TrackingNote("Saving…", live)
            state.unsaved?.let { Problem(settingsTrouble(it), live) }
            state.unread?.let { Problem(MailError(it).description, live, "Try again", perform = state::load) }
            MainButton(if (known == null) "Connect" else "Save", enabled = ready && filled) {
                state.connect(typed, pixel, close)
            }
            if (known != null) TextButton(onClick = { leaving = true }, Flush, ready) { Text("Disconnect") }
            TextButton(onClick = close, Flush) { Text("Cancel") }
        }
    }
    if (leaving && ready && known != null) Confirm("Disconnect ${serviceName(known)}?",
        "New messages and messages waiting to be sent go out without an image. Images in mail you already sent stay active until they expire. " +
            "You can still stop them under Tracked messages.", "Disconnect", { leaving = false }) { state.disconnect(close) }
}

// Older events can name a single copy without a count. A group never identifies an individual.
private val TrackedImage.copyLabel: String?
    get() = when {
        recipientCount > 1 -> "Shared by $recipientCount recipients"
        recipientCount < 0 -> null
        else -> recipient?.takeIf { it.length <= 320 && '<' !in it && validRecipient(it) }?.let { "Copy for $it" }
    }

/** One message. What was recorded last stays in view when a request fails. */
@Composable private fun ImageRow(state: MailboxTracking, image: TrackedImage, clock: Clock, now: Long) {
    val copy = image.copyLabel
    val action = if (copy == null) Modifier else Modifier.semantics { stateDescription = copy }
    val removing = image.state == ImageState.removing
    val load = image.firstLoadAt?.let { "Images loaded. First request ${clock.sent(it, now)}" }
    val (result, note) = when (image.state) {
        ImageState.active -> (load ?: "No image load recorded") to "${serviceName(image.origin)}, active until ${clock.brief(image.expiresAt, now)}."
        ImageState.reserved -> "Image registered" to "It is not confirmed that the message went out with it."
        ImageState.unavailable -> "Image omitted" to "The service did not confirm the image, so it was left out of the message."
        ImageState.missing -> "Image not found" to "The service cannot find it, so new loads may not be recorded."
        ImageState.removing -> "Deletion not confirmed" to "The image may still be active."
        ImageState.revoked -> "Tracking stopped" to null
    }
    val answered = state.checked[image.eventId]
    val failure = state.failures[image.eventId].takeIf { image.state.canStop }
    val busy = state.asking
    val own = busy?.takeIf { it.image.sameCopy(image) }
    Column(Modifier.fillMaxWidth().padding(horizontal = Edge).padding(top = 16.dp)) {
        Column(Modifier.semantics(mergeDescendants = true) {}) {
            HStack(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Rest(image.subject.ifBlank { "No subject" }, MaterialTheme.typography.titleMedium, Modifier.alignByBaseline())
                Text(clock.brief(image.createdAt, now), Modifier.alignByBaseline().semantics { contentDescription = clock.full(image.createdAt) },
                    MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"), maxLines = 1)
            }
            if (copy != null) Text(copy, style = MaterialTheme.typography.bodyMedium)
            // Only an answer that someone just asked for is announced.
            Text(result, if (answered == null) Modifier else Modifier.semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodyMedium)
            // A load that was recorded before stays true.
            if (load != null && result != load) Text(load, style = MaterialTheme.typography.bodyMedium)
            if (note != null) TrackingNote(note + answered?.takeIf { image.state.canCheck }?.let { " Checked ${clock.sent(it, now)}." }.orEmpty())
        }
        if (failure != null) Problem(when {
            !failure.stop -> "This result may be out of date. "
            removing -> ""
            else -> "Tracking not stopped. "
        } + imageTrouble(failure.code), Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        if (image.state.canStop) FlowRow(Flush) {
            if (image.state.canCheck) TextButton(modifier = action, enabled = busy == null, onClick = { state.check(image) }) {
                Text(if (own?.stop == false) "Checking…" else if (failure?.stop == false) "Retry check" else "Check now")
            }
            // Someone has already agreed to delete it if that is only not confirmed yet.
            TextButton(modifier = action, enabled = busy == null, onClick = { if (removing) state.stop(image) else state.reviewStop(image) }) {
                Text(if (own?.stop == true) "Stopping…" else if (removing) "Retry deletion" else "Stop tracking")
            }
        }
    }
}

/** What else is lost with a mailbox, or nothing if no image in its sent mail is active. */
@Composable internal fun trackedImagesNote(vm: Mailbox, account: Account): String {
    val live by produceState(false, account.id) { value = vm.tracking.of(account).anyLive() }
    return if (live) "\n\nSent messages still have active tracked images. Once the account is removed, Spoke cannot stop them. " +
        "To stop them first, cancel and open Delivery options." else ""
}

// Composer

/** The sending engine adds the link. The editable text stays unchanged. */
@Composable internal fun DraftFooter(tracking: DraftTracking, enabled: Boolean) {
    val shown = tracking.shown ?: return
    HorizontalDivider(Modifier.padding(horizontal = Edge))
    TrackingSwitch(FOOTER, shown.spokeFooter, enabled, change = tracking::includeFooter)
}

/** What this message asks for, like its files and times. */
@Composable internal fun TrackingRows(tracking: DraftTracking, enabled: Boolean) {
    val shown = tracking.shown ?: return
    val origin = shown.origin
    if (shown.pixel && origin != null) Extra(if (shown.sample) "Simulates image loads" else "Tracks image loads through ${serviceName(origin)}",
        if (shown.sample) "Do not simulate image loads" else "Do not track image loads", enabled) { tracking.trackImages(false) }
    if (shown.receipt) Extra("Requests a read receipt", "Do not request a read receipt", enabled) { tracking.requestReceipt(false) }
}

/** Menu entries for what this message does not ask for yet. */
internal fun trackingItems(tracking: DraftTracking): Array<Item> {
    val shown = tracking.shown ?: return emptyArray()
    return listOfNotNull(
        if (shown.origin != null && !shown.pixel) Item(if (shown.sample) "Simulate image loads" else "Track image loads") { tracking.trackImages(true) } else null,
        if (!shown.receipt) Item("Request read receipt") { tracking.requestReceipt(true) } else null,
    ).toTypedArray()
}

@Composable internal fun TrackingProblem(tracking: DraftTracking) {
    val text = tracking.trouble ?: return
    // A message that lost its image can still be sent as it is now.
    Problem(text, Modifier.padding(horizontal = Edge).semantics { liveRegion = LiveRegionMode.Polite },
        if (tracking.problem == "service") null else "Try again", perform = tracking::retry)
}
