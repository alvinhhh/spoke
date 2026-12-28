package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** A rule while someone edits it. Without an ID it is a new one. */
internal class RuleForm(val initial: LabelRule) {
    val label = TextFieldState(initial.label)
    /** A whole address, or just a domain for everyone there. */
    val from = TextFieldState(initial.sender ?: initial.domain.orEmpty())
    val to = TextFieldState(initial.recipient.orEmpty())
    val subject = TextFieldState(initial.subject.orEmpty())
    var files by mutableStateOf(initial.hasAttachment)
    var enabled by mutableStateOf(initial.enabled)

    // Pasted text can contain line breaks, which the engine refuses.
    private fun TextFieldState.value() = text.replace(Regex("\\p{Cc}+"), " ").trim().ifEmpty { null }
    val rule: LabelRule get() {
        val sender = from.value()
        val domain = sender?.removePrefix("@")?.takeIf { '@' !in it }
        return LabelRule(initial.id, label.value().orEmpty(), enabled, sender.takeIf { domain == null }, domain, to.value(), subject.value(), files)
    }
    val changed get() = rule != initial

    /** How often a preview or save was refused. Problems show only after the first time, not while someone types. */
    var refused by mutableIntStateOf(0); private set
    val labelProblem get() = rule.label.let { if (it.isEmpty()) "Enter a label." else if ('"' in it) "Labels cannot contain quotation marks." else null }
    val fromProblem get() = rule.run {
        if (sender?.let(::validAddress) == false || domain?.let(::validDomain) == false) "Enter a complete address, or a domain such as example.org." else null
    }
    val toProblem get() = if (rule.recipient?.let(::validAddress) == false) "Enter a complete address." else null
    val conditionProblem get() = if (rule.conditions.isEmpty()) "Fill in at least one condition." else null
    fun check() = listOf(labelProblem, fromProblem, toProblem, conditionProblem).all { it == null }.also { if (!it) refused++ }
}

/** Mail that a rule would label or, without a [rule], that a cleanup would archive. Nothing changes until someone chooses it. */
internal class LabelReview(val rule: LabelRule?, val sender: String) {
    var found by mutableStateOf<LabelMatches?>(null); private set
    /** Message IDs. */
    var selected by mutableStateOf(emptySet<String>()); private set
    var problem by mutableStateOf<String?>(null)
    val matches get() = found?.matches.orEmpty()
    val chosen get() = matches.filter { it.messageId in selected }
    val all get() = matches.isNotEmpty() && selected.size == matches.size

    /** What was chosen stays chosen only while it is still listed. */
    fun show(next: LabelMatches) { found = next; selected = selected intersect next.matches.mapTo(HashSet()) { it.messageId } }
    fun toggle(match: LabelMatch) { selected = if (match.messageId in selected) selected - match.messageId else selected + match.messageId }
    fun toggleAll() { selected = if (all) emptySet() else matches.mapTo(mutableSetOf()) { it.messageId } }
}

