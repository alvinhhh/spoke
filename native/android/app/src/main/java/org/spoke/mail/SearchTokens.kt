package org.spoke.mail

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

internal enum class SearchFlag(val title: String, val token: String) {
    Unread("Unread", "is:unread"), Starred("Starred", "is:starred"), Files("Has files", "has:attachment")
}

/** Keep source offsets for editing, but recognize operators as the store does after removing quotes. */
internal class SearchTokens(private val text: String) {
    private class Token(val start: Int, val end: Int, val flag: SearchFlag?)
    private val tokens = mutableListOf<Token>()
    val openQuote: Boolean
    val pending: Boolean
    val terms: String

    init {
        var quoted = false
        var start = 0
        var tail = ""
        for (i in 0..text.length) {
            if (i < text.length) {
                if (text[i] == '"') quoted = !quoted
                if (quoted || !text[i].isWhitespace()) continue
            }
            if (i > start) {
                tail = text.substring(start, i)
                tokens += Token(start, i, flag(tail.replace("\"", "")))
            }
            start = i + 1
        }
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

    operator fun contains(flag: SearchFlag) = tokens.any { it.flag == flag }
    val hasFlags get() = tokens.any { it.flag != null }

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

    private fun removeFlags(selection: TextRange, remove: (SearchFlag) -> Boolean): TextFieldValue {
        val result = StringBuilder(text)
        var anchor = selection.start
        var cursor = selection.end
        for (token in tokens.asReversed()) {
            if (token.flag == null || !remove(token.flag)) continue
            var start = token.start
            var end = token.end
            if (end < result.length) end++ else if (start > 0) start--
            result.delete(start, end)
            fun shift(offset: Int) = offset - (offset.coerceIn(start, end) - start)
            anchor = shift(anchor)
            cursor = shift(cursor)
        }
        return TextFieldValue(result.toString(), TextRange(anchor, cursor))
    }
}
