package org.spoke.mail

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

internal const val HOSTED_SERVICE = "https://spoke-open.alvinhua.ng"

/** The engine's tracking command in memory. It follows docs/tracking.md. A service only exists as far as a test scripts it. */
internal class FakeTracking(private val engine: FakeEngine) {
    @Serializable data class Saved(val origin: String? = null, val pixel: Boolean = false, val receipt: Boolean = false, val spokeFooter: Boolean = true)
    /** A null footer follows this mailbox's default. */
    data class Choice(val imageOrigin: String? = null, val receipt: Boolean = false, val spokeFooter: Boolean? = null)

    val defaults = mutableMapOf<String, Saved>()
    val hostedOrigins = mutableMapOf<String, String>()
    /** A draft records the image origin only when it asks for an image. */
    val choices = mutableMapOf<Pair<String, String>, Choice>()
    /** What each queued message was captured with. */
    val queued = mutableMapOf<Pair<String, String>, Saved>()
    /** Newest first. */
    val images = mutableMapOf<String, List<TrackedImage>>()
    /** Drafts that were sent or deleted in another window. */
    val gone = mutableSetOf<String>()
    /** What a service says about an image. It throws `offline` if it does not answer. */
    var service: (TrackedImage) -> TrackedImage = { it }
    /** Error codes to answer with instead, by action. */
    val failures = mutableMapOf<String, String>()
    /** Runs before an action is carried out, like something that another window does in the meantime. */
    var before: (String) -> Unit = {}

    private val codec = Json { encodeDefaults = true }
    private val fields = mapOf("status" to setOf("draftId"), "configure" to setOf("origin", "pixel", "receipt", "spokeFooter", "confirmed"),
        "choose" to setOf("draftId", "origin", "pixel", "receipt", "spokeFooter"), "events" to setOf("offset"),
        "refresh" to setOf("eventId", "origin"), "revoke" to setOf("eventId", "origin"))
    private fun JsonObject.maybe(name: String) = this[name]?.jsonPrimitive?.contentOrNull
    private fun JsonObject.text(name: String) = maybe(name) ?: throw MailError("invalid")
    private fun JsonObject.flag(name: String) = this[name]?.jsonPrimitive?.booleanOrNull ?: throw MailError("invalid")
    /** Has to be there, but can be null. */
    private fun JsonObject.origin(): String? { if ("origin" !in this) throw MailError("invalid"); return maybe("origin") }

    fun connect(id: String, origin: String = "https://images.example.org", pixel: Boolean = true, receipt: Boolean = false) {
        defaults[id] = Saved(origin, pixel, receipt)
    }
    fun image(id: String, subject: String = id, state: ImageState = ImageState.active, load: Long? = null, sent: Long = engine.now() - 3600) =
        TrackedImage(id, subject, "https://images.example.org", sent, sent + 14 * 86_400, load, state)
    fun capture(draft: Draft) { queued[draft.accountId to draft.id] = resolve(draft.accountId, draft.id) }
    fun matches(draft: Draft, delivery: JsonElement?) =
        delivery == codec.encodeToJsonElement(resolve(draft.accountId, draft.id))

    private fun resolve(id: String, draft: String?): Saved {
        val own = defaults[id] ?: Saved()
        val choice = choices[id to draft.orEmpty()] ?: return own
        return Saved(own.origin, choice.imageOrigin != null && choice.imageOrigin == own.origin, choice.receipt,
            choice.spokeFooter ?: own.spokeFooter)
    }

    fun choice(key: Pair<String, String>, imageOrigin: String?, receipt: Boolean, spokeFooter: Boolean): Choice {
        // Changing only receipts must not pin an inherited footer. Turning it off and back on does.
        val explicit = !spokeFooter || defaults[key.first]?.spokeFooter == false || choices[key]?.spokeFooter != null
        return Choice(imageOrigin, receipt, spokeFooter.takeIf { explicit })
    }

