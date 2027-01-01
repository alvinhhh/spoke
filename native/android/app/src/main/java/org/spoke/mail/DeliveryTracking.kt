package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

// docs/tracking.md is the contract. The engine stores every choice and result, decides what a message carries and makes every
// request to an image service. The key that reads or deletes an image never reaches this side.

/** What mail asks for: the defaults of a mailbox, or what applies to one draft. Without [origin] there is no image service. */
@Serializable internal data class TrackingSettings(
    val accountId: String, val sample: Boolean, val origin: String? = null, val pixel: Boolean, val receipt: Boolean,
    val spokeFooter: Boolean = true,
)

/** What is known about the image of a message. */
internal enum class ImageState {
    /** Part of the message that went out. */
    active,
    /** Registered at the service. It is not confirmed that the message went out with it. */
    reserved,
    /** Never confirmed by the service, so it was left out of the message. */
    unavailable,
    /** The service cannot find it. A load from before stays on record. */
    missing,
    /** To be deleted, but the service has not confirmed that. */
    removing,
    /** Deleted at the service. */
    revoked;

    val canCheck get() = this == active || this == missing
    val canStop get() = this != revoked
    /** Whether the message that went out contains it. */
    val sent get() = this == active || this == missing
    /** Whether a message that went out can still lead to a request. */
    val live get() = this == active || this == reserved || this == removing
}

/** The image of one message. A load does not say that someone read the message, or who loaded it. */
@Serializable internal data class TrackedImage(
    val eventId: String, val subject: String, val origin: String, val createdAt: Long, val expiresAt: Long,
    val firstLoadAt: Long? = null, val state: ImageState, val recipient: String? = null, val recipientCount: Int = 0,
) {
    fun sameCopy(other: TrackedImage) = eventId == other.eventId && origin == other.origin &&
        recipientCount == other.recipientCount && recipient == other.recipient
}

/** One class per action, with exactly the fields that the engine accepts for it. */
@Serializable internal sealed interface TrackingCommand {
    @Serializable @SerialName("status") data class Status(val draftId: String? = null) : TrackingCommand
    // The engine insists on an origin, even if it is null. Fields without a default are always written.
    /** [confirmed] means that a person chose exactly this. */
    @Serializable @SerialName("configure") data class Configure(
        val origin: String?, val pixel: Boolean, val receipt: Boolean, val spokeFooter: Boolean, val confirmed: Boolean,
    ) : TrackingCommand
    @Serializable @SerialName("choose") data class Choose(
        val draftId: String, val origin: String?, val pixel: Boolean, val receipt: Boolean, val spokeFooter: Boolean,
    ) : TrackingCommand
    @Serializable @SerialName("events") data class Events(val offset: Int = 0) : TrackingCommand
    @Serializable @SerialName("refresh") data class Refresh(val eventId: String, val origin: String) : TrackingCommand
    @Serializable @SerialName("revoke") data class Revoke(val eventId: String, val origin: String) : TrackingCommand

    /** The action and its fields as the engine reads them. */
    val fields get() = wire.encodeToJsonElement(this).jsonObject
}
private val wire = Json { classDiscriminator = "action"; ignoreUnknownKeys = true }
/** The code of a request that contains nothing a person typed, so `invalid` must not send them looking for a mistake. */
private val Exception.fault get() = code.takeIf { it != "invalid" } ?: "internal"

/** Asks the engine, and refuses an answer that is about something else. One per engine, so windows change settings in turn. */
internal class DeliveryTracking(private val engine: Engine) {
    companion object {
        /** The engine lists this many images at a time. */
        const val PAGE = 100
    }
    // A new draft must not inherit an intermediate choice while this mailbox's switches are being saved.
    private val changes = ConcurrentHashMap<String, Mutex>()
    private fun settingsLock(account: Account) = changes.computeIfAbsent(account.id) { Mutex() }

    private inline fun <reified T> JsonElement.decode(): T =
        try { wire.decodeFromJsonElement<T>(this) } catch (_: IllegalArgumentException) { throw MailError("internal") }
    private fun JsonElement.settingsFor(account: Account) = decode<TrackingSettings>().also {
        if (it.accountId != account.id || it.sample != account.sample) throw MailError("wrongAccount")
    }

