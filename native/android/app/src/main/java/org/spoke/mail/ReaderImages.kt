package org.spoke.mail

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.ColorSpace
import android.graphics.ImageDecoder
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableStateSetOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.AnnotatedString
import java.io.IOException
import java.nio.ByteBuffer
import java.util.Base64
import java.util.WeakHashMap
import kotlin.math.sqrt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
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

// Older layouts can omit actions (v1) or embedded pictures (v2).
// Only both flags together allow automatic repair of an existing layout.
internal fun Message.wantsReaderHtml(): Boolean {
    if (formatSender != null || isUnsent || id.startsWith("smtp-copy:") || "spoke:body-unavailable" in labels) return false
    if (readerHtml == null) return needsHtmlRefresh || canRequestHtml
    return canRequestHtml && (needsHtmlRefresh || htmlVersion == 1 || htmlVersion == 2)
}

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

internal val ReaderBlock.Picture.thumbnail: Boolean
    get() = width in 1..192 && (height == null || height in 1..192) || width == null && height in 1..192

// A short declared side alone doesn't tell us whether the other side fits.
// The decoder and the displayed row use the same natural aspect ratio.
internal fun ReaderBlock.Picture?.naturalWidth(w: Int, h: Int): Float =
    this?.width?.toFloat() ?: this?.height?.let { it * (w.toFloat() / h) } ?: w.toFloat()

private fun ReaderBlock.Picture?.fitsThumbnail(w: Int, h: Int): Boolean {
    val natural = naturalWidth(w, h)
    return natural <= 192f && natural <= 192f * (w.toFloat() / h)
}

/** Use only visible ordinals. A folded quote or a footer full of small icons
 * shouldn't make a receipt in the same message unreadable. */
