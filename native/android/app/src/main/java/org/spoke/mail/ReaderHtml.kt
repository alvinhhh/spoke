package org.spoke.mail

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.em

internal sealed interface ReaderBlock {
    class Line(val text: AnnotatedString, val align: TextAlign, val ranges: List<ReaderRange>) : ReaderBlock
    data class Picture(val index: Int, val width: Int?, val align: TextAlign, val slot: Int?,
                       val height: Int? = null, val alt: String = "", val review: (() -> Unit)? = null) : ReaderBlock {
        override fun toString() = "Picture(index=$index)"
    }
    data class Cells(val columns: List<List<ReaderBlock>>, val header: Boolean = false,
                     val labels: List<String> = emptyList()) : ReaderBlock {
        override fun toString() = "Cells(count=${columns.size})"
    }
    data object Rule : ReaderBlock
}

internal class ReaderRange(val slot: Int, val start: Int, val end: Int)
internal class ReaderDocument(
    val html: String, val blocks: List<ReaderBlock>, val ordinals: Set<Int>, val slots: Set<Int>,
)

// The engine has already reconstructed this fragment. Interpret only display hints. Neither
// attribute values nor displayed URLs ever go to a browser, an Intent or an image decoder.
private val attribute = Regex(""" ([a-z]+)="([^"]*)"""")
private val source = Regex("""spoke-image://local/(0|[1-9][0-9]?)""")
private val anchor = Regex("""a data-spoke-link="([0-9]|[12][0-9]|3[01])"""")
private val whitespace = Regex("[ \\t\\r\\n]+")
private val entity = Regex("""&(#x[\da-fA-F]{1,6}|#\d{1,7}|amp|lt|gt|quot|apos|nbsp);""")
private fun String.unescapeText() = entity.replace(this) {
    when (val name = it.groupValues[1]) {
        "amp" -> "&"
        "lt" -> "<"
        "gt" -> ">"
        "quot" -> "\""
        "apos" -> "'"
        "nbsp" -> "\u00a0"
        else -> {
            val code = if (name.startsWith("#x")) name.drop(2).toInt(16) else name.drop(1).toInt()
            if (code in 1..0x10ffff && code !in 0xd800..0xdfff) String(Character.toChars(code)) else "�"
        }
    }
}

private val headings = setOf("h1", "h2", "h3", "h4", "h5", "h6")
private val containers = headings + setOf("div", "p", "section", "article", "header", "footer", "address",
    "blockquote", "pre", "ul", "ol", "li", "dl", "dt", "dd", "center", "table", "thead", "tbody", "tfoot", "caption", "tr", "th", "td")
private val inlines = setOf("span", "b", "strong", "i", "em", "u", "s", "del", "strike", "code", "kbd", "samp", "small", "sub", "sup", "a", "font")
private class Format(val tag: String, val style: SpanStyle, val align: TextAlign, val pre: Boolean, val slot: Int? = null) {
    var nextItem = 1
    var marker: String? = null
}

private fun Format.child(tag: String, attributes: Map<String, String>, link: Int?): Format {
    val css = attributes["style"].orEmpty().lowercase().split(';').associate {
        it.substringBefore(':').trim() to it.substringAfter(':', "").trim()
    }
    val weight = css["font-weight"]
    val size = css["font-size"]?.removeSuffix("px")?.toIntOrNull()
    val scale = when {
        tag == "h1" -> 1.5f
        tag == "h2" -> 1.3f
        tag in headings -> 1.15f
        tag == "small" -> 0.88f
        size != null -> (size / 16f).coerceIn(0.88f, 1.5f)
        else -> null
    }
    val childStyle = style.merge(SpanStyle(
        fontWeight = when {
            weight == "normal" || weight == "400" -> FontWeight.Normal
            weight == "500" -> FontWeight.Medium
            tag in headings || tag == "b" || tag == "strong" || tag == "th" || tag == "dt" ||
                weight == "bold" || (weight?.toIntOrNull() ?: 0) >= 600 -> FontWeight.Bold
            else -> null
        },
        fontStyle = if (tag == "em" || tag == "i" || css["font-style"] == "italic") FontStyle.Italic else null,
        fontFamily = if (tag == "pre" || tag == "code" || tag == "kbd" || tag == "samp") FontFamily.Monospace else null,
        fontSize = scale?.em ?: style.fontSize,
        textDecoration = when {
            tag == "s" || tag == "del" || tag == "strike" || css["text-decoration"] == "line-through" -> TextDecoration.LineThrough
            tag == "u" || css["text-decoration"] == "underline" -> TextDecoration.Underline
            else -> null
        },
    ))
    val alignment = when {
        tag == "table" -> TextAlign.Unspecified
        tag in inlines -> align
        else -> when (css["text-align"] ?: attributes["align"]?.lowercase() ?: tag) {
            "center" -> TextAlign.Center
            "right", "end" -> TextAlign.End
            "left", "start" -> TextAlign.Start
            else -> align
        }
    }
    return Format(tag, childStyle, alignment, pre || tag == "pre" || css["white-space"] == "pre-wrap", link)
}

private class ReceiptRow(val parent: MutableList<ReaderBlock>) {
    val columns = mutableListOf<MutableList<ReaderBlock>>()
    var allHeadings = true
}

internal fun List<ReaderBlock>.singleLine() = singleOrNull() as? ReaderBlock.Line

// Decide which columns are gutters across rows of the same shape. A blank tax or
// quantity on one item must never move its price under the preceding heading.
private class ReceiptTable(val parent: MutableList<ReaderBlock>) {
    val blocks = mutableListOf<ReaderBlock>()

    fun finish() {
        val rows = blocks.filterIsInstance<ReaderBlock.Cells>().groupBy { it.columns.size }
        val positions = rows.mapValues { (_, group) ->
            group.first().columns.indices.filter { i -> group.any { it.columns[i].isNotEmpty() } }
        }
        val labels = mutableMapOf<Int, List<String>>()
        for (block in blocks) {
            if (block !is ReaderBlock.Cells) {
                parent.add(block)
                continue
            }
            val size = block.columns.size
            val indices = positions.getValue(size)
            val cells = indices.map { block.columns[it] }
            if (cells.none { it.isNotEmpty() }) continue
            if (cells.size == 1) {
                parent.addAll(cells.single())
                continue
            }
            // Many receipts use td even for the heading. Infer only short text
            // headings followed by numeric values, and never copy link actions.
            val group = rows.getValue(size)
            val candidate = cells.size in 3..6 && (block.header || block === group.first())
            val names = if (candidate) cells.map { it.singleLine()?.text?.text.orEmpty().trim() } else emptyList()
            val heading = names.isNotEmpty() && names.drop(1).all { it.length in 1..24 && it.none(Char::isDigit) } &&
                (block.header || group.getOrNull(1)?.let { next ->
                    indices.drop(1).count { next.columns[it].singleLine()?.text?.text?.any(Char::isDigit) == true } >= 2
                } == true)
            if (heading) labels[size] = names
            else if (block.header) labels.remove(size)
            parent.add(ReaderBlock.Cells(cells, heading || block.header, if (heading) emptyList() else labels[size].orEmpty()))
        }
    }
}

/** Bound both parsing and the number of native views in one lazy-list item. A malformed,
 * oversized or unsupported layout falls back to the existing selectable message body. */
internal fun parseReaderHtml(html: String, pictures: Set<Int>): ReaderDocument? {
    if (html.length !in 1..524288 || html.toByteArray().size > 524288) return null
    val root = mutableListOf<ReaderBlock>()
    val ordinals = mutableSetOf<Int>()
    val slots = mutableSetOf<Int>()
    var ambiguousAnchors = false
    val rows = ArrayDeque<ReceiptRow>()
    val tables = ArrayDeque<ReceiptTable>()
    val stack = ArrayDeque<Format>()
    stack.addLast(Format("", SpanStyle(), TextAlign.Unspecified, false))
    var target = root
    var line = AnnotatedString.Builder()
    var ranges = mutableListOf<ReaderRange>()
    var align = TextAlign.Unspecified
    var count = 0
    var simpleCells = 0
    // Keep the general block budget. Allow up to 256 more single-line fields
    // in compact item rows, enough for 90 four-column items plus totals.
    fun overBudget() = count > 384 + minOf(simpleCells, 256)
    var offset = 0
    var tokens = 0
    var characters = 0
    var lineBreaks = 0
    fun flush() {
        if (line.length > 0) {
            val text = line.toAnnotatedString()
            if (text.text.isNotBlank()) {
                val visible = ranges.filter { !text.text.substring(it.start, it.end).isBlank() }
                visible.mapTo(slots) { it.slot }
                target.add(ReaderBlock.Line(text, align, visible))
                count++
            }
            ranges = mutableListOf()
            line = AnnotatedString.Builder()
        }
    }
    while (offset < html.length) {
        if (++tokens > 8192 || overBudget() || stack.size > 48 || rows.size > 8 || tables.size > 8 || characters > 48000) return null
        val format = stack.last()
        if (html[offset] != '<') {
            val end = html.indexOf('<', offset).let { if (it == -1) html.length else it }
            val raw = html.substring(offset, end).unescapeText()
            offset = end
            val text = if (format.pre) raw else whitespace.replace(raw, " ").let {
                if (line.length == 0) it.trimStart(' ') else it
            }
            if (text.isEmpty() || !format.pre && line.length == 0 && text.isBlank()) continue
            if (line.length == 0) {
                align = format.align
                val item = stack.lastOrNull { it.tag == "li" }
                if (item?.marker != null && text.isNotBlank()) {
                    line.append(requireNotNull(item.marker))
                    item.marker = null
                }
            }
            characters += text.length
            lineBreaks += text.count { it == '\n' || it == '\r' }
            if (lineBreaks > 256 || line.length + text.length > 8192) return null
            val start = line.length
            line.append(text)
            line.addStyle(format.style, start, line.length)
            format.slot?.let { slot ->
                // A style change inside one label should not create another tap target.
                val last = ranges.lastOrNull()
                if (last != null && last.slot == slot && last.end == start) {
                    ranges[ranges.lastIndex] = ReaderRange(slot, last.start, line.length)
                } else ranges.add(ReaderRange(slot, start, line.length))
            }
            continue
        }
        val end = html.indexOf('>', offset)
        if (end < 0 || end - offset > 4096) return null
        val rawTag = html.substring(offset + 1, end)
        val token = rawTag.trim().removeSuffix("/")
        offset = end + 1
        val closing = token.startsWith('/')
        val tag = token.removePrefix("/").substringBefore(' ')
        if (tag in containers) flush()
        if (closing) {
            if (stack.size == 1 || format.tag != tag) return null
            if (tag == "a" && rawTag != "/a") ambiguousAnchors = true
            stack.removeLast()
            if (tag == "tr") {
                val row = rows.removeLast()
                target = row.parent
                val cells = row.columns
                if (cells.any { it.isNotEmpty() }) {
                    if (cells.size in 2..6) {
                        simpleCells += cells.drop(1).count { it.singleLine() != null }
                    }
                    target.add(ReaderBlock.Cells(cells, row.allHeadings || stack.last().tag == "thead"))
                    count++
                }
            } else if (tag == "table") {
                val table = tables.removeLast()
                table.finish()
                target = table.parent
            }
            continue
        }
        val attrs = attribute.findAll(token).associate { it.groupValues[1] to it.groupValues[2] }
        when (tag) {
            "br" -> flush()
            "hr" -> { flush(); target.add(ReaderBlock.Rule); count++ }
            "img" -> {
                flush()
                val index = source.matchEntire(attrs["src"].orEmpty())?.groupValues?.get(1)?.toInt() ?: return null
                if (index !in 0..63 || index !in pictures || !ordinals.add(index)) return null
                fun dimension(name: String) = attrs[name]?.toIntOrNull()?.takeIf { it in 1..1024 }
                format.slot?.let { slots.add(it) }
                target.add(ReaderBlock.Picture(index, dimension("width"), format.align, format.slot,
                    dimension("height"), attrs["alt"].orEmpty().unescapeText().take(240).trim()))
                count++
            }
            in containers, in inlines -> {
                if (tag == "table") {
                    val table = ReceiptTable(target)
                    tables.addLast(table)
                    target = table.blocks
                }
                if (tag == "tr") {
                    if (tables.lastOrNull()?.blocks !== target) return null
                    rows.addLast(ReceiptRow(target))
                }
                if (tag == "th" || tag == "td") {
                    val row = rows.lastOrNull() ?: return null
                    if (format.tag != "tr" || row.columns.size >= 24) return null
                    if (tag != "th") row.allHeadings = false
                    target = mutableListOf()
                    row.columns.add(target)
                }
                val slot = if (tag != "a") format.slot else {
                    if (stack.any { it.tag == "a" }) ambiguousAnchors = true
                    anchor.matchEntire(rawTag)?.groupValues?.get(1)?.toInt()
                }
                val child = format.child(tag, attrs, slot)
                if (tag == "li") {
                    val list = stack.lastOrNull { it.tag == "ol" || it.tag == "ul" }
                    child.marker = if (list != null && list.tag == "ol") "${list.nextItem++}. " else "• "
                }
                stack.addLast(child)
            }
            else -> return null
        }
    }
    flush()
    if (stack.size != 1 || root.isEmpty() || characters > 48000 || overBudget() ||
        characters == 0 && ordinals.isEmpty()) return null
    return ReaderDocument(html, root, ordinals, if (ambiguousAnchors) emptySet() else slots)
}
