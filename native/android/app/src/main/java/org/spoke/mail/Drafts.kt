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

/** Splits on commas and semicolons, except inside a quoted name. Keep unfinished entries for review. */
private fun recipientParts(text: String): List<String> {
    var quoted = false
    val parts = mutableListOf(StringBuilder())
    for (c in text) {
        if (c == '"') quoted = !quoted
        if (!quoted && (c == ',' || c == ';')) parts += StringBuilder() else parts.last().append(c)
    }
    return parts.map { it.toString().trim() }
}
internal fun recipients(text: String): List<String> = recipientParts(text).filter(String::isNotEmpty)
private val ADDRESS = Regex("""[!-~&&[^<>"(),:;\\@]]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?""")
internal fun validRecipient(entry: String): Boolean {
    val bracket = entry.indexOf('<')
    if (bracket < 0) return ADDRESS.matches(entry)
    return entry.substring(0, bracket).none { it in ">@" } && entry.endsWith('>') &&
        ADDRESS.matches(entry.substring(bracket + 1, entry.length - 1).trim())
}

internal class SeparateTo(val addresses: List<String>? = null, val hint: String? = null)
internal fun Draft.separateRecipients() = separateTo()?.addresses

/** Every entry must describe exactly one copy. Never drop or merge an address to make a list eligible. */
internal fun Draft.separateTo(): SeparateTo? {
    if (threadId != null || to.isBlank()) return null
    if (cc.isNotBlank() || bcc.isNotBlank()) return SeparateTo(hint = "Send separately is unavailable with Cc or Bcc.")
    fun incomplete() = SeparateTo(hint = "Complete each To address to send separately.")
    fun tooLong() = SeparateTo(hint = "Shorten the To list to send separately.")
    // Check the same header that queueing will submit, including the spaces added between entries.
    if (to.length > 8192) return tooLong()
    val entries = recipientParts(to)
    if (entries.size < 2) return null
    if (entries.size > 25) return SeparateTo(hint = "Send separately supports up to 25 To addresses.")
    if (entries.joinToString(", ").toByteArray().size > 8192) return tooLong()
    if (to.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }) return incomplete()
    val seen = HashSet<String>()
    for (entry in entries) {
        if (!validRecipient(entry) || entry.count { it == '"' } % 2 != 0) return incomplete()
        val address = entry.substringAfter('<').removeSuffix(">").trim().lowercase()
        if (!seen.add(address)) return SeparateTo(hint = "Remove duplicate To addresses to send separately.")
        if (address.startsWith('.') || ".@" in address || ".." in address) return incomplete()
        val domain = address.substringAfter('@')
        if (domain.length > 254 || domain.split('.').any { it.length > 63 || it.startsWith('-') || it.endsWith('-') }) return incomplete()
    }
    return SeparateTo(addresses = entries)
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

/** Review the same revision and normalized address fields that will be saved before queueing. */
internal fun Draft.preparedForSend(): Draft {
    val tidy = tidied()
    return if (tidy == this) this else tidy.copy(revision = revision + 1)
}

internal val Draft.hasGroupRecipients get() = cc.isNotBlank() || bcc.isNotBlank() || recipients(to).size > 1

/** A postscript or quoted text below the signature also counts as reply content. */
internal fun Draft.isEmptyReply(signature: String): Boolean {
    if (threadId == null || attachments.isNotEmpty()) return false
    val start = body.indexOfFirst { !it.isWhitespace() }
    if (start == -1) return true
    if (!body.startsWith("--", start)) return false
    if (body.indexOfLast { !it.isWhitespace() } == start + 1) return true
    if (signature.isEmpty()) return false
    val end = body.indexOfAny(charArrayOf('\r', '\n'), start)
    if (end == -1 || body.substring(start, end).trimEnd() != "--") return false
    fun normalized(text: String) = text.trim().replace("\r\n", "\n").replace('\r', '\n')
    return normalized(body.substring(end + 1)) == normalized(signature)
}