    /** Only mailbox replies can offer a service. Drafts and restoreDelivery carry just the chosen settings. */
    data class Defaults(val settings: TrackingSettings, val hostedOrigin: String?)
    private suspend fun mailbox(account: Account, command: TrackingCommand): Defaults {
        val reply = engine.track(account.id, command)
        val settings = reply.settingsFor(account)
        val hosted = (reply.jsonObject["hostedOrigin"] as? JsonPrimitive)?.contentOrNull
            ?.takeIf { !account.sample && it == "https://spoke-open.alvinhua.ng" }
        return Defaults(settings, hosted)
    }

    /** What new mail in this mailbox starts with. */
    suspend fun defaults(account: Account) = settingsLock(account).withLock { mailbox(account, TrackingCommand.Status()) }
    suspend fun choice(account: Account, draftId: String) = settingsLock(account).withLock {
        engine.track(account.id, TrackingCommand.Status(draftId)).settingsFor(account)
    }

    suspend fun configure(account: Account, seen: TrackingSettings, wanted: TrackingSettings) = configure(account, seen) { wanted }

    /**
     * Call only for something a person just chose. [seen] is what they were looking at. If that is out of date nothing changes,
     * because an old window could otherwise bring back a service that was removed.
     */
    suspend fun configure(account: Account, seen: TrackingSettings, latest: () -> TrackingSettings) = settingsLock(account).withLock {
        var expected = seen
        var wanted: TrackingSettings
        var result: Defaults
        do {
            if (mailbox(account, TrackingCommand.Status()).settings != expected) throw MailError("conflict")
            wanted = latest()
            result = mailbox(account, TrackingCommand.Configure(wanted.origin, wanted.pixel, wanted.receipt, wanted.spokeFooter, confirmed = true))
            // The engine has its own way of writing an address.
            val saved = result.settings
            if (saved != wanted.copy(origin = saved.origin) || (saved.origin == null) != (wanted.origin == null)) throw MailError("internal")
            expected = saved
        } while (latest() != wanted)
        result
    }

    /** Refused with `conflict` if the mailbox has another service by now, or the draft can no longer be edited. */
    suspend fun choose(account: Account, draftId: String, wanted: TrackingSettings) =
        engine.track(account.id, TrackingCommand.Choose(draftId, wanted.origin, wanted.pixel, wanted.receipt, wanted.spokeFooter))
            .settingsFor(account).also {
                if (it != wanted) throw MailError("internal")
            }

    /** What this device has recorded, newest first and a [PAGE] at a time. Contacts no service. */
    suspend fun images(account: Account, offset: Int = 0) =
        engine.track(account.id, TrackingCommand.Events(offset)).decode<List<TrackedImage>>()
    /** Whether mail from this mailbox can still lead to requests at an image service. */
    suspend fun anyLive(account: Account): Boolean {
        var offset = 0
        do {
            val page = images(account, offset)
            if (page.any { it.state.live }) return true
            offset += page.size
        } while (page.size >= PAGE && offset < 10_000)
        return false
    }
    /** Contacts the image's service once. */
    suspend fun check(account: Account, image: TrackedImage) = contact(account, image, TrackingCommand.Refresh(image.eventId, image.origin))
    /** Asks the image's service to delete it. Without an answer the engine remembers that it still has to be deleted. */
    suspend fun stop(account: Account, image: TrackedImage) = contact(account, image, TrackingCommand.Revoke(image.eventId, image.origin))
    private suspend fun contact(account: Account, image: TrackedImage, command: TrackingCommand): TrackedImage {
        // Nothing in sample mail may lead to a request.
        if (account.sample) throw MailError("denied")
        return engine.track(account.id, command).decode<TrackedImage>().also {
            if (!image.sameCopy(it)) throw MailError("internal")
        }
    }
}

/**
 * What one open draft asks for. It keeps the account and draft it was opened with, and never touches the draft's text, revision
 * or sender. [free] says whether the draft can be changed at the moment.
 */
