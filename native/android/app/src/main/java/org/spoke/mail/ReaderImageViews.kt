package org.spoke.mail

import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

private const val ImageDisclosure = "Remote images can reveal when you open a message. Tracker filtering can miss some."

@Composable private fun DisplaySwitch(label: String, on: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    HStack(Modifier.fillMaxWidth().heightIn(min = 48.dp)
        .toggleable(on, enabled = enabled, role = Role.Switch, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f).padding(end = 12.dp))
        Switch(on, onCheckedChange = null, enabled = enabled)
    }
}

@Composable internal fun ImageSettingsButton(vm: Mailbox, owner: Account, ready: Boolean) {
    var open by remember(vm, owner) { mutableStateOf(false) }
    TextButton(enabled = ready, onClick = { open = true }) { Text("Email display") }
    if (!open) return
    val prefs = remember(vm, owner) { vm.imagePreferences(owner) }
    DisposableEffect(prefs) {
        prefs.dialogClosed = false
        onDispose { prefs.dialogClosed = true }
    }
    val scope = rememberCoroutineScope()
    LaunchedEffect(prefs) { vm.readDisplay(prefs) }
    val settings = prefs.settings
    val enabled = !prefs.busy && prefs.current()
    val dismiss = { prefs.dialogClosed = true; open = false }
    AlertDialog(onDismissRequest = dismiss, title = { Text("Email display") }, text = {
        LazyColumn {
            item {
                Text(owner.email, style = MaterialTheme.typography.titleSmall)
                if (prefs.failed) Problem("Couldn’t update display settings.", action = "Try again") {
                    scope.launch { vm.readDisplay(prefs) }
                }
                if (settings == null && prefs.busy) Waiting()
            }
            if (settings != null) {
                item {
                    DisplaySwitch("Show formatted email", settings.formatted, enabled) { vm.setFormatted(prefs, it) }
                    DisplaySwitch("Always load remote images", settings.always, enabled) { value ->
                        vm.setMailboxImages(prefs, value)
                    }
                    Text("Remote images can reveal when you open mail. Spam and Trash always ask first.",
                        style = MaterialTheme.typography.bodySmall)
                    if (!settings.formatted || !settings.always) {
                        Text("To add an exception, open a message from that sender.", Modifier.padding(top = 8.dp),
                            style = MaterialTheme.typography.bodySmall)
                    }
                    if (settings.formattedSenders.isNotEmpty()) {
                        HorizontalDivider(Modifier.padding(vertical = 12.dp))
                        Heading("Formatting exceptions")
                    }
                }
                items(settings.formattedSenders) { sender ->
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(sender, Modifier.weight(1f))
                        TextButton(enabled = enabled, onClick = { vm.removeFormattedSender(prefs, sender) },
                            modifier = Modifier.semantics { contentDescription = "Remove formatting for $sender" }) { Text("Remove") }
                    }
                }
                if (settings.senders.isNotEmpty()) {
                    item {
                        HorizontalDivider(Modifier.padding(vertical = 12.dp))
                        Heading("Remote image exceptions")
                        Text("Each exception covers only the image sites you approved for that sender.",
                            style = MaterialTheme.typography.bodySmall)
                    }
                }
                items(settings.senders) { sender ->
                    HStack(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(sender, Modifier.weight(1f))
                        TextButton(enabled = enabled, onClick = { vm.removeImageSender(prefs, sender) },
                            modifier = Modifier.semantics { contentDescription = "Remove image exception for $sender" }) { Text("Remove") }
                    }
                }
            }
        }
    }, confirmButton = { TextButton(onClick = dismiss) { Text("Close") } })
}

// A window can stop, or a sheet can cover the reader, before Compose removes the
// effect. Only an interruption leaves the request unfinished, even on the same frame.
internal suspend fun Lifecycle.readerRequest(visible: () -> Boolean, request: suspend () -> Boolean) {
    var finished = false
    repeatOnLifecycle(Lifecycle.State.STARTED) {
        while (!finished) {
            snapshotFlow(visible).first { it }
            finished = request()
        }
    }
}

