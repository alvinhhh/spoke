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

/** For display in settings only. [ImagePolicy] decides what one message may load. */
@Serializable internal class ImageSettings(val always: Boolean, val senders: List<String>)

/** [onceOnly] marks Spam and Trash, where nothing loads unasked and no choice can be saved. */
@Serializable internal class ImagePolicy(val allowed: Boolean, val onceOnly: Boolean) {
    val automatic get() = allowed && !onceOnly
}

private val rasterTypes = setOf("image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp")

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

    private val policies = mutableStateMapOf<Triple<String, String, String>, Pair<Int, ImagePolicy>>()
    /** Counts saved choices. Each one can change the policy of every message in this visit. */
    var changes by mutableIntStateOf(0)
        private set
    private fun Message.policyKey() = pictures?.let { Triple(id, it.version, folder) }
    fun arrivedLater(message: Message) = visit != null && !visit.openedWith(message)

    fun policy(message: Message): ImagePolicy? {
        if (message.accountId != owner.id || revoking) return null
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
        if (!open() || asked != changes || version != revocation) return true
        if (policy == null) policies.remove(key) else policies[key] = version to policy
        return policy != null
    }

    private suspend fun update(saves: Boolean = true, revoke: Boolean = false, request: suspend () -> ImageSettings) {
        if (busy || !current() || owner.sample) return
        busy = true
        failed = false
        if (revoke) {
            revoked.pending++
            revoked.version++
        }
        try {
            val result = request()
            if (current()) settings = result
        } catch (_: MailError) {
            if (current()) failed = true
        } finally {
            // A failed or cancelled request may still have been saved.
            if (revoke) revoked.pending--
            if (saves) changes++
            busy = false
        }
    }

    suspend fun status() = update(saves = false) { engine.imageSettings(owner.id) }
    suspend fun setAlways(always: Boolean) = update(revoke = !always) { engine.setMailboxImages(owner.id, always) }
    suspend fun allow(message: Message) {
        if (message.accountId == owner.id && policy(message)?.onceOnly == false) update { engine.allowImageSender(message) }
    }
    suspend fun remove(sender: String) = update(revoke = true) { engine.removeImageSender(owner.id, sender) }

    // Bound both the temporary base64/decode allocations and the sum of images held by composed rows.
    private val loads = Mutex()
    private var retained = 0
    fun release(bitmap: Bitmap) { retained -= bitmap.allocationByteCount }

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
        // Cancellation can discard the return value on dispatch back to the reader.
        // Recycle only unpublished pixels. Compose may still be drawing a released row.
        var unpublished: Bitmap? = null
        try {
            withContext(Dispatchers.Default) { unpublished = decodePicture(data.data, pictures.items.size) }
            val bitmap = unpublished ?: return null
            if (!eligible() || bitmap.width > 1280 || bitmap.height > 1280 ||
                bitmap.allocationByteCount > 12 * 1024 * 1024 - retained) return null
            retained += bitmap.allocationByteCount
            unpublished = null
            bitmap
        } finally {
            unpublished?.recycle()
        }
    }
}

internal fun imageSample(width: Int, height: Int, count: Int): Int? {
    if (width !in 1..16384 || height !in 1..16384 || width * height > 32 * 1024 * 1024) return null
    val limit = 1024 * 1024 / count.coerceIn(1, 64)
    var sample = 1
    while (true) {
        val w = (width + sample - 1) / sample
        val h = (height + sample - 1) / sample
        if (w <= 1280 && h <= 1280 && w * h <= limit) return sample
        sample *= 2
    }
}

private fun decodePicture(data: String, count: Int): Bitmap? {
    if (data.length !in 1..(12 * 1024 * 1024)) return null
    return try {
        val bytes = Base64.getDecoder().decode(data)
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        options.inSampleSize = imageSample(options.outWidth, options.outHeight, count) ?: return null
        options.inJustDecodeBounds = false
        options.inPreferredConfig = Bitmap.Config.ARGB_8888
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    } catch (_: RuntimeException) { null }
    catch (_: OutOfMemoryError) { null }
}
