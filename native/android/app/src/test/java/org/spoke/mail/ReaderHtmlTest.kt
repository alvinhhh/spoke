package org.spoke.mail

import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextAlign
import org.junit.Assert.*
import org.junit.Test

class ReaderHtmlTest {
    private fun blocks(html: String) = requireNotNull(parseReaderHtml(html, emptySet())).blocks

    private val photos = """<tr><td><a data-spoke-link="0"><img src="spoke-image://local/0" alt="Sage" width="160"></a></td>
        <td><a data-spoke-link="1"><img src="spoke-image://local/1" alt="Brass" width="160"></a></td></tr>"""
    private val captions = """<tr><td align="center"><a data-spoke-link="2"><b>Sage notebook</b></a><br>CA$32.00</td>
        <td><a data-spoke-link="3">Brass pen</a> CA$18.00</td></tr>"""

    @Test fun pairedPhotosKeepTheirOwnCaptionStylesPricesAndLinkSlots() {
        val html = "<table><tr><td><table><tbody>$photos$captions</tbody></table></td></tr></table>"
        val doc = requireNotNull(parseReaderHtml(html, setOf(0, 1)))
        val row = doc.blocks.single() as ReaderBlock.Cells
        assertTrue(row.pairedPhotos)
        assertEquals(setOf(0, 1, 2, 3), doc.slots)
        assertEquals(2, row.columns.size)
        row.columns.forEachIndexed { i, column ->
            val picture = column.first() as ReaderBlock.Picture
            assertEquals(i, picture.index)
            assertEquals(i, picture.slot)
            val label = column[1] as ReaderBlock.Line
            val range = label.ranges.single()
            assertEquals(i + 2, range.slot)
            assertEquals(if (i == 0) "Sage notebook" else "Brass pen", label.text.text.substring(range.start, range.end))
        }
        val name = row.columns.first()[1] as ReaderBlock.Line
        assertEquals(TextAlign.Center, name.align)
        assertEquals(FontWeight.Bold, name.text.spanStyles.single().item.fontWeight)
        assertEquals("CA$32.00", (row.columns.first().last() as ReaderBlock.Line).text.text)
        assertEquals("Brass pen CA$18.00", (row.columns.last().last() as ReaderBlock.Line).text.text)
    }

    @Test fun onlyCompletePhotoAndCaptionTablesArePaired() {
        val total = "<tr><td>Total</td><td>CA$50.00</td></tr>"
        for (rows in listOf(
            "$photos$total", "$photos$captions$total", "$photos</table><table>$captions",
            "$photos<tr><td>&nbsp;</td><td></td></tr>$captions",
            "$photos<tr><td>Sage</td><td>&nbsp;</td></tr>",
            photos.replaceFirst("<td>", """<td rowspan="2">""") + captions,
            photos + captions.replaceFirst("<td ", """<td colspan="2" """),
            photos + captions.replaceFirst("<td ", "<td colspan=2 "),
            photos + captions.replaceFirst("</td>", "</td>extra"),
            "<thead>$photos</thead>$captions", "$photos<tfoot>$captions</tfoot>",
            photos + captions.replaceFirst("<td ", "<th ").replaceFirst("</td>", "</th>"),
            photos.replaceFirst("<td>", "<td>Item") + captions,
            photos + captions.replaceFirst("Sage notebook", "<table><tr><td>Sage notebook</td></tr></table>"),
        )) {
            val doc = requireNotNull(parseReaderHtml("<table>$rows</table>", setOf(0, 1)))
            assertTrue(rows, doc.blocks.size >= 2)
            assertFalse(rows, doc.blocks.filterIsInstance<ReaderBlock.Cells>().any { it.pairedPhotos })
        }
    }

    private fun row(vararg cells: String) = cells.joinToString("", "<tr>", "</tr>") { "<td>$it</td>" }
    private fun photo(index: Int, hints: String = "") = """<img src="spoke-image://local/$index"$hints>"""
    private fun photoRows(rows: String) =
        requireNotNull(parseReaderHtml("<table>$rows</table>", (0..5).toSet())).blocks.map { it as ReaderBlock.Cells }

