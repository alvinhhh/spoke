package org.spoke.mail

import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import org.junit.Assert.*
import org.junit.Test

class ReaderHtmlTest {
    private fun blocks(html: String) = requireNotNull(parseReaderHtml(html, emptySet())).blocks

    @Test fun conventionalColumnsUseTheWidestAmountAndKeepBlankQuantitiesInPlace() {
        val rows = blocks("""<table><tr><th>Item</th><th>Qty</th><th>Price</th><th>Total</th></tr>
            <tr><td>Linen journal with dot grid paper</td><td>2</td><td>$16.00</td><td>$32.00</td></tr>
            <tr><td>Shipping</td><td></td><td></td><td>$105.00</td></tr>
            <tr><td colspan="3">Total</td><td>$137.00</td></tr></table>""")
        val widths = receiptColumns(rows, 312, 8, 112) { it.length * 8 }
        assertEquals(setOf(0, 1, 2), widths.keys)
        assertEquals(listOf(160, 24, 48, 56), widths[0])
        assertEquals(widths[0], widths[2])
        assertTrue(receiptColumns(rows, 312, 8, 112) { it.length * 12 }.isEmpty())
        assertEquals(listOf("Total\u00a0$105.00"),
            (rows[2] as ReaderBlock.Cells).compactFields()?.map { it.text })
    }

    @Test fun compactReceiptKeepsLabelsAcrossEmptyAmountsAndRemovesOnlyGutters() {
        for (heading in listOf("th", "td")) {
            val cells = listOf("Item", "Qty", "&nbsp;", "Price", "Total").joinToString("") { "<$heading>$it</$heading>" }
            val html = """<table><tr>$cells</tr>
                <tr><td>Tea</td><td>2</td><td></td><td>4.50</td><td>9.00</td></tr>
                <tr><td>Shipping</td><td></td><td>&nbsp;</td><td>&#160;</td><td><b>1.25</b></td></tr>
                <tr><th colspan="4">Total</th><td>10.25</td></tr></table>"""
            val rows = blocks(html).map { it as ReaderBlock.Cells }
            assertTrue(rows.first().header)
            assertEquals(listOf("Item", "Qty", "Price", "Total"), rows[1].labels)
            assertEquals(listOf("Qty\u00a02", "Price\u00a04.50", "Total\u00a09.00"), rows[1].compactFields()?.map { it.text })
            assertEquals(listOf(false, true, true, false), rows[2].columns.map { it.isEmpty() })
            val amount = requireNotNull(rows[2].compactFields()).single()
            assertEquals("Total\u00a01.25", amount.text)
            assertEquals(FontWeight.Bold, amount.spanStyles.last().item.fontWeight)
            assertEquals(listOf("Total", "10.25"), rows.last().columns.map { it.singleLine()?.text?.text })
        }
    }

    @Test fun nestedLayoutGuttersDoNotShrinkOrRelabelTheInnerTable() {
        val html = """<table style="text-align:center;"><tr><td>&nbsp;</td><td>
            <table><tr><td>Book</td><td>1</td><td>39.00</td></tr>
            <tr><td>Credit</td><td></td><td>-3.00</td></tr></table>
            </td><td><p>&#xa0;</p></td></tr></table>"""
        val rows = blocks(html).map { it as ReaderBlock.Cells }
        assertEquals(2, rows.size)
        assertEquals(TextAlign.Unspecified, rows[0].columns.first().singleLine()?.align)
        assertEquals(listOf("1", "39.00"), rows[0].compactFields()?.map { it.text })
        assertTrue(rows[1].columns[1].isEmpty())
        assertEquals("-3.00", rows[1].compactFields()?.single()?.text)
    }

