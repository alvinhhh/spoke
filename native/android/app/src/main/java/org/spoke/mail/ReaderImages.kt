package org.spoke.mail

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.AnnotatedString
import java.util.Base64
import java.util.WeakHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable

@Serializable data class ReaderPicture(val offset: Int, val alt: String, val remote: Boolean) {
    override fun toString() = "ReaderPicture(<redacted>)"
}

@Serializable data class ReaderPictures(val version: String, val sender: String? = null, val items: List<ReaderPicture>) {
    override fun toString() = "ReaderPictures(<redacted>)"
}

@Serializable internal class ImageData(val data: String)

/** Display choices never grant permission for remote images. Only [ImagePolicy] can do that. */
@Serializable internal class ImageSettings(
    val always: Boolean, val senders: List<String>, val formatted: Boolean = true,
    val formattedSenders: List<String> = emptyList(),
) {
    fun formats(message: Message): Boolean {
        if (formatted) return true
        val entry = recipients(message.from).singleOrNull()?.takeIf(::validRecipient) ?: return false
        val address = entry.substringAfter('<').removeSuffix(">").trim()
        return formattedSenders.any { it.equals(address, ignoreCase = true) }
    }
}

/** [onceOnly] marks Spam and Trash, where nothing loads unasked and no choice can be saved. */
@Serializable internal class ImagePolicy(val allowed: Boolean, val onceOnly: Boolean) {
    val automatic get() = allowed && !onceOnly
}

private val rasterTypes = setOf("image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp")

internal fun Message.wantsReaderHtml() = (needsHtmlRefresh || canRequestHtml) && readerHtml == null &&
    formatSender == null && !isUnsent && !id.startsWith("smtp-copy:") && "spoke:body-unavailable" !in labels

// Short cached letters can be requested explicitly without downloading every plain message on upgrade.
internal fun Message.autoRefreshHtml() = needsHtmlRefresh && wantsReaderHtml() && htmlRefreshIssue == null &&
    !folder.equals("spam", true) && !folder.equals("junk", true) && !folder.equals("trash", true)

internal fun Message.formattingProblem(): String? = if (!wantsReaderHtml()) null else when (htmlRefreshIssue) {
    null -> null
    "notFound" -> "The server couldn’t find this message."
    "tooLarge" -> "This message is too large to refresh."
    else -> "Formatting is unavailable for this message."
}

internal fun Message.formattingOffer() = formatSender?.takeIf {
    readerHtml == null && !isUnsent && "spoke:body-unavailable" !in labels && validAddress(it)
}

internal fun Message.needsImageRefresh() = !imagesScanned && pictures == null &&
    (remoteImages > suspectedTrackers || attachments.any { it.mime.substringBefore(';').trim().lowercase() in rasterTypes })

/** The ordinal belongs to the original manifest, even when a quote is folded or two pictures share an offset. */
internal fun Message.visiblePictures(content: AnnotatedString, folded: Boolean): List<IndexedValue<ReaderPicture>> {
    val manifest = pictures ?: return emptyList()
    if (manifest.version.isBlank() || folder == "drafts" || id.isBlank() || "spoke:body-unavailable" in labels) return emptyList()
    val links = content.getLinkAnnotations(0, content.length)
    return manifest.items.take(64).withIndex().filter { (_, item) ->
        val at = item.offset
        at in 0..(if (folded) content.length else body.length) &&
            !(at in 1 until body.length && body[at - 1].isHighSurrogate() && body[at].isLowSurrogate()) &&
            links.none { at > it.start && at < it.end }
    }.sortedBy { it.value.offset }
}

internal enum class ImageAccess { Blocked, Once, Normal }

internal fun Set<Int>.visibleImageGrants(visible: List<IndexedValue<ReaderPicture>>) =
    intersect(visible.map { it.index })

/** Without an answer from the engine, remote pictures stay blocked unless someone asks for them once. */
internal fun ReaderPicture.access(policy: ImagePolicy?, once: Boolean) = when {
    !remote || policy?.automatic == true -> ImageAccess.Normal
    once -> ImageAccess.Once
    else -> ImageAccess.Blocked
}