internal class DraftTracking(
    private val host: Host, private val client: DeliveryTracking, private val scope: CoroutineScope,
    private val account: Account, private val draftId: String, private val free: () -> Boolean,
) {
    /** What the composer shows. A message is sent with exactly this or not at all. Null until the engine has answered. */
    var shown by mutableStateOf<TrackingSettings?>(null); private set
    /** Why [shown] is missing or not stored: an error code, or `service` if the mailbox has another image service by now. */
    var problem by mutableStateOf<String?>(null); private set
    val loading get() = shown == null && problem == null
    private var stored by mutableStateOf<TrackingSettings?>(null)
    val saved get() = shown != null && shown == stored && problem == null
    private val writing = Mutex()

    /** [problem] in words. */
    val trouble get() = when (val code = problem) {
        null -> null
        "service" -> "The image service changed, so this message no longer has a tracked image."
        else -> (if (shown == null) "Delivery options did not load. " else "Delivery options not saved. ") + when (code) {
            "conflict", "unavailable" -> "This draft was sent or deleted in another window."
            else -> MailError(code).description
        }
    }

    fun trackImages(on: Boolean) = change { copy(pixel = on && origin != null) }
    fun requestReceipt(on: Boolean) = change { copy(receipt = on) }
    fun includeFooter(on: Boolean) = change { copy(spokeFooter = on) }
    private fun change(edit: TrackingSettings.() -> TrackingSettings) {
        if (!free()) return
        shown = (shown ?: return).edit()
        save()
    }
    /** For a copy of a draft. It asks for the same as the original, if the mailbox still offers that. */
    fun adopt(original: DraftTracking) { shown = original.shown ?: return; save() }
    fun retry() { if (shown == null) load() else save() }

    /** The engine rejected a reviewed send. Read its current choices before offering another review. */
    fun reloadAfterChange() {
        shown = null
        stored = null
        problem = null
        load()
    }

    /** The write finishes even if the window closes. */
    private fun save() { host.scope.launch { store() } }
    private fun load() {
        scope.launch {
            writing.withLock {
                try {
                    val current = client.choice(account, draftId)
                    stored = current
                    // A copy already has what its original asked for.
                    if (shown == null) shown = current
                    problem = null
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) { problem = e.fault }
            }
        }
    }

    /** Stores what is on screen, because queueing a message captures what is stored. Returns whether the two are the same now. */
    suspend fun store(onlyIfChanged: Boolean = false): Boolean = writing.withLock {
        // A pending write may have finished while we waited. Do not overwrite another window's newer choices.
        if (onlyIfChanged && saved) return true
        val wanted = shown ?: return false
        try {
            val saved = try { client.choose(account, draftId, wanted) } catch (e: MailError) {
                if (e.code != "conflict") throw e
                val now = client.defaults(account).settings
                if (now.origin == wanted.origin) throw e
                // Never track through a service that was not on screen.
                client.choose(account, draftId, wanted.copy(origin = now.origin, pixel = false))
            }
            stored = saved
            // Anything chosen in the meantime has its own write.
            if (shown == wanted) shown = saved
            problem = if (wanted.pixel && !saved.pixel) "service" else null
            problem == null
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.fault; false }
    }
    /** Even a return to the original choice must wait for any intervening write. */
    suspend fun settle() = shown == null || store(onlyIfChanged = true)

    // Last, because this reads the state declared above.
    init { load() }
}

