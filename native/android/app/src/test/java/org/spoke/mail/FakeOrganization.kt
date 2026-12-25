package org.spoke.mail

import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.*

/** Rules, local labels, cleanup and inbox history as docs/rules.md describes them. As strict about requests as the engine. */
internal class FakeOrganization(private val fake: FakeEngine) {
    private val codec = Json { explicitNulls = false; encodeDefaults = true }
    private class Mark(val label: String, var excluded: Boolean = false, var receipt: String? = null, val at: Long = 0)
    private data class Days(val last: Long? = null, val days: Int = 0, val streak: Int = 0, val best: Int = 0)
    /** [cleared] is the receipt that emptied the inbox, until the provider has confirmed it. [award] keeps what counted before it. */
    private class Record(var enabled: Boolean, var stats: Days = Days(), var cleared: String? = null, var award: Pair<String, Days>? = null)

    val rules = mutableMapOf<String, MutableList<LabelRule>>()
    private val marks = linkedMapOf<Triple<String, String, String>, Mark>()
    private val records = mutableMapOf<String, Record>()
    /** Accounts whose inbox at the provider is not known for certain. */
    val unsure = mutableSetOf<String>()
    private var ids = 0

    fun labels(mail: Message) = marks.filterKeys { it.first == mail.accountId && it.second == mail.id }.values.filterNot { it.excluded }.map { it.label }
    private fun mail(id: String) = fake.messages.filter { it.accountId == id }
    private fun record(id: String) = records.getOrPut(id) { Record(enabled = fake.accounts.first { it.id == id }.sample) }
    /** Days on which this inbox was cleared before, the last one yesterday. */
    fun remember(id: String, streak: Int, days: Int = streak, best: Int = streak) {
        records[id] = Record(enabled = true, Days(fake.now() / 86_400 - 1, days, streak, best))
    }

    fun answer(op: String, request: JsonObject): JsonElement {
        fun text(name: String) = request.getValue(name).jsonPrimitive.content
        fun list(name: String) = request.getValue(name).jsonArray.map { it.jsonPrimitive.content }
        fun rule() = try { checked(codec.decodeFromJsonElement<LabelRule>(request.getValue("rule"))) } catch (_: SerializationException) { throw MailError("invalid") }
        fun only(vararg fields: String) { if (request.keys != setOf("op", "accountId") + fields) throw MailError("invalid") }
        val id = text("accountId")
        if (fake.accounts.none { it.id == id }) throw MailError("unavailable")
        if (op == "achievements") {
            only("action", "offsetMinutes")
            if (request.getValue("offsetMinutes").jsonPrimitive.int !in -720..840) throw MailError("invalid")
            return history(id, HistoryAction.valueOf(text("action")))
        }
        if (op == "cleanupArchive") {
            only("sender", "threadIds")
            val threads = list("threadIds")
            if (threads.size !in 1..100) throw MailError("invalid")
            if (threads.distinct() != threads || !candidates(id, text("sender")).take(100).map { it.threadId }.containsAll(threads)) throw MailError("conflict")
            return fake.mutate(threads.map { ThreadKey(id, it) }, buildJsonObject { put("kind", "archive") })
        }
        return when (val action = text("action")) {
            "list" -> { only("action"); index(id) }
            "save" -> { only("action", "rule"); buildJsonObject { put("rule", codec.encodeToJsonElement(save(id, rule()))) } }
            "delete" -> { only("action", "id"); buildJsonObject { put("deleted", rules[id].orEmpty().any { it.id == text("id") }); rules[id]?.removeAll { it.id == text("id") } } }
            "preview" -> { only("action", "rule"); page(matches(id, rule())) }
            "apply" -> { only("action", "rule", "messageIds"); apply(id, rule(), list("messageIds")) }
            "undo" -> {
                only("action", "receipt")
                val gone = marks.filterValues { it.receipt == text("receipt") }.keys.toList()
                marks -= gone.toSet(); fake.changed(emptyList())
                buildJsonObject { put("count", gone.size) }
            }
            "labels" -> {
                only("action", "threadId")
                val thread = fake.thread(ThreadKey(id, text("threadId"))).map { mail ->
                    val own = marks.filterKeys { it.first == id && it.second == mail.id }.values
                    MessageLabels(mail.id, own.filterNot { it.excluded }.map { it.label }, own.filter { it.excluded }.map { it.label })
                }
                buildJsonObject { put("messages", codec.encodeToJsonElement(thread)) }
            }
            "remove", "restore" -> {
                only("action", "messageId", "label")
                val mark = marks[Triple(id, text("messageId"), text("label").lowercase())]?.takeIf { it.excluded == (action == "restore") }
                mark?.excluded = action == "remove"; mark?.receipt = null; fake.changed(emptyList())
                buildJsonObject { put("changed", mark != null) }
            }
            "cleanup" -> { only("action", "sender"); page(candidates(id, text("sender"))) }
            else -> throw MailError("invalid")
        }
    }

    // Rules

