package org.spoke.mail

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.PersistableBundle
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.net.URI
import java.net.URISyntaxException
import kotlinx.serialization.Serializable

sealed interface ReviewLink {
    val host: String
    val url: String
}

@Serializable data class FormattedLink(val slot: Int, override val host: String, override val url: String) : ReviewLink {
    override fun toString() = "FormattedLink(<redacted>)"
}

@Serializable data class WebLink(
    val start: Int, val length: Int, override val host: String, override val url: String,
    /** Additional UTF-16 offsets of the same literal in the original body. */
    val repeats: List<Int> = emptyList(),
) : ReviewLink {
    override fun toString() = "WebLink(<redacted>)"
}

private val dnsLabel = Regex("[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")
private val topLevel = Regex("[a-z]{2,63}")
private val privateSuffixes = setOf("localhost", "local", "internal", "home", "lan", "arpa", "onion", "invalid")
private val dotSegment = Regex("""(?:\.|%2[eE]){1,2}""")

// A syntactically valid prefix can still omit part of the authority, path or query.
// Allow the wrappers and trailing prose punctuation stripped by the reader.
// Match Rust char::is_whitespace, including NEL, without admitting JVM-only separators.
private fun Char.isLinkSpace() = this == '\u0085' || (isWhitespace() && this !in '\u001C'..'\u001F')

private fun WebLink.isWholeLiteral(body: String, start: Int): Boolean {
    if (start !in 0..(body.length - length) || !body.regionMatches(start, url, 0, length)) return false
    val opener = body.getOrNull(start - 1)
    if (opener != null && !opener.isLinkSpace() && opener !in "<\"(['") return false
    var end = start + length
    if (opener == '<') return body.getOrNull(end) == '>'
    var closer = when (opener) {
        '[' -> ']'
        '\'' -> '\''
        else -> null
    }
    while (end < body.length) {
        val c = body[end]
        when {
            c.isLinkSpace() || c in "<>\"" -> return true
            c == '.' && body.getOrNull(end + 1) == '.' -> return false
            c in ".,!?;:)" -> Unit
            c == closer -> closer = null
            else -> return false
        }
        end++
    }
    return true
}

// Check the exact text supplied by the reader. Never discover destinations in the message here.
private fun ReviewLink.checkedUri(): Uri? {
    if (url.length !in 1..2048 || !url.startsWith("https://") ||
        url.any { it !in '!'..'~' || it == '\\' || it == '[' || it == ']' }) return null
    if (host.length !in 4..253 || '.' !in host) return null
    val suffix = host.substringAfterLast('.')
    if (suffix in privateSuffixes || !topLevel.matches(suffix) ||
        !host.split('.').all(dnsLabel::matches)) return null

    // Android's Uri parser is lenient. Check syntax and the entire raw authority before
    // asking Android for the host or port, then hand off only that same unmodified Uri.
    val parsed = try { URI(url) } catch (_: URISyntaxException) { return null }
    if (!host.equals(parsed.rawAuthority, ignoreCase = true) || !host.equals(parsed.host, ignoreCase = true) ||
        parsed.rawUserInfo != null || parsed.port != -1 || parsed.rawPath.orEmpty().split('/').any(dotSegment::matches)) return null
    return Uri.parse(url).takeIf {
        it.scheme == "https" && it.encodedAuthority == parsed.rawAuthority && it.host == parsed.host &&
            it.userInfo == null && it.port == -1 && it.toString() == url
    }
}

private class LinkOccurrence(val index: Int, val start: Int, val end: Int)
private class CheckedLinks(val links: List<WebLink>, val occurrences: List<LinkOccurrence>)

private fun Message.canReview() = !isUnsent && "spoke:body-unavailable" !in labels && id.isNotBlank() && revision.isNotBlank()