/** The page for rules, local labels and cleanup. It stays in one [account] until it closes. */
internal class Labeling(
    private val organizer: Organizer, private val scope: CoroutineScope, val account: Account,
    /** The thread it was opened from. */
    val thread: ThreadKey?,
    private val notify: (Notice) -> Unit,
    /** Runs after mail got or lost labels. */
    private val changed: () -> Unit,
    private val beginArchive: () -> Long,
    private val archived: (Long, Receipt?, List<ThreadKey>) -> Unit,
) {
    companion object { const val RULES = 100 }

    var index by mutableStateOf<LabelIndex?>(null); private set
    /** Why [index] could not be read. */
    var problem by mutableStateOf<String?>(null); private set
    /** A review lies over the form it was opened from, and both over the overview. */
    var form by mutableStateOf<RuleForm?>(null); private set
    var review by mutableStateOf<LabelReview?>(null); private set
    /** Set while the person is asked whether to give up changes to a rule. */
    var discarding by mutableStateOf(false)
    /** True while the button that finishes a form or review is at work. */
    var busy by mutableStateOf(false); private set
    private var reader: Job? = null
    private var finder: Job? = null

    init { load() }

    fun load() {
        reader?.cancel()
        reader = scope.launch {
            try { index = organizer.index(account.id); problem = null }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.description() }
        }
    }
    // A change is never canceled. Its answer is what makes it possible to undo.
    private fun work(action: suspend () -> Unit) = scope.launch {
        try { action() }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { notify(Notice(e.organizing())) }
        load()
    }
    private fun finish(action: suspend () -> Unit) {
        if (busy) return
        busy = true
        work(action).invokeOnCompletion { busy = false }
    }

    /** Returns false when there is nothing before this page. */
    fun back(): Boolean {
        when {
            review != null -> { finder?.cancel(); review = null }
            form?.changed == true -> discarding = true
            form != null -> form = null
            else -> return false
        }
        return true
    }
    fun discard() { discarding = false; form = null }

    // Rules

    fun edit(rule: LabelRule) { form = RuleForm(rule) }
    fun turn(rule: LabelRule, on: Boolean) = work { organizer.save(account.id, rule.copy(enabled = on)) }
    fun save() {
        val current = form ?: return
        if (!current.check()) return
        if (current.initial.id == null && index?.rules.orEmpty().size >= RULES) {
            notify(Notice("An account can have $RULES rules. Delete one first.")); return
        }
        finish {
            val saved = organizer.save(account.id, current.rule)
            if (form === current) form = null
            notify(if (saved.enabled) Notice("Rule saved") else Notice("Rule saved. It is off.", "Turn on") { turn(saved, true) })
        }
    }
    fun delete() {
        val current = form ?: return
        val rule = current.initial
        finish {
            organizer.delete(account.id, rule.id ?: return@finish)
            if (form === current) form = null
            // It comes back under a new ID.
            notify(Notice("Rule deleted. Labels it added stay.", "Undo") { work { organizer.save(account.id, rule.copy(id = null)) } })
        }
    }

    // Labels on mail

    /** Takes a label off a thread. No rule adds it to those messages again. */
    fun remove(label: ThreadLabel) = mark(label.on, label.name, false)
    fun restore(label: ThreadLabel) = mark(label.off, label.name, true)
    private fun mark(messages: List<String>, name: String, on: Boolean): Job = work {
        val done = mutableListOf<String>()
        try { for (id in messages) if (organizer.mark(account.id, id, name, on)) done += id }
        finally {
            if (done.isNotEmpty()) notify(Notice(if (on) "“$name” restored" else "“$name” removed", "Undo") { mark(done, name, !on) })
            changed()
        }
    }
    fun undo(receipt: String, name: String) = work {
        val count = organizer.undo(account.id, receipt)
        notify(Notice(if (count == 0) "These labels have changed since. None were removed." else "“$name” removed from ${messageCount(count)}"))
        changed()
    }

    // Reviews

    /** Shows what the rule on screen would label. It need not be saved. */
    fun preview() { form?.let { if (it.check()) start(LabelReview(it.rule, "")) } }
    fun cleanUp(sender: String) = start(LabelReview(null, sender.trim()))
    private fun start(next: LabelReview) { review = next; find() }

    /** Looks again. [note] says why, if nobody asked for it. */
    fun find(note: String? = null) {
        val current = review ?: return
        finder?.cancel()
        current.problem = note
        finder = scope.launch {
            try { current.show(current.rule?.let { organizer.preview(account.id, it) } ?: organizer.cleanup(account.id, current.sender)) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { current.problem = e.organizing() }
        }
    }

    /** Labels or archives exactly the mail that was chosen. */
    fun confirm() {
        val current = review ?: return
        val chosen = current.chosen
        if (chosen.isEmpty() || busy) return
        // Reserve the number at confirmation, before another archive can overtake this one.
        val number = if (current.rule == null) beginArchive() else null
        finish {
            try {
                if (current.rule != null) label(current.rule, chosen)
                else archive(checkNotNull(number), current.sender, chosen.map { it.threadId })
                // The rest can only show up now that these are dealt with.
                if (review === current) { if (current.found?.hasMore == true) find() else review = null }
            } catch (e: MailError) {
                if (review !== current) throw e
                if (e.code == "conflict") find(e.organizing()) else current.problem = e.organizing()
            }
        }
    }
    private suspend fun label(rule: LabelRule, chosen: List<LabelMatch>) {
        val receipt = organizer.apply(account.id, rule, chosen.map { it.messageId })
        notify(Notice("${messageCount(chosen.size)} labeled “${rule.label}”", "Undo") { undo(receipt, rule.label) })
        changed()
    }
    private suspend fun archive(number: Long, sender: String, threads: List<String>) {
        var receipt: Receipt? = null
        try { receipt = organizer.archive(account.id, sender, threads) }
        finally { archived(number, receipt, threads.map { ThreadKey(account.id, it) }) }
    }
}

internal fun messageCount(count: Int) = if (count == 1) "1 message" else "$count messages"

/** Labels worth searching for in the accounts on screen: those from rules, and those from providers seen so far. */
internal suspend fun Mailbox.labelNames(): List<String> = accounts.filter { filter == null || it.id == filter }.flatMap { account ->
    val local = try { organizer.index(account.id).run { rules.map { it.label } + undo.map { it.label } } } catch (_: MailError) { emptyList() }
    local + knownLabels(account.id)
}.filter { '"' !in it }.distinctBy(String::lowercase).sortedBy(String::lowercase)