    @Test fun productFallbackUsesTheDisplayedAltAndKeepsTheTitleAndPicture() {
        val name = "Sage notebook with dotted pages & linen cover"
        val image = photo(0, " alt=\"Sage notebook with dotted pages &amp; linen cover\"")
        val item = """<a data-spoke-link="2"><b>Sage&nbsp;notebook</b> with dotted pages &amp; linen cover</a><br>Qty 2"""
        val doc = requireNotNull(parseReaderHtml("<table>" + row(image, "", item, "CA$32.00") + "</table>", setOf(0)))
        val cells = (doc.blocks.single() as ReaderBlock.Cells).columns
        val picture = cells.first().single() as ReaderBlock.Picture
        assertEquals(setOf(0), doc.ordinals)
        assertEquals(name, picture.alt)
        assertNull(picture.fallbackLabel(picture.alt, blocked = true, failed = false))
        assertNull(picture.fallbackLabel(picture.alt, blocked = false, failed = true))
        for (alt in listOf("Sage notebook", name.lowercase(), "$name (back view)")) {
            assertEquals(alt, picture.fallbackLabel(alt, blocked = true, failed = false))
        }
        val title = cells[1].first() as ReaderBlock.Line
        assertEquals(name.replaceFirst(" ", "\u00a0"), title.text.text)
        assertEquals(2, title.ranges.single().slot)
        assertEquals("Qty 2", (cells[1].last() as ReaderBlock.Line).text.text)
        assertEquals("CA$32.00", cells.last().singleLine()?.text?.text)
    }

    @Test fun galleryFallbackKeepsDistinctCaptionsAndMatchingLinkedPictures() {
        val images = row(photo(0, " alt=\"Sage notebook\""), photo(1, " alt=\"Brass pen, detail\""),
            """<a data-spoke-link="3">${photo(2, " alt=\"Blue ink\"")}</a>""")
        val names = row("Sage notebook", "Brass pen", "Blue ink")
        val band = photoRows(images + names + row("$32", "$18", "$9")).single()
        assertTrue(band.pairedPhotos)
        val pictures = band.columns.map { it.first() as ReaderBlock.Picture }
        assertEquals(listOf(null, "Brass pen, detail", "Blue ink"),
            pictures.map { it.fallbackLabel(it.alt, blocked = true, failed = false) })
        assertEquals(3, pictures.last().slot)
        assertEquals("Blue ink", pictures.last().fallbackLabel("Blue ink", blocked = false, failed = true))
    }

    @Test fun sameCellThumbnailUsesOnlyTheFollowingProductTitle() {
        val rows = photoRows(row(photo(0) + "<b>Brass pen</b>", "$18") +
            row(photo(1, " alt=\"Blue ink refill\"") + "Blue ink", "$9"))
        val first = rows.first().columns.first()
        val picture = first.first() as ReaderBlock.Picture
        assertNull(picture.fallbackLabel("Brass pen", blocked = true, failed = false))
        assertEquals("Brass pen", (first.last() as ReaderBlock.Line).text.text)
        val second = rows.last().columns.first().first() as ReaderBlock.Picture
        assertEquals("Blue ink refill", second.fallbackLabel(second.alt, blocked = true, failed = false))
    }

    @Test fun ambiguousRowsKeepThePictureLabel() {
        val image = photo(0, " alt=\"Sage notebook\"")
        for (html in listOf(row(image, "Sage notebook", "Details"), row(image, "Other<br>Sage notebook", "$32"),
            row(image + photo(1), "Sage notebook", "$32"), row(image, "Sage notebook and pen", "$32"))) {
            val picture = photoRows(html).single().columns.first().first() as ReaderBlock.Picture
            assertEquals(html, picture.alt, picture.fallbackLabel(picture.alt, blocked = true, failed = false))
        }
    }

    @Test fun labelsAndSingleAmountsStayTogetherBelowPhotos() {
        for ((label, value) in listOf(
            "Total (2 items)" to "CA$50.00", "Order 1042" to "CAD 50.00",
            "Total 2" to "CAD 50", "Order 1042" to "50 kr", "Visa 4242" to "US$12",
            "Discount 10%" to "-CA$5.00", "Discount 2" to "($5.00)", "Shipping" to "Free",
            "Item" to "Price", "Order 1042" to "Invoice 4242", "Sage notebook" to "Free",
            "Brass pen" to "Sage notebook", "Sage notebook CA$32.00" to "CA$18.00",
            "PEN 2" to "CA$12.00", "1 CUP" to "CA$4.00", "Order total CA$50.00" to "US$37.00 EUR 34.00",
            "Order total CA$50.00" to "CA$50.00 / (US$37.00)",
        )) {
            val rows = photoRows(photos + row(label, value))
            assertEquals(label, 2, rows.size)
            assertFalse(label, rows.any { it.pairedPhotos })
            assertEquals(listOf(label, value), rows.last().columns.map { it.singleLine()?.text?.text })
        }
        val linked = row("""<a data-spoke-link="2">Visa 4242</a>""", """<a data-spoke-link="3">US$12</a>""")
        assertEquals(2, photoRows(photos + linked).size)
    }