private fun Message.checkedLinks(): CheckedLinks? {
    if (!canReview() || webLinks.size !in 1..32) return null
    val seen = HashSet<String>()
    val links = mutableListOf<WebLink>()
    val occurrences = mutableListOf<LinkOccurrence>()
    var remaining = 32
    for ((index, entry) in webLinks.withIndex()) {
        if (entry.repeats.size > remaining) return null
        remaining -= entry.repeats.size
        // Freeze both levels of the decoded list before binding actions to their ordinals.
        val link = entry.copy(repeats = entry.repeats.toList())
        if (link.length != link.url.length || link.checkedUri() == null) return null
        if (link.start <= (links.lastOrNull()?.start ?: -1) || !seen.add(link.url)) return null
        links.add(link)
        var previous = -1
        for (start in listOf(link.start) + link.repeats) {
            if (start <= previous || !link.isWholeLiteral(body, start)) return null
            occurrences.add(LinkOccurrence(index, start, start + link.length))
            previous = start
        }
    }
    // Repeats can interleave with other destinations. Keep the dialog in canonical order.
    occurrences.sortBy { it.start }
    for (i in 1 until occurrences.size) if (occurrences[i].start < occurrences[i - 1].end) return null
    return CheckedLinks(links, occurrences)
}

internal class MessageLinkReview(
    private val visit: ThreadVisit,
    private val message: Message,
    visibleEnd: Int = message.body.length,
    private val document: ReaderDocument? = null,
    private val reading: () -> Boolean = { true },
) {
    private val all = message.checkedLinks()
    private val formatted = if (document != null && document.html == message.readerHtml && message.canReview() &&
        message.formattedLinks.size in 1..32) message.formattedLinks.toList() else emptyList()
    private val pictures = if (formatted.isEmpty()) null else message.pictures?.let { it.copy(items = it.items.toList()) }
    private val bySlot = mutableMapOf<Int, Int>()
    val links = buildList<ReviewLink> {
        addAll(all?.links.orEmpty().takeWhile { it.start + it.length <= visibleEnd })
        // Slots are sparse. Only a displayed slot with one unambiguous mapping can request review.
        for (slot in document?.slots.orEmpty()) {
            val link = formatted.singleOrNull { it.slot == slot } ?: continue
            if (slot !in 0..31 || link.checkedUri() == null) continue
            val index = indexOfFirst { it.url == link.url && it.host == link.host }
            if (index == -1) add(link)
            bySlot[slot] = if (index == -1) lastIndex else index
        }
    }
    private val visible = all?.occurrences.orEmpty().takeWhile { it.end <= visibleEnd }
    private var disposed = false
    // Keep the original ordinals even when the dialog contains only the tapped link.
    class Session(val indices: IntRange)
    var session by mutableStateOf<Session?>(null)
        private set

    fun annotate(content: AnnotatedString, color: Color, review: (Int) -> Unit): AnnotatedString {
        if (links.isEmpty() || !message.body.startsWith(content.text)) return content
        val styles = TextLinkStyles(style = SpanStyle(color = color, textDecoration = TextDecoration.Underline))
        return AnnotatedString.Builder(content).apply {
            for (occurrence in visible) {
                if (occurrence.end > content.length) break
                val index = occurrence.index
                // A URL annotation can dispatch to the browser. This action only requests review.
                addLink(LinkAnnotation.Clickable("review-$index", styles) { review(index) }, occurrence.start, occurrence.end)
            }
        }.toAnnotatedString()
    }

    fun receipt(color: Color, review: (Int) -> Unit): ReaderDocument? {
        val source = document ?: return null
        if (bySlot.isEmpty()) return source
        val styles = TextLinkStyles(style = SpanStyle(color = color, textDecoration = TextDecoration.Underline))
        fun bind(blocks: List<ReaderBlock>): List<ReaderBlock> = blocks.map { block ->
            when (block) {
                is ReaderBlock.Line -> {
                    val text = AnnotatedString.Builder(block.text)
                    for (range in block.ranges) {
                        val index = bySlot[range.slot] ?: continue
                        text.addLink(LinkAnnotation.Clickable("review-$index", styles) { review(index) }, range.start, range.end)
                    }
                    ReaderBlock.Line(text.toAnnotatedString(), block.align, block.ranges)
                }
                is ReaderBlock.Picture -> {
                    val index = block.slot?.let(bySlot::get)
                    if (index == null) block else block.copy(review = { review(index) })
                }
                is ReaderBlock.Cells -> block.copy(columns = block.columns.map { bind(it) })
                ReaderBlock.Rule -> block
            }
        }
        return ReaderDocument(source.html, bind(source.blocks), source.ordinals, source.slots)
    }

    private fun current(active: ThreadVisit?, messages: List<Message>): Boolean {
        if (disposed || active !== visit || visit.key.accountId != message.accountId ||
            visit.key.threadId != message.threadId || !reading()) return false
        val live = messages.singleOrNull { it.id == message.id } ?: return false
        if (live.accountId != message.accountId || live.threadId != message.threadId || live.at != message.at ||
            live.revision != message.revision || live.contentVersion != message.contentVersion ||
            live.body != message.body || !live.canReview() || live.checkedLinks()?.links != all?.links) return false
        return bySlot.isEmpty() || (live.readerHtml == document?.html && live.pictures == pictures &&
            live.formattedLinks == formatted && bySlot.all { (slot, index) ->
                val link = live.formattedLinks.singleOrNull { it.slot == slot }
                link != null && link.url == links[index].url && link.host == links[index].host && link.checkedUri() != null
            })
    }

    fun show(active: ThreadVisit?, messages: List<Message>, index: Int? = null) {
        if (session != null || links.isEmpty() || (index != null && index !in links.indices)) return
        if (current(active, messages)) session = Session(if (index == null) links.indices else index..index)
    }

    fun close(token: Session? = session) {
        if (token === session) session = null
    }

    fun dispose() {
        disposed = true
        close()
    }

    fun destination(token: Session, index: Int, active: ThreadVisit?, messages: List<Message>): Uri? {
        if (token !== session || index !in token.indices) return null
        if (!current(active, messages)) return null
        return links[index].checkedUri()
    }
}