internal class PictureLayout(visible: List<IndexedValue<ReaderPicture>>, document: ReaderDocument?,
                             private val folded: Int = 0) {
    val indices = visible.mapTo(mutableSetOf()) { it.index }
    val slots = indices.size + folded
    private val hints = mutableMapOf<Int, ReaderBlock.Picture>()
    fun hint(index: Int) = hints[index]
    private val small = mutableStateSetOf<Int>()
    val thumbnails: Set<Int> get() = small
    private val unavailable = mutableStateSetOf<Int>()
    val waiting = mutableStateSetOf<Int>()
    val pictureCount get() = indices.size - unavailable.size
    val thumbnailCount get() = small.count { it !in unavailable }

    fun pending() = indices.toMutableSet().apply { removeAll(unavailable) }

    // A photo that failed or needs permission still has a Retry or Load once
    // action. Keep a share for it, without sizing the whole letter around it.
    fun reservedBytes(index: Int, available: Int, remaining: Int): Int {
        val later = folded + unavailable.size - if (index in unavailable) 1 else 0
        return minOf(messageReserve, later * latePictureBytes, available / (remaining + later) * later)
    }

    fun setUnavailable(index: Int, value: Boolean) {
        if (value) unavailable.add(index) else unavailable.remove(index)
    }

    init {
        fun collect(blocks: List<ReaderBlock>) {
            for (block in blocks) when (block) {
                is ReaderBlock.Picture -> if (block.index in indices) {
                    hints[block.index] = block
                    if (block.thumbnail) small.add(block.index)
                }
                is ReaderBlock.Cells -> block.columns.forEach(::collect)
                else -> Unit
            }
        }
        if (document != null) collect(document.blocks)
    }

    // Plain-text fallbacks and many footer icons have no declared dimensions.
    // Refine the height allowance as their actual sizes become known.
    fun measured(index: Int, hint: ReaderBlock.Picture?, width: Int, height: Int) {
        if (index !in indices || width <= 0 || height <= 0) return
        if (hint.fitsThumbnail(width, height)) small.add(index) else small.remove(index)
    }
}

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
    private val engine: Engine, val owner: Account, val visit: ThreadVisit? = null, val current: () -> Boolean,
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
    private var failedPicture by mutableStateOf<Triple<String, String, String>?>(null)
    fun imageChangeFailed(message: Message) = message.accountId == owner.id &&
        failedPicture != null && failedPicture == message.policyKey()
    // The dialog can close while its Settings page remains on screen.
    var dialogClosed = false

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
        // A bridge error can race cancellation when the window stops.
        currentCoroutineContext().ensureActive()
        // An answer from before a saved choice is out of date. The next check replaces it.
        if (!open() || arrivedLater(message) || asked != changes || version != revocation) return true
        if (policy == null) policies.remove(key) else policies[key] = version to policy
        return policy != null
    }

    // The mailbox still needs the write result if Settings closed while the engine was saving.
    private suspend fun update(changesImages: Boolean = true, revoke: Boolean = false, from: Message? = null,
                               request: suspend () -> ImageSettings): Boolean {
        if (busy || !current() || owner.sample) return false
        busy = true
        failed = false
        if (changesImages) failedPicture = null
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
                if (changesImages) failedPicture = from?.policyKey()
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
    suspend fun setAlways(always: Boolean, from: Message? = null) =
        update(revoke = !always, from = from) { engine.setMailboxImages(owner.id, always) }
    suspend fun setFormatted(formatted: Boolean) = update(changesImages = false) { engine.setFormatted(owner.id, formatted) }
    suspend fun setFormattedSender(sender: String, allowed: Boolean) = update(changesImages = false) {
        engine.setFormattedSender(owner.id, sender, allowed)
    }
    suspend fun allow(message: Message) = !message.pictures?.sender.isNullOrBlank() &&
        policy(message)?.onceOnly == false && update(from = message) { engine.allowImageSender(message) }
    suspend fun remove(sender: String) = update(revoke = true) { engine.removeImageSender(owner.id, sender) }

    // Bound both the temporary base64/decode allocations and the sum of images held by composed rows.
    private val loads = Mutex()
    private class Detail(val data: String, val plan: ImagePlan)
    private data class LoadedPicture(
        val key: Triple<String, String, String>, val index: Int, val share: Share, val tall: Boolean, val detail: Detail?,
    )
    private val retained = WeakHashMap<Bitmap, LoadedPicture>()
    private val spaceChanges = MutableStateFlow(0)
    fun release(picture: ReaderBitmap) {
        if (retained.remove(picture.bitmap) != null) spaceChanges.value++
    }

    private class Share(var reserved: Int = 0)

    private class Space(val used: Int, val here: Int, val reserved: Int) {
        val other get() = used - here
        val available get() = imageSpace(used + reserved, here)
    }

    // Holds belong to a message, including the gap between checking a policy
    // and granting it. A second row must leave those pixels available.
    private fun space(key: Triple<String, String, String>, replacing: Bitmap? = null): Space {
        var used = 0
        var here = 0
        val others = mutableSetOf<Share>()
        for ((bitmap, loaded) in retained) {
            val bytes = bitmap.allocationByteCount
            used += bytes
            if (loaded.key == key) {
                if (bitmap !== replacing) here += bytes
            } else {
                others.add(loaded.share)
            }
        }
        return Space(used, here, others.sumOf { it.reserved })
    }

    // A third message should not decode a receipt from the scraps left by the
    // first two. Give each message the same minimum share before it starts.
    private suspend inline fun withImageSpace(message: Message, index: Int, layout: PictureLayout?,
                                              load: (Space) -> ReaderBitmap?): ReaderBitmap? {
        val key = message.policyKey() ?: return null
        while (true) {
            val before = spaceChanges.value
            loads.withLock {
                val space = space(key)
                val minimum = if (space.here == 0) messageReserve else messageReserve / 64
                if (space.available >= minimum) return load(space)
            }
            layout?.waiting?.add(index)
            try {
                spaceChanges.first { it != before }
            } finally {
                layout?.waiting?.remove(index)
            }
        }
    }

    suspend fun load(message: Message, index: Int, access: ImageAccess, version: Int = revocation,
                     layout: PictureLayout? = null, reading: () -> Boolean): ReaderBitmap? = withImageSpace(message, index, layout) { space ->
        val pictures = message.pictures ?: return null
        val item = pictures.items.getOrNull(index) ?: return null
        fun eligible() = reading() && current() && message.accountId == owner.id &&
            (!item.remote || !owner.sample && !revoking && version == revocation) &&
            access != ImageAccess.Blocked && item.access(policy(message), access == ImageAccess.Once) == access
        if (!eligible()) return null
        // Embedded and remote pictures can finish in a different order from the manifest.
        // Count only published rows from this version, but charge every open message.
        val key = message.policyKey() ?: return null
        val pending = layout?.pending() ?: pictures.items.indices.take(64).toMutableSet()
        var firstTicket = true
        for (loaded in retained.values) {
            if (loaded.key == key) {
                if (loaded.tall) firstTicket = false
                pending.remove(loaded.index)
            }
        }
        pending.remove(index)
        val thumbnails = if (layout == null) 0 else pending.count { it in layout.thumbnails }
        val hint = layout?.hint(index)
        val remaining = 1 + pending.size
        val free = space.available
        val available = free - (layout?.reservedBytes(index, free, remaining) ?: 0)
        val byteLimit = imageByteLimit(remaining, available)
        if (byteLimit < 4) return null
        val data = try {
            engine.readerImage(message, index, access == ImageAccess.Once) {
                // The reader queue can outlive the screen. Read the visit, viewport and policy
                // together from a fresh read-only snapshot on the worker just before dispatch.
                val snapshot = Snapshot.takeSnapshot()
                try { snapshot.enter { eligible() } } finally { snapshot.dispose() }
            }
        } catch (_: MailError) {
            currentCoroutineContext().ensureActive()
            return null
        }
        if (!eligible()) return null
        return decodeAndPublish(data.data, byteLimit, ::eligible, { width, height ->
            imagePlan(width, height, remaining, available, thumbnails, hint.fitsThumbnail(width, height), firstTicket)
        }) { picture ->
            val width = picture.sourceWidth
            val height = picture.sourceHeight
            val thumbnail = hint.fitsThumbnail(width, height)
            // Scrolling can leave two expanded messages sharing the screen for
            // only a moment. Keep a bounded copy of compressed data for rows
            // that would look visibly sharper on their own. Never fetch twice.
            val detail = if (space.other > 0 && !thumbnail &&
                data.data.length + retained.values.sumOf { it.detail?.data?.length ?: 0 } <= maxDetailChars) {
                val count = (layout?.pictureCount ?: pictures.items.size).coerceIn(1, 64)
                val alone = imageSpace(0, 0)
                val room = alone - (layout?.reservedBytes(index, alone, count) ?: 0)
                val small = (layout?.thumbnailCount ?: 0).coerceIn(0, count - 1)
                val share = (room - small * minOf(thumbnailBytes, room / count)) / (count - small)
                imagePlan(width, height, available = share)
                    ?.takeIf { it.width > picture.bitmap.width * 5 / 4 }
                    ?.let { Detail(data.data, it) }
            } else null
            // A disposed row has already had its turn. Releasing its pixels
            // must not create a new reservation in the remaining rows.
            val siblings = retained.values.filter { it.key == key }
            val share = siblings.firstOrNull()?.share ?: Share()
            val slots = (layout?.slots ?: pictures.items.size).coerceAtMost(64)
            val waiting = (slots - siblings.size - 1).coerceAtLeast(0)
            // A second partially blocked letter can only hold what it left
            // free. Otherwise it would spend the first letter's allowance.
            share.reserved = minOf(messageReserve, waiting * latePictureBytes, free - picture.bitmap.allocationByteCount)
            retained[picture.bitmap] = LoadedPicture(key, index, share, !thumbnail && portrait(width, height), detail)
            spaceChanges.value++
        }
    }

    fun canSharpen(shown: ReaderBitmap) = retained[shown.bitmap]?.detail != null

    suspend fun sharpen(shown: ReaderBitmap, reading: () -> Boolean): ReaderBitmap? {
        val old = retained[shown.bitmap] ?: return null
        val detail = old.detail ?: return null
        val bytes = detail.plan.width * detail.plan.height * 4
        fun eligible() = reading() && current() && retained[shown.bitmap] === old
        while (eligible()) {
            val before = spaceChanges.value
            loads.withLock {
                if (!eligible()) return null
                // The old pixels are still on screen during the decode.
                if (bytes <= space(old.key, shown.bitmap).available - old.share.reserved) {
                    return decodeAndPublish(detail.data, bytes, ::eligible, { _, _ -> detail.plan }) { picture ->
                        retained.remove(shown.bitmap)
                        retained[picture.bitmap] = old.copy(detail = null)
                    }
                }
            }
            spaceChanges.first { it != before }
        }
        return null
    }

    private suspend fun decodeAndPublish(
        data: String, byteLimit: Int, eligible: () -> Boolean, target: (Int, Int) -> ImagePlan?,
        publish: (ReaderBitmap) -> Unit,
    ): ReaderBitmap? {
        // Cancellation can discard the return value on dispatch back to the reader.
        // Recycle only unpublished pixels. Compose may still be drawing a released row.
        var unpublished: ReaderBitmap? = null
        try {
            withContext(Dispatchers.Default) {
                unpublished = decodePicture(data, target)
            }
            val picture = unpublished ?: return null
            val bitmap = picture.bitmap
            if (!eligible() || bitmap.width > maxPictureWidth || bitmap.height > maxPictureHeight ||
                bitmap.allocationByteCount !in 1..byteLimit) return null
            publish(picture)
            unpublished = null
            return picture
        } finally {
            unpublished?.bitmap?.recycle()
        }
    }
}