    @Test fun photoCaptionsNeedEvidenceInEveryColumnEvenWhenOnlyOneIncludesAPrice() {
        val images = row(photo(0), photo(1))
        val names = row("Sage notebook CA$32.00", "Brass pen")
        assertEquals(2, photoRows(images + names).size)
        assertTrue(photoRows(photos + names).single().pairedPhotos)
        val matching = row(photo(0, " alt=\"Sage notebook\""), photo(1, " alt=\"brass\""))
        assertTrue(photoRows(matching + names).single().pairedPhotos)
        val linked = row("""<a data-spoke-link="0">Carnet</a>""", """<a data-spoke-link="1">Stylo</a>""")
        assertTrue(photoRows(photos + linked).single().pairedPhotos)
        val linkedPrice = row("""<a data-spoke-link="0">Carnet</a>""", """Total <a data-spoke-link="1">CA$20.00</a>""")
        assertEquals(2, photoRows(photos + linkedPrice).size)
        assertEquals(2, photoRows(images + linked).size)
        assertEquals(2, photoRows(photos + linked.replace("data-spoke-link=\"1\"", "")).size)
        val nested = linked.replace("Stylo", """<a data-spoke-link="2">Stylo</a>""")
        assertEquals(2, photoRows(images + nested).size)
        val priced = row("Carnet<br>CA$32.00", "Stylo 18,00 €")
        assertTrue(photoRows(images + priced).single().pairedPhotos)
    }

    @Test fun orderLinksCannotIdentifyProductsOrSplitTotals() {
        for ((label, value) in listOf(
            "Shipping" to "Free", "Order" to "INV-1042", "Total (2 items)" to "$50.00 USD",
            "Shipping" to "MXN 50.00", "Discount" to "-CA$5.00",
        )) {
            fun links(a: Int, b: Int) = row("""<a data-spoke-link="$a">$label</a>""",
                """<a data-spoke-link="$b">$value</a>""")
            val shared = photos.replace("data-spoke-link=\"1\"", "data-spoke-link=\"0\"")
            for (source in listOf(photos + links(2, 3), shared + links(0, 0), photos + links(1, 0))) {
                assertEquals(source, 2, photoRows(source).size)
            }
        }
    }

    @Test fun pricesCanIncludeACurrencyCodeAndSymbolOrLocalSeparators() {
        val images = row(photo(0), photo(1)) + row("Paper", "Ink")
        for ((a, b) in listOf("$32.00 USD" to "CA$18.00 CAD", "CHF 1’200.00" to "₹1,00,000.00",
            "MXN 50.00" to "50,00 PLN", "-CA$5.00" to "12.50", "12,50" to "240 Kč")) {
            val bands = photoRows(images + row(a, b))
            assertTrue("$a / $b", bands.size == 1 && bands.single().pairedPhotos)
        }
    }

    @Test fun raisedCentsStayInProductCaptionsAndStandalonePrices() {
        val images = row(photo(0), photo(1))
        val price = "$19<sup>99</sup>"
        val captions = photoRows(images + row("Notebook $price", "Pen 4,<sup>50</sup> €")).single()
        assertTrue(captions.pairedPhotos)
        assertEquals(listOf("Notebook $19⁹⁹", "Pen 4,⁵⁰ €"), captions.columns.map {
            (it.last() as ReaderBlock.Line).text.text
        })
        val prices = photoRows(images + row("Notebook", "Pen") + row(price, "$4.50")).single()
        assertTrue(prices.pairedPhotos)
        assertEquals("$19⁹⁹", (prices.columns.first().last() as ReaderBlock.Line).text.text)
    }

    @Test fun bareOrderNumbersWithFootnotesDoNotRearrangeThePhotos() {
        val images = row(photo(0), photo(1))
        for (marker in listOf("<sup>1</sup>", "<sup>12</sup>", " <sup>12</sup>")) {
            assertEquals(2, photoRows(images + row("Order 4821$marker", "Order 4822$marker")).size)
        }
        val priced = row("Paper 4.<sup>99</sup>", "Ink 3,50<sup>1</sup>")
        assertTrue(photoRows(images + priced).single().pairedPhotos)
    }

    @Test fun lastProductCanHaveEmptyColumnsButNotAnUnmatchedPrice() {
        val full = row(photo(0), photo(1), photo(2), photo(3)) + row("$5", "$6", "$7", "$8")
        val more = row(photo(4), "", "", "") + row("Refill", "", "", "")
        val bands = photoRows(full + more + row("$9", "", "", ""))
        assertEquals(listOf(4, 1), bands.map { it.columns.size })
        assertEquals(4, (bands.last().columns.single().first() as ReaderBlock.Picture).index)
        assertFalse(photoRows(full + more + row("$9", "", "", "$10")).any { it.pairedPhotos })
    }