/** Reasons a draft cannot be sent yet. */
internal fun Draft.problems(account: Account, now: Long, undoSend: UndoSend = UndoSend.Ten): List<String> = buildList {
    if (recipients(to).isEmpty()) add("Add a recipient in To.")
    listOf(to, cc, bcc).flatMap(::recipients).filterNot(::validRecipient).forEach { add("“$it” is not a complete address.") }
    if (isEmptyReply(account.signature)) add(EMPTY_REPLY)
    if (sendAt != null && sendAt <= now) add("The send time has passed. Choose another time.")
    val due = if (sendAt == null) now + undoSend.seconds else maxOf(sendAt, now + 10)
    if (remindAt != null && remindAt <= due) add("Set the reminder after the send time.")
    if (!attachments.fits(account.fileBudget)) add(account.fileLimit.description)
}
private val MENTIONS_FILE = Regex("""\b(?:attached|attachments?|enclosed)\b""", RegexOption.IGNORE_CASE)
/** Things worth a second look that do not prevent sending. */
internal fun Draft.cautions(): List<String> = buildList {
    val message = BodyParts(body).message
    if (subject.isBlank()) add("No subject.")
    if (threadId == null && message.isBlank() && attachments.isEmpty()) add("The message is empty.")
    if (attachments.isEmpty() && message.lineSequence().any { !it.startsWith('>') && MENTIONS_FILE.containsMatchIn(it) })
        add("The message mentions an attachment, but no file is added.")
}

internal data class WordMarks(val text: String, val ranges: List<IntRange>)
internal data class Comparison(val draft: WordMarks, val suggestion: WordMarks) {
    val unchanged get() = draft.ranges.isEmpty() && suggestion.ranges.isEmpty()
}

private val word = Regex("""\S+""")

/** Indices into two real strings. The editor never has to reconstruct either side from a diff. */
internal fun changes(old: String, new: String): Comparison {
    fun whole(text: String) = WordMarks(text, listOfNotNull(text.indices.takeUnless { it.isEmpty() }))
    fun replacement() = Comparison(whole(old), whole(new))
    if (old == new) return Comparison(WordMarks(old, emptyList()), WordMarks(new, emptyList()))

    // Bound both tokenization and alignment during a paste or an IME edit.
    if (old.length > 12_000 || new.length > 12_000) return replacement()
    fun words(text: String) = word.findAll(text).take(513).toList()
    val a = words(old)
    val b = words(new)
    if (a.size > 512 || b.size > 512 || a.size * b.size > 100_000) return replacement()

    val common = Array(a.size + 1) { IntArray(b.size + 1) }
    val left = a.map { it.value }
    val right = b.map { it.value }
    for (i in a.indices.reversed()) for (j in b.indices.reversed())
        common[i][j] = if (left[i] == right[j]) common[i + 1][j + 1] + 1 else maxOf(common[i + 1][j], common[i][j + 1])

    val removed = mutableListOf<IntRange>()
    val added = mutableListOf<IntRange>()
    var oldEnd = 0
    var newEnd = 0
    fun markGap(oldStart: Int, newStart: Int) {
        val before = old.substring(oldEnd, oldStart)
        val after = new.substring(newEnd, newStart)
        if (before == after) return
        val whitespaceOnly = before.isBlank() && after.isBlank()
        fun mark(gap: String, offset: Int, ranges: MutableList<IntRange>) {
            val first = if (whitespaceOnly) 0 else gap.indexOfFirst { !it.isWhitespace() }
            if (first < 0 || gap.isEmpty()) return
            val last = if (whitespaceOnly) gap.lastIndex else gap.indexOfLast { !it.isWhitespace() }
            ranges += offset + first..offset + last
        }
        mark(before, oldEnd, removed)
        mark(after, newEnd, added)
    }

    var i = 0
    var j = 0
    while (i < a.size && j < b.size) when {
        left[i] == right[j] -> {
            markGap(a[i].range.first, b[j].range.first)
            oldEnd = a[i++].range.last + 1
            newEnd = b[j++].range.last + 1
        }
        common[i + 1][j] >= common[i][j + 1] -> i++
        else -> j++
    }
    markGap(old.length, new.length)
    return Comparison(WordMarks(old, removed), WordMarks(new, added))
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
