package org.spoke.mail

import android.graphics.Bitmap
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

private const val ImageDisclosure = "Remote images can reveal when you open a message. Tracker filtering can miss some."

@Composable internal fun ImageSettingsButton(vm: Mailbox, owner: Account, ready: Boolean) {
    var open by remember(vm, owner) { mutableStateOf(false) }
    TextButton(enabled = ready, onClick = { open = true }) { Text("Remote images") }
    if (!open) return
    val prefs = remember(vm, owner) { vm.imagePreferences(owner) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(prefs) { prefs.status() }
    val settings = prefs.settings
    val enabled = !prefs.busy && prefs.current()
    val dismiss = { open = false }
    AlertDialog(onDismissRequest = dismiss, title = { Text("Remote images") }, text = {
        LazyColumn {
            item {
                Text(owner.email, style = MaterialTheme.typography.titleSmall)
                Text(ImageDisclosure, Modifier.padding(vertical = 8.dp))
                if (prefs.failed) Problem("Couldn’t update image settings.", action = "Try again") {
                    scope.launch { prefs.status() }
                }
                if (settings == null && prefs.busy) Waiting()
            }
            if (settings != null) {
                item {
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        val title = "Always load in this account"
                        Text(title, Modifier.weight(1f))
                        Switch(settings.always, enabled = enabled, modifier = Modifier.semantics { contentDescription = title },
                            onCheckedChange = { value -> scope.launch { prefs.setAlways(value) } })
                    }
                    Text("Images in Spam and Trash never load automatically.", style = MaterialTheme.typography.bodySmall)
                    if (settings.senders.isNotEmpty()) {
                        HorizontalDivider(Modifier.padding(vertical = 12.dp))
                        Heading("Allowed senders")
                        Text("Images load only from the sites in the message you chose for each sender.",
                            style = MaterialTheme.typography.bodySmall)
                        if (settings.always) Text("These senders stay allowed when the account setting is off.")
                    }
                }
                items(settings.senders) { sender ->
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(sender, Modifier.weight(1f))
                        TextButton(enabled = enabled, onClick = { scope.launch { prefs.remove(sender) } },
                            modifier = Modifier.semantics { contentDescription = "Remove $sender" }) { Text("Remove") }
                    }
                }
            }
        }
    }, confirmButton = { TextButton(onClick = dismiss) { Text("Close") } })
}