    fun discard(key: Pair<String, String>): Choice {
        val saved = resolve(key.first, key.second)
        val selected = choice(key, saved.origin.takeIf { saved.pixel }, saved.receipt, saved.spokeFooter)
        choices.remove(key)
        return selected
    }

    fun answer(request: JsonObject): JsonElement {
        val action = request.text("action")
        before(action)
        failures[action]?.let { throw MailError(it) }
        // The engine refuses fields it does not know.
        val known = fields[action] ?: throw MailError("invalid")
        if (!known.containsAll(request.keys - setOf("op", "accountId", "action"))) throw MailError("invalid")
        val account = engine.accounts.find { it.id == request.text("accountId") } ?: throw MailError("unavailable")
        val id = account.id
        // A client that omits this setting leaves the existing choice alone.
        fun footer(draft: String? = null) = when (request["spokeFooter"]) {
            null, JsonNull -> resolve(id, draft).spokeFooter
            else -> request.flag("spokeFooter")
        }
        fun settings(draft: String? = null): JsonElement {
            val reply = codec.encodeToJsonElement(resolve(id, draft).run { TrackingSettings(id, account.sample, origin, pixel, receipt, spokeFooter) })
            val offer = hostedOrigins[id]?.takeIf { draft == null } ?: return reply
            return JsonObject(reply.jsonObject + ("hostedOrigin" to JsonPrimitive(offer)))
        }
        return when (action) {
            "status" -> { if (request.maybe("draftId") in gone) throw MailError("unavailable"); settings(request.maybe("draftId")) }
            "configure" -> {
                if (!request.flag("confirmed")) throw MailError("denied")
                val next = Saved(request.origin()?.let(::normal), request.flag("pixel"), request.flag("receipt"), footer())
                if (next.pixel && next.origin == null) throw MailError("invalid")
                if (next.origin != defaults[id]?.origin) {
                    // Another service never gets what was meant for this one.
                    choices.keys.filter { it.first == id }.forEach { choices[it] = choices.getValue(it).copy(imageOrigin = null) }
                    queued.keys.filter { it.first == id }.forEach { queued[it] = queued.getValue(it).copy(pixel = false) }
                }
                defaults[id] = next
                settings()
            }
            "choose" -> {
                val draft = request.text("draftId")
                val origin = request.origin()
                if (origin != defaults[id]?.origin || draft in gone || draft in engine.outbox) throw MailError("conflict")
                if (request.flag("pixel") && origin == null) throw MailError("invalid")
                val key = id to draft
                choices[key] = choice(key, origin.takeIf { request.flag("pixel") }, request.flag("receipt"), footer(draft))
                settings(draft)
            }
            "events" -> codec.encodeToJsonElement(listed(id).drop(request["offset"]?.jsonPrimitive?.int ?: 0).take(100))
            else -> {
                if (account.sample) throw MailError("invalid")
                val image = listed(id).find { it.eventId == request.text("eventId") && it.origin == request.text("origin") } ?: throw MailError("unavailable")
                val stop = action == "revoke"
                val allowed = if (stop) ImageState.entries - ImageState.revoked else listOf(ImageState.active, ImageState.missing)
                if (image.state !in allowed) throw MailError("unavailable")
                fun note(change: TrackedImage) { images[id] = images.getValue(id).map { if (it.eventId == change.eventId) change else it } }
                // A deletion counts as wanted from now on, whether or not the service answers.
                if (stop) note(image.copy(state = ImageState.removing))
                val answer = service(image).let { if (stop) it.copy(state = ImageState.revoked, firstLoadAt = null) else it }
                note(answer)
                codec.encodeToJsonElement(answer)
            }
        }
    }
    private fun listed(id: String) = images[id].orEmpty().filter { it.expiresAt > engine.now() }
    /** The engine accepts an HTTPS origin only, and writes it in one way. */
    private fun normal(raw: String) = Regex("""https://([a-z0-9-]+(\.[a-z0-9-]+)+(:\d+)?)/?""", RegexOption.IGNORE_CASE).matchEntire(raw)
        ?.let { "https://${it.groupValues[1].lowercase()}" } ?: throw MailError("invalid")
}