    @Test fun repeatedPhotoBandsKeepNamesAndPricesAcrossAlignedGutters() {
        val first = row(photo(0), "&nbsp;", photo(1)) + row("Carnet", "", "Stylo") +
            row("<b>CAD 32</b>", "", "18&nbsp;kr")
        val second = row(photo(2), "", photo(3)) + row("CA$15.00", "&#160;", "12.50")
        val bands = photoRows(first + second)
        assertEquals(2, bands.size)
        assertTrue(bands.all { it.pairedPhotos && it.columns.size == 2 })
        val products = bands.flatMap { it.columns }
        assertEquals(listOf(0, 1, 2, 3), products.map { (it.first() as ReaderBlock.Picture).index })
        assertEquals(listOf(listOf("Carnet", "CAD 32"), listOf("Stylo", "18\u00a0kr"),
            listOf("CA$15.00"), listOf("12.50")), products.map { cell ->
            cell.drop(1).map { (it as ReaderBlock.Line).text.text }
        })
        assertEquals(FontWeight.Bold, (products.first().last() as ReaderBlock.Line).text.spanStyles.single().item.fontWeight)
        for (invalid in listOf(first + second.replace("12.50", "Free"), first.replace("18&nbsp;kr", ""),
            first.replace("Carnet</td><td></td>", "Carnet</td>"), first.replace("&nbsp;</td>", "Qty</td>"),
            first.replace("CAD 32", "Total"), first + row(photo(2), "", photo(3)))) {
            assertFalse(invalid, photoRows(invalid).any { it.pairedPhotos })
        }
    }

    @Test fun threePhotoColumnsKeepTheirOwnStandaloneAmounts() {
        val images = row(photo(0), photo(1), photo(2))
        val prices = listOf("CA$32.00", "18 kr", "CAD 50")
        val band = photoRows(images + row(*prices.toTypedArray())).single()
        assertTrue(band.pairedPhotos)
        assertNull(band.compactFields())
        assertEquals(prices, band.columns.map { (it.last() as ReaderBlock.Line).text.text })
        assertEquals(2, photoRows(images + row("CA$32.00", "Total", "CAD 50")).size)
    }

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

    @Test fun raisedCentsKeepReceiptColumnsAndCompactTotals() {
        val price = "$19<sup>99</sup>"
        val rows = blocks("<table>" + row("Item", "Qty", "Amount") + row("Notebook", "1", price) +
            row("", "Total", price) + "</table>").map { it as ReaderBlock.Cells }
        assertTrue(rows.first().header)
        assertEquals("$19⁹⁹", rows[1].columns.last().singleLine()?.text?.text)
        assertEquals(setOf(0, 1, 2), receiptColumns(rows, 320, 8, 112) { it.length * 8 }.keys)
        assertEquals(listOf("Qty\u00a01", "Amount\u00a0$19⁹⁹"), rows[1].compactFields()?.map { it.text })
        val (label, value) = requireNotNull(rows.last().billLine(compact = true))
        assertEquals("Total" to "$19⁹⁹", label.text.text to value.text.text)
    }

    @Test fun aRaisedFootnoteKeepsTheTotalPaired() {
        for ((source, printed) in listOf(
            "$19.99<sup>1</sup>" to "$19.99¹", "$20<sup>1</sup>" to "$20¹",
            "20<sup>1</sup> €" to "20¹ €", "¥1200<sup>2</sup>" to "¥1200²",
            "$19<sup>99<sup>1</sup></sup>" to "$19⁹⁹¹", "$19 <sup>99</sup>" to "$19 ⁹⁹",
        )) {
            val rows = blocks("<table>" + row("Item", "Qty", "Price") + row("Tea", "1", source) +
                row("", "Total", source) + "</table>").map { it as ReaderBlock.Cells }
            assertEquals(printed, rows[1].columns.last().singleLine()?.text?.text)
            val (label, value) = requireNotNull(rows.last().billLine(compact = true)) { source }
            assertEquals("Total" to printed, label.text.text to value.text.text)
        }
    }

    @Test fun printedCentsUseTheSurroundingSizeEvenWhenTheSenderShrinksThem() {
        val price = """<span style="font-size:24px">$19<sup style="font-size:14px"><b style="font-size:12px">99</b></sup></span>"""
        val text = requireNotNull(blocks(price).singleLine()).text
        assertEquals("$19⁹⁹", text.text)
        assertEquals(listOf(1.5f, 1.5f), text.spanStyles.map { it.item.fontSize.value })
    }

