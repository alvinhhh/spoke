package org.spoke.mail

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em

/** Only display hints cross the boundary. No HTML parser, links or image loader. */
internal fun formattedBody(body: String, runs: List<BodyRun>): AnnotatedString {
    if (runs.isEmpty() || runs.size > 1024) return AnnotatedString(body)
    val result = AnnotatedString.Builder(body)
    var previous = 0
    fun splitPair(index: Int): Boolean = index > 0 && index < body.length &&
        body[index].isLowSurrogate() && body[index - 1].isHighSurrogate()
    for ((start, length, mask) in runs) {
        if (start < previous || length <= 0 || length > body.length - start ||
            mask !in 1..31 || splitPair(start) || splitPair(start + length)) return AnnotatedString(body)
        val heading = mask and 8 != 0
        val style = SpanStyle(
            fontWeight = if (heading || mask and 1 != 0) FontWeight.SemiBold else null,
            fontStyle = if (mask and (2 or 16) != 0) FontStyle.Italic else null,
            fontFamily = if (mask and 4 != 0) FontFamily.Monospace else null,
            fontSize = if (heading) 1.18.em else 1.em,
        )
        previous = start + length
        result.addStyle(style, start, previous)
    }
    return result.toAnnotatedString()
}
