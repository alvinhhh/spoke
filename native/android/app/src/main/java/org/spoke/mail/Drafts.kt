package org.spoke.mail

private val BOUNDARY = Regex("""(?m)^(?:-- ?|—|-{5,} ?(?:Forwarded message|Original Message).*)$""")
/** What a person wrote, apart from the signature and any forwarded mail below it. */
internal class BodyParts(body: String) {
    companion object {
        /** The field can style the suffix without copying both halves on each keystroke. */
        fun messageEnd(body: String): Int {
            var start = BOUNDARY.find(body)?.range?.first ?: return body.length
            // Walk back once. A leading whitespace wildcard would retry from each space in a paste.
            while (start > 0 && body[start - 1].isWhitespace()) start--
            return start
        }
    }
    private val end = messageEnd(body)
    val message = body.substring(0, end)
    private val rest = body.substring(end)
    /** The signature and forwarded mail stay exactly as they are. */
    fun with(text: String) = if (rest.isEmpty()) text else text + (if (rest.startsWith("\n")) "" else "\n\n") + rest
}

/** Splits on commas and semicolons, except inside a quoted name. */
internal fun recipients(text: String): List<String> {
    var quoted = false
    val parts = mutableListOf(StringBuilder())
    for (c in text) {
        if (c == '"') quoted = !quoted
        if (!quoted && (c == ',' || c == ';')) parts += StringBuilder() else parts.last().append(c)
    }
    return parts.map { it.toString().trim() }.filter(String::isNotEmpty)
}
private val ADDRESS = Regex("""[!-~&&[^<>"(),:;\\@]]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?""")
internal fun validRecipient(entry: String): Boolean {
    val bracket = entry.indexOf('<')
    if (bracket < 0) return ADDRESS.matches(entry)
    return entry.substring(0, bracket).none { it in ">@" } && entry.endsWith('>') &&
        ADDRESS.matches(entry.substring(bracket + 1, entry.length - 1).trim())
}

/** After the engine reports ambiguity, offer the receiving addresses of this mailbox only.
 * If the visible headers do not explain the ambiguity, let the engine check the selection. */
internal suspend fun Engine.replySenders(account: Account, thread: List<Message>): List<String> {
    val options = senderOptions(account).addresses
    val reached = thread.lastOrNull { it.folder != "drafts" }?.run { to + cc }.orEmpty().map {
        it.substringAfter('<').removeSuffix(">").trim()
    }
    val matches = options.filter { address -> reached.any { it.equals(address, true) } }
    return if (matches.size < 2 && account.usesGmailSenders) options else matches.ifEmpty { options }
}
/** The engine rejects empty entries, such as the one after a trailing comma. */
internal fun Draft.tidied(): Draft {
    fun tidy(text: String) = recipients(text).joinToString(", ")
    return copy(to = tidy(to), cc = tidy(cc), bcc = tidy(bcc))
}

/** Reasons a draft cannot be sent yet. */
internal fun Draft.problems(account: Account, now: Long): List<String> = buildList {
    if (recipients(to).isEmpty()) add("Add a recipient in To.")
    listOf(to, cc, bcc).flatMap(::recipients).filterNot(::validRecipient).forEach { add("“$it” is not a complete address.") }
    if (sendAt != null && sendAt <= now) add("The send time has passed. Choose another time.")
    if (remindAt != null && remindAt <= maxOf(sendAt ?: now, now + 10)) add("Set the reminder after the send time.")
    if (!attachments.fits(account.fileBudget)) add(account.fileLimit.description)
}
private val MENTIONS_FILE = Regex("""\b(?:attached|attachments?|enclosed)\b""", RegexOption.IGNORE_CASE)
/** Things worth a second look that do not prevent sending. */
internal fun Draft.cautions(): List<String> = buildList {
    val message = BodyParts(body).message
    if (subject.isBlank()) add("No subject.")
    if (message.isBlank() && attachments.isEmpty()) add("The message is empty.")
    if (attachments.isEmpty() && message.lineSequence().any { !it.startsWith('>') && MENTIONS_FILE.containsMatchIn(it) })
        add("The message mentions an attachment, but no file is added.")
}

