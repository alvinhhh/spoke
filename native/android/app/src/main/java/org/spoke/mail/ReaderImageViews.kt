package org.spoke.mail

import android.graphics.Bitmap
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

private const val ImageDisclosure = "Remote images can reveal when you open a message. Tracker filtering can miss some."

@Composable internal fun ImageSettingsButton(vm: Mailbox, owner: Account, ready: Boolean) {
    var open by remember(vm, owner) { mutableStateOf(false) }
    TextButton(enabled = ready, onClick = { open = true }) { Text("Email display") }
    if (!open) return
    val prefs = remember(vm, owner) { vm.imagePreferences(owner) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(prefs) { prefs.status() }
    val settings = prefs.settings
    val enabled = !prefs.busy && prefs.current()
    val dismiss = { open = false }
    AlertDialog(onDismissRequest = dismiss, title = { Text("Email display") }, text = {
        LazyColumn {
            item {
                Text(owner.email, style = MaterialTheme.typography.titleSmall)
                if (prefs.failed) Problem("Couldn’t update display settings.", action = "Try again") {
                    scope.launch { prefs.status() }
                }
                if (settings == null && prefs.busy) Waiting()
            }
            if (settings != null) {
                item {
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        val title = "Show formatted email"
                        Text(title, Modifier.weight(1f))
                        Switch(settings.formatted, enabled = enabled, modifier = Modifier.semantics { contentDescription = title },
                            onCheckedChange = { value -> vm.setFormatted(prefs, value) })
                    }
                    if (settings.formattedSenders.isNotEmpty()) {
                        Heading("Always format mail from")
                        if (settings.formatted) Text("These senders stay formatted when the account setting is off.",
                            style = MaterialTheme.typography.bodySmall)
                    }
                }
                items(settings.formattedSenders) { sender ->
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(sender, Modifier.weight(1f))
                        TextButton(enabled = enabled, onClick = { vm.removeFormattedSender(prefs, sender) },
                            modifier = Modifier.semantics { contentDescription = "Remove formatting for $sender" }) { Text("Remove") }
                    }
                }
                item {
                    HorizontalDivider(Modifier.padding(vertical = 12.dp))
                    Heading("Remote images")
                    Text(ImageDisclosure, Modifier.padding(vertical = 8.dp))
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
    prefs: ImagePreferences, message: Message, content: AnnotatedString, folded: Boolean,
    document: ReaderDocument?, reading: () -> Boolean,
) {
    val visible = remember(content, message, folded, document) {
        message.visiblePictures(content, folded).filter { document == null || it.index in document.ordinals }
    }
    val sections = remember(content, visible, document) {
        if (document != null) return@remember emptyList<AnnotatedString?>()
        val cuts = listOf(0) + visible.map { it.value.offset.coerceAtMost(content.length) } + content.length
        cuts.zipWithNext { start, end -> if (start < end) content.subSequence(start, end) else null }
    }
    val sender = message.pictures?.sender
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
            else if (prefs.imageChangeFailed) Problem("Couldn’t update image settings.")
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
        val picture: @Composable (Int, ReaderBlock.Picture?) -> Unit = { index, hint ->
            val image = visible.firstOrNull { it.index == index }?.value
            if (image != null) {
                val access = image.access(policy, index in once)
                // Forget both the pixels and the pending request when permission is withdrawn.
                val permission = if (image.remote) version else 0
                key(index, permission, access == ImageAccess.Blocked) {
                    InlinePicture(prefs, message, index, image, access, permission, active, reading, hint)
                }
            }
        }
        if (document == null) {
            visible.forEachIndexed { position, item ->
                sections[position]?.let { MessageText(it) }
                picture(item.index, null)
            }
            sections.last()?.let { MessageText(it) }
        } else SelectionContainer {
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                ReceiptBlocks(document.blocks, maxWidth / LocalDensity.current.fontScale, picture = picture)
            }
        }
    }
}

// Reflow each nested table against its own available width. Single-cell wrappers have
// already been flattened, so they cannot progressively shrink a receipt on a phone.
@Composable private fun ReceiptBlocks(
    blocks: List<ReaderBlock>, width: Dp, trailing: Boolean = false, picture: @Composable (Int, ReaderBlock.Picture?) -> Unit,
) {
    val widths = receiptWidths(blocks, width)
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        blocks.forEachIndexed { row, block ->
            when (block) {
                is ReaderBlock.Line -> Text(block.text, Modifier.fillMaxWidth(),
                    style = MaterialTheme.typography.bodyLarge,
                    textAlign = if (block.align == TextAlign.Unspecified && trailing) TextAlign.End else block.align)
                is ReaderBlock.Picture -> Box(Modifier.fillMaxWidth(), contentAlignment = when (block.align) {
                    TextAlign.Center -> Alignment.Center
                    TextAlign.End -> Alignment.CenterEnd
                    else -> Alignment.CenterStart
                }) {
                    val review = block.review
                    if (review == null) picture(block.index, block)
                    else Column(Modifier.clickable(onClickLabel = "Review link", onClick = review)) {
                        picture(block.index, block)
                        Text("Review link", style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline)
                    }
                }
                ReaderBlock.Rule -> HorizontalDivider()
                is ReaderBlock.Cells -> {
                    val cells = block.columns
                    val available = width - 8.dp * (cells.size - 1) / LocalDensity.current.fontScale
                    val first = cells.first().singleLine()
                    val last = cells.last().singleLine()
                    val measured = widths[row]
                    if (measured != null) {
                        HStack(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            cells.forEachIndexed { i, cell ->
                                Column(if (i == 0) Modifier.weight(1f) else Modifier.width(measured[i])) {
                                    if (cell.isNotEmpty()) {
                                        ReceiptBlocks(cell, measured[i] / LocalDensity.current.fontScale, i > 0, picture)
                                    }
                                }
                            }
                        }
                    } else if (cells.size == 2 && first != null && last != null) {
                        BillLine(first, last)
                    } else if (available < 104.dp * cells.size) {
                        val fields = remember(block) { block.compactFields() }
                        if (fields != null) {
                            Column(Modifier.fillMaxWidth().padding(vertical = 3.dp)) {
                                if (!block.header && cells.first().isNotEmpty()) {
                                    ReceiptBlocks(cells.first(), width, picture = picture)
                                }
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                    fields.forEach { Text(it, style = MaterialTheme.typography.bodyLarge) }
                                }
                            }
                        } else {
                            cells.forEachIndexed { i, cell ->
                                if (cell.isNotEmpty()) ReceiptBlocks(cell, width, i == cells.lastIndex, picture)
                            }
                        }
                    } else HStack(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        cells.forEachIndexed { index, cell ->
                            val share = if (cells.size != 2) 1f / cells.size else if (index == 0) 0.58f else 0.42f
                            Column(Modifier.weight(share)) {
                                if (cell.isNotEmpty()) ReceiptBlocks(cell, available * share, index == cells.lastIndex, picture)
                            }
                        }
                    }
                }
            }
        }
    }
}