    @Test fun mixedSuperscriptsBoundStyleWorkWithoutLosingText() {
        val line = requireNotNull(blocks("<sup>" + "1a".repeat(4000) + "</sup>").singleLine())
        assertEquals("¹a".repeat(4000), line.text.text)
        assertTrue(line.text.spanStyles.size < 600)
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

    @Test fun paddedRefundSummariesKeepOriginalLinesWhenColumnsDoNotFit() {
        val rows = blocks("""<table><tr><th>Item</th><th>Quantity</th><th>Refund</th></tr>
            <tr><td>Notebook</td><td>2</td><td>$60</td></tr>
            <tr><td>&nbsp;</td><td><a data-spoke-link="3">Tax</a></td><td>$4</td></tr>
            <tr><td></td><td><b>Total</b></td><td><b>$64</b></td></tr>
            <tfoot><tr><th colspan="2">Shipping</th><td>Free</td></tr></tfoot></table>""")
            .map { it as ReaderBlock.Cells }
        assertTrue(receiptColumns(rows, 200, 8, 112) { it.length * 8 }.isEmpty())
        assertEquals(setOf(0, 1, 2, 3), receiptColumns(rows, 400, 8, 112) { it.length * 8 }.keys)
        assertEquals(listOf("Quantity\u00a02", "Refund\u00a0$60"), rows[1].compactFields()?.map { it.text })
        for (row in rows.slice(2..3)) {
            assertNull(row.compactFields())
            assertNull(row.billLine(compact = false))
            val (label, value) = requireNotNull(row.billLine(compact = true))
            assertSame(row.columns[1].singleLine(), label)
            assertSame(row.columns[2].singleLine(), value)
        }
        val tax = requireNotNull(rows[2].billLine(compact = true))
        assertEquals("Tax" to "$4", tax.first.text.text to tax.second.text.text)
        assertEquals(3, tax.first.ranges.single().slot)
        val total = requireNotNull(rows[3].billLine(compact = true))
        assertEquals("Total" to "$64", total.first.text.text to total.second.text.text)
        assertEquals(FontWeight.Bold, total.first.text.spanStyles.single().item.fontWeight)
        assertEquals(FontWeight.Bold, total.second.text.spanStyles.single().item.fontWeight)
        for (compact in listOf(true, false)) {
            val footer = requireNotNull(rows.last().billLine(compact))
            assertEquals("Shipping" to "Free", footer.first.text.text to footer.second.text.text)
        }
    }

    @Test fun compactFooterUsesItsOwnLabelAndKeepsWideColumns() {
        val rows = blocks("""<table><tr><th>Item</th><th>Qty</th><th></th><th>Price</th><th>Total</th></tr>
            ${row("Tea", "2", "", "4,50 €", "9,00 €")}
            <tfoot>
            <tr><td></td><th>Livraison</th><td>&nbsp;</td><td></td><td>Free</td></tr>
            ${row("Total TTC", "", "", "", "9,00 €")}
            <tr><th></th><th></th><th></th><th>Remise</th><th>−1,00 €</th></tr>
            </tfoot></table>""").map { it as ReaderBlock.Cells }
        assertTrue(receiptColumns(rows, 200, 8, 112) { it.length * 8 }.isEmpty())
        val widths = receiptColumns(rows, 400, 8, 112) { it.length * 8 }
        assertEquals(rows.indices.toSet(), widths.keys)
        assertEquals(72, widths.getValue(1)[1])
        for ((index, column) in listOf(2 to 1, 3 to 0, 4 to 2)) {
            val row = rows[index]
            assertEquals(4, row.columns.size)
            assertNull(row.compactFields())
            assertNull(row.billLine(compact = false))
            val (label, value) = requireNotNull(row.billLine(compact = true))
            assertSame(row.columns[column].singleLine(), label)
            assertSame(row.columns.last().singleLine(), value)
        }
        assertEquals(FontWeight.Bold, rows[2].columns[1].singleLine()?.text?.spanStyles?.single()?.item?.fontWeight)
    }

    @Test fun footerRequiresOnlyOneShortLabelAndOnePrice() {
        val rows = blocks("""<table><tr><th>Item</th><th>Qty</th><th>Price</th><th>Total</th></tr>
            ${row("Tea", "2", "$4", "$8")}
            <tfoot>
            ${row("", "Livraison", "$3", "")}
            ${row("", "Livraison", "$3", "$11")}
            ${row("", "2", "", "$8")}
            ${row("", "Order 123", "", "$8")}
            ${row("", "Total", "", "Pending")}
            ${row("", "Tax", "", "123")}
            ${row("", "Tax<br>Local", "", "$1")}
            ${row("", "Estimated delivery after the holiday", "", "$3")}
            </tfoot></table>""").map { it as ReaderBlock.Cells }
        val (label, value) = requireNotNull(rows[2].billLine(compact = true))
        assertEquals("Livraison" to "$3", label.text.text to value.text.text)
        for (row in rows.drop(3)) assertNull(row.billLine(compact = true))
    }

    @Test fun sparseStatementTotalsAndNumericReferencesKeepDebitAndCredit() {
        val rows = blocks("""<table><tr><th>Date</th><th>Ref</th><th>Debit</th><th>Credit</th></tr>
            <tr><td>Jan 4</td><td>1042</td><td>$8</td><td></td></tr>
            <tr><td>Jan 5</td><td>1043</td><td></td><td>$4</td></tr>
            <tr><td></td><td>Tax</td><td></td><td>$2</td></tr>
            <tfoot><tr><td>Total</td><td></td><td>$8</td><td></td></tr>
            <tr><td>Total</td><td></td><td></td><td>$6</td></tr></tfoot></table>""")
            .map { it as ReaderBlock.Cells }
        assertEquals(listOf("Ref\u00a0Tax", "Credit\u00a0$2"), rows[3].compactFields()?.map { it.text })
        assertEquals("Debit\u00a0$8", rows[4].compactFields()?.single()?.text)
        assertEquals("Credit\u00a0$6", rows[5].compactFields()?.single()?.text)
    }

    @Test fun fractionalHoursAndTaxPercentagesKeepTheirValue() {
        val rows = blocks("""<table><tr><th>Service</th><th>Hours</th><th>Amount</th></tr>
            <tr><td>Design</td><td>1,5</td><td>$150</td></tr>
            <tr><td></td><td>Subtotal</td><td>$150</td></tr>
            <tfoot><tr><td></td><td>VAT 20%</td><td>$30</td></tr>
            <tr><td>Total</td><td></td><td>$180</td></tr></tfoot></table>""")
            .map { it as ReaderBlock.Cells }
        assertEquals(listOf("Subtotal", "VAT 20%", "Total"), rows.drop(2).map {
            it.billLine(compact = true)?.first?.text?.text
        })
    }

    @Test fun separateDebitAndCreditEntriesKeepTheirColumnLabels() {
        val rows = blocks("""<table><tr><th>Entry</th><th>Debit</th><th>Credit</th></tr>
            ${row("Tea", "$8", "")}
            ${row("Return", "", "$4")}
            ${row("", "Tax", "$1")}</table>""").map { it as ReaderBlock.Cells }
        assertEquals("Debit\u00a0$8", rows[1].compactFields()?.single()?.text)
        assertEquals("Credit\u00a0$4", rows[2].compactFields()?.single()?.text)
        assertNull(rows[3].billLine(compact = true))
        assertEquals(listOf("Debit\u00a0Tax", "Credit\u00a0$1"), rows[3].compactFields()?.map { it.text })
    }

    @Test fun paddedShippingKeepsBlankRecordsAndRepeatedHeadingsSeparate() {
        val rows = blocks("""<table><tr><th>Item</th><th>Qty</th><th>Price</th><th>Total</th></tr>
            ${row("Journal", "2", "$12", "$24")}
            ${row("", "1", "", "$12")}
            ${row("", "", "Pending", "$5")}
            ${row("", "", "Shipping", "Free")}
            <tr><th>Order</th><th>Region</th><th>Category</th><th>Amount</th></tr>
            ${row("A", "West", "Supplies", "$24")}
            ${row("", "", "Tax", "$2")}</table>""").map { it as ReaderBlock.Cells }
        assertEquals(listOf("Qty\u00a01", "Total\u00a0$12"), rows[2].compactFields()?.map { it.text })
        assertEquals(listOf("Price\u00a0Pending", "Total\u00a0$5"), rows[3].compactFields()?.map { it.text })
        val shipping = requireNotNull(rows[4].billLine(compact = true))
        assertEquals("Shipping" to "Free", shipping.first.text.text to shipping.second.text.text)
        assertNull(rows.last().billLine(compact = true))
        assertEquals(listOf("Category\u00a0Tax", "Amount\u00a0$2"), rows.last().compactFields()?.map { it.text })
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

    @Test fun scriptDigitsSurviveCopyingAndNestedLinkStyles() {
        val html = """<p>📦 12 <a data-spoke-link="3">$19<sup><strong>9&#57;</strong></sup></a> 34 H<sub>2</sub>O <a data-spoke-link="7">56</a></p>"""
        val doc = requireNotNull(parseReaderHtml(html, emptySet()))
        val line = requireNotNull(doc.blocks.singleLine())
        assertEquals("📦 12 $19⁹⁹ 34 H₂O 56", line.text.text)
        assertEquals(setOf(3, 7), doc.slots)
        assertEquals(listOf(3 to "$19⁹⁹", 7 to "56"), line.ranges.map {
            it.slot to line.text.text.substring(it.start, it.end)
        })
        val bold = line.text.spanStyles.single { it.item.fontWeight == FontWeight.Bold }
        assertEquals("⁹⁹", line.text.text.substring(bold.start, bold.end))
        assertNull(bold.item.baselineShift)
    }

    @Test fun scriptsShiftOnlyTextWithoutUnicodeDigitReplacements() {
        val line = requireNotNull(blocks("<sup>0123456789th</sup> 42 <sub>i0123456789</sub>").singleLine())
        assertEquals("⁰¹²³⁴⁵⁶⁷⁸⁹th 42 i₀₁₂₃₄₅₆₇₈₉", line.text.text)
        assertEquals(listOf("th" to BaselineShift.Superscript, "i" to BaselineShift.Subscript),
            line.text.spanStyles.mapNotNull { span ->
                span.item.baselineShift?.let { line.text.text.substring(span.start, span.end) to it }
            })
    }

    @Test fun preLineKeepsBreaksAndLinkOffsetsAcrossInlineStyles() {
        val html = "<p style=\"white-space:pre-line\">📦  \t<a data-spoke-link=\"7\">" +
            "Track \t<b>  order \t</b>\r\n  <span>Gate&nbsp;B</span>&#10;&#10;Desk\t 4</a> today</p>"
        val doc = requireNotNull(parseReaderHtml(html, emptySet()))
        val line = requireNotNull(doc.blocks.singleLine())
        val label = "Track order\nGate\u00a0B\n\nDesk 4"
        assertEquals("📦 $label today", line.text.text)
        assertEquals(setOf(7), doc.slots)
        val range = line.ranges.single()
        assertEquals(7, range.slot)
        assertEquals(label, line.text.text.substring(range.start, range.end))
    }

    @Test fun normalResetsNestedWhiteSpaceAndClosingSpansRestoreTheParent() {
        val html = "<p style=\"white-space:pre-wrap\">Route  A\n" +
            "<span style=\"white-space:normal\">  Stop\t 1\n<b>North   gate</b></span>" +
            "\n  Stop\t2</p><p>Next\n  day</p>" +
            "<pre>Bay  3<span style=\"white-space:pre-line\">\n  Dock   A</span>\n  Exit</pre>" +
            "<p style=\"white-space:pre\">A\t  B\n  C</p>"
        val lines = blocks(html).map { (it as ReaderBlock.Line).text.text }
        assertEquals(listOf("Route  A\nStop 1 North gate\n  Stop\t2", "Next day",
            "Bay  3\nDock A\n  Exit", "A\t  B\n  C"), lines)
    }

    @Test fun preLineReceiptKeepsMultilineLabelsAndLinksInsideTheirCells() {
        val html = "<table style=\"white-space:pre-line\">\n<tr><th>Item</th><th>Pack\n  size</th><th>Price</th></tr>\n" +
            "<tr><td>Tea \t<a data-spoke-link=\"2\">Mint\n  <b>Loose  leaf</b></a></td>\n" +
            "<td style=\"white-space:normal\">2\n  oz</td><td>USD\n  5.00</td></tr>\n</table>"
        val rows = blocks(html).map { it as ReaderBlock.Cells }
        assertEquals(2, rows.size)
        assertEquals(listOf("Item", "Pack\nsize", "Price"), rows.last().labels)
        val cells = rows.last().columns.map { requireNotNull(it.singleLine()) }
        assertEquals(listOf("Tea Mint\nLoose leaf", "2 oz", "USD\n5.00"), cells.map { it.text.text })
        val range = cells.first().ranges.single()
        assertEquals(2, range.slot)
        assertEquals("Mint\nLoose leaf", cells.first().text.text.substring(range.start, range.end))
        assertTrue(cells.drop(1).all { it.ranges.isEmpty() })
    }

    @Test fun preLineCellIndentationDoesNotConsumeBreaks() {
        val cell = "\n    Tea\n    "
        val html = "<table style=\"white-space:pre-line\">" + row(cell, cell, cell, cell).repeat(33) + "</table>"
        val rows = blocks(html).map { it as ReaderBlock.Cells }
        assertEquals(33, rows.size)
        rows.forEach { row -> assertEquals(List(4) { "Tea" }, row.columns.map { it.singleLine()?.text?.text }) }
    }

    @Test fun preLineListIndentationKeepsMarkersWithStyledAndPlainText() {
        val html = "<ol style=\"white-space:pre-line\"><li>\n<b>Tea</b></li>" +
            "<li>\n    Milk\n    </li><li>&nbsp;<b>Water</b><br>Cold</li></ol>"
        val lines = blocks(html).map { it as ReaderBlock.Line }
        assertEquals(listOf("1. Tea", "2. Milk", "3. Water", "Cold"), lines.map { it.text.text })
        assertEquals(3, lines.first().text.spanStyles.single().start)
    }

    @Test fun preLineWrappedFooterKeepsTheAmountWithItsLabelAtBothWidths() {
        val rows = blocks("""<table style="white-space:pre-line"><thead><tr>
            <th>Item</th><th>Qty</th><th>Price</th><th>Total</th></tr></thead>
            <tr><td>Tea</td><td>2</td><td>$4</td><td>$8</td></tr>
            <tfoot><tr><td></td><td></td><td><b>Grand
                total</b></td><td>$9</td></tr></tfoot></table>""")
            .map { it as ReaderBlock.Cells }
        val footer = rows.last()
        val (label, amount) = requireNotNull(footer.billLine(compact = true))
        assertEquals("Grand\ntotal" to "$9", label.text.text to amount.text.text)
        assertEquals(FontWeight.Bold, label.text.spanStyles.single().item.fontWeight)
        val sizes = receiptColumns(rows, 400, 8, 112) { value -> value.text.lines().maxOf { it.length } * 8 }
        assertEquals(listOf(3, 5, 5).map { it * 8 }, sizes.getValue(0).drop(1))
        assertEquals(sizes[0], sizes[2])
        assertTrue(receiptColumns(rows, 200, 8, 112) { it.length * 8 }.isEmpty())
    }

    @Test fun preLineLinkEdgesExcludeBreaksButKeepInternalBlankLines() {
        val html = "<p style=\"white-space:pre-line\">📦<a data-spoke-link=\"4\">\n  Track" +
            "<b>\r\n</b>\n order\n</a>  Today</p>"
        val line = requireNotNull(blocks(html).singleLine())
        assertEquals("📦\nTrack\n\norder\nToday", line.text.text)
        val range = line.ranges.single()
        assertEquals(4, range.slot)
        assertEquals("Track\n\norder", line.text.text.substring(range.start, range.end))
    }

    @Test fun preLineTrimsAroundNormalOverridesAndPreservesExplicitBreaks() {
        val html = "<p style=\"white-space:pre-line\">\n Tea <span style=\"white-space:normal\">" +
            "  and\n  milk </span>\n  Toast\n<i>\n</i></p>" +
            "<pre>\n  Tea\n</pre><p style=\"white-space:pre-wrap\">\n  Milk\n</p>"
        assertEquals(listOf("Tea and milk\nToast", "\n  Tea\n", "\n  Milk\n"),
            blocks(html).map { (it as ReaderBlock.Line).text.text })
    }

    @Test fun preLineBreaksShareTheDocumentLimitWithPreformattedText() {
        fun message(breaks: Int) = "<pre>Order\nSummary</pre><p style=\"white-space:pre-line\">" +
            "Item\n".repeat(breaks) + "Total</p>"
        assertEquals(2, blocks(message(255)).size)
        assertNull(parseReaderHtml(message(256), emptySet()))
    }

    @Test fun preLineDeferredBreaksCountOnlyBetweenInlineRuns() {
        fun message(size: Int, breaks: Int) = "<p style=\"white-space:pre-line\">" +
            "A".repeat(size) + "<i>" + "\n".repeat(breaks) + "</i><b>B</b>\n</p>"
        assertEquals(8192, blocks(message(7935, 256)).singleLine()?.text?.length)
        assertNull(parseReaderHtml(message(7936, 256), emptySet()))
        assertNull(parseReaderHtml(message(1, 257), emptySet()))
    }

    @Test fun preLineCountsCollapsedSpacesAcrossSpansTowardLineLength() {
        fun reference(size: Int) = "<p style=\"white-space:pre-line\">" +
            "A".repeat(size) + " \t<span>  B</span></p>"
        assertEquals(8192, blocks(reference(8190)).singleLine()?.text?.length)
        assertNull(parseReaderHtml(reference(8191), emptySet()))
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
