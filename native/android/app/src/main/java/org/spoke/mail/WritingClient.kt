package org.spoke.mail

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** How a message opens. The names are the engine's. */
@Serializable internal enum class Greeting(val title: String) { hi("Hi"), hello("Hello"), hey("Hey"), none("No greeting") }

/**
 * How suggested mail from one account opens. With a [recipient] it applies only to mail for that person alone.
 * [examples] says how each chosen message opened. The engine keeps nothing else of them, neither text nor IDs.
 */
@Serializable internal data class StyleProfile(
    val accountId: String, val recipient: String? = null,
    val greeting: Greeting, val paragraphBreak: Boolean, val examples: List<Greeting>,
)

private const val DAY_SECONDS = 86_400L
/** Which replies the engine prepares before anyone asks. [used] belongs to [day], and days change at midnight UTC. */
@Serializable internal data class Preparation(
    val enabled: Boolean = false, val paused: Boolean = false, val dailyLimit: Int = 0,
    val excludedSenders: List<String> = emptyList(), val day: Long? = null, val used: Int = 0,
) {
    fun usedToday(now: Long) = if (day == now.floorDiv(DAY_SECONDS)) used else 0
    /** When the count starts again. */
    fun renews(now: Long) = (now.floorDiv(DAY_SECONDS) + 1) * DAY_SECONDS
}

private val SPACE = Regex("""[\s\p{Z}]+""")
/** What the engine understood of a search in plain words. */
@Serializable internal data class SearchFilters(
    val from: String? = null, val unread: Boolean = false, val starred: Boolean = false,
    val hasAttachment: Boolean = false, val text: String = "",
) {
    /** The same search as the search field takes it. The engine refuses a word without a letter or digit. */
    val query: String get() {
        val sender = from.orEmpty().replace("\"", "").split(SPACE).filter { it.any(Char::isLetterOrDigit) }
        return listOfNotNull(when (sender.size) { 0 -> null; 1 -> "from:${sender.single()}"; else -> "from:\"${sender.joinToString(" ")}\"" },
            "is:unread".takeIf { unread }, "is:starred".takeIf { starred }, "has:attachment".takeIf { hasAttachment })
            .plus(text.split(SPACE).filter { it.any(Char::isLetterOrDigit) }).joinToString(" ")
    }
}

@Serializable private class Assistance(val accountId: String, val predraft: Preparation)
@Serializable private class SavedStyles(val profiles: List<StyleProfile>)

private val codec = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }
private suspend inline fun <reified T> Engine.call(op: String, id: String, change: Boolean = false, noinline fields: JsonObjectBuilder.() -> Unit = {}): T {
    val answer = organize(op, id, change, fields)
    return try { codec.decodeFromJsonElement<T>(answer) } catch (_: IllegalArgumentException) { throw MailError("internal") }
}
private fun StyleProfile.checked(id: String) = if (accountId == id) this else throw MailError("wrongAccount")

internal suspend fun Engine.preparation(id: String): Preparation =
    call<Assistance>("getAI", id).also { if (it.accountId != id) throw MailError("wrongAccount") }.predraft
/** Replaces all choices together, so start from what [preparation] returns. The engine refuses this while suggestions are off. */
internal suspend fun Engine.setPreparation(id: String, wanted: Preparation) {
    organize("setPredraft", id, true) {
        put("enabled", wanted.enabled); put("paused", wanted.paused); put("dailyLimit", wanted.dailyLimit)
        put("excludedSenders", codec.encodeToJsonElement(wanted.excludedSenders))
    }
}
/** Every saved profile of an account, the newest last. */
internal suspend fun Engine.styles(id: String): List<StyleProfile> =
    call<SavedStyles?>("getStyle", id)?.profiles.orEmpty().onEach { it.checked(id) }
/**
 * Learns from these sent messages only. Call it for messages that someone has just chosen, because it states their consent.
 * The result replaces the profile for the same [recipient], along with any corrections.
 */
internal suspend fun Engine.learnStyle(id: String, messageIds: List<String>, recipient: String? = null): StyleProfile =
    call<StyleProfile>("style", id, change = true) {
        put("messageIds", codec.encodeToJsonElement(messageIds)); put("recipient", recipient); put("consent", true)
    }.checked(id)
/** Corrects the greeting of a saved profile. Its examples stay. */
internal suspend fun Engine.editStyle(profile: StyleProfile): StyleProfile =
    call<StyleProfile>("editStyle", profile.accountId, change = true) { put("profile", codec.encodeToJsonElement(profile)) }.checked(profile.accountId)
/** Also drops suggestions that wait for review, because they can already use a greeting. */
internal suspend fun Engine.eraseStyles(id: String) { organize("clearStyle", id, true) {} }

/**
 * A reply to the newest mail in a thread, if the account wants one. No draft is created.
 * Asking again returns the same reply while it fits, and each message counts once towards the daily limit.
 */
internal suspend fun Engine.prepareReply(key: ThreadKey): Proposal =
    call("predraft", key.accountId, change = true) { put("threadId", key.threadId) }

/** Reads a search in plain words on this device. It searches nothing. */
internal suspend fun Engine.readSearch(id: String, text: String): SearchFilters = call("searchFilters", id) { put("text", text) }

/** What an engine code means for writing help, where a refusal has nothing to do with signing in. */
internal fun Throwable.writing() = (if (code == "denied") suggesting() else this).description()