internal enum class Edit { Same, Removed, Added }
internal data class Change(val edit: Edit, val text: String)
/** Word changes in reading order. Texts too long to compare are shown as one replacement. */
internal fun changes(old: String, new: String): List<Change> {
    val a = Regex("""\S+\s*""").findAll(old.trim()).map { it.value }.toList()
    val b = Regex("""\S+\s*""").findAll(new.trim()).map { it.value }.toList()
    if (a.size.toLong() * b.size > 1_000_000) return listOf(Change(Edit.Removed, old.trim()), Change(Edit.Added, new.trim()))
    val common = Array(a.size + 1) { IntArray(b.size + 1) }
    for (i in a.indices.reversed()) for (j in b.indices.reversed())
        common[i][j] = if (a[i].trim() == b[j].trim()) common[i + 1][j + 1] + 1 else maxOf(common[i + 1][j], common[i][j + 1])
    val result = mutableListOf<Change>()
    fun add(edit: Edit, text: String) {
        val last = result.lastOrNull()
        if (last?.edit == edit) { result[result.lastIndex] = last.copy(text = last.text + text); return }
        // Nothing follows the last word of either text, but something can follow it here.
        if (last != null && !last.text.last().isWhitespace()) result[result.lastIndex] = last.copy(text = last.text + " ")
        result += Change(edit, text)
    }
    var i = 0
    var j = 0
    while (i < a.size || j < b.size) when {
        i < a.size && j < b.size && a[i].trim() == b[j].trim() -> { add(Edit.Same, b[j]); i++; j++ }
        i < a.size && (j == b.size || common[i + 1][j] >= common[i][j + 1]) -> add(Edit.Removed, a[i++])
        else -> add(Edit.Added, b[j++])
    }
    return result
}

private val FIGURE = Regex("""(?:(?:USD|EUR|GBP|JPY|CAD|AUD)\s?|[$€£¥])?\d[\d.,:/-]*%?|\b(?:mon|tues|wednes|thurs|fri|satur|sun)day\b""" +
    """|\b(?:january|february|march|april|may|june|july|august|september|october|november|december)\b(?=\s+\d)|\b[\w.+-]+@[\w.-]+\w""",
    RegexOption.IGNORE_CASE)
private fun figures(text: String) = FIGURE.findAll(text).map { it.value.trimEnd('.', ',', ':', '/', '-') }
private fun plain(figure: String) = figure.lowercase().filterNot { it == ',' || it.isWhitespace() }
    .let { if (it.any(Char::isDigit) && '@' !in it) it.dropWhile { c -> !c.isDigit() } else it }
/** Amounts, dates and addresses in [text] that none of the [evidence] contains. */
internal fun unsupported(text: String, evidence: List<String>): List<String> {
    val known = evidence.flatMap(::figures).mapTo(HashSet(), ::plain)
    return figures(text).filter { plain(it) !in known }.distinct().toList()
}

/** Quoted history at the end of a received message, so a long thread stays readable. */
internal fun splitQuote(body: String): Pair<String, String> {
    val lines = body.trimEnd().lines()
    var start = lines.size
    while (start > 0 && (lines[start - 1].startsWith(">") || lines[start - 1].isBlank())) start--
    if (lines.drop(start).none { it.startsWith(">") }) return body.trimEnd() to ""
    val lead = (start - 1 downTo 0).firstOrNull { lines[it].isNotBlank() }
    if (lead != null && lines[lead].trimEnd().endsWith("wrote:")) {
        start = lead
        if (!lines[lead].startsWith("On ") && lead > 0 && lines[lead - 1].startsWith("On ")) start = lead - 1
    }
    return lines.take(start).joinToString("\n").trimEnd() to lines.drop(start).joinToString("\n").trim()
}