    private fun checked(rule: LabelRule): LabelRule {
        val addresses = listOfNotNull(rule.sender, rule.recipient)
        if (rule.label.trim().length !in 1..80 || rule.label.any { it == '"' || it < ' ' } || addresses.any { !Regex("""[^\s<>,;"@]+@[a-zA-Z0-9.-]+""").matches(it) } ||
            rule.domain?.let { '@' in it || it.isEmpty() } == true || rule.sender != null && rule.domain != null ||
            listOf(rule.sender, rule.domain, rule.recipient, rule.subject, rule.hasAttachment).all { it == null }) throw MailError("invalid")
        return rule.copy(label = rule.label.trim())
    }
    private fun save(id: String, rule: LabelRule): LabelRule {
        val own = rules.getOrPut(id) { mutableListOf() }
        if (rule.id == null) { if (own.size >= 100) throw MailError("invalid"); return rule.copy(id = "rule-${++ids}").also { own += it } }
        val place = own.indexOfFirst { it.id == rule.id }
        if (place < 0) throw MailError("unavailable")
        own[place] = rule
        return rule
    }
    private fun index(id: String): JsonElement {
        val batches = marks.filterKeys { it.first == id }.values.filter { it.receipt != null }.groupBy { it.receipt!! }
        return codec.encodeToJsonElement(LabelIndex(rules[id].orEmpty().sortedBy { it.label.lowercase() },
            listOf("Newsletters" to "newsletter", "Receipts" to "receipt", "Travel" to "itinerary").map { (label, subject) -> LabelRule(label = label, subject = subject) },
            batches.map { (receipt, marks) -> LabelBatch(receipt, marks.first().label, marks.size, marks.first().at) }.sortedByDescending { it.at }))
    }
    private fun LabelRule.matches(mail: Message) = (sender == null || mail.from.equals(sender, true)) &&
        (domain == null || mail.from.substringAfter('@').equals(domain, true)) && (recipient == null || (mail.to + mail.cc).any { it.equals(recipient, true) }) &&
        (subject == null || mail.subject.contains(subject, true)) && (hasAttachment == null || mail.attachments.isNotEmpty() == hasAttachment)
    private fun matches(id: String, rule: LabelRule) = mail(id).filter { mail ->
        mail.folder != "drafts" && Triple(id, mail.id, rule.label.lowercase()) !in marks && rule.matches(mail)
    }.sortedByDescending { it.at }
    private fun page(found: List<Message>): JsonElement =
        codec.encodeToJsonElement(LabelMatches(found.take(100).map { LabelMatch(it.id, it.threadId, it.from, it.subject, it.at) }, found.size > 100))
    private fun apply(id: String, rule: LabelRule, messages: List<String>): JsonElement {
        if (messages.size !in 1..100 || messages.distinct() != messages) throw MailError("invalid")
        if (!matches(id, rule).take(100).map { it.id }.containsAll(messages)) throw MailError("conflict")
        val receipt = "batch-${++ids}"
        messages.forEach { marks[Triple(id, it, rule.label.lowercase())] = Mark(rule.label, receipt = receipt, at = fake.now()) }
        fake.changed(emptyList())
        return buildJsonObject { put("count", messages.size); put("receipt", receipt) }
    }

    // Cleanup

    private fun candidates(id: String, sender: String): List<Message> = mail(id).groupBy { it.threadId }.values.filter { thread ->
        thread.any { it.folder == "inbox" } && (fake.snoozed[ThreadKey(id, thread.first().threadId)] ?: 0) <= fake.now() &&
            fake.drafts.values.none { it.accountId == id && it.threadId == thread.first().threadId } &&
            thread.all { it.from.equals(sender, true) && it.folder in setOf("inbox", "archive") && !it.starred && it.at in 1..fake.now() - 7 * 86_400 }
    }.map { thread -> thread.maxBy { it.at } }.sortedByDescending { it.at }

    // History

    private fun waiting(id: String) = mail(id).filter { it.folder == "inbox" }.map { it.threadId }.distinct().size
    /** Mail left the inboxes of these accounts. Reading or starring something never counts. */
    fun cleared(ids: List<String>, receipt: String) = ids.forEach { if (waiting(it) == 0 && record(it).enabled) record(it).cleared = receipt }
    fun reversed(receipt: String) = records.values.forEach { record ->
        if (record.cleared == receipt) record.cleared = null
        record.award?.takeIf { it.first == receipt }?.let { (_, before) -> record.stats = before; record.award = null }
    }
    private fun history(id: String, action: HistoryAction): JsonElement {
        val today = fake.now() / 86_400
        if (action == HistoryAction.reset) records[id] = Record(enabled = false)
        val record = record(id)
        if (action == HistoryAction.enable) record.enabled = true
        if (action == HistoryAction.disable) { record.enabled = false; record.cleared = null }
        val complete = id !in unsure
        if (waiting(id) != 0) record.cleared = null
        val receipt = record.cleared
        if (record.enabled && complete && receipt != null) {
            val before = record.stats
            record.cleared = null
            if (before.last != today) {
                val streak = if (before.last == today - 1) before.streak + 1 else 1
                record.stats = Days(today, before.days + 1, streak, maxOf(before.best, streak))
                record.award = receipt to before
            }
        }
        return codec.encodeToJsonElement(record.stats.run {
            InboxHistory(record.enabled, complete, waiting(id).toLong(), days, if ((last ?: 0L) < today - 1) 0 else streak, best, last == today,
                listOf(1, 3, 7, 30, 100).map { Milestone(it, best >= it) })
        })
    }
}