// Material Icons link, Google, Apache License 2.0. Not in the core icon set.
private val chain by lazy {
    ImageVector.Builder("Link", 24.dp, 24.dp, 24f, 24f).addPath(PathParser().parsePathString(
        "M3.9,12c0,-1.71 1.39,-3.1 3.1,-3.1h4V7H7a5,5 0,0 0,0 10h4v-1.9H7c-1.71,0 -3.1,-1.39 -3.1,-3.1z" +
            "M8,13h8v-2H8zM17,7h-4v1.9h4a3.1,3.1 0,0 1,0 6.2h-4V17h4a5,5 0,0 0,0 -10z"
    ).toNodes(), fill = SolidColor(Color.Black)).build()
}

@Composable internal fun rememberMessageLinkReview(
    vm: Mailbox, visit: ThreadVisit, message: Message, visibleEnd: Int, document: ReaderDocument?, visible: () -> Boolean,
): MessageLinkReview? {
    val account = vm.account(message.accountId) ?: return null
    fun reading() = !vm.removing && vm.editor == null && vm.account(message.accountId) == account &&
        (vm.filter == null || vm.filter == message.accountId)
    if (!reading() || vm.visit !== visit || !message.canReview() ||
        visit.key.accountId != message.accountId || visit.key.threadId != message.threadId) return null
    val review = remember(vm, visit, account, message, visibleEnd, document) {
        MessageLinkReview(visit, message, visibleEnd, document) { visible() && reading() }
    }
    if (review.links.isEmpty()) return null
    DisposableEffect(review) { onDispose { review.dispose() } }
    return review
}

@Composable internal fun MessageLinks(vm: Mailbox, review: MessageLinkReview) {
    val single = review.links.singleOrNull()
    TextButton(onClick = { review.show(vm.visit, vm.messages) },
        modifier = Modifier.padding(horizontal = Edge - 12.dp)) {
        Icon(chain, null, Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        if (single == null) Text("Review ${review.links.size} links")
        else Text(single.host, Modifier.weight(1f, fill = false).semantics {
            contentDescription = "Review link to ${single.host}"
        }, style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr))
    }

    val token = review.session ?: return
    key(token) {
        LinkDialog(review.links, token.indices, { review.close(token) }) { index ->
            review.destination(token, index, vm.visit, vm.messages)
        }
    }
}