private const val readerImageBytes = 12 * 1024 * 1024
private const val messageReserve = 2 * 1024 * 1024
private const val latePictureBytes = 384 * 384 * 4
private const val maxDetailChars = 1024 * 1024
private const val maxPictureBytes = 4 * 1024 * 1024
private const val maxPictureWidth = 1280
private const val maxPictureHeight = 4096
private const val thumbnailBytes = 192 * 192 * 4

// Two expanded messages can share the viewport, particularly a search hit
// and the latest reply. A single newsletter cannot spend the whole visit.
internal fun imageSpace(used: Int, inMessage: Int) =
    minOf(readerImageBytes - used, readerImageBytes - messageReserve - inMessage).coerceAtLeast(0)

private fun portrait(width: Int, height: Int) = height > 192 && 2 * height >= 3 * width

internal class ReaderBitmap(val bitmap: Bitmap, val sourceWidth: Int, val sourceHeight: Int) {
    // Sample once on the decode worker. A failed contrast check can still display the original.
    val ink = try { bitmap.transparentInk() }
        catch (_: RuntimeException) { null }
        catch (_: OutOfMemoryError) { null }
}

internal enum class PictureInk { Dark, Light }

private fun Bitmap.transparentInk(): PictureInk? {
    if (!hasAlpha()) return null
    val w = width
    val h = height
    val columns = minOf(w, 64)
    val rows = minOf(h, 64)
    // Read one scanline per sampled row instead of crossing into native
    // code for each pixel. getPixels returns straight sRGB.
    val pixels = IntArray(w)
    var clear = 0
    var ink = 0
    var dark = 0
    var light = 0
    for (row in 0 until rows) {
        val y = (2 * row + 1) * h / (2 * rows)
        getPixels(pixels, 0, w, 0, y, w, 1)
        for (column in 0 until columns) {
            val x = (2 * column + 1) * w / (2 * columns)
            val pixel = pixels[x]
            val alpha = Color.alpha(pixel)
            if (alpha < 16) {
                clear++
                continue
            }
            ink += alpha
            val luma = 54 * Color.red(pixel) + 183 * Color.green(pixel) + 19 * Color.blue(pixel)
            if (luma <= 96 * 256) dark += alpha
            if (luma >= 160 * 256) light += alpha
        }
    }
    // Full circular photos have about 21% clear space. Allow a colored mark
    // beside the lettering, but leave designs with mixed dark and light ink alone.
    if (clear * 4 < columns * rows || ink == 0) return null
    return when {
        dark * 2 >= ink && dark >= light * 3 -> PictureInk.Dark
        light * 2 >= ink && light >= dark * 3 -> PictureInk.Light
        else -> null
    }
}