@Composable internal fun IllustratedBody(
    vm: Mailbox, prefs: ImagePreferences, message: Message, content: AnnotatedString, folded: Boolean,
    document: ReaderDocument?, reading: () -> Boolean,
) {
    val eligible = remember(content, message, document) {
        message.visiblePictures(content, false).filter { document == null || it.index in document.ordinals }
    }
    // Plain messages keep their original rows when a quote opens. Leave
    // room for hidden pictures without loading them or asking for access.
    val visible = remember(eligible, folded, content.length) {
        if (folded) eligible.takeWhile { it.value.offset <= content.length } else eligible
    }
    val repeats = remember(prefs, message.id, message.folder, message.pictures?.version, eligible) {
        PictureRepeats(eligible)
    }
    // The body is keyed by the original document. Rebinding its link callbacks
    // on a read-state update does not change the dimensions or restart image loads.
    val layout = remember(visible, repeats, document != null) {
        PictureLayout(visible, document, folded = eligible.size - visible.size, repeats = repeats)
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
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // Keep displayed pixels when covered. Only share them during one uninterrupted view.
    if (active && repeats.any) DisposableEffect(repeats, lifecycle, policy) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) repeats.endVisibility()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            repeats.endVisibility()
        }
    }
    var unchecked by remember(version) { mutableStateOf(false) }
    var attempt by remember { mutableIntStateOf(0) }
    val currentReading by rememberUpdatedState(reading)
    // Only an open message on screen asks, and again if it changes, such as when it is marked read.
    // Embedded pictures need no permission.
    if (active && !later && !prefs.owner.sample && !prefs.revoking && visible.any { it.value.remote }) {
        val changes = prefs.changes
        LaunchedEffect(lifecycle, message, changes, version, attempt) {
            val open = { prefs.current() && currentReading() && prefs.changes == changes &&
                prefs.revocation == version && !prefs.revoking && !prefs.arrivedLater(message) }
            lifecycle.readerRequest(open) {
                val checked = prefs.check(message) { currentReading() }
                if (!open()) return@readerRequest false
                unchecked = !checked
                true
            }
        }
    }
    val blocked = visible.filter { (index, image) -> image.access(policy, index in once) == ImageAccess.Blocked }
    val body = prefs.visit?.openBody(message)
    Column(Modifier.padding(horizontal = Edge).padding(top = 4.dp, bottom = 12.dp)) {
        if (active && layout.waiting.isNotEmpty()) {
            Text("Collapse another message to load images.", color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodySmall)
        }
        // Wait for the answer, so choices never flash above images that are already allowed.
        if (blocked.isNotEmpty() && !prefs.owner.sample && (later || policy != null || unchecked)) {
            Text(ImageDisclosure, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            if (policy?.onceOnly == true) Text("Images in Spam and Trash never load automatically.",
                color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            if (unchecked) Problem("Couldn’t check image settings.", action = "Try again") { attempt++ }
            else if (prefs.imageChangeFailed(message)) Problem("Couldn’t update image settings.")
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(enabled = active && !prefs.revoking, onClick = {
                    if (prefs.current() && reading() && !prefs.revoking && prefs.revocation == version &&
                        prefs.visit?.openBody(message) === body) once = once + blocked.map { it.index }
                }) { Text("Load images once") }
                if (policy?.onceOnly == false && body != null) Box {
                    var choosing by remember(body, version, active) { mutableStateOf(false) }
                    TextButton(enabled = active && !prefs.busy, onClick = { choosing = true }) { Text("Always load…") }
                    DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                        if (!sender.isNullOrBlank()) DropdownMenuItem(enabled = !prefs.busy, text = {
                            Text("Always load from $sender\nOnly images from sites in this message")
                        }, onClick = {
                            choosing = false
                            vm.allowRemoteImages(prefs, message, body, version, forAccount = false, reading = reading)
                        })
                        DropdownMenuItem(enabled = !prefs.busy, text = {
                            Text("Always load in this account\nAll senders in ${prefs.owner.email} except Spam and Trash")
                        }, onClick = {
                            choosing = false
                            vm.allowRemoteImages(prefs, message, body, version, forAccount = true, reading = reading)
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
                    InlinePicture(prefs, message, index, image, access, permission, active, reading, hint, layout)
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
                    val compact = available < 104.dp * cells.size
                    val measured = widths[row]
                    val bill = if (measured == null) block.billLine(compact) else null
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
                    } else if (bill != null) {
                        BillLine(bill.first, bill.second)
                    } else if (compact) {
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
                                if (cell.isNotEmpty()) ReceiptBlocks(cell, width, !block.pairedPhotos && i == cells.lastIndex, picture)
                            }
                        }
                    } else HStack(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        cells.forEachIndexed { index, cell ->
                            val share = when {
                                block.pairedPhotos || cells.size != 2 -> 1f / cells.size
                                index == 0 -> 0.58f
                                else -> 0.42f
                            }
                            val column = Modifier.weight(share)
                            Column(if (block.pairedPhotos) column.semantics { isTraversalGroup = true } else column) {
                                val trailingCell = !block.pairedPhotos && index == cells.lastIndex
                                if (cell.isNotEmpty()) ReceiptBlocks(cell, available * share, trailingCell, picture)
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
                measurer.measure(it, style, softWrap = false).size.width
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
                // A footer label may wrap deliberately. Measure its widest line
                // without treating a multi-line amount as a single price.
                if (value.length > 32 || (i != row.summaryLabel && '\n' in value)) return@forEachIndexed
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

internal fun ReaderBlock.Cells.billLine(compact: Boolean): Pair<ReaderBlock.Line, ReaderBlock.Line>? {
    val labelIndex = if (columns.size == 2) 0 else summaryLabel?.takeIf { compact } ?: return null
    val label = columns[labelIndex].singleLine() ?: return null
    val valueIndex = columns.indexOfLast { it.isNotEmpty() }
    if (valueIndex <= labelIndex) return null
    val value = columns[valueIndex].singleLine() ?: return null
    return label to value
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
    if (pairedPhotos || summaryLabel != null || columns.size !in 3..6) return null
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
internal fun pictureSize(available: Float, hint: ReaderBlock.Picture?, pixelsWide: Int?, pixelsHigh: Int?,
                         pictures: Int = 1, thumbnails: Int = 0): PictureSize? {
    val w = pixelsWide ?: hint?.width ?: return null
    val h = pixelsHigh ?: hint?.height ?: return null
    if (w <= 0 || h <= 0 || available <= 0f) return null
    val ratio = w.toFloat() / h
    val natural = hint.naturalWidth(w, h)
    // Tickets can be several screens tall. Keep the column readable while
    // bounding the total height of pictures in one composed message.
    val count = pictures.coerceIn(1, 64)
    val small = thumbnails.coerceIn(0, count - 1)
    val maxHeight = if (natural <= 192f && natural <= 192f * ratio) 192f
        else minOf(4096f, (32768f - 192f * small) / (count - small))
    val width = minOf(natural, available, 600f, maxHeight * ratio)
    return PictureSize(width.coerceAtLeast(1f), (width / ratio).coerceAtLeast(1f))
}

internal fun ReaderBitmap.backdrop(surface: Color): Color? = when (ink) {
    PictureInk.Dark -> LightPalette.colors.surface.takeIf { surface.luminance() < 0.5f }
    PictureInk.Light -> DarkPalette.colors.surface.takeIf { surface.luminance() >= 0.5f }
    null -> null
}

private fun Modifier.pictureBackdrop(picture: ReaderBitmap, surface: Color): Modifier {
    val color = picture.backdrop(surface) ?: return this
    val source = Size(picture.bitmap.width.toFloat(), picture.bitmap.height.toFloat())
    return drawBehind {
        // Match the painter's pixel rounding and alignment when the decoded aspect ratio differs.
        val fitted = source * ContentScale.Fit.computeScaleFactor(source, size).scaleX
        val pixels = IntSize(fitted.width.roundToInt(), fitted.height.roundToInt())
        val bounds = IntSize(size.width.roundToInt(), size.height.roundToInt())
        val origin = Alignment.Center.align(pixels, bounds, layoutDirection)
        drawRect(color, Offset(origin.x.toFloat(), origin.y.toFloat()), Size(pixels.width.toFloat(), pixels.height.toFloat()))
    }
}

internal fun ReaderBlock.Picture?.fallbackLabel(alt: String, blocked: Boolean, failed: Boolean): String? = when {
    this?.repeatsTitle(alt) == true -> null
    alt.isNotEmpty() -> alt
    blocked -> "Remote image blocked"
    failed -> "Image unavailable"
    else -> "Loading image…"
}

@Composable private fun InlinePicture(
    prefs: ImagePreferences, message: Message, index: Int, image: ReaderPicture, access: ImageAccess,
    permission: Int, active: Boolean, reading: () -> Boolean, hint: ReaderBlock.Picture?, layout: PictureLayout,
) {
    val alt = image.alt.take(240).trim().ifEmpty { hint?.alt.orEmpty() }
    var bitmap by remember { mutableStateOf<ReaderBitmap?>(null) }
    // A refusal belongs to the permission that was tried, not to a later choice.
    var failed by remember(access) { mutableStateOf(false) }
    val currentReading by rememberUpdatedState(reading)
    DisposableEffect(Unit) { onDispose { bitmap?.let(prefs::release) } }
    val shown = bitmap
    val blocked = access == ImageAccess.Blocked || image.remote && prefs.owner.sample
    // Leave room while a permission check is in flight. Once a picture has
    // been declined or failed, its label doesn't need a share of the pixels.
    val unavailable = failed || blocked && (prefs.owner.sample || prefs.arrivedLater(message) || prefs.policy(message) != null)
    SideEffect {
        layout.setUnavailable(index, unavailable)
        if (shown != null) layout.measured(index, hint, shown.sourceWidth, shown.sourceHeight)
    }
    if (!blocked && active && !failed) {
        val lifecycle = LocalLifecycleOwner.current.lifecycle
        val open = { prefs.current() && currentReading() && (!image.remote ||
            prefs.revocation == permission && !prefs.revoking &&
                image.access(prefs.policy(message), access == ImageAccess.Once) == access) }
        if (shown == null) LaunchedEffect(lifecycle, access, layout) {
            lifecycle.readerRequest(open) {
                // The worker can reject a queued load before the reader becomes
                // visible again on the main thread. Remember that refusal for this attempt.
                val interrupted = AtomicBoolean()
                bitmap = prefs.load(message, index, access, permission, layout, onInterrupted = { interrupted.set(true) }) {
                    open().also { if (!it) interrupted.set(true) }
                }
                if (bitmap == null) {
                    if (interrupted.get() || !open()) return@readerRequest false
                    failed = true
                }
                true
            }
        } else if (prefs.canSharpen(shown)) LaunchedEffect(lifecycle, shown, access) {
            lifecycle.readerRequest(open) {
                prefs.sharpen(shown, open)?.let { bitmap = it }
                true
            }
        }
    }
    val label = hint.fallbackLabel(alt, blocked, failed)
    if (shown == null && blocked && label == null) return
    BoxWithConstraints(Modifier.padding(vertical = 4.dp)) {
        val size = pictureSize(maxWidth.value, hint, shown?.sourceWidth, shown?.sourceHeight, layout.pictureCount, layout.thumbnailCount)
        if (shown != null && size != null) {
            Image(shown.bitmap.asImageBitmap(), alt.ifEmpty { "Message image" },
                Modifier.size(size.width.dp, size.height.dp).pictureBackdrop(shown, MaterialTheme.colorScheme.surface),
                contentScale = ContentScale.Fit)
        } else {
            val reserve = if (!blocked && !failed && active) size?.height ?: 0f else 0f
            Column(Modifier.heightIn(min = reserve.dp), verticalArrangement = Arrangement.Center) {
                if (label != null) Text(label, style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (failed && !blocked) TextButton(enabled = active, onClick = { failed = false }) { Text("Retry image") }
            }
        }
    }
}