    @Test fun styleChangesStayLocalAndInlineAlignmentDoesNotMoveTheParagraph() {
        val html = """<p align="right"><span style="text-align:center;font-weight:700">Tea</span>
            <i>hot</i></p><p><b><span style="font-weight:normal">Today</span></b></p>
            <dl><dt>Code</dt><dd><kbd>Q</kbd> <samp>009</samp></dd></dl>"""
        val lines = blocks(html).map { it as ReaderBlock.Line }
        assertEquals(TextAlign.End, lines.first().align)
        assertEquals(FontWeight.Bold, lines.first().text.spanStyles.first().item.fontWeight)
        assertNull(lines.first().text.spanStyles.last().item.fontWeight)
        assertEquals(FontStyle.Italic, lines.first().text.spanStyles.last().item.fontStyle)
        assertEquals(TextAlign.Unspecified, lines[1].align)
        assertEquals(FontWeight.Normal, lines[1].text.spanStyles.single().item.fontWeight)
        assertEquals(FontWeight.Bold, lines[2].text.spanStyles.single().item.fontWeight)
        assertEquals("Q 009", lines[3].text.text)
        assertEquals(2, lines[3].text.spanStyles.count { it.item.fontFamily == FontFamily.Monospace })
    }

    @Test fun listMarkersBelongToTheFirstParagraphAndStayOutsideLinks() {
        val html = """<ol><li><p><a data-spoke-link="3">Tea</a></p><p>Hot</p>
            <ul><li><p>Mint</p></li></ul></li><li>Milk</li></ol><ol><li>New</li></ol>"""
        val lines = blocks(html).map { it as ReaderBlock.Line }
        assertEquals(listOf("1. Tea", "Hot", "• Mint", "2. Milk", "1. New"), lines.map { it.text.text })
        val range = lines.first().ranges.single()
        assertEquals("Tea", lines.first().text.text.substring(range.start, range.end))
    }

    @Test fun ninetyItemsAndTotalsFitButUnboundedTablesFallBack() {
        fun receipt(count: Int) = "<table><tr><th>Item</th><th>Qty</th><th>Price</th><th>Total</th></tr>" +
            "<tr><td>Mint tea<br>Loose leaf</td><td>2</td><td>3.00</td><td>6.00</td></tr>".repeat(count) +
            "<tr><th>Total</th><td>540.00</td></tr></table>"
        val rows = blocks(receipt(90))
        assertEquals(92, rows.size)
        val first = rows[1] as ReaderBlock.Cells
        assertEquals(2, first.columns.first().size)
        assertEquals(3, first.compactFields()?.size)
        assertEquals("540.00", (rows.last() as ReaderBlock.Cells).columns.last().singleLine()?.text?.text)
        assertNull(parseReaderHtml(receipt(160), emptySet()))
    }

    @Test fun canonicalSlotsSurviveNestedFormattingLineBreaksPicturesAndCells() {
        val html = """<table><tr><td>📦 <a data-spoke-link="31"><b>View</b> &amp; print<br>Invoice</a>.</td>""" +
            """<td><a data-spoke-link="0"><span><img src="spoke-image://local/4"></span></a></td></tr></table>"""
        val doc = requireNotNull(parseReaderHtml(html, setOf(4)))
        assertEquals(setOf(31, 0), doc.slots)
        val columns = (doc.blocks.single() as ReaderBlock.Cells).columns
        val labels = columns.first().map { block ->
            val line = block as ReaderBlock.Line
            val range = line.ranges.single()
            assertEquals(31, range.slot)
            assertTrue(line.text.getLinkAnnotations(0, line.text.length).isEmpty())
            line.text.text.substring(range.start, range.end)
        }
        assertEquals(listOf("View & print", "Invoice"), labels)
        val picture = columns.last().single() as ReaderBlock.Picture
        assertEquals(0, picture.slot)
        assertNull(picture.review)
    }

