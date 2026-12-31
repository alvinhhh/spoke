package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

internal enum class SearchFlag(val title: String, val token: String) {
    Related("Related", "is:related"), Unread("Unread", "is:unread"), Starred("Starred", "is:starred"), Files("Has files", "has:attachment")
}

/** One sender the search asks for. The store requires every one of them, so each is edited on its own. */
internal data class SearchSender(val index: Int, val source: String, val value: String)

private val SEPARATORS = Regex("""[\s\p{Z}\p{Cc}"]+""")
private val PLAIN_WORD = Regex("[A-Za-z]{3,}")
/** A query cannot escape a quotation mark. The index ignores punctuation, so a space finds the same name. */
internal fun senderValue(text: String) = text.replace(SEPARATORS, " ").trim()
/** The engine refuses a value without a letter or digit. */
internal fun canSearchSender(value: String) = value.codePoints().anyMatch(Character::isLetterOrDigit)
private fun senderQuery(value: String) = "from:" + if (' ' in value) "\"$value\"" else value

/** A sender being typed beside the quick filters. [editing] is null for a new one. */
internal class SenderEdit(val account: String?, val editing: SearchSender?) {
    val text = TextFieldState(editing?.value.orEmpty())
    val value get() = senderValue(text.text.toString())
    val ready get() = canSearchSender(value)
    val changed get() = value != senderValue(editing?.value.orEmpty())
    /** Whether the field still has to take the keyboard. Returning from a thread must not open it again. */
    var focusing by mutableStateOf(true)
}

/** Keep source offsets for editing, but recognize operators as the store does after removing quotes. */
internal class SearchTokens(private val text: String) {
    private class Token(val start: Int, val end: Int, val flag: SearchFlag?, val sender: SearchSender?)
    private val tokens = mutableListOf<Token>()
    val senders: List<SearchSender>
    val openQuote: Boolean
    val pending: Boolean
    val terms: String

    init {
        var quoted = false
        var start = 0
        var tail = ""
        val from = mutableListOf<SearchSender>()
        for (i in 0..text.length) {
            if (i < text.length) {
                if (text[i] == '"') quoted = !quoted
                if (quoted || !text[i].isWhitespace()) continue
            }
            if (i > start) {
                tail = text.substring(start, i)
                val part = tail.replace("\"", "")
                val sender = sender(part)?.let { SearchSender(from.size, tail, it) }
                if (sender != null) from += sender
                val flag = if (tail.lowercase() == SearchFlag.Related.token) SearchFlag.Related else flag(part)
                tokens += Token(start, i, flag, sender)
            }
            start = i + 1
        }
        senders = from
        openQuote = quoted
        // Match the typed field before removing quotes. A quoted "has:" is a search term.
        pending = tail.isNotEmpty() && tail.all { it in '!'..'~' } && searchable(tail).isEmpty()
        terms = if (pending) text.take(tokens.last().start).trim() else text.trim()
    }

    private fun flag(part: String): SearchFlag? {
        val split = part.indexOf(':')
        if (split < 0) return null
        val prefix = part.take(split)
        if (prefix.any { it.code > 127 }) return null
        return when (prefix.lowercase() + part.substring(split)) {
            SearchFlag.Unread.token -> SearchFlag.Unread
            SearchFlag.Starred.token -> SearchFlag.Starred
            SearchFlag.Files.token, "has:attachments" -> SearchFlag.Files
            else -> null
        }
    }

    private fun sender(part: String): String? {
        val split = part.indexOf(':')
        if (split < 0) return null
        val prefix = part.take(split)
        if (prefix.any { it.code > 127 } || prefix.lowercase() !in listOf("from", "sender")) return null
        return part.substring(split + 1)
    }

    operator fun contains(flag: SearchFlag) = tokens.any { it.flag == flag }
    val hasFlags get() = tokens.any { it.flag != null }

    /** The store can drop one plain word from a related search, preserving the others in order. */
    fun canShortenTo(words: String): Boolean {
        if (words.length > 48 || tokens.size !in 4..6 || tokens.count { it.flag == SearchFlag.Related } != 1) return false
        val original = tokens.filterNot { it.flag == SearchFlag.Related }.map { text.substring(it.start, it.end) }
        if (original.any { !PLAIN_WORD.matches(it) }) return false
        return original.indices.any { dropped ->
            original.filterIndexed { index, _ -> index != dropped }.joinToString(" ") == words
        }
    }

    fun toggle(flag: SearchFlag, selection: TextRange): TextFieldValue {
        if (flag !in this) {
            // Prepend so continued typing (including a pending field) stays exactly where it was.
            val prefix = flag.token + " "
            return TextFieldValue(prefix + text, TextRange(selection.start + prefix.length, selection.end + prefix.length))
        }
        return removeFlags(selection) { it == flag }
    }

    fun clearFlags(selection: TextRange): TextFieldValue {
        val edited = removeFlags(selection) { true }
        return if (edited.text.isBlank()) TextFieldValue() else edited
    }

    /** Replaces only [sender], or adds one in front as [toggle] does. */
    fun withSender(sender: SearchSender?, value: String, selection: TextRange): TextFieldValue {
        val token = tokens.find { it.sender != null && it.sender == sender }
            ?: return TextFieldValue(text, selection).splice(0, 0, senderQuery(value) + " ")
        // Typing after the last filter starts a new word.
        val space = if (token.end == text.length) " " else ""
        return TextFieldValue(text, selection).splice(token.start, token.end, senderQuery(value) + space)
    }

    fun withoutSender(sender: SearchSender, selection: TextRange): TextFieldValue {
        val token = tokens.find { it.sender == sender } ?: return TextFieldValue(text, selection)
        val edited = TextFieldValue(text, selection).without(token)
        return if (edited.text.isBlank()) TextFieldValue() else edited
    }

    private fun removeFlags(selection: TextRange, remove: (SearchFlag) -> Boolean): TextFieldValue {
        // Later tokens go first, so the offsets of earlier ones still hold.
        return tokens.asReversed().filter { it.flag != null && remove(it.flag) }
            .fold(TextFieldValue(text, selection)) { edited, token -> edited.without(token) }
    }

    /** Takes one of the spaces around the token with it. */
    private fun TextFieldValue.without(token: Token): TextFieldValue {
        var start = token.start
        var end = token.end
        if (end < text.length) end++ else if (start > 0) start--
        return splice(start, end, "")
    }

    private fun TextFieldValue.splice(start: Int, end: Int, with: String): TextFieldValue {
        fun shift(offset: Int) = when {
            offset < start || (offset == start && end > start) -> offset
            else -> offset - (offset.coerceAtMost(end) - start) + with.length
        }
        return TextFieldValue(text.replaceRange(start, end, with), TextRange(shift(selection.start), shift(selection.end)))
    }
}