// Settings and open readers have separate preferences. Share only invalidation, never grants or images.
private class ImageRevocations {
    var version by mutableIntStateOf(0)
    var pending by mutableIntStateOf(0)
}

private val revocations = WeakHashMap<Engine, MutableMap<String, ImageRevocations>>()

/** One settings dialog or one visit. Late replies cannot change the next account's policy. */
internal class ImagePreferences(
    private val engine: Engine, val owner: Account, private val visit: ThreadVisit? = null, val current: () -> Boolean,
) {
    private val revoked = synchronized(revocations) {
        revocations.getOrPut(engine) { mutableMapOf() }.getOrPut(owner.id) { ImageRevocations() }
    }
    val revocation get() = revoked.version
    val revoking get() = revoked.pending > 0
    var settings by mutableStateOf<ImageSettings?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    var failed by mutableStateOf(false)
        private set
    var imageChangeFailed by mutableStateOf(false)
        private set

    private val policies = mutableStateMapOf<Triple<String, String, String>, Pair<Int, ImagePolicy>>()
    /** Only a remote image choice can change the policy of every message in this visit. */
    var changes by mutableIntStateOf(0)
        private set
    private fun Message.policyKey() = pictures?.let { Triple(id, it.version, folder) }
    fun arrivedLater(message: Message) = visit != null && !visit.openedWith(message)

    fun policy(message: Message): ImagePolicy? {
        if (message.accountId != owner.id || revoking || arrivedLater(message)) return null
        val (version, policy) = policies[message.policyKey() ?: return null] ?: return null
        return policy.takeIf { version == revocation }
    }

    /** Returns false when the engine could not answer for a message that is still open. */
    suspend fun check(message: Message, reading: () -> Boolean): Boolean {
        val key = message.policyKey() ?: return true
        fun open() = current() && reading()
        if (owner.sample || message.accountId != owner.id || arrivedLater(message) || !open() || revoking) return true
        val asked = changes
        val version = revocation
        val policy = try { engine.imagePolicy(message) } catch (_: MailError) { null }
        // An answer from before a saved choice is out of date. The next check replaces it.
        if (!open() || arrivedLater(message) || asked != changes || version != revocation) return true
        if (policy == null) policies.remove(key) else policies[key] = version to policy
        return policy != null
    }

    // The mailbox still needs the write result if Settings closed while the engine was saving.
    private suspend fun update(changesImages: Boolean = true, revoke: Boolean = false, request: suspend () -> ImageSettings): Boolean {
        if (busy || !current() || owner.sample) return false
        busy = true
        failed = false
        if (changesImages) imageChangeFailed = false
        if (revoke) {
            revoked.pending++
            revoked.version++
        }
        try {
            val result = request()
            if (current()) settings = result
            return true
        } catch (_: MailError) {
            if (current()) {
                failed = true
                if (changesImages) imageChangeFailed = true
            }
            return false
        } finally {
            // A failed or cancelled request may still have been saved.
            if (revoke) revoked.pending--
            if (changesImages) changes++
            busy = false
        }
    }

    suspend fun status() = update(changesImages = false) { engine.imageSettings(owner.id) }
    suspend fun setAlways(always: Boolean) = update(revoke = !always) { engine.setMailboxImages(owner.id, always) }
    suspend fun setFormatted(formatted: Boolean) = update(changesImages = false) { engine.setFormatted(owner.id, formatted) }
    suspend fun setFormattedSender(sender: String, allowed: Boolean) = update(changesImages = false) {
        engine.setFormattedSender(owner.id, sender, allowed)
    }
    suspend fun allow(message: Message) {
        if (message.accountId == owner.id && policy(message)?.onceOnly == false) update { engine.allowImageSender(message) }
    }
    suspend fun remove(sender: String) = update(revoke = true) { engine.removeImageSender(owner.id, sender) }

    // Bound both the temporary base64/decode allocations and the sum of images held by composed rows.
    private val loads = Mutex()
    private val retained = WeakHashMap<Bitmap, Triple<String, String, String>>()
    fun release(bitmap: Bitmap) { retained.remove(bitmap) }

    suspend fun load(message: Message, index: Int, access: ImageAccess, version: Int = revocation,
                     reading: () -> Boolean): Bitmap? = loads.withLock {
        val pictures = message.pictures ?: return null
        val item = pictures.items.getOrNull(index) ?: return null
        fun eligible() = current() && reading() && message.accountId == owner.id &&
            (!item.remote || !owner.sample && !revoking && version == revocation) &&
            access != ImageAccess.Blocked && item.access(policy(message), access == ImageAccess.Once) == access
        if (!eligible()) return null
        val data = try {
            engine.readerImage(message, index, access == ImageAccess.Once) {
                // The reader queue can outlive the screen. Read the visit, viewport and policy
                // together from a fresh read-only snapshot on the worker just before dispatch.
                val snapshot = Snapshot.takeSnapshot()
                try { snapshot.enter { eligible() } } finally { snapshot.dispose() }
            }
        } catch (_: MailError) { return null }
        if (!eligible()) return null
        // Embedded and remote pictures can finish in a different order from the manifest.
        // Count only published rows from this version, but charge every open message.
        val key = message.policyKey() ?: return null
        val remaining = pictures.items.size.coerceAtMost(64) - retained.values.count { it == key }
        val available = readerImageBytes - retained.keys.sumOf { it.allocationByteCount }
        val byteLimit = imageByteLimit(remaining, available)
        if (byteLimit < 4) return null
        // Cancellation can discard the return value on dispatch back to the reader.
        // Recycle only unpublished pixels. Compose may still be drawing a released row.
        var unpublished: Bitmap? = null
        try {
            withContext(Dispatchers.Default) { unpublished = decodePicture(data.data, remaining, available) }
            val bitmap = unpublished ?: return null
            if (!eligible() || bitmap.width > maxPictureWidth || bitmap.height > maxPictureHeight ||
                bitmap.allocationByteCount !in 1..byteLimit) return null
            retained[bitmap] = key
            unpublished = null
            bitmap
        } finally {
            unpublished?.recycle()
        }
    }
}

