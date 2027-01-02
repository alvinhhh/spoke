package org.spoke.mail

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em

internal sealed interface ReaderBlock {
    class Line(val text: AnnotatedString, val align: TextAlign, val ranges: List<ReaderRange>) : ReaderBlock
    data class Picture(val index: Int, val width: Int?, val align: TextAlign, val slot: Int?,
                       val height: Int? = null, val alt: String = "", val review: (() -> Unit)? = null,
                       private val adjacentTitle: String? = null) : ReaderBlock {
        fun repeatsTitle(label: String) = slot == null && review == null &&
            adjacentTitle != null && adjacentTitle == label.captionText()

        override fun toString() = "Picture(index=$index)"
    }
    data class Cells(val columns: List<List<ReaderBlock>>, val header: Boolean = false,
                     val labels: List<String> = emptyList(), val pairedPhotos: Boolean = false,
                     val summaryLabel: Int? = null, val footer: Boolean = false) : ReaderBlock {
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
private val cellSpan = Regex("""\s(?:colspan|rowspan)\b""", RegexOption.IGNORE_CASE)
private val source = Regex("""spoke-image://local/(0|[1-9][0-9]?)""")
private val anchor = Regex("""a data-spoke-link="([0-9]|[12][0-9]|3[01])"""")
private val whitespace = Regex("[ \\t\\r\\n]+")
private val preLineWhitespace = Regex("[ \\t]*(?:\\r\\n?|\\n)[ \\t]*|[ \\t]+")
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
private enum class WhiteSpace { Normal, PreLine, Preserve }

private enum class Script(val digits: String, shift: BaselineShift) {
    Super("⁰¹²³⁴⁵⁶⁷⁸⁹", BaselineShift.Superscript),
    Sub("₀₁₂₃₄₅₆₇₈₉", BaselineShift.Subscript);

    val shifted = SpanStyle(baselineShift = shift)
}

private val needsBaselineShift = Regex("[^0-9${Script.Super.digits}${Script.Sub.digits}]+")

private class Format(val tag: String, val style: SpanStyle, val align: TextAlign,
                     val whiteSpace: WhiteSpace = WhiteSpace.Normal, val slot: Int? = null,
                     val script: Script? = null, val scriptSize: TextUnit? = null) {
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
    val mode = when (css["white-space"]) {
        "normal" -> WhiteSpace.Normal
        "pre-line" -> WhiteSpace.PreLine
        "pre", "pre-wrap" -> WhiteSpace.Preserve
        else -> if (tag == "pre") WhiteSpace.Preserve else whiteSpace
    }
    val childScript = when (tag) {
        "sup" -> Script.Super
        "sub" -> Script.Sub
        else -> script
    }
    val sizeBeforeScript = if (childScript == null) null else scriptSize ?: style.fontSize
    return Format(tag, childStyle, alignment, mode, link, childScript, sizeBeforeScript)
}

private class ReceiptRow(val parent: MutableList<ReaderBlock>) {
    val columns = mutableListOf<MutableList<ReaderBlock>>()
    var allHeadings = true
}

internal fun List<ReaderBlock>.singleLine() = singleOrNull() as? ReaderBlock.Line

// A short label such as "1 CUP" or "PEN 2" can also be an ISO code.
// When uncertain, leave the label and its value together in source order.
private val currencyCodes = setOf(
    "USD", "CAD", "AUD", "NZD", "EUR", "GBP", "CHF", "JPY", "CNY", "INR", "HKD", "SGD", "SEK", "NOK",
    "DKK", "MXN", "PLN", "BRL", "ZAR", "CZK", "KRW", "TWD", "kr", "zł", "Kč",
)
private val raisedDigit = "[${Script.Super.digits}]"
// Keep raised cents and footnotes separate from the currency.
private val amount = Regex(
    """([A-Z]{0,2}\p{Sc}|[A-Z]{3}|kr|zł|Kč)? ?[-−+]? ?\d+(?:(?:,\d{2})+,\d{3}|(?:[.,'’ ]\d{3})*)([.,]\d{2}|[., ]?$raisedDigit{2})?$raisedDigit? ?(\p{Sc}|[A-Z]{3}|kr|zł|Kč)?"""
)
private val captionSpaces = Regex("""[\s\p{Zs}]+""")
private fun String.captionText() = captionSpaces.replace(this, " ").trim()

// The manifest can supply different alt text. Compare the displayed label only
// at render time, keeping the picture and its original description intact.
private fun List<ReaderBlock>.withProductTitle(next: List<ReaderBlock>?): List<ReaderBlock> {
    val picture = firstOrNull() as? ReaderBlock.Picture ?: return this
    val rest = drop(1)
    val lines = rest.ifEmpty { next ?: return this }
    if (lines.any { it !is ReaderBlock.Line }) return this
    val title = (lines.firstOrNull() as? ReaderBlock.Line)?.text?.text?.captionText() ?: return this
    if (title.none(Char::isLetter) || title.priceStart() == 0) return this
    return listOf(picture.copy(adjacentTitle = title)) + rest
}

// Only inspect a short price at the end of a caption. A bare integer can just
// as easily be an order number or the last digits of a card.
private fun String.priceStart(): Int? {
    for (start in maxOf(0, length - 48) until length) {
        if (start > 0 && this[start - 1] != ' ') continue
        val value = substring(start).removeSurrounding("(", ")").trimStart('-', '−', '+', ' ')
        val (prefix, decimal, suffix) = amount.matchEntire(value)?.destructured ?: continue
        if (prefix.isNotEmpty() && suffix.isNotEmpty()) {
            if (prefix.last().category == CharCategory.CURRENCY_SYMBOL && suffix in currencyCodes) return start
            continue
        }
        val unit = prefix + suffix
        if (unit.isEmpty()) {
            // Without a currency, a raised number may just be a footnote on an ID.
            if (decimal.startsWith('.') || decimal.startsWith(',')) return start
        } else if (unit.last().category == CharCategory.CURRENCY_SYMBOL || unit in currencyCodes) {
            return start
        }
    }
    return null
}

private fun String.matchesName(name: String): Boolean {
    val label = captionText()
    return label.count(Char::isLetter) >= 2 && name.startsWith(label, ignoreCase = true) &&
        (name.length == label.length || name[label.length] == ' ')
}

private fun ReaderBlock.Line.linksName(slot: Int, name: String): Boolean = ranges.any { range ->
    if (range.slot != slot) return@any false
    val label = text.text.substring(range.start, range.end).captionText()
    val title = label.take(label.priceStart() ?: label.length).trimEnd()
    title.any(Char::isLetter) && title in name
}

private val totalLabels = setOf("subtotal", "total", "grand total")
private val summaryLabels = totalLabels + setOf("shipping", "handling", "tax", "sales tax")
private val quantity = Regex("""\d+(?:[.,]\d+)?""")

private fun List<ReaderBlock>.isBillValue(): Boolean {
    val value = singleLine()?.text?.text?.captionText() ?: return false
    return value.priceStart() == 0 || value.equals("Free", ignoreCase = true)
}

// An explicit footer can name its own amount in any language. Keep the
// original columns for measurement, including blanks on either side.
private fun footerLabel(cells: List<List<ReaderBlock>>): Int? {
    val filled = cells.indices.filter { cells[it].isNotEmpty() }
    if (filled.size != 2 || !cells[filled.last()].isBillValue()) return null
    val label = cells[filled.first()].singleLine()?.text?.text?.captionText() ?: return null
    return filled.first().takeIf {
        label.length in 1..24 && label.any(Char::isLetter) && (label.none(Char::isDigit) || label.endsWith('%'))
    }
}

// A receipt may put its totals under a numeric column instead of spanning
// the item columns. Keep the grid intact for widths where it still fits.
private class ReceiptHeading(val names: List<String>) {
    private val numeric = BooleanArray(names.size)
    private val commonAmounts = BooleanArray(names.size) { true }

    fun summaryLabel(cells: List<List<ReaderBlock>>, footer: Boolean): Int? {
        if (footer) {
            val index = footerLabel(cells) ?: return null
            return index.takeIf { commonAmounts[cells.indexOfLast { it.isNotEmpty() }] }
        }
        val amounts = cells.map { it.isBillValue() }
        if (!amounts.contains(true)) return null
        // Do not drop Debit or Credit from totals when different entries
        // post to different columns, even with a numeric reference.
        for (i in cells.indices) if (!amounts[i]) commonAmounts[i] = false
        if (!commonAmounts.last()) return null
        val index = (0 until cells.lastIndex).singleOrNull { cells[it].isNotEmpty() }
        if (index != null) {
            val label = cells[index].singleLine()?.text?.text?.captionText()?.removeSuffix(":")?.trimEnd()?.lowercase()
            if (index == 0 && numeric.contains(true) && label in totalLabels) return index
            if (numeric[index] && label in summaryLabels) return index
        }
        if (cells.first().isNotEmpty()) for (i in 1 until cells.lastIndex) {
            val value = cells[i].singleLine()?.text?.text?.captionText() ?: continue
            if (amounts[i] || value.matches(quantity)) numeric[i] = true
        }
        return null
    }
}

// Decide which columns are gutters across rows of the same shape. A blank tax or
// quantity on one item must never move its price under the preceding heading.
private class ReceiptTable(val parent: MutableList<ReaderBlock>) {
    val blocks = mutableListOf<ReaderBlock>()
    var canPairPhotos = true

    // Validate the entire table before changing reading order. Only columns
    // blank in every row may be skipped, including between successive bands.
    private fun pairedPhotos(indices: List<Int>): List<ReaderBlock.Cells>? {
        if (indices.size < 2 || blocks.size < 2) return null
        val rows = blocks.map { (it as? ReaderBlock.Cells)?.columns ?: return null }
        val bands = mutableListOf<ReaderBlock.Cells>()
        var row = 0
        while (row < rows.size) {
            val photos = rows[row++]
            val captions = rows.getOrNull(row++) ?: return null
            val products = indices.takeWhile { photos[it].isNotEmpty() }
            if (products.isEmpty()) return null
            val prices = rows.getOrNull(row)?.takeUnless { it[indices.first()].singleOrNull() is ReaderBlock.Picture }
            if (prices != null) {
                if (products.any { prices[it].singleLine()?.text?.text?.captionText()?.priceStart() != 0 }) return null
                row++
            }
            // An odd last item can have empty cells to its right. A missing
            // name or a value in any of those cells makes the grid ambiguous.
            if (products.size < indices.size && (row != rows.size || indices.drop(products.size).any {
                photos[it].isNotEmpty() || captions[it].isNotEmpty() || !prices?.get(it).isNullOrEmpty()
            })) return null
            var amounts = 0
            var identified = 0
            var priced = 0
            for (i in products) {
                val picture = photos[i].singleOrNull() as? ReaderBlock.Picture ?: return null
                val lines = captions[i].map { it as? ReaderBlock.Line ?: return null }
                val text = lines.joinToString(" ") { it.text.text }.captionText()
                val price = text.priceStart()
                if (price == 0) {
                    amounts++
                    continue
                }
                val name = text.take(price ?: text.length).trimEnd()
                if (name.none(Char::isLetter)) return null
                if (price != null && name.trimEnd(' ', '/', '|', '·').priceStart() == 0) return null
                if (price != null) priced++
                // A shared order link can also wrap a shipping label and value.
                val linked = picture.slot != null && products.none { j ->
                    i != j && (photos[j].singleOrNull() as? ReaderBlock.Picture)?.slot == picture.slot
                } && lines.any { it.linksName(picture.slot, name) }
                if (linked || picture.alt.matchesName(name)) identified++
            }
            // A single amount belongs with its label, even if both are linked.
            if (amounts > 0) {
                if (amounts != products.size || prices != null) return null
            } else if (prices == null && identified != products.size && priced != products.size) return null
            bands.add(ReaderBlock.Cells(products.map { i ->
                photos[i].withProductTitle(captions[i]) + captions[i] + prices?.get(i).orEmpty()
            }, pairedPhotos = true))
        }
        return bands
    }

    fun finish() {
        val rows = blocks.filterIsInstance<ReaderBlock.Cells>().groupBy { it.columns.size }
        val positions = rows.mapValues { (_, group) ->
            group.first().columns.indices.filter { i -> group.any { it.columns[i].isNotEmpty() } }
        }
        if (canPairPhotos && positions.size == 1) {
            pairedPhotos(positions.values.single())?.let {
                parent.addAll(it)
                return
            }
        }
        val headings = mutableMapOf<Int, ReceiptHeading>()
        for (block in blocks) {
            if (block !is ReaderBlock.Cells) {
                parent.add(block)
                continue
            }
            val size = block.columns.size
            val indices = positions.getValue(size)
            val cells = indices.mapTo(mutableListOf()) { block.columns[it] }
            if (cells.none { it.isNotEmpty() }) continue
            if (cells.size == 1) {
                parent.addAll(cells.single())
                continue
            }
            // Many receipts use td even for the heading. Infer only short text
            // headings followed by numeric values, and never copy link actions.
            val group = rows.getValue(size)
            val candidate = !block.footer && cells.size in 3..6 && (block.header || block === group.first())
            val names = if (candidate) cells.map { it.singleLine()?.text?.text.orEmpty().trim() } else emptyList()
            val heading = names.isNotEmpty() && names.drop(1).all { it.length in 1..24 && it.none(Char::isDigit) } &&
                (block.header || group.getOrNull(1)?.let { next ->
                    indices.drop(1).count { next.columns[it].singleLine()?.text?.text?.any(Char::isDigit) == true } >= 2
                } == true)
            if (heading) headings[size] = ReceiptHeading(names)
            else if (block.header) headings.remove(size)
            if (!heading && !block.header && cells.size in 2..4 && cells.first().firstOrNull() is ReaderBlock.Picture &&
                cells.last().singleLine()?.text?.text?.captionText()?.priceStart() == 0) {
                cells[0] = cells.first().withProductTitle(if (cells.size > 2) cells[1] else null)
            }
            val fields = if (heading) null else headings[size]
            val summary = if (fields != null) fields.summaryLabel(cells, block.footer)
                else if (block.footer) footerLabel(cells) else null
            parent.add(block.copy(columns = cells, header = heading || block.header,
                labels = fields?.names.orEmpty(), summaryLabel = summary))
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
    stack.addLast(Format("", SpanStyle(), TextAlign.Unspecified))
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
    // One text token can alternate digits and letters thousands of times.
    var remainingScriptSpans = 512
    var lineBreaks = 0
    var trimLeading = true
    var pendingSpace: Format? = null
    val pendingBreaks = mutableListOf<Pair<Int, Format>>()
    fun appendStyled(text: String, format: Format) {
        val start = line.length
        val script = format.script
        if (script == null) {
            line.append(text)
        } else {
            // One code unit per digit keeps copied text and link offsets in sync.
            for (char in text) line.append(if (char in '0'..'9') script.digits[char - '0'] else char)
            for (run in needsBaselineShift.findAll(text).take(remainingScriptSpans)) {
                line.addStyle(script.shifted, start + run.range.first, start + run.range.last + 1)
                remainingScriptSpans--
            }
        }
        // The glyphs already sit above or below the baseline at a smaller size.
        val style = if (format.scriptSize != null && text.any { it in '0'..'9' })
            format.style.copy(fontSize = format.scriptSize) else format.style
        line.addStyle(style, start, line.length)
        format.slot?.let { slot ->
            // A style change inside one label should not create another tap target.
            val last = ranges.lastOrNull()
            if (last != null && last.slot == slot && last.end == start) {
                ranges[ranges.lastIndex] = ReaderRange(slot, last.start, line.length)
            } else ranges.add(ReaderRange(slot, start, line.length))
        }
    }
    fun flush() {
        trimLeading = true
        pendingSpace = null
        pendingBreaks.clear()
        if (line.length > 0) {
            val text = line.toAnnotatedString()
            if (text.text.isNotBlank()) {
                // Keep internal breaks in a single label, but leave gaps at its edges untappable.
                val visible = ranges.mapNotNull { range ->
                    var start = range.start
                    var end = range.end
                    while (start < end && text[start] == '\n') start++
                    while (end > start && text[end - 1] == '\n') end--
                    if (text.text.substring(start, end).isBlank()) null else ReaderRange(range.slot, start, end)
                }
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
            val mode = format.whiteSpace
            val normalized = when (mode) {
                WhiteSpace.Preserve -> raw
                WhiteSpace.Normal -> whitespace.replace(raw, " ")
                WhiteSpace.PreLine -> preLineWhitespace.replace(raw) {
                    if ('\n' in it.value || '\r' in it.value) "\n" else " "
                }
            }
            val text = when {
                mode == WhiteSpace.PreLine && line.length == 0 -> normalized.trimStart(' ', '\n')
                trimLeading && mode != WhiteSpace.Preserve -> normalized.trimStart(' ')
                else -> normalized
            }
            if (text.isEmpty() || mode != WhiteSpace.Preserve && line.length == 0 && text.isBlank()) continue
            if (format.tag == "tr" && text.isNotBlank()) tables.lastOrNull()?.canPairPhotos = false
            if (line.length == 0) {
                align = format.align
                val item = stack.lastOrNull { it.tag == "li" }
                if (item?.marker != null && text.isNotBlank()) {
                    line.append(requireNotNull(item.marker))
                    item.marker = null
                }
            }
            // A pre-line break can discard a space even across a normal inline override.
            val space = pendingSpace?.takeUnless { text.first() == '\n' || text.first() == '\r' }
            pendingSpace = format.takeIf {
                mode != WhiteSpace.Preserve && text.endsWith(' ') && stack.any { it.whiteSpace == WhiteSpace.PreLine }
            }
            trimLeading = text.endsWith('\n') || text.endsWith('\r') || (mode != WhiteSpace.Preserve && text.endsWith(' '))
            // Only charge trailing pre-line breaks if more text follows in this block.
            val content = when {
                pendingSpace != null -> text.dropLast(1)
                mode == WhiteSpace.PreLine -> text.trimEnd('\n')
                else -> text
            }
            if (content.isNotEmpty()) {
                val breaks = pendingBreaks.sumOf { it.first }
                val length = content.length + breaks + if (space == null) 0 else 1
                characters += length
                lineBreaks += breaks + content.count { it == '\n' || it == '\r' }
                if (lineBreaks > 256 || line.length + length > 8192) return null
                for ((size, owner) in pendingBreaks) appendStyled("\n".repeat(size), owner)
                pendingBreaks.clear()
                if (space != null) appendStyled(" ", space)
                appendStyled(content, format)
            }
            if (mode == WhiteSpace.PreLine && text.endsWith('\n')) {
                pendingBreaks.add((text.length - content.length) to format)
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
                    val section = stack.last().tag
                    val header = section == "thead" || (row.allHeadings && section != "tfoot")
                    target.add(ReaderBlock.Cells(cells, header, footer = section == "tfoot"))
                    count++
                } else tables.last().canPairPhotos = false
            } else if (tag == "table") {
                val table = tables.removeLast()
                table.finish()
                target = table.parent
            }
            continue
        }
        val attrs = attribute.findAll(token).associate { it.groupValues[1] to it.groupValues[2] }
        if (format.tag == "tr" && tag != "td" || tag == "tr" && format.tag != "table" && format.tag != "tbody") {
            tables.lastOrNull()?.canPairPhotos = false
        }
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
                if (tag == "table" || tag == "caption" || tag == "thead" || tag == "tfoot" || tag == "th" ||
                    tag == "td" && cellSpan.containsMatchIn(token)) {
                    tables.lastOrNull()?.canPairPhotos = false
                }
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
                    if (stack.any { it.tag == "a" }) {
                        ambiguousAnchors = true
                        tables.lastOrNull()?.canPairPhotos = false
                    }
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