internal data class ImagePlan(val width: Int, val height: Int)

internal fun imageByteLimit(remaining: Int, available: Int): Int {
    // Keep at least a thumbnail for every remaining picture whenever possible.
    val count = remaining.coerceIn(1, 64)
    val bytes = available.coerceIn(0, readerImageBytes)
    val reserve = minOf(thumbnailBytes, bytes / count)
    return minOf(maxPictureBytes, bytes - (count - 1) * reserve)
}

internal fun imagePlan(width: Int, height: Int, count: Int = 1, available: Int = readerImageBytes,
                       thumbnails: Int = 0, thumbnail: Boolean = false, firstTicket: Boolean = true): ImagePlan? {
    if (width !in 1..16384 || height !in 1..16384 || width * height > 32 * 1024 * 1024) return null
    val limit = imageByteLimit(count, available) / 4
    if (limit < 1) return null
    val bytes = available.coerceIn(0, readerImageBytes)
    val remaining = count.coerceIn(1, 64)
    val small = thumbnails.coerceIn(0, remaining - 1)
    val share = maxOf(1, (bytes - small * minOf(thumbnailBytes, bytes / remaining)) / (remaining - small) / 4)
    val column = minOf(320, width)
    val pixels = minOf(limit, when {
        thumbnail -> thumbnailBytes / 4
        // Keep one ticket sharp even if its footer icons have no size hints.
        // Split the rest evenly instead of starving the last panel.
        firstTicket && portrait(width, height) -> maxOf(share, column * column * height / width)
        width >= height -> maxOf(share, (bytes - (readerImageBytes - maxPictureBytes)) / 4)
        else -> share
    })
    val scale = minOf(1.0, maxPictureWidth.toDouble() / width, maxPictureHeight.toDouble() / height,
        sqrt(pixels.toDouble() / (width * height)))
    val w = (width * scale).toInt().coerceIn(1, pixels)
    return ImagePlan(w, (height * scale).toInt().coerceIn(1, pixels / w))
}

private fun decodePicture(data: String, target: (Int, Int) -> ImagePlan?): ReaderBitmap? {
    if (data.length !in 1..(12 * 1024 * 1024)) return null
    return try {
        val source = ImageDecoder.createSource(ByteBuffer.wrap(Base64.getDecoder().decode(data)))
        var width = 0
        var height = 0
        // Decode to the exact target. Rounding the sample to a power of two can
        // halve the resolution of a ticket that barely exceeds the pixel budget.
        val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            width = info.size.width
            height = info.size.height
            val plan = requireNotNull(target(width, height))
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB))
            decoder.setTargetSize(plan.width, plan.height)
        }
        ReaderBitmap(bitmap, width, height)
    } catch (_: IOException) { null }
    catch (_: RuntimeException) { null }
    catch (_: OutOfMemoryError) { null }
}