private const val readerImageBytes = 12 * 1024 * 1024
private const val maxPictureBytes = 4 * 1024 * 1024
private const val maxPictureWidth = 1280
private const val maxPictureHeight = 4096

internal fun imageByteLimit(remaining: Int, available: Int): Int {
    // Leave a 192 x 192 ARGB thumbnail per outstanding picture. If another message
    // has already used that space, share what remains equally. Tiny icons return
    // their unused allowance to the next decode.
    val count = remaining.coerceIn(1, 64)
    val bytes = available.coerceIn(0, readerImageBytes)
    val reserve = minOf(192 * 192 * 4, bytes / count)
    return minOf(maxPictureBytes, bytes - (count - 1) * reserve)
}

internal fun imageSample(width: Int, height: Int, count: Int = 1, available: Int = readerImageBytes): Int? {
    if (width !in 1..16384 || height !in 1..16384 || width * height > 32 * 1024 * 1024) return null
    val limit = imageByteLimit(count, available) / 4
    if (limit < 1) return null
    var sample = 1
    while (true) {
        val w = (width + sample - 1) / sample
        val h = (height + sample - 1) / sample
        if (w <= maxPictureWidth && h <= maxPictureHeight && w * h <= limit) return sample
        sample *= 2
    }
}

private fun decodePicture(data: String, remaining: Int, available: Int): Bitmap? {
    if (data.length !in 1..(12 * 1024 * 1024)) return null
    return try {
        val bytes = Base64.getDecoder().decode(data)
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        options.inSampleSize = imageSample(options.outWidth, options.outHeight, remaining, available) ?: return null
        options.inJustDecodeBounds = false
        options.inScaled = false
        options.inPreferredConfig = Bitmap.Config.ARGB_8888
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    } catch (_: RuntimeException) { null }
    catch (_: OutOfMemoryError) { null }
}