@Composable internal fun IllustratedBody(
    prefs: ImagePreferences, message: Message, content: AnnotatedString, folded: Boolean, reading: () -> Boolean,
) {
    val pictures = message.pictures ?: return
    val visible = remember(content, pictures, folded) { message.visiblePictures(content, folded) }
    val sections = remember(content, visible) {
        val cuts = listOf(0) + visible.map { it.value.offset.coerceAtMost(content.length) } + content.length
        cuts.zipWithNext { start, end -> if (start < end) content.subSequence(start, end) else null }
    }
    val sender = pictures.sender
    val active = prefs.current() && reading()
    val version = prefs.revocation
    var once by remember(version, message.folder) { mutableStateOf<Set<Int>>(emptySet()) }
    // Folding removes the image rows and their pixels. Drop just those one-time permissions too.
    if (folded && once.isNotEmpty()) SideEffect { once = once.visibleImageGrants(visible) }
    val later = prefs.arrivedLater(message)
    val policy = prefs.policy(message)
    var unchecked by remember(version) { mutableStateOf(false) }
    var attempt by remember { mutableIntStateOf(0) }
    val currentReading by rememberUpdatedState(reading)
    // Only an open message on screen asks, and again if it changes, such as when it is marked read.
    // Embedded pictures need no permission.
    if (active && !later && !prefs.owner.sample && !prefs.revoking && visible.any { it.value.remote }) {
        LaunchedEffect(message, prefs.changes, version, attempt) {
            unchecked = !prefs.check(message) { currentReading() }
        }
    }
    val blocked = visible.filter { (index, image) -> image.access(policy, index in once) == ImageAccess.Blocked }
    val scope = rememberCoroutineScope()
    Column(Modifier.padding(horizontal = Edge).padding(top = 4.dp, bottom = 12.dp)) {
        // Wait for the answer, so choices never flash above images that are already allowed.
        if (blocked.isNotEmpty() && !prefs.owner.sample && (later || policy != null || unchecked)) {
            Text(ImageDisclosure, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            if (policy?.onceOnly == true) Text("Images in Spam and Trash never load automatically.",
                color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            if (unchecked) Problem("Couldn’t check image settings.", action = "Try again") { attempt++ }
            else if (prefs.failed) Problem("Couldn’t update image settings.")
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(enabled = active, onClick = {
                    if (prefs.current() && reading()) once = once + blocked.map { it.index }
                }) { Text("Load images once") }
                if (policy?.onceOnly == false) Box {
                    var choosing by remember(version, active) { mutableStateOf(false) }
                    TextButton(enabled = active && !prefs.busy, onClick = { choosing = true }) { Text("Always load…") }
                    DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                        if (!sender.isNullOrBlank()) DropdownMenuItem(enabled = !prefs.busy, text = {
                            Text("Always load from $sender\nOnly images from sites in this message")
                        }, onClick = {
                            choosing = false
                            scope.launch { if (currentReading()) prefs.allow(message) }
                        })
                        DropdownMenuItem(enabled = !prefs.busy, text = {
                            Text("Always load in this account\nAll senders in ${prefs.owner.email} except Spam and Trash")
                        }, onClick = {
                            choosing = false
                            scope.launch {
                                if (currentReading() && prefs.policy(message)?.onceOnly == false) prefs.setAlways(true)
                            }
                        })
                    }
                }
            }
        }
        visible.forEachIndexed { position, (index, image) ->
            sections[position]?.let { MessageText(it) }
            val access = image.access(policy, index in once)
            // Forget both the pixels and the pending request when permission is withdrawn.
            val permission = if (image.remote) version else 0
            key(index, permission, access == ImageAccess.Blocked) {
                InlinePicture(prefs, message, index, image, access, permission, active, reading)
            }
        }
        sections.last()?.let { MessageText(it) }
    }
}

@Composable private fun InlinePicture(
    prefs: ImagePreferences, message: Message, index: Int, image: ReaderPicture, access: ImageAccess,
    permission: Int, active: Boolean, reading: () -> Boolean,
) {
    val alt = image.alt.take(240).trim()
    var bitmap by remember { mutableStateOf<Bitmap?>(null) }
    // A refusal belongs to the permission that was tried, not to a later choice.
    var failed by remember(access) { mutableStateOf(false) }
    val currentReading by rememberUpdatedState(reading)
    DisposableEffect(Unit) { onDispose { bitmap?.let(prefs::release) } }
    val shown = bitmap
    if (shown != null) {
        Image(shown.asImageBitmap(), alt.ifEmpty { "Message image" },
            Modifier.padding(vertical = 4.dp).widthIn(max = 600.dp).heightIn(max = 420.dp),
            contentScale = ContentScale.Inside)
        return
    }
    val blocked = access == ImageAccess.Blocked || image.remote && prefs.owner.sample
    if (!blocked && active && !failed) LaunchedEffect(access) {
        bitmap = prefs.load(message, index, access, permission) { currentReading() }
        // Folding a quote can invalidate a load but leave this row composed. Keep retry available.
        if (bitmap == null) failed = true
    }
    val label = alt.ifEmpty { when {
        blocked -> "Remote image blocked"
        failed -> "Image unavailable"
        else -> "Loading image…"
    } }
    Text(label, Modifier.padding(vertical = 4.dp), style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
    if (failed && !blocked) TextButton(enabled = active, onClick = { failed = false }) { Text("Retry image") }
}