/** The tracking page of one mailbox. It shows what this device has stored. Only a press contacts a service. */
internal class MailboxTracking(
    private val host: Host, private val client: DeliveryTracking, private val scope: CoroutineScope, val account: Account,
    private val settingsChanged: () -> Unit = {},
) {
    class Request(val image: TrackedImage, val stop: Boolean)
    class Failure(val code: String, val stop: Boolean)

    /** What the engine last said. */
    private var defaults by mutableStateOf<DeliveryTracking.Defaults?>(null)
    val settings get() = defaults?.settings
    val hostedOrigin get() = defaults?.hostedOrigin
    /** What is being stored, to show in place of [settings]. */
    var saving by mutableStateOf<TrackingSettings?>(null); private set
    private var changingService by mutableStateOf(false)
    private var recovering by mutableStateOf(false)
    val shown get() = saving ?: settings?.takeUnless { recovering || unread != null }
    val canToggle get() = shown != null && !changingService
    val canEditService get() = canToggle && saving == null
    /** Set when storing takes noticeably long. The engine finishes a sync first. */
    var slow by mutableStateOf(false); private set
    var images by mutableStateOf<List<TrackedImage>?>(null); private set
    /** Whether there may be more than [images]. */
    var more by mutableStateOf(false); private set
    var reading by mutableStateOf(false); private set
    /** Error codes: the settings or the images were not read, or the last change was not stored. What was there before stays. */
    var unread by mutableStateOf<String?>(null); private set
    var unlisted by mutableStateOf<String?>(null); private set
    var unsaved by mutableStateOf<String?>(null); private set
    /** The image whose service is being asked. The engine asks for one at a time in a mailbox. */
    var asking by mutableStateOf<Request?>(null); private set
    /** A confirmation belongs to this mailbox, even when the row scrolls out of view. */
    var confirming by mutableStateOf<TrackedImage?>(null); private set
    /** One notice at a time for failed stops that have no error on the row. */
    private val missedStops = mutableStateListOf<TrackedImage>()
    val missedStop get() = missedStops.firstOrNull()
    val missedStopCount get() = missedStops.size
    // A later request can replace a slow read before it resolves an earlier failure.
    private val verifyingStops = mutableListOf<TrackedImage>()
    private fun MutableList<TrackedImage>.addCopy(image: TrackedImage) {
        if (none(image::sameCopy)) add(image)
    }
    /** Requests without an answer, by image. The result from before stays, marked as possibly out of date. */
    val failures = mutableStateMapOf<String, Failure>()
    /** When a service last answered, by image. The engine does not keep this, so it lasts as long as the window. */
    val checked = mutableStateMapOf<String, Long>()
    private var reader: Job? = null
    /** How far back the list goes. */
    private var reach = DeliveryTracking.PAGE

    fun load() {
        reader?.cancel()
        reading = true
        reader = scope.launch {
            unread = attempt {
                val previous = settings
                defaults = client.defaults(account)
                recovering = false
                if (previous != null && previous != settings) settingsChanged()
            }
            unlisted = attempt { list() }
            // An unavailable image may already have been stopped in another window.
            for (image in verifyingStops) {
                val row = currentCopy(image)
                if (row == null || row.state.canStop && failures[image.eventId]?.stop != true) missedStops.addCopy(image)
            }
            verifyingStops.clear()
            reading = false
        }
    }
    /** Also reads the pages before it again, so the list never mixes old and new results. */
    fun loadMore() { if (more && !reading) { reach += DeliveryTracking.PAGE; load() } }
    private suspend fun list() {
        val found = linkedMapOf<String, TrackedImage>()
        val requested = reach
        var offset = 0
        var visible = 0
        var full = false
        while (true) {
            val page = client.images(account, offset)
            val before = found.size
            val stops = listOfNotNull(confirming, asking?.takeIf { it.stop }?.image) + verifyingStops
            val reached = stops.any { it.eventId !in found && page.any(it::sameCopy) }
            // Something sent in the meantime moves the rest down, so an image can come twice.
            page.associateByTo(found) { it.eventId }
            val next = page.size >= DeliveryTracking.PAGE
            // Only extend the visible history through a page that contains a selected copy.
            if (offset < requested || reached) {
                visible = found.size
                full = next
                reach = maxOf(reach, offset + DeliveryTracking.PAGE)
            }
            offset += page.size
            if (!next || before == found.size) break
            if (offset < requested) continue
            // Newer sends can push a pending stop past the last requested page. Equal timestamps can span pages.
            val pending = stops.any {
                it.eventId !in found && it.expiresAt > host.now() && page.last().createdAt >= it.createdAt
            }
            if (!pending || offset - requested >= 10 * DeliveryTracking.PAGE) break
        }
        for (old in images.orEmpty()) {
            val current = found[old.eventId]
            if (current == null || !old.sameCopy(current)) {
                failures -= old.eventId
                checked -= old.eventId
            }
        }
        images = found.values.take(visible); more = full
        confirming = confirming?.let(::currentCopy)?.takeIf { it.state.canStop }
        missedStops.removeAll { currentCopy(it)?.state == ImageState.revoked }
    }
    private suspend fun attempt(action: suspend () -> Unit): String? =
        try { action(); null } catch (e: CancellationException) { throw e } catch (e: Exception) { e.fault }
    /** Whether removing this mailbox would leave an image that nobody can stop. */
    suspend fun anyLive(): Boolean {
        var live = false
        attempt { live = client.anyLive(account) }
        return live
    }

    fun connect(origin: String, pixel: Boolean, done: () -> Unit) = change(done) { copy(origin = origin, pixel = pixel) }
    fun disconnect(done: () -> Unit) = change(done) { copy(origin = null, pixel = false) }
    fun showSampleOpens(on: Boolean) {
        if (!account.sample) return
        change { copy(origin = if (on) "https://images.example.org" else origin, pixel = on) }
    }
    fun trackImages(on: Boolean) = change { copy(pixel = on) }
    fun requestReceipts(on: Boolean) = change { copy(receipt = on) }
    fun includeFooter(on: Boolean) = change { copy(spokeFooter = on) }
    private fun change(done: (() -> Unit)? = null, edit: TrackingSettings.() -> TrackingSettings) {
        val seen = settings ?: return
        if (!canToggle || (done != null && !canEditService)) return
        // Each switch edits the latest visible choices. Service changes need their own confirmation.
        val pending = saving
        saving = (pending ?: seen).edit()
        if (pending != null) return
        changingService = done != null
        unsaved = null
        // Reserve the mailbox before another window can open a draft. Finish even if this window closes.
        host.scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val timer = launch { delay(400); slow = true }
            try {
                defaults = client.configure(account, seen) { checkNotNull(saving) }
                settingsChanged()
                done?.invoke()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                // An earlier write may already have succeeded. Read back the stored choices before allowing more edits.
                recovering = true
                unsaved = e.code
            } finally {
                timer.cancel()
                slow = false
                saving = null
                changingService = false
                load()
            }
        }
    }
    fun forgetProblem() { unsaved = null }

    private fun currentCopy(image: TrackedImage) = images?.firstOrNull(image::sameCopy)
    fun reviewStop(image: TrackedImage) {
        if (asking == null) confirming = currentCopy(image)?.takeIf { it.state.canStop }
    }
    fun cancelStop() { confirming = null }
    fun dismissMissedStop(image: TrackedImage) {
        missedStops.removeAll(image::sameCopy)
        verifyingStops.removeAll(image::sameCopy)
    }
    fun check(image: TrackedImage) = ask(image, stop = false)
    fun stop(image: TrackedImage) = ask(image, stop = true)
    private fun ask(image: TrackedImage, stop: Boolean) {
        if (asking != null) return
        // A confirmed stop follows this copy through activation or a new load. A check needs the exact row.
        fun target(): TrackedImage? {
            if (!stop) return images?.firstOrNull { it == image && it.state.canCheck }
            val row = currentCopy(image)
            if (row == null) missedStops.addCopy(image)
            return row?.takeIf { it.state.canStop }
        }
        asking = Request(target() ?: return, stop)
        host.scope.launch {
            try {
                val latest = target() ?: return@launch
                val answer = if (stop) client.stop(account, latest) else client.check(account, latest)
                if (stop) dismissMissedStop(image)
                val current = images ?: return@launch
                if (current.none(image::sameCopy)) return@launch
                images = current.map { if (image.sameCopy(it)) answer else it }
                failures -= image.eventId; checked[image.eventId] = host.now()
                // What is being read may be older than this answer.
                if (reader?.isActive == true) load()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (currentCopy(image) == null) {
                    if (stop) missedStops.addCopy(image)
                    return@launch
                }
                if (stop) verifyingStops.addCopy(image)
                if (e.code == "unavailable") failures -= image.eventId else failures[image.eventId] = Failure(e.code, stop)
                // The engine has also noted what is still to be deleted.
                load()
            } finally { asking = null }
        }
    }
}

/** The tracking pages of a window. Nothing is read before one is shown. */
internal class TrackingPages(
    private val host: Host, private val client: DeliveryTracking, private val scope: CoroutineScope,
    private val settingsChanged: (String) -> Unit = {},
) {
    private val pages = mutableMapOf<String, MailboxTracking>()
    fun of(account: Account) = pages.getOrPut(account.id) {
        MailboxTracking(host, client, scope, account) { settingsChanged(account.id) }
    }
}

/** Why the settings of a mailbox were not stored. */
internal fun settingsTrouble(code: String) = when (code) {
    "invalid" -> "Enter an HTTPS address without a path, such as https://images.example.org."
    "conflict" -> "These settings were changed in another window. Check them and try again."
    else -> MailError(code).description
}
/** Why a service did not answer about an image. */
internal fun imageTrouble(code: String) = when (code) {
    "offline" -> "The image service did not answer."
    "invalid" -> "The image service gave no usable answer."
    "conflict" -> "This mailbox is syncing. Wait a moment."
    else -> MailError(code).description
}