// Share the actual width of each amount across a run of rows. A short quantity
// needn't take a quarter of a phone screen. Leave room for the item description
// or use the stacked, labelled fields instead.
@Composable private fun receiptWidths(blocks: List<ReaderBlock>, width: Dp): Map<Int, List<Dp>> {
    if (blocks.none { it is ReaderBlock.Cells && it.header && it.columns.size in 3..6 }) return emptyMap()
    val measurer = rememberTextMeasurer()
    val style = MaterialTheme.typography.bodyLarge
    val density = LocalDensity.current
    return remember(blocks, width, measurer, style, density) {
        with(density) {
            receiptColumns(blocks, (width * fontScale).roundToPx(), 8.dp.roundToPx(), 112.sp.roundToPx()) {
                measurer.measure(it, style, softWrap = false, maxLines = 1).size.width
            }.mapValues { (_, sizes) -> sizes.map { it.toDp() } }
        }
    }
}

internal fun receiptColumns(
    blocks: List<ReaderBlock>, width: Int, gap: Int, minItem: Int, measure: (AnnotatedString) -> Int,
): Map<Int, List<Int>> = buildMap {
    blocks.forEachIndexed { index, heading ->
        if (heading !is ReaderBlock.Cells || !heading.header || heading.columns.size !in 3..6) return@forEachIndexed
        val names = heading.columns.map { it.singleLine()?.text?.text.orEmpty().trim() }
        val sizes = MutableList(names.size) { 0 }
        var end = index
        while (end < blocks.size) {
            val row = blocks[end] as? ReaderBlock.Cells ?: break
            if (end != index && (row.header || row.labels != names)) break
            for (i in 1..names.lastIndex) {
                val cell = row.columns[i]
                if (cell.isEmpty()) continue
                val value = cell.singleLine()?.text ?: return@forEachIndexed
                if (value.length > 32 || '\n' in value) return@forEachIndexed
                sizes[i] = maxOf(sizes[i], measure(value))
            }
            end++
        }
        sizes[0] = width - gap * names.lastIndex - sizes.sum()
        if (end > index + 1 && sizes[0] >= minItem) {
            for (row in index until end) put(row, sizes)
        }
    }
}