    @Test fun malformedAndUntrustedAnchorAttributesLeaveTheReceiptReadable() {
        for (attribute in listOf("href=\"https://example.com\"", "data-spoke-link=\"0\" href=\"https://example.com\"",
            "data-spoke-link=\"0\" data-spoke-link=\"1\"", "style=\"data-spoke-link=0\"") +
            listOf("", "-1", "+1", "00", "01", "32", "100", "1.0", " 1", "&#49;", "١").map { "data-spoke-link=\"$it\"" }) {
            val html = """<a $attribute><b>Order</b><img src="spoke-image://local/0"></a>"""
            val doc = requireNotNull(parseReaderHtml(html, setOf(0)))
            assertTrue(attribute, doc.slots.isEmpty())
            assertEquals("Order", (doc.blocks.first() as ReaderBlock.Line).text.text)
            assertNull((doc.blocks.last() as ReaderBlock.Picture).slot)
        }
        val nested = """<a data-spoke-link="0">Order <a data-spoke-link="1">details</a></a>"""
        assertTrue(requireNotNull(parseReaderHtml(nested, emptySet())).slots.isEmpty())
        val blank = """Order<a data-spoke-link="7"> &nbsp; </a>details"""
        assertTrue(requireNotNull(parseReaderHtml(blank, emptySet())).slots.isEmpty())
    }

    @Test fun nestedReceiptPreservesRowsHeadingsAndEscapedText() {
        val html = """
            <table><tbody><tr><td>
            <h2>Store &amp; Co.</h2>
            <table><tr><td>Tea <b>&#x1f375;</b></td><td style="text-align: right; font-weight:700">2.45</td></tr>
            <tr><th>Total</th><td>2.45</td></tr></table>
            </td></tr></tbody></table>
        """.trimIndent()
        val blocks = requireNotNull(parseReaderHtml(html, emptySet())).blocks
        assertEquals(3, blocks.size)
        val title = (blocks.first() as ReaderBlock.Line).text
        assertEquals("Store & Co.", title.text)
        assertEquals(FontWeight.Bold, title.spanStyles.single().item.fontWeight)
        val item = (blocks[1] as ReaderBlock.Cells).columns
        assertEquals("Tea 🍵", (item.first().single() as ReaderBlock.Line).text.text)
        val price = item.last().single() as ReaderBlock.Line
        assertEquals(TextAlign.End, price.align)
        assertEquals(FontWeight.Bold, price.text.spanStyles.single().item.fontWeight)
        assertEquals("Total", ((blocks.last() as ReaderBlock.Cells).columns.first().single() as ReaderBlock.Line).text.text)
    }

    @Test fun onlyManifestOrdinalsBecomePicturesAndTextNeverBecomesALink() {
        val picture = """<img src="spoke-image://local/3" alt="tea" width="64">"""
        val doc = requireNotNull(parseReaderHtml("""<div style="text-align:center">$picture</div>
            <p>https://example.org/ &lt;img&gt;</p>""", setOf(0, 3)))
        assertEquals(setOf(3), doc.ordinals)
        val image = doc.blocks.first() as ReaderBlock.Picture
        assertEquals(3, image.index)
        assertEquals(64, image.width)
        assertEquals(TextAlign.Center, image.align)
        val text = (doc.blocks.last() as ReaderBlock.Line).text
        assertEquals("https://example.org/ <img>", text.text)
        assertTrue(text.getLinkAnnotations(0, text.length).isEmpty())
        assertNull(parseReaderHtml(picture, setOf(0)))
        assertNull(parseReaderHtml(picture + picture, setOf(3)))
        for (url in listOf("https://example.org", "file:///x", "data:image/png,x", "spoke-image://local/3?x",
            "spoke-image://local/03", "spoke-image://local/-1", "spoke-image://other/3")) {
            assertNull(parseReaderHtml(picture.replace("spoke-image://local/3", url), setOf(3)))
        }
    }

    @Test fun unsupportedUnbalancedOrExcessiveLayoutsFallBackToText() {
        for (html in listOf("", "   ", "<b>Open", "<td>Detached</td>", "<script>test</script>",
            "<iframe>test</iframe>", "<div>".repeat(60) + "x" + "</div>".repeat(60),
            "<p>line</p>".repeat(400), "🐋".repeat(131073))) {
            assertNull(parseReaderHtml(html, emptySet()))
        }
    }
}
