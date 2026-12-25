package org.spoke.mail

import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/**
 * Labels mail on this device. A message has to meet every condition.
 * [sender] is one address and [domain] everyone at exactly that domain, so a rule has at most one of them.
 */
@Serializable internal data class LabelRule(
    val id: String? = null, val label: String = "", val enabled: Boolean = false,
    val sender: String? = null, val domain: String? = null, val recipient: String? = null,
    val subject: String? = null, val hasAttachment: Boolean? = null,
) {
    /** The conditions in words. Empty without any. */
    val conditions get() = listOfNotNull(sender?.let { "from $it" }, domain?.let { "from anyone at $it" }, recipient?.let { "to or cc $it" },
        subject?.let { "subject contains “$it”" }, hasAttachment?.let { if (it) "with files" else "without files" })
        .joinToString(", ").replaceFirstChar(Char::uppercase)
}
/** Mail that a rule or a cleanup would change. */
@Serializable internal data class LabelMatch(val messageId: String, val threadId: String, val sender: String, val subject: String, val at: Long)
/** The newest matches. With [hasMore], older ones only show up once some of these are dealt with. */
@Serializable internal data class LabelMatches(val matches: List<LabelMatch>, val hasMore: Boolean)
/** Labels that were added to existing mail in one go. */
@Serializable internal data class LabelBatch(val receipt: String, val label: String, val count: Int, val at: Long)
@Serializable internal data class LabelIndex(val rules: List<LabelRule>, val suggestions: List<LabelRule>, val undo: List<LabelBatch>)
/** [exceptions] were taken off this message by hand, so no rule adds them again. */
@Serializable internal data class MessageLabels(val messageId: String, val labels: List<String>, val exceptions: List<String>)

@Serializable internal data class Milestone(val days: Int, val earned: Boolean)
/**
 * Days on which someone cleared a whole inbox. The engine alone decides what counts.
 * [complete] is false while the engine cannot be sure what the provider's inbox holds. [inboxCount] includes snoozed mail.
 */
@Serializable internal data class InboxHistory(
    val enabled: Boolean, val complete: Boolean, val inboxCount: Long, val days: Int, val streak: Int, val best: Int,
    val today: Boolean, val milestones: List<Milestone>,
)
internal enum class HistoryAction { status, enable, disable, reset }

@Serializable private class SavedRule(val rule: LabelRule)
@Serializable private class ThreadLabels(val messages: List<MessageLabels>)
@Serializable private class Labeled(val receipt: String)
@Serializable private class Undone(val count: Int)
@Serializable private class Marked(val changed: Boolean)

/** Local labels, sender cleanup and inbox history of one store. Only the mail that a cleanup archives reaches a provider. */
internal class Organizer(private val engine: Engine, private val io: CoroutineDispatcher) {
    private val codec = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }

    private suspend inline fun <reified T> call(op: String, id: String, edits: Boolean, noinline fields: JsonObjectBuilder.() -> Unit): T =
        withContext(io) {
            val answer = engine.organize(op, id, edits, fields)
            try { codec.decodeFromJsonElement<T>(answer) } catch (_: IllegalArgumentException) { throw MailError("internal") }
        }
    private suspend inline fun <reified T> rules(id: String, action: String, edits: Boolean = false, crossinline fields: JsonObjectBuilder.() -> Unit = {}): T =
        call("rules", id, edits) { put("action", action); fields() }
    private fun JsonObjectBuilder.putRule(rule: LabelRule) { put("rule", codec.encodeToJsonElement(rule)) }

    suspend fun index(id: String) = rules<LabelIndex>(id, "list")
    /** Returns the rule with its ID. This labels nothing that is already here. */
    suspend fun save(id: String, rule: LabelRule) = rules<SavedRule>(id, "save", edits = true) { putRule(rule) }.rule
    suspend fun delete(id: String, ruleId: String) { rules<JsonObject>(id, "delete", edits = true) { put("id", ruleId) } }
    /** Mail without this label that the rule matches. The rule need not be saved or on. */
    suspend fun preview(id: String, rule: LabelRule) = rules<LabelMatches>(id, "preview") { putRule(rule) }
    /** Labels reviewed messages and returns the receipt. The engine refuses all of them if one no longer matches. */
    suspend fun apply(id: String, rule: LabelRule, messages: List<String>) = rules<Labeled>(id, "apply", edits = true) {
        putRule(rule); put("messageIds", codec.encodeToJsonElement(messages))
    }.receipt
    /** Returns how many labels this took off. Any that were changed by hand since then stay. */
    suspend fun undo(id: String, receipt: String) = rules<Undone>(id, "undo", edits = true) { put("receipt", receipt) }.count
    suspend fun labels(key: ThreadKey) = rules<ThreadLabels>(key.accountId, "labels") { put("threadId", key.threadId) }.messages
    /** Takes a label off one message or puts it back. Returns whether that changed anything. */
    suspend fun mark(id: String, messageId: String, label: String, on: Boolean) =
        rules<Marked>(id, if (on) "restore" else "remove", edits = true) { put("messageId", messageId); put("label", label) }.changed
    /** The latest message of each inbox thread that a cleanup would archive. */
    suspend fun cleanup(id: String, sender: String) = rules<LabelMatches>(id, "cleanup") { put("sender", sender) }
    /** Archives reviewed threads. The engine refuses all of them if one no longer qualifies. */
    suspend fun archive(id: String, sender: String, threads: List<String>) = call<Receipt>("cleanupArchive", id, edits = true) {
        put("sender", sender); put("threadIds", codec.encodeToJsonElement(threads))
    }
    /** Every call tells the engine the time zone, because that decides when a day ends. A plain look can also record a cleared inbox. */
    suspend fun history(id: String, action: HistoryAction, now: Long) = call<InboxHistory>("achievements", id, edits = true) {
        put("action", action.name)
        put("offsetMinutes", ZoneId.systemDefault().rules.getOffset(Instant.ofEpochSecond(now)).totalSeconds / 60)
    }
}

/** What an engine code means for rules, local labels and cleanup. */
internal fun Throwable.organizing() = when (code) {
    "invalid" -> "Check the label and the conditions."
    "conflict" -> "Some of this mail has changed. Check the selection, then try again."
    "unavailable" -> "This rule no longer exists."
    else -> description()
}

// The engine makes the same checks. Making them here puts a mistake next to its field.
internal fun validDomain(text: String) = text.length <= 253 && text.split('.').all { part ->
    part.length in 1..63 && part.first() != '-' && part.last() != '-' && part.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' }
}
/** One address without a name. */
internal fun validAddress(text: String): Boolean {
    val local = text.substringBefore('@', "")
    return text.toByteArray().size <= 320 && local.isNotEmpty() && local.none { it.isWhitespace() || it.isISOControl() || it in "<>,;\"" } &&
        validDomain(text.substringAfter('@'))
}

/** Finds a label from the provider or from a rule. */
internal fun labelQuery(label: String) = "label:" + if (label.any(Char::isWhitespace)) "\"$label\"" else label

/** One local label in a thread, with the messages that have it and those it was taken off. */
internal class ThreadLabel(val name: String, val on: List<String>, val off: List<String>)
internal fun List<MessageLabels>.byLabel(): List<ThreadLabel> {
    fun List<String>.has(name: String) = any { it.equals(name, ignoreCase = true) }
    return flatMap { it.labels + it.exceptions }.distinctBy(String::lowercase).sortedBy(String::lowercase).map { name ->
        ThreadLabel(name, filter { it.labels.has(name) }.map { it.messageId }, filter { it.exceptions.has(name) }.map { it.messageId })
    }
}
