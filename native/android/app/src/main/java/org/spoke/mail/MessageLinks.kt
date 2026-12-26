package org.spoke.mail

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.PersistableBundle
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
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
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.net.URI
import java.net.URISyntaxException
import kotlinx.serialization.Serializable

@Serializable data class WebLink(val start: Int, val length: Int, val host: String, val url: String) {
    override fun toString() = "WebLink(<redacted>)"
}

private val dnsLabel = Regex("[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")
private val topLevel = Regex("[a-z]{2,63}|xn--[a-z0-9-]+[a-z0-9]")

// Check the exact text supplied by the reader. Never discover destinations in the message here.
private fun WebLink.checkedUri(body: String): Uri? {
    if (length !in 1..2048 || length != url.length || start !in 0..(body.length - length) ||
        !body.regionMatches(start, url, 0, length) || !url.startsWith("https://") ||
        url.any { it !in '!'..'~' || it == '\\' }) return null
    if (host.length !in 4..253 || '.' !in host || !topLevel.matches(host.substringAfterLast('.')) ||
        !host.split('.').all(dnsLabel::matches)) return null

    // Android's Uri parser is lenient. Check syntax and the entire raw authority before
    // asking Android for the host or port, then hand off only that same unmodified Uri.
    val parsed = try { URI(url) } catch (_: URISyntaxException) { return null }
    if (!host.equals(parsed.rawAuthority, ignoreCase = true) || !host.equals(parsed.host, ignoreCase = true) ||
        parsed.rawUserInfo != null || parsed.port != -1) return null
    return Uri.parse(url).takeIf {
        it.scheme == "https" && it.encodedAuthority == parsed.rawAuthority && it.host == parsed.host &&
            it.userInfo == null && it.port == -1 && it.toString() == url
    }
}

private fun Message.checkedLinks(): List<WebLink> {
    if (folder == "drafts" || "spoke:body-unavailable" in labels || id.isBlank() || revision.isBlank() || webLinks.size !in 1..32) return emptyList()
    val seen = HashSet<String>()
    var end = 0
    for (link in webLinks) {
        if (link.start < end || link.checkedUri(body) == null || !seen.add(link.url)) return emptyList()
        end = link.start + link.length
    }
    // Freeze the order shown in the dialog, even if the decoded list is mutable.
    return webLinks.toList()
}

internal class MessageLinkReview(
    private val visit: ThreadVisit,
    private val message: Message,
    visibleEnd: Int = message.body.length,
) {
    private val all = message.checkedLinks()
    val links = all.takeWhile { it.start + it.length <= visibleEnd }
    // Give each presentation a fresh identity, including reopening the very same message.
    var session by mutableStateOf<Any?>(null)
        private set

    private fun current(active: ThreadVisit?, messages: List<Message>): Message? {
        if (active !== visit || visit.key.accountId != message.accountId || visit.key.threadId != message.threadId) return null
        return messages.singleOrNull { it.id == message.id }?.takeIf {
            it.accountId == message.accountId && it.threadId == message.threadId && it.folder != "drafts" &&
                "spoke:body-unavailable" !in it.labels && it.revision == message.revision &&
                it.body == message.body && it.webLinks == all
        }
    }

    fun show(active: ThreadVisit?, messages: List<Message>) {
        if (links.isNotEmpty() && current(active, messages) != null) session = Any()
    }

    fun close() { session = null }

    fun destination(token: Any, index: Int, active: ThreadVisit?, messages: List<Message>): Uri? {
        if (token !== session) return null
        val live = current(active, messages) ?: return null
        return links.getOrNull(index)?.checkedUri(live.body)
    }
}

// Material Icons link, Google, Apache License 2.0. Not in the core icon set.
private val chain by lazy {
    ImageVector.Builder("Link", 24.dp, 24.dp, 24f, 24f).addPath(PathParser().parsePathString(
        "M3.9,12c0,-1.71 1.39,-3.1 3.1,-3.1h4V7H7a5,5 0,0 0,0 10h4v-1.9H7c-1.71,0 -3.1,-1.39 -3.1,-3.1z" +
            "M8,13h8v-2H8zM17,7h-4v1.9h4a3.1,3.1 0,0 1,0 6.2h-4V17h4a5,5 0,0 0,0 -10z"
    ).toNodes(), fill = SolidColor(Color.Black)).build()
}

@Composable internal fun MessageLinks(vm: Mailbox, message: Message, visibleEnd: Int) {
    val visit = vm.visit ?: return
    val account = vm.account(message.accountId) ?: return
    fun reading() = !vm.removing && vm.editor == null && vm.account(message.accountId) == account &&
        (vm.filter == null || vm.filter == message.accountId)
    if (!reading() || message.folder == "drafts") return
    val review = remember(vm, visit, account, message.threadId, message.id, message.revision, message.body, message.webLinks, visibleEnd) {
        MessageLinkReview(visit, message, visibleEnd)
    }
    if (review.links.isEmpty()) return
    DisposableEffect(review) { onDispose { review.close() } }
    val single = review.links.singleOrNull()
    TextButton(onClick = { if (reading()) review.show(vm.visit, vm.messages) },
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
        LinkDialog(review.links, review::close) { index ->
            if (reading()) review.destination(token, index, vm.visit, vm.messages) else null
        }
    }
}

@Composable private fun LinkDialog(links: List<WebLink>, dismiss: () -> Unit, destination: (Int) -> Uri?) {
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
                        Text(if (links.size == 1) "Review link" else "Review links",
                            Modifier.semantics { heading() }, style = type.titleLarge)
                        TextButton(dismiss, Modifier.focusRequester(cancel)) { Text("Cancel") }
                    }
                    if (initial) LaunchedEffect(Unit) {
                        cancel.requestFocus()
                        initial = false
                    }
                    Text("Opening a link can tell the sender you visited it.", color = quiet, style = type.bodyMedium)
                }
                itemsIndexed(links) { index, link ->
                    if (index > 0) HorizontalDivider()
                    Text(link.host, Modifier.padding(top = 16.dp, bottom = 4.dp).semantics { heading() },
                        style = type.titleMedium.copy(textDirection = TextDirection.Ltr))
                    Text(link.url, style = type.bodyMedium.copy(textDirection = TextDirection.Ltr))
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        val target = "${index + 1} of ${links.size}, ${link.host}"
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