@Composable private fun LinkDialog(links: List<ReviewLink>, indices: IntRange, dismiss: () -> Unit, destination: (Int) -> Uri?) {
    val context = LocalContext.current
    var feedback by remember { mutableStateOf<Pair<Int, String>?>(null) }
    fun act(index: Int, copy: Boolean) {
        val uri = destination(index) ?: return dismiss()
        try {
            if (copy) {
                val clipboard = context.getSystemService(ClipboardManager::class.java)
                val clip = ClipData.newPlainText("Link", uri.toString())
                clip.description.extras = PersistableBundle().apply {
                    // ClipDescription.EXTRA_IS_SENSITIVE, also on Android versions before API 33.
                    putBoolean("android.content.extra.IS_SENSITIVE", true)
                }
                requireNotNull(clipboard).setPrimaryClip(clip)
                feedback = index to "Link copied"
            } else {
                context.startActivity(Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE))
                dismiss()
            }
        } catch (_: RuntimeException) {
            feedback = index to if (copy) "Couldn’t copy this link." else "Couldn’t open this link. Copy it into a browser."
        }
    }

    Dialog(onDismissRequest = dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.padding(16.dp).widthIn(max = 520.dp).fillMaxWidth().onPreviewKeyEvent {
            if (it.key != Key.Escape) false else {
                if (it.type == KeyEventType.KeyUp) dismiss()
                true
            }
        }, shape = AlertDialogDefaults.shape, color = AlertDialogDefaults.containerColor) {
            val type = MaterialTheme.typography
            val quiet = MaterialTheme.colorScheme.onSurfaceVariant
            val cancel = remember { FocusRequester() }
            var initial by remember { mutableStateOf(true) }
            LazyColumn(contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp)) {
                item {
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween,
                        itemVerticalAlignment = Alignment.CenterVertically) {
                        Text(if (indices.first == indices.last) "Review link" else "Review links",
                            Modifier.semantics { heading() }, style = type.titleLarge)
                        TextButton(dismiss, Modifier.focusRequester(cancel)) { Text("Cancel") }
                    }
                    if (initial) LaunchedEffect(Unit) {
                        cancel.requestFocus()
                        initial = false
                    }
                    Text("Opening a link can tell the sender you visited it.", color = quiet, style = type.bodyMedium)
                }
                items(indices.count()) { row ->
                    val index = indices.first + row
                    val link = links[index]
                    val ordinal = "${index + 1} of ${links.size}"
                    if (row > 0) HorizontalDivider()
                    HStack(Modifier.fillMaxWidth().padding(top = 16.dp, bottom = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (links.size > 1) Text(ordinal, Modifier.alignByBaseline(), color = quiet, style = type.labelLarge)
                        Text(link.host, Modifier.weight(1f).alignByBaseline().semantics { heading() },
                            fontWeight = FontWeight.SemiBold, style = type.titleMedium.copy(textDirection = TextDirection.Ltr))
                    }
                    Text(link.url, Modifier.fillMaxWidth(), softWrap = true,
                        style = type.bodyMedium.copy(textDirection = TextDirection.Ltr))
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        val target = "$ordinal, ${link.host}"
                        TextButton(onClick = { act(index, copy = true) }) {
                            Text("Copy link", Modifier.semantics { contentDescription = "Copy link $target" })
                        }
                        TextButton(onClick = { act(index, copy = false) }) {
                            Text("Open link", Modifier.semantics { contentDescription = "Open link $target" })
                        }
                    }
                    feedback?.takeIf { it.first == index }?.let {
                        Text(it.second, Modifier.padding(bottom = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
                            color = quiet, style = type.bodyMedium)
                    }
                }
            }
        }
    }
}
