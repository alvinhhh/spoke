package org.spoke.mail

import java.text.BreakIterator
import java.util.Locale

private const val MAX_LEADING_SPACE = 8192
private const val QUOTE_WINDOW = 1536
private const val EXCERPT_LIMIT = 280

/** Only the linked message supplies the byline, excerpt and received files. */
internal class ReplyReference(source: ReplySource) {
    val message = source.message
    val newer = source.newer
    private val earlier = source.earlier
    private val unavailable = "spoke:body-unavailable" in message.labels
    private val text = replyExcerpt(message.body)
    val bodyWarning = if (unavailable && text.isNotEmpty()) "Part of this message is unavailable." else null
    val excerpt = text.ifEmpty {
        when {
            unavailable -> "Message text unavailable"
            message.body.take(MAX_LEADING_SPACE).isNotBlank() -> "Quoted text"
            message.body.length > MAX_LEADING_SPACE -> "Message preview unavailable"
            else -> "No message text"
        }
    }

    fun conversationAction(default: String) = when (newer) {
        0 -> when (earlier) {
            0 -> default
            1 -> "View 1 earlier message"
            else -> "View $earlier earlier messages"
        }
        1 -> "View 1 newer message"
        else -> "View $newer newer messages"
    }
}

/** Bound both quote parsing and the text exposed to accessibility services. */
internal fun replyExcerpt(body: String): String {
    var start = 0
    while (start < minOf(body.length, MAX_LEADING_SPACE) && body[start].isWhitespace()) start++
    if (start == body.length || start == MAX_LEADING_SPACE) return ""
    val stop = start + minOf(body.length - start, QUOTE_WINDOW)
    val (text, quote) = splitQuote(body.substring(start, stop))
    val paragraphs = text.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.take(6).toList()
    val lines = paragraphs.take(5).joinToString("\n")
    if (lines.isEmpty()) return ""
    // A window ending in quoted history hasn't cut off the visible answer.
    val clipped = stop < body.length && quote.isEmpty()
    if (paragraphs.size <= 5 && lines.length <= EXCERPT_LIMIT && !clipped) return lines
    val end = when {
        lines.length > EXCERPT_LIMIT -> BreakIterator.getCharacterInstance(Locale.ROOT).run {
            setText(lines)
            preceding(EXCERPT_LIMIT + 1)
        }
        lines.last().isHighSurrogate() -> lines.lastIndex
        else -> lines.length
    }
    return lines.take(end).trimEnd() + "…"
}