// Measure the actual strings at the current type size. A long amount gets the
// entire next line before it ever has to wrap inside the number.
@Composable private fun BillLine(label: ReaderBlock.Line, value: ReaderBlock.Line) {
    Layout(modifier = Modifier.fillMaxWidth(), content = {
        Text(label.text, style = MaterialTheme.typography.bodyLarge, textAlign = label.align)
        Text(value.text, style = MaterialTheme.typography.bodyLarge,
            textAlign = if (value.align == TextAlign.Unspecified) TextAlign.End else value.align)
    }) { children, constraints ->
        val loose = constraints.copy(minWidth = 0)
        val right = children.last().measure(loose)
        val width = constraints.maxWidth
        val remaining = width - right.width - 12.dp.roundToPx()
        val wrapLabel = remaining >= 112.sp.roundToPx() && right.width * 2 <= width
        val left = children.first().measure(if (wrapLabel) loose.copy(maxWidth = remaining) else loose)
        val fits = left.width <= remaining
        layout(width, if (fits) maxOf(left.height, right.height) else left.height + right.height) {
            left.placeRelative(0, 0)
            right.placeRelative(width - right.width, if (fits) 0 else left.height)
        }
    }
}

// Preserve the original annotations on values. Labels copied from the heading
// are display text only, and an empty field never shifts another value's label.
internal fun ReaderBlock.Cells.compactFields(): List<AnnotatedString>? {
    if (columns.size !in 3..6) return null
    val start = if (header) 0 else 1
    val fields = mutableListOf<AnnotatedString>()
    for (i in start..columns.lastIndex) {
        if (columns[i].isEmpty()) continue
        val text = columns[i].singleLine()?.text ?: return null
        val name = labels.getOrNull(i)
        if (!header && name == null && (text.length > 32 || text.text.none(Char::isDigit))) return null
        fields.add(if (name.isNullOrBlank()) text else buildAnnotatedString {
            append(name)
            addStyle(SpanStyle(fontSize = 0.88.em), 0, length)
            append("\u00a0")
            append(text)
        })
    }
    return fields.takeIf { it.isNotEmpty() }
}

internal data class PictureSize(val width: Float, val height: Float)

// HTML dimensions are logical pixels. Decoded pixels only supply the aspect
// ratio and a natural size for images with no declared dimensions.
internal fun pictureSize(available: Float, hint: ReaderBlock.Picture?, pixelsWide: Int?, pixelsHigh: Int?): PictureSize? {
    val w = pixelsWide ?: hint?.width ?: return null
    val h = pixelsHigh ?: hint?.height ?: return null
    val ratio = w.toFloat() / h
    val natural = hint?.width?.toFloat() ?: hint?.height?.let { it * ratio } ?: w.toFloat()
    val width = minOf(natural, available, 600f, 420f * ratio)
    return PictureSize(width.coerceAtLeast(1f), (width / ratio).coerceAtLeast(1f))
}

@Composable private fun InlinePicture(
    prefs: ImagePreferences, message: Message, index: Int, image: ReaderPicture, access: ImageAccess,
    permission: Int, active: Boolean, reading: () -> Boolean, hint: ReaderBlock.Picture?,
) {
    val alt = image.alt.take(240).trim().ifEmpty { hint?.alt.orEmpty() }
    var bitmap by remember { mutableStateOf<Bitmap?>(null) }
    // A refusal belongs to the permission that was tried, not to a later choice.
    var failed by remember(access) { mutableStateOf(false) }
    val currentReading by rememberUpdatedState(reading)
    DisposableEffect(Unit) { onDispose { bitmap?.let(prefs::release) } }
    val shown = bitmap
    val blocked = access == ImageAccess.Blocked || image.remote && prefs.owner.sample
    if (shown == null && !blocked && active && !failed) LaunchedEffect(access) {
        bitmap = prefs.load(message, index, access, permission) { currentReading() }
        // Folding a quote can invalidate a load but leave this row composed. Keep retry available.
        if (bitmap == null) failed = true
    }
    BoxWithConstraints(Modifier.padding(vertical = 4.dp)) {
        val size = pictureSize(maxWidth.value, hint, shown?.width, shown?.height)
        if (shown != null && size != null) {
            Image(shown.asImageBitmap(), alt.ifEmpty { "Message image" },
                Modifier.size(size.width.dp, size.height.dp), contentScale = ContentScale.Fit)
        } else {
            val label = alt.ifEmpty { when {
                blocked -> "Remote image blocked"
                failed -> "Image unavailable"
                else -> "Loading image…"
            } }
            val reserve = if (!blocked && !failed && active) size?.height ?: 0f else 0f
            Column(Modifier.heightIn(min = reserve.dp), verticalArrangement = Arrangement.Center) {
                Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (failed && !blocked) TextButton(enabled = active, onClick = { failed = false }) { Text("Retry image") }
            }
        }
    }
}
