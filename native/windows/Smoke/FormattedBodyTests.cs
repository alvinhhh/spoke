using Spoke.Desktop;
using static Spoke.Desktop.FormattedBody;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class FormattedBodyTests
{
    internal static readonly (string Name, Func<Task> Run)[] All =
    [
        ("native receipt layout, emphasis and image slots", Receipt),
        ("centered receipt tables keep names and amounts aligned", ReceiptAlignment),
        ("receipt gutters, amounts and blank lines", Spacing),
        ("selectable superscripts, subscripts and raised cents", ScriptDigits),
        ("receipt addresses and pickup codes inherit whitespace", ReceiptWhitespace),
        ("receipt photo breaks and linked slices", PhotoBreaks),
        ("narrow receipts keep headings, actions and totals in order", ReceiptFields),
        ("statement columns and ambiguous receipt layouts", ReceiptBoundaries),
        ("photo rows keep captions, prices and links together", PhotoCaptions),
        ("blocked thumbnails only repeat a title if linked", OfflineCaptions),
        ("complete photo bands use their own names and prices", PhotoBands),
        ("ambiguous receipt rows keep their original order", PhotoBoundaries),
        ("long wrapped receipts and layout limits", LongReceipt),
        ("formatted receipt links review text and pictures", Review),
        ("formatted receipt links reject ambiguous slots and addresses", InertLinks),
        ("formatted receipt links require the displayed revision", CurrentLinks),
        ("unreadable or unsafe fragments keep the text", Invalid),
        ("formatted reader legacy open and reload", Legacy),
        ("receipt keeps its layout while missing links refresh", MissingLinks),
        ("version 1 receipts refresh only on click without a refresh hint", () => ManualLayout(1)),
        ("version 2 receipts refresh only on click without a refresh hint", () => ManualLayout(2)),
        ("version 3 receipts refresh only on click without a refresh hint", () => ManualLayout(3)),
        ("receipt redrawn while waiting for sync", QueuedFormatting),
        ("receipt interrupted before the cache write", InterruptedFormatting),
        ("receipt waits for a healthy mailbox read after offline", () => RecoverFormatting("offline", "rateLimited")),
        ("receipt waits for a healthy mailbox read after rateLimited", () => RecoverFormatting("rateLimited", "offline")),
        ("receipt recovery stays with the opened copy", RecoveryScope),
        ("an earlier check or a deferred Gmail page cannot recover the reader", ReaderCheckOrder),
        ("receipt changed flags while waiting for sync", ChangedFormatting),
        ("completed receipt survives a canceled panel", CompletedFormatting),
        ("refreshed receipt images stay with the opened version", HydratedImages),
        ("saved receipt formatting failures need a manual retry", RefreshIssues),
        ("formatting rules use only eligible senders", Sender)
    ];

    private static Message Letter(object? html, bool legacy = false, object? formattedLinks = null, object? webLinks = null,
        string body = "Text receipt", string? htmlRefreshIssue = null, string? formatSender = null, bool canRequestHtml = false,
        object? htmlVersion = null) =>
        Wire.Decode<Message>(Wire.Encode(new { ok = true, data = new
        {
            accountId = "a", threadId = "t", id = "m", revision = "r", folder = "inbox",
            labels = Array.Empty<string>(), attachments = Array.Empty<object>(), body, formattedLinks, webLinks,
            readerHtml = html, htmlVersion, needsHtmlRefresh = legacy, htmlRefreshIssue, formatSender, canRequestHtml,
            pictures = new { version = "v", items = new[]
            {
                new { offset = 0, alt = "Logo", remote = false }, new { offset = 4, alt = "Photo", remote = true }
            } }
        } }));

    private static Task Receipt()
    {
        var defaults = Wire.Decode<ReaderImageSettings>("""{"ok":true,"data":{"always":true,"formatted":true,"senders":[]}}""");
        That(defaults is { Always: true, Formatted: true, Senders: [] }, "New mailboxes enable independent image and formatting settings");
        var message = Letter("""
            <h1>Order &amp; pickup</h1>
            <p>Paid <strong>today</strong><br><em>Thank you</em></p>
            <table><thead><tr><th colspan="2">Receipt</th></tr></thead>
            <tbody><tr><td rowspan="2"><img src="spoke-image://local/1" alt="Photo" width="80" height="60"></td>
            <td><table><tr><td>Tea</td><td style="text-align:right;font-weight:700;">$4</td></tr></table></td></tr>
            <tr><td>Total &lt; $5</td></tr></tbody></table>
            <hr><ol><li><p>Collect</p></li><li>Enjoy</li></ol><img src="spoke-image://local/0" alt="Logo">
            """);
        var prepared = ReaderMessages.Prepare([message with { Id = "older" }, message], _ => false);
        That(prepared.BodyAt(0) == null && prepared.BodyAt(1)?.Formatted != null, "Only the displayed message is prepared");
        var blocks = prepared.BodyAt(1)!.Formatted!.Blocks;
        That(blocks is [Paragraph { Style.Heading: 1, Parts: [{ Text: "Order & pickup" }] },
            Paragraph { Parts: [{ Text: "Paid " }, { Text: "today", Style.Flags: BodyRun.Bold }] },
            Paragraph { Parts: [{ Text: "Thank you", Style.Flags: BodyRun.Italic }] },
            Table { Rows: 3, Columns: 2 }, Rule, Paragraph { Parts: [{ Text: "1. " }, { Text: "Collect" }] },
            Paragraph { Parts: [{ Text: "2. " }, { Text: "Enjoy" }] }, Picture { Index: 0 }],
            "Text is decoded once, without executing markup or losing the original picture order");
        var cells = ((Table)blocks[3]).Cells;
        That(cells is [{ Columns: 2 }, { Rows: 2, Content: [Picture { Index: 1, Width: 80, Height: 60 }] },
            { Column: 1, Content: [Table { Columns: 2 }] }, { Row: 2, Column: 1, Content: [Paragraph { Parts: [{ Text: "Total < $5" }] }] }],
            "Nested tables stay in their cell and a rowspan reserves the next column");
        var price = ((Table)cells[2].Content.Single()).Cells[1];
        That(price.Content is [Paragraph { Style: { Align: "right", Flags: BodyRun.Bold }, Parts: [{ Text: "$4" }] }],
            "Prices retain alignment and emphasis");
        That(Read(message with { ReaderHtml = null }) == null && Read(message with { Folder = "drafts" }) == null &&
            Read(message with { Labels = ["spoke:body-unavailable"] }) == null, "Plain text, drafts and placeholders stay on the text path");
        That(!Wire.Encode(message).Contains("readerHtml") && !message.ToString().Contains("pickup"), "Reader markup stays out of requests and logs");
        return Task.CompletedTask;
    }

    private static Task ReceiptAlignment()
    {
        var layout = Read(Letter("""
            <div style="text-align:center;"><table style="text-align:center;">
            <tr><td style="text-align:center;"><img src="spoke-image://local/0" alt="Logo"></td></tr>
            <tr><td><table><tr><td>Blue mug</td><td style="text-align:right;">$18</td></tr></table></td></tr>
            <tr><td>Refunded</td></tr></table><p>Thank you</p></div>
            """));
        That(layout?.Blocks is [Picture { Align: "center" },
            Table { Cells: [{ Content: [Paragraph { Style.Align: "left" }] },
                            { Content: [Paragraph { Style.Align: "right" }] }] },
            Paragraph { Style.Align: "left" }, Paragraph { Style.Align: "center" }],
            "Center the logo and closing line without centering the whole item list");
        return Task.CompletedTask;
    }

    private static Task Spacing()
    {
        var layout = Read(Letter("""
            <table><tr><td>&#160;</td><td>Before<br><br>After<div><br></div>Signature</td><td><br></td></tr></table>
            <table><tr><th colspan="5">Receipt</th></tr>
            <tr><td rowspan="2"></td><td>Large breakfast assortment</td><td></td><td>$10.20</td><td></td></tr>
            <tr><td colspan="2">Delivery</td><td colspan="2">$2.50</td></tr>
            <tr><td colspan="3">Total</td><td>$12.70</td><td></td></tr></table>
            """))!;
        That(layout.Blocks is [Paragraph { Parts: [{ Text: "Before" }] }, Blank, Paragraph { Parts: [{ Text: "After" }] },
            Blank, Paragraph { Parts: [{ Text: "Signature" }] }, Table { Columns: 2, Rows: 4 }],
            "Remove empty padding beside content and retain intentional blank lines");
        var table = (Table)layout.Blocks[^1];
        That(table.Cells is [{ Column: 0, Columns: 2 }, { Column: 0 }, { Column: 1 },
            { Column: 0, Columns: 1 }, { Column: 1, Columns: 1 }, { Column: 0, Columns: 1 }, { Column: 1 }] &&
            table.CompactWidths() is [0, > 0 and < 120], "Spans cross removed gutters and prices do not get half the page");
        That(Read(Letter("<table><tr><td></td><td>Tea</td></tr><tr><td><img src=\"spoke-image://local/0\"></td><td></td></tr></table>"))
            ?.Blocks is [Table { Columns: 2, Cells: [{ Column: 1 }, { Column: 0, Content: [Picture] }] }],
            "A column containing only a picture still counts");
        That(Read(Letter("Start" + string.Concat(Enumerable.Repeat("<br>", 8200)) + "End"))?.Blocks is
            [Paragraph, Blank, Blank, Blank, Paragraph], "Limit a run of breaks without dropping the surrounding text");
        return Task.CompletedTask;
    }

    private static Task ScriptDigits()
    {
        var message = Letter("""
            <p>H<sub>2</sub>O 1999 <small>42</small></p>
            <p><sup>0123456789*</sup><sub><i>0123456789</i></sub><sup style="font-size:18px;">th</sup></p>
            <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
            <tr><td>Notebook</td><td>1</td><td style="font-size:22px;">$19<sup style="font-size:14px;"><a data-spoke-link="2"><b style="font-size:12px;">99</b></a></sup></td></tr>
            <tr><td colspan="2">Total</td><td>$19<sup>99</sup></td></tr></table>
            """, formattedLinks: new[] { Target(2) });
        var layout = Read(message)!;
        That(layout.Blocks is [
            Paragraph { Parts: [{ Text: "H" }, { Text: "₂", Style.Size: 15 }, { Text: "O 1999 " }, { Text: "42", Style.Size: 13 }] },
            Paragraph { Parts: [{ Text: "⁰¹²³⁴⁵⁶⁷⁸⁹*" }, { Text: "₀₁₂₃₄₅₆₇₈₉", Style.Flags: BodyRun.Italic },
                { Text: "th", Style.Size: 18 }] },
            Table { Receipt: { Labels: ["Item", "Qty", "Price"], TotalsStart: 6 } }],
            "Only digits inside sup and sub change, and raised cents still identify the price column and total");
        var cells = ((Table)layout.Blocks[2]).Cells;
        That(cells[5].Content is [Paragraph { Parts: [{ Text: "$19", Style.LinkIndex: null },
                { Text: "⁹⁹", Style: { Size: 22, Flags: BodyRun.Bold, LinkIndex: 0 } }] }] &&
            layout.Links.Resolve(message, message, 0)?.OriginalString == Url &&
            cells[7].Content is [Paragraph { Parts: [{ Text: "$19" }, { Text: "⁹⁹", Style.Size: 15 }] }],
            "Keep raised cents selectable at the surrounding size with their original emphasis and destination");
        CheckOrder(PhotoTable(Images + Names + "<tr><td>$19<sup>99</sup></td><td>8<sup>05</sup> kr</td></tr>"),
            0, 2, 4, 1, 3, 5);
        foreach (string price in new[] { "$19.99<sup>1</sup>", "$20<sup>1</sup>", "20<sup>1</sup> €",
            "¥1200<sup>2</sup>", "$19<sup>99<sup>1</sup></sup>", "$19 <sup>99</sup>" })
        {
            var footnote = Letter($"""
                <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
                <tr><td>Tea</td><td>1</td><td>{price}</td></tr>
                <tr><td></td><td>Total</td><td>{price}</td></tr></table>
                """);
            That(Read(footnote)?.Blocks is [Table { Receipt: { TotalsStart: 6 } }],
                $"Keep the total with its price for {price}");
        }
        return Task.CompletedTask;
    }

    private static Task ReceiptWhitespace()
    {
        var layout = Read(Letter(
            "<table style=\"white-space:pre-wrap;\"><tr><td>Order   43\nBay\t2</td>" +
            "<td style=\"white-space:normal;\">  Blue  mug\n  set</td></tr></table>" +
            "<div style=\"white-space:pre-line;\">  Ship\t  to <b>  Fern   Hill </b>\r\n  " +
            "8   Oak\tLane  \n \t\n  Suite&#160;  4\n<span style=\"white-space:normal;\">  Leave\n  at   desk</span>" +
            "\n  Before   noon</div>" +
            "<pre>SKU    Qty\nMUG\t  1</pre><p style=\"white-space:pre;\">Code   04\t39</p>"))!;
        That(layout.Blocks is [
            Table { Cells: [{ Content: [Paragraph { Parts: [{ Text: "Order   43\nBay\t2" }] }] },
                { Content: [Paragraph { Parts: [{ Text: "Blue mug set" }] }] }] },
            Paragraph { Parts: [{ Text: "Ship to " }, { Text: "Fern Hill", Style.Flags: BodyRun.Bold },
                { Text: "\n8 Oak Lane\n\nSuite\u00a0 4\n" }, { Text: "Leave at desk" }, { Text: "\nBefore noon" }] },
            Paragraph { Parts: [{ Text: "SKU    Qty\nMUG\t  1", Style.Flags: BodyRun.Monospace }] },
            Paragraph { Parts: [{ Text: "Code   04\t39" }] }],
            "Collapse spaces across emphasis, keep address lines and restore inherited spacing after a normal span");
        return Task.CompletedTask;
    }

    private static Task PhotoBreaks()
    {
        const string top = """<img src="spoke-image://local/0" alt="Order summary" width="480">""";
        const string bottom = """<img src="spoke-image://local/1" alt="Pickup code" width="480">""";
        var message = Letter($"""
            <table><tr><td><br><a data-spoke-link="2">{top}</a>
            <br>
            <a data-spoke-link="31">{bottom}</a><br></td></tr></table>
            """, formattedLinks: new[] { Target(2), Target(31, Url + "1") });
        var layout = Read(message)!;
        That(layout.Blocks is [Blank, Picture { Index: 0, LinkIndex: 0 }, Picture { Index: 1, LinkIndex: 1 }, Blank] &&
            layout.Links.Resolve(message, message, 0)?.OriginalString == Url &&
            layout.Links.Resolve(message, message, 1)?.OriginalString == Url + "1",
            "Keep both slice destinations and the outer spacing without inserting a blank between slices");
        That(Read(Letter($"{top}<br>{bottom}"))?.Blocks is [Picture, Picture] &&
            Read(Letter($"{top}<br><br>{bottom}"))?.Blocks is [Picture, Blank, Blank, Picture] &&
            Read(Letter($"{top}<div><br></div>{bottom}"))?.Blocks is [Picture, Blank, Picture] &&
            Read(Letter($"{top}<br>Pickup details<br>{bottom}"))?.Blocks is [Picture, Blank, Paragraph, Picture],
            "Only a single inline break directly between photos is redundant");
        return Task.CompletedTask;
    }

    private static Task ReceiptFields()
    {
        var message = Letter("""
            <table><thead><tr><th>Photo</th><th><br>Item <b>name</b></th><th>Qty</th><th>Price</th></tr></thead>
            <tbody><tr><td><a data-spoke-link="2"><img src="spoke-image://local/1" width="64"></a></td>
            <td><a data-spoke-link="31">Notebook</a><br>Blue</td><td>&#160;</td><td>$8</td></tr>
            <tr><td><img src="spoke-image://local/0" width="64"></td><td>Pen</td><td>2</td><td>$4</td></tr></tbody>
            <tfoot><tr><th colspan="3">Shipping</th><td>Free</td></tr>
            <tr><td><br></td><td colspan="2">Tax</td><td>$1</td></tr>
            <tr><td colspan="2"></td><th>Total</th><td style="text-align:right;">$13</td></tr></tfoot></table>
            """, formattedLinks: new[] { Target(2), Target(31, Url + "1") });
        var layout = Read(message)!;
        var table = (Table)layout.Blocks.Single();
        var fields = table.Receipt!;
        That(fields is { Labels: ["Photo", "Item name", "Qty", "Price"], TotalsStart: 11 } &&
            table.Cells.Select((cell, i) => fields.Label(i, cell)).ToArray() is
                [null, null, null, null, "Photo", "Item name", "Price", "Photo", "Item name", "Qty", "Price",
                 null, null, null, null, null, null], "Only nonempty detail cells repeat their own column names");
        That(layout.Links.Count == 2 && table.Cells[4].Content is [Picture { Index: 1, LinkIndex: 0 }] &&
            table.Cells[5].Content is [Paragraph { Parts: [{ Text: "Notebook", Style.LinkIndex: 1 }] }, Paragraph] &&
            table.Cells[7].Content is [Picture { Index: 0, LinkIndex: null }],
            "The two picture slots and independent review actions stay on their original cells");
        var widths = table.CompactWidths();
        int minimum = widths.Sum(w => w == 0 ? 112 : w) + 8 * (widths.Length - 1);
        That(table.Mode(minimum, 1, minimum) == TableMode.Wide &&
            table.Mode(minimum - 1, 1, minimum) == TableMode.SideBySide &&
            table.Mode(200, 1.5, minimum) == TableMode.Stacked &&
            table.Mode(300, 1.5, minimum) == TableMode.SideBySide &&
            table.Mode(minimum * 1.5, 1.5, minimum) == TableMode.Wide,
            "Cross both thresholds in each direction as available width and text scale change");
        That(fields.Position(3, true) == null && fields.Position(4, true) == (0, 1) &&
            fields.Position(6, true) == (2, 1) && fields.Position(11, true) == (7, 0) &&
            fields.Position(12, true) == (7, 1) && fields.Position(16, true) == (9, 1) &&
            fields.Position(4, false) == (1, 0) && fields.Position(11, false) == (14, 0) &&
            fields.Position(16, false) == (19, 0), "Very narrow fields place the label directly above its value");
        CheckOrder(table, Enumerable.Range(0, 17).ToArray());
        That(table.Cells[11] is { Row: 3, Column: 0, Columns: 3 } &&
            table.Cells[^1] is { Row: 5, Column: 3, Content: [Paragraph { Style.Align: "right" }] } &&
            widths.SequenceEqual(table.CompactWidths()), "Wide placement and alignment survive stacking");
        return Task.CompletedTask;
    }

    private static Task ReceiptBoundaries()
    {
        const string header = "<tr><th>Item</th><th>Qty</th><th>Amount</th></tr>";
        const string item = "<tr><td>Tea</td><td>2</td><td>$6</td></tr>";
        const string total = """<tr><td colspan="2">Total</td><td>$6</td></tr>""";
        That(PhotoTable(header + item + total).Receipt is { Labels.Length: 3, TotalsStart: 6 },
            "Three explicit headings with a merged trailing total");
        That(PhotoTable(header + item + """
            <tr><td><br></td></tr><tr><td>Tea tin</td><td></td><td>$9</td></tr>
            <tfoot><tr><td>Delivery</td><td></td><td>Free</td></tr>
            <tr><td></td><td>Total</td><td>$15</td></tr></tfoot>
            """).Receipt is { TotalsStart: 8 }, "An empty quantity stays distinct from blank-padded totals");
        That(PhotoTable("""
            <tr><th>Item</th><th>Qty</th><th>Price</th><th>Code</th></tr>
            <tr><td>Tea</td><td>2</td><td>$6</td><td>A1</td></tr>
            <tr><th colspan="2">Total</th><td>$6</td><td></td></tr>
            """).Receipt is { TotalsStart: 8 }, "A trailing blank does not detach a merged total");
        var statement = PhotoTable("""
            <tr><td></td><th>Date</th><th>Reference</th><th>Memo</th><th>Debit</th><th>Credit</th><th>Balance</th></tr>
            <tr><td></td><td>Jan 4</td><td>A12</td><td>Refund</td><td></td><td>CAD 12</td><td>CAD 42</td></tr>
            <tr><td></td><td>Jan 5</td><td>A13</td><td>Paper</td><td>CAD 5</td><td></td><td>CAD 37</td></tr>
            """);
        That(statement.Receipt is { Labels.Length: 6, TotalsStart: 16 } fields &&
            fields.Label(9, statement.Cells[9]) == "Credit" && fields.Label(14, statement.Cells[14]) == "Debit",
            "Empty gutters disappear and sparse statement entries retain their heading");
        var sameDay = PhotoTable("""
            <tr><th>Date</th><th>Memo</th><th>Debit</th><th>Credit</th></tr>
            <tr><td>Jan 4</td><td>Paper</td><td>CAD 5</td><td></td></tr>
            <tr><td></td><td>Refund</td><td></td><td>CAD 12</td></tr>
            <tr><td></td><td>Tax</td><td>CAD 2</td><td></td></tr>
            """);
        That(sameDay.Receipt is { TotalsStart: 11 } day &&
            day.Label(8, sameDay.Cells[8]) == "Credit" && day.Label(10, sameDay.Cells[10]) == "Debit",
            "A missing date cannot turn a credit or debit into an unlabelled total");
        var split = PhotoTable("""
            <tr><th>Date</th><th>Ref</th><th>Debit</th><th>Credit</th></tr>
            <tr><td>Jan 4</td><td>1042</td><td>$8</td><td></td></tr>
            <tr><td>Jan 5</td><td>1043</td><td></td><td>$4</td></tr>
            <tr><td></td><td>Tax</td><td></td><td>$2</td></tr>
            <tfoot><tr><td>Total</td><td></td><td>$8</td><td></td></tr>
            <tr><td>Total</td><td></td><td></td><td>$6</td></tr></tfoot>
            """);
        That(split.Receipt is { TotalsStart: 16 } splitFields &&
            splitFields.Label(11, split.Cells[11]) == "Credit" &&
            splitFields.Label(13, split.Cells[13]) == "Debit" && splitFields.Label(15, split.Cells[15]) == "Credit",
            "Totals in separate amount columns still need their column name");
        foreach (var quantity in new[] { "1.5", "1,5", "<span>2</span>\n", "2&#160;" })
            That(PhotoTable(header + item.Replace(">2<", $">{quantity}<") +
                "<tr><td></td><td>Total</td><td>$6</td></tr>").Receipt is { TotalsStart: 6 },
                $"Amount follows a decimal or formatted quantity {quantity}");
        That(PhotoTable(header + item + """
            <tr><td></td><td>Shipping</td><td>Free</td></tr>
            <tr><td>Total</td><td></td><td>$6</td></tr>
            """).Receipt is { TotalsStart: 6 }, "Totals can have an empty cell on either side of their label");
        That(PhotoTable(header + item + """
            <tr><td></td><td>1</td><td>$3</td></tr>
            <tfoot><tr><th>Total TTC</th><td></td><td>$9</td></tr></tfoot>
            """).Receipt is { TotalsStart: 8 }, "Missing item names keep the quantity before a translated footer");
        foreach (string rows in new[]
        {
            header + item + "<tr><td>Paid by card</td><td>Total</td><td>$6</td></tr>",
            header.Replace("Qty", "Unit price") + item.Replace(">2<", ">$3<") +
                "<tr><td>Thank you</td><td>Total</td><td>$6</td></tr>",
            header.Replace("th", "td") + item,
            header.Replace("<th>Qty</th>", "<td><b>Qty</b></td>") + item,
            header.Replace("Qty", "ITEM") + item,
            header.Replace("Qty", "") + item,
            header.Replace("Qty", "How many were ordered in this shipment") + item,
            header.Replace("Qty", "How<br>many") + item,
            header.Replace("Qty", Anchor) + item,
            header.Replace("Qty", """<img src="spoke-image://local/0">""") + item,
            header.Replace("<th>Qty</th>", "") + item.Replace("<td>2</td>", ""),
            header.Replace("Qty", "Qty</th><th>A</th><th>B</th><th>C</th><th>D") +
                item.Replace(">2<", ">2</td><td>A</td><td>B</td><td>C</td><td>D<"),
            header + item.Replace("$6", "Pending"),
            header + item.Replace("Tea", "1.25"),
            header + item.Replace("<td>Tea", """<td colspan="bad">Tea"""),
            header + item.Replace("Tea", "<table><tr><td>Tea</td></tr></table>"),
            header + item.Replace("<td>2</td>", ""),
            header.Replace("<th>Item", """<th colspan="2">Item""") + item.Replace("<td>Tea", "<td></td><td>Tea"),
            header + item.Replace("<td>Tea", """<td rowspan="2">Tea""") + "<tr><td>3</td><td>$9</td></tr>",
            header + item + header + item,
            header + item + total + item,
            header + item + total.Replace("$6", "See invoice"),
            header + item + total.Replace("Total", "Notes<br>and terms"),
            header + item + """<tr><td colspan="3">Pickup tomorrow</td></tr>"""
        })
        {
            var table = PhotoTable(rows);
            That(table.Receipt == null && table.Mode(240, 1, 320) == TableMode.Stacked &&
                ReferenceEquals(table.ReadingOrder(), table.Cells), $"Keep the original stack for {rows}");
        }
        return Task.CompletedTask;
    }

    private static Task PhotoCaptions()
    {
        const string photos = """
            <tr><td><a data-spoke-link="2"><img src="spoke-image://local/1" width="160"></a></td>
            <td><a data-spoke-link="31"><img src="spoke-image://local/0" width="160"></a></td></tr>
            """;
        const string captions = """
            <tr><td><a data-spoke-link="2">Sage notebook</a><br>CA$32.00</td>
            <td><a data-spoke-link="31">Brass pen</a><br>CA$18.00</td></tr>
            """;
        const string notebook = "https://orders.example.org/notebook", pen = "https://orders.example.org/pen";
        var message = Letter($"<table>{photos}{captions}</table>", formattedLinks: new[] { Target(2, notebook), Target(31, pen) })
            with { Pictures = new("v", null, [new(0, "Pen", true), new(4, "Notebook", true)]) };
        var layout = Read(message)!;
        var table = (Table)layout.Blocks.Single();
        var order = table.ReadingOrder();
        That(!new PictureRequest().Sends(new(false, false), opened: true, active: true) &&
            table.Cells is [{ Row: 0, Column: 0 }, { Row: 0, Column: 1 }, { Row: 1, Column: 0 }, { Row: 1, Column: 1 }],
            "The remote pictures remain blocked and the source grid stays in row order");
        That(order is [
                { Row: 0, Column: 0, Content: [Picture { Index: 1, Width: 160, LinkIndex: 0 }] },
                { Row: 1, Column: 0, Content: [Paragraph { Parts: [{ Text: "Sage notebook", Style.LinkIndex: 0 }] },
                    Paragraph { Parts: [{ Text: "CA$32.00", Style.LinkIndex: null }] }] },
                { Row: 0, Column: 1, Content: [Picture { Index: 0, Width: 160, LinkIndex: 1 }] },
                { Row: 1, Column: 1, Content: [Paragraph { Parts: [{ Text: "Brass pen", Style.LinkIndex: 1 }] },
                    Paragraph { Parts: [{ Text: "CA$18.00", Style.LinkIndex: null }] }] }
            ], "Blocked remote slots keep their own captions and prices in reading order and their wide grid positions");
        That(layout.Links.Resolve(message, message, 0)?.OriginalString == notebook &&
            layout.Links.Resolve(message, message, 1)?.OriginalString == pen,
            "Each photo and caption review the same destination");

        string titles = captions.Replace("<br>CA$32.00", "").Replace("<br>CA$18.00", "");
        string linkedHtml = $"<table>{photos}{titles}</table>";
        var linked = (Table)Read(message with { ReaderHtml = linkedHtml })!.Blocks.Single();
        CheckOrder(linked, 0, 2, 1, 3);
        var inert = (Table)Read(Letter(linkedHtml))!.Blocks.Single();
        That(ReferenceEquals(inert.ReadingOrder(), inert.Cells), "Unresolved links cannot identify products");
        foreach (var (label, value) in new[] { ("Shipping", "Free"), ("Order", "INV-1042"),
            ("Total (2 items)", "$50.00 USD"), ("Shipping", "MXN 50.00"), ("Discount", "-CA$5.00") })
        {
            var details = titles.Replace("Sage notebook", label).Replace("Brass pen", value);
            foreach (string rows in new[] {
                (photos + details).Replace("link=\"31\"", "link=\"2\""),
                photos + details.Replace("link=\"31\"", "link=\"2\""),
                Images + details
            })
            {
                var summary = (Table)Read(message with { ReaderHtml = $"<table>{rows}</table>" })!.Blocks.Single();
                That(ReferenceEquals(summary.ReadingOrder(), summary.Cells), $"Keep {label} beside {value}");
            }
        }
        return Task.CompletedTask;
    }

    private const string Images = """
        <tr><td><img src="spoke-image://local/1"></td><td><img src="spoke-image://local/0"></td></tr>
        """;
    private const string Names = "<tr><td>Notebook</td><td>Pen</td></tr>";
    private const string Prices = "<tr><td>CA$32.00</td><td>18 kr</td></tr>";

    private static Table PhotoTable(string rows)
    {
        var message = Letter($"<table>{rows}</table>") with
        {
            Pictures = new("v", null, [new(0, "Pen", true), new(3, "Notebook", true), new(6, "Bag", true), new(9, "Cup", true)])
        };
        return (Table)Read(message)!.Blocks.Single();
    }

    private static void CheckOrder(Table table, params int[] expected)
    {
        var source = table.Cells.ToArray();
        var order = table.ReadingOrder();
        That(order.Count == expected.Length && order.Select((cell, i) => ReferenceEquals(cell, source[expected[i]])).All(same => same) &&
            table.Cells.SequenceEqual(source.OrderBy(cell => cell.Row).ThenBy(cell => cell.Column)),
            "Traversal reuses each original cell without changing the wide grid");
    }

    private static Task OfflineCaptions()
    {
        var receipt = PhotoTable("""
            <tr><td><img src="spoke-image://local/1"></td>
                <td><strong>Archival linen</strong> notebook<br>Quantity 1</td><td>$32.00</td></tr>
            <tr><td><img src="spoke-image://local/0"></td><td>Pen</td><td>$8.00</td></tr>
            <tr><td colspan="2">Total</td><td>$40.00</td></tr>
            """);
        var notebook = (Picture)receipt.Cells[0].Content.Single();
        That(notebook.Fallback(" Archival  linen notebook ") == "" &&
            notebook.Fallback("Archival linen notebook, green") == "Archival linen notebook, green" &&
            notebook.Fallback("ARCHIVAL linen notebook") == "ARCHIVAL linen notebook" &&
            (notebook with { LinkIndex = 0 }).Fallback("Archival linen notebook") == "Archival linen notebook",
            "A matching title is already visible; a link or a different description stays");
        var gallery = PhotoTable(Images + Names);
        That(((Picture)gallery.Cells[0].Content.Single()).Fallback("Notebook") == "" &&
            ((Picture)gallery.Cells[1].Content.Single()).Fallback("Blue ink") == "Blue ink",
            "Grouped pictures use their own captions");
        var line = PhotoTable("""
            <tr><td><img src="spoke-image://local/0">Pen</td><td>$8.00</td></tr>
            """);
        That(((Picture)line.Cells[0].Content[0]).Fallback("Pen") == "", "A price and a name in the same row");
        var unrelated = PhotoTable("""
            <tr><td><img src="spoke-image://local/0"></td><td>Pen</td><td>Pending</td></tr>
            """);
        That(((Picture)unrelated.Cells[0].Content.Single()).Fallback("Pen") == "Pen",
            "A layout table still shows the whole caption");
        return Task.CompletedTask;
    }

    private static Task PhotoBands()
    {
        const string titles = "<tr><td>Gouache 12</td><td>筆</td></tr>";
        const string more = """
            <tr><td><img src="spoke-image://local/2"></td><td><img src="spoke-image://local/3"></td></tr>
            """;
        CheckOrder(PhotoTable(Images + Names), 0, 2, 1, 3);
        CheckOrder(PhotoTable(Images.Replace("/1\"", "/1\" alt=\"Tinte\"") + "<tr><td>tinte</td><td>Pen</td></tr>"),
            0, 2, 1, 3);
        CheckOrder(PhotoTable(Images + Prices), 0, 2, 1, 3);
        CheckOrder(PhotoTable(Images + "<tr><td>US$50</td><td>CAD&#160;<b>18</b></td></tr>"), 0, 2, 1, 3);
        CheckOrder(PhotoTable(Images + titles + Prices), 0, 2, 4, 1, 3, 5);
        foreach (var (a, b) in new[] { ("$32.00 USD", "CA$18.00 CAD"), ("CHF 1’200.00", "₹1,00,000.00"),
            ("MXN 50.00", "50,00 PLN"), ("-CA$5.00", "12.50") })
            CheckOrder(PhotoTable(Images + titles + $"<tr><td>{a}</td><td>{b}</td></tr>"), 0, 2, 4, 1, 3, 5);
        CheckOrder(PhotoTable(Images + titles + Prices + more + Prices), 0, 2, 4, 1, 3, 5, 6, 8, 7, 9);
        CheckOrder(PhotoTable(Images + Names + more + titles + Prices), 0, 2, 1, 3, 4, 6, 8, 5, 7, 9);
        const string odd = """<tr><td><img src="spoke-image://local/2"></td><td></td></tr><tr><td>Bag</td><td></td></tr>""";
        var lastItem = PhotoTable(Images + Names + odd);
        CheckOrder(lastItem, 0, 2, 1, 3, 4, 5);
        That(lastItem.Cells is [.., { Row: 2, Column: 0 }, { Row: 3, Column: 0 }],
            "The last product keeps its own column even without a neighbor");
        var mismatch = PhotoTable(Images + Names + odd + Prices);
        That(ReferenceEquals(mismatch.ReadingOrder(), mismatch.Cells), "Leave trailing unmatched prices in source order");

        var spaced = PhotoTable(Images.Replace("<img", "<br><img").Replace("</td>", "<br></td>") +
            "<tr><td><b>Ink</b><br><br>US$5</td><td><br>Brush 2 CAD 10</td></tr>");
        CheckOrder(spaced, 0, 2, 1, 3);
        That(spaced.ReadingOrder() is [
            { Content: [Blank, Picture { Index: 1 }, Blank] },
            { Content: [Paragraph { Parts: [{ Style.Flags: BodyRun.Bold }] }, Blank, Paragraph] },
            { Content: [Blank, Picture { Index: 0 }, Blank] },
            { Content: [Blank, Paragraph] }], "Spacer breaks, inline styles and blocked slots stay in their cells");
        return Task.CompletedTask;
    }

    private static Task PhotoBoundaries()
    {
        foreach (string rows in new[]
        {
            "<tr><td>Deposit</td><td>$30</td></tr><tr><td>Balance</td><td>$80</td></tr>",
            Images + "<tr><td>Total</td><td>CA$50.00</td></tr>",
            Images + "<tr><td>Total (2 items)</td><td>CAD 50.00</td></tr>",
            Images + "<tr><td>Visa 4242</td><td>50 kr</td></tr>",
            Images + "<tr><td>TAX 2</td><td>CAD 50</td></tr>",
            Images + "<tr><td>PEN 2</td><td>CA$12.00</td></tr>",
            Images + "<tr><td>Order total CA$50.00</td><td>US$37.00 EUR 34.00</td></tr>",
            Images + "<tr><td>Order total CA$50.00</td><td>CA$50.00 / (US$37.00)</td></tr>",
            Images + "<tr><td>Shipping</td><td>Free</td></tr>",
            Images + "<tr><td>Item</td><td>Price</td></tr>",
            Images + "<tr><td>Notebook</td><td>US$50</td></tr>",
            Images + "<tr><td>CA$50</td><td>Pen</td></tr>",
            Images + "<tr><td>Ink $5</td><td>CAD 50</td></tr>",
            Images + "<tr><td>Ink $5</td><td>Brush 2</td></tr>",
            Images + "<tr><td>Ink $5</td><td>Pen</td></tr>",
            Images + "<tr><td>Pen</td><td>Notebook</td></tr>",
            Images + "<tr><td>Notebook</td><td>Brush</td></tr>",
            Images + "<tr><td>Notebook</td><td><hr>Pen</td></tr>",
            Images + "<tr><td colspan=\"2\">Shared caption</td></tr>",
            Images + "<tr><td>Only one caption</td><td></td></tr>",
            Images + "<tr><td>Notebook</td><td>Pen</td><td></td></tr>",
            Images.Replace("</td>", " Details</td>") + Prices,
            Images.Replace("<td>", "<th>").Replace("</td>", "</th>") + Prices,
            Images + Names.Replace("<td>", "<th>").Replace("</td>", "</th>"),
            "<thead>" + Images + "</thead>" + Prices,
            Images + "<tfoot>" + Prices + "</tfoot>",
            Images.Replace("<td>", "<td colspan=\"bad\">") + Prices,
            Images.Replace("<td>", "<td rowspan=\"2\">") + Names,
            Images + "<tr></tr>" + Prices,
            Images + Names + "<tr><td>Total</td><td>CA$50.00</td></tr>",
            Images + Names + "<tr><td>$32</td><td>Free</td></tr>",
            Images + Names + Images.Replace("/1\"", "/3\"").Replace("/0\"", "/2\"") +
                "<tr><td>Total (2 items)</td><td>US$50</td></tr>"
        })
        {
            var table = PhotoTable(rows);
            That(ReferenceEquals(table.ReadingOrder(), table.Cells), $"Preserve source order for {rows}");
        }
        return Task.CompletedTask;
    }

    private static Task LongReceipt()
    {
        string rows = string.Concat(Enumerable.Range(1, 180).Select(i => $"""
            <tr><td></td><td><div><strong><span>Item {i}</span></strong></div>
            <div><span><em>Breakfast</em></span></div><div><span><small>Pickup</small></span></div></td>
            <td><div><b><span>1</span></b></div></td><td><div><strong><span>$5.00</span></strong></div></td><td></td></tr>
            """));
        string html = $"<table>{rows}</table>";
        for (int i = 0; i < 12; i++) html = $"<table><tbody><tr><td>{html}</td></tr></tbody></table>";
        var receipt = Read(Letter(html));
        That(receipt?.Blocks is [Table { Rows: 180, Columns: 3, Cells.Count: 540 } table] &&
            table.Cells[^3].Content is [Paragraph { Parts: [{ Text: "Item 180" }] }, ..] &&
            table.Cells[^1].Content is [Paragraph { Parts: [{ Text: "$5.00" }] }],
            "Keep the final price and item across deep single-column wrappers and thousands of formatting tags");
        html = "Inside";
        for (int i = 0; i < 11; i++) html = $"<table><tr><td>{html}</td><td>Side</td></tr></table>";
        That(Read(Letter(html)) == null, "Nested multi-column grids have a separate layout depth limit");
        return Task.CompletedTask;
    }

    private const string Host = "orders.example.org", Url = "https://orders.example.org/collect?order=7&shop=2";
    private const string Anchor = """<a data-spoke-link="0">Collect</a>""";
    private static FormattedLink Target(int slot, string url = Url, string host = Host) => new(slot, host, url);

    private static Task Review()
    {
        const string html = """
            <p>Order <a data-spoke-link="0">not available</a> <a data-spoke-link="2">View <b>receipt</b></a>.</p>
            <table><tr><td><a data-spoke-link="31"><img src="spoke-image://local/1" alt="Photo"></a></td>
            <td><a data-spoke-link="2">Again</a></td></tr></table>
            """;
        var message = Letter(html, formattedLinks: new[] { Target(2), Target(31, Url + "1") });
        var layout = ReaderMessages.Prepare([message], _ => false).BodyAt(0)!.Formatted!;
        That(layout.Blocks is [Paragraph { Parts: [{ Text: "Order " }, { Text: "not available", Style.LinkIndex: null },
            { Text: " " }, { Text: "View ", Style.LinkIndex: 0 }, { Text: "receipt", Style: { LinkIndex: 0, Flags: BodyRun.Bold } },
            { Text: ".", Style.LinkIndex: null }] },
            Table { Cells: [{ Content: [Picture { Index: 1, LinkIndex: 1 }] },
                { Content: [Paragraph { Parts: [{ Text: "Again", Style.LinkIndex: 0 }] }] }] }],
            "Keep sparse slots, runs, table cells and image ordinals distinct");
        That(layout.Links.Count == 2 && layout.Links.Resolve(message, message, 0)?.OriginalString == Url &&
            layout.Links.Resolve(message, message, 1)?.OriginalString == Url + "1" && !MessageLinks.CanReview(message) &&
            !message.Body.Contains(Url) && !Wire.Encode(message).Contains("formattedLinks") &&
            !message.FormattedLinks[0].ToString().Contains(Host), "Review only the supplied destinations without leaking them");

        var both = Letter(html, formattedLinks: new[] { Target(2), Target(31, Url + "1") },
            webLinks: new[] { new WebLink(0, Url.Length + 1, Host, Url + "1") }, body: Url + "1");
        var merged = Read(both)!.Links;
        That(merged.Count == 2 && merged.IndexFor(31) == 0 && merged.IndexFor(2) == 1 &&
            merged.Resolve(both, both, 0)?.OriginalString == Url + "1" && merged.Resolve(both, both, 1)?.OriginalString == Url,
            "Shared URLs retain their plain review index even when formatted order differs");
        var mismatch = both with { Body = Url + "12" };
        That(!MessageLinks.CanReview(mismatch) && MessageLinks.ReaderParts(mismatch, true).All(p => p.LinkIndex == null) &&
            Read(mismatch)!.Links.IndexFor(31) == 1, "A formatted destination cannot authorize a plain prefix");
        return Task.CompletedTask;
    }

    private static Task InertLinks()
    {
        static void Inert(string html, object? field)
        {
            var message = Letter("<p>Before</p>" + html + "<p>After</p>", formattedLinks: field);
            var layout = Read(message);
            That(layout != null && layout.Links.Count == 0 && layout.Links.Resolve(message, message, 0) == null &&
                layout.Blocks.OfType<Paragraph>().SelectMany(p => p.Parts).All(p => p.Style.LinkIndex == null) &&
                layout.Blocks is [Paragraph { Parts: [{ Text: "Before" }] }, .., Paragraph { Parts: [{ Text: "After" }] }],
                "Invalid destinations leave the receipt visible and inert");
        }
        foreach (object? field in new object?[] { null, 7, new object?[] { null }, new[] { new { host = Host, url = Url } },
            new[] { new { slot = "0", host = Host, url = Url } }, new[] { Target(-1) }, new[] { Target(32) }, new[] { Target(1) },
            new[] { Target(0), Target(0, Url + "1") }, new[] { Target(0), Target(1) }, new[] { Target(0, Url, "wrong.example.org") },
            new[] { Target(0, "https://router.local/a", "router.local") }, new[] { Target(0, "https://127.0.0.1/", "127.0.0.1") },
            new[] { Target(0, "https://orders.example.org:443/") }, new[] { Target(0, "https://orders.example.org/a/%2e./b") },
            new[] { Target(0, "http://orders.example.org") }, new[] { Target(0, "https://@orders.example.org") },
            new[] { Target(0, Url + "%zz") }, new[] { Target(0, null!) }, new[] { Target(0, Url, null!) } })
            Inert(Anchor, field);
        foreach (var slot in new[] { "", "-1", "+0", "00", " 0", "0 ", "32", "&#48;", "999999999999999999" })
            Inert(Anchor.Replace("0", slot), new[] { Target(0) });
        var second = Anchor.Replace("0", "1");
        Inert(second + Anchor, new[] { Target(0), Target(1, Url + "1") });
        Inert(Anchor + second, new[] { Target(1, Url + "1"), Target(0) });
        Inert(Anchor.Replace("Collect", second), new[] { Target(0), Target(1) });
        Inert(Anchor.Replace("Collect", " "), new[] { Target(0) });
        Inert("<a>Collect</a>", new[] { Target(0) });
        return Task.CompletedTask;
    }

    private static Task CurrentLinks()
    {
        Message Decode(string url = Url) => Letter(Anchor, formattedLinks: new[] { Target(0, url) });
        var message = Decode();
        var links = Read(message)!.Links;
        var fresh = Decode();
        var flagged = fresh with { Revision = "s", Starred = true };
        That(links.Resolve(message, fresh, 0)?.OriginalString == Url && links.Resolve(flagged, flagged, 0)?.OriginalString == Url &&
            links.Resolve(message, fresh, -1) == null && links.Resolve(message, fresh, 1) == null, "Check ordinals and bind to the click revision");
        foreach (var changed in new[] { flagged, Decode(Url + "1"), fresh with { AccountId = "b" }, fresh with { ThreadId = "x" },
            fresh with { Id = "n" }, fresh with { Body = "Other" }, fresh with { ReaderHtml = Anchor + "!" },
            fresh with { Pictures = null }, fresh with { FormattedLinks = default }, fresh with { Labels = ["spoke:body-unavailable"] },
            fresh with { Folder = "drafts" } })
            That(links.Resolve(message, changed, 0) == null, "Do not copy or launch a stale destination");
        return Task.CompletedTask;
    }

    private static Task Invalid()
    {
        foreach (object? html in new object?[]
        {
            null, 7, new { value = "wrong" }, "<p>", "<script>bad</script>", "<a href=\"https://example.org\">open</a>",
            "<!DOCTYPE x [<!ENTITY x SYSTEM 'file:///never'>]><p>&x;</p>", "<p onclick=\"bad\">text</p>",
            "<img src=\"https://example.org/p.png\">", "<img src=\"data:image/png;base64,AA==\">",
            "<img src=\"spoke-image://local/2\">", "<img src=\"spoke-image://local/1?x\">",
            "<img src=\"spoke-image://local/01\">", "<img src=\"spoke-image://local/0\"><img src=\"spoke-image://local/0\">",
            string.Concat(Enumerable.Repeat("<div>", 70)) + "x" + string.Concat(Enumerable.Repeat("</div>", 70)),
            string.Concat(Enumerable.Repeat("<br>", 65536)) + "x", string.Concat(Enumerable.Repeat("<p>x</p>", 4097)),
            new string('é', 256 * 1024 + 1)
        })
        {
            var message = Letter(html);
            That(Read(message) == null && message.Body == "Text receipt", "Malformed or over-budget content falls back to text");
        }
        That(Letter(new string('é', 256 * 1024)).ReaderHtml != null, "The size limit counts UTF-8 bytes inclusively");
        That(Read(Letter("<img src=\"spoke-image://local/0\">") with { Pictures = null }) == null, "No image without a valid manifest");
        That(Read(Letter("<p>&lt;img src=&quot;https://example.org&quot;&gt;</p>"))?.Blocks is
            [Paragraph { Parts: [{ Text: "<img src=\"https://example.org\">" }] }], "Escaped markup remains literal text");
        return Task.CompletedTask;
    }

    private static async Task Legacy()
    {
        var account = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ImagesScanned = true };
        That(Mail.CanRefreshHtml(account, key, old) && !Mail.CanFindImages(account, key, old), "A cached layout may still lack formatting");
        foreach (var item in new[] { old with { AccountId = "other" }, old with { Folder = "drafts" }, old with { Revision = "" },
            old with { NeedsHtmlRefresh = false }, old with { ReaderHtml = "present" }, old with { Labels = ["spoke:body-unavailable"] } })
            That(!Mail.CanRefreshHtml(account, key, item), "Only a complete eligible message can request formatting");
        That(!Mail.CanRefreshHtml(account with { Sample = true }, key, old), "Sample mail stays offline");
        int calls = 0;
        await using var mail = new Mail(new Script().On("loadMessage", request =>
        {
            calls++;
            That(request.GetProperty("messageId").GetString() == "m" && request.GetProperty("messageRevision").GetString() == "r",
                "Load only the opened revision");
            return new { more = false, changed = 1 };
        }));
        var visit = new ReaderVisit();
        visit.Start(key);
        visit.Loaded(key, [old]);
        var here = ConversationVisit.Of(mail, key, new SearchSession(), visit)!;
        That(!visit.RequestHtml(here, old), "Automatic selection is never a download");
        visit.Open(key);
        That(visit.RequestHtml(here, old) && !visit.RequestHtml(here, old), "One explicit open, one pending request");
        visit.Take(key);
        That(visit.PendingHtml(here, old) == MessageLoadReason.Automatic && visit.PendingHtml(here with { Selection = 1 }, old) == null &&
            visit.PendingHtml(here, old with { Revision = "changed" }) == null &&
            visit.BeginHtml(here, old with { Id = "late" }, MessageLoadReason.Automatic) == null,
            "Deferring for visibility preserves only the opened copy");
        That(visit.BeginHtml(here, old, MessageLoadReason.Automatic) != null && visit.BeginHtml(here, old, MessageLoadReason.Automatic) == null,
            "Spend the attempt only at download time");
        var other = old with { Id = "other", ContentVersion = "same-content" };
        visit.Loaded(key, [old, other]);
        That(!visit.RequestHtml(here, other) && !visit.RequestHtml(here, old, expanded: true), "No sweep or loop on refresh or refold");
        That(visit.RequestHtml(here, other, expanded: true), "Opening a folded letter is explicit");
        That(visit.PendingHtml(here, other with { Revision = "flag-change" }) == MessageLoadReason.Automatic &&
            visit.PendingHtml(here, other with { ContentVersion = "new-content" }) == null,
            "Only a flag change can carry the pending request to a different revision");
        await mail.LoadMessage(account, key, old, "synthetic");
        await Fails("conflict", () => mail.LoadMessage(account, key, old with { NeedsHtmlRefresh = false }, "synthetic"));
        That(calls == 1, "No second operation");

        var shortCopy = Letter(null, canRequestHtml: true) with { Pictures = null };
        visit.Start(key);
        visit.Open(key);
        visit.Loaded(key, [shortCopy]);
        here = ConversationVisit.Of(mail, key, new SearchSession(), visit)!;
        That(Mail.CanRefreshHtml(account, key, shortCopy) && !Wire.Encode(shortCopy).Contains("canRequestHtml") &&
            !visit.RequestHtml(here, shortCopy) && !visit.RequestHtml(here, shortCopy, expanded: true) &&
            visit.BeginHtml(here, shortCopy, MessageLoadReason.Automatic) == null &&
            visit.BeginHtml(here, shortCopy, MessageLoadReason.Manual) != null && visit.Hydrating(here, shortCopy) != null,
            "A short legacy alternative allows a manual request only");
        await mail.LoadMessage(account, key, shortCopy, "synthetic");
        That(calls == 2, "One explicit download with no sender setting change");
    }

    private static async Task MissingLinks()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var plain = new[] { new WebLink(0, Url.Length, Host, Url) };
        var old = Letter(Anchor, legacy: true, formattedLinks: new[] { Target(0, Url + "1") },
            webLinks: plain, body: Url, canRequestHtml: true) with { ContentVersion = "body" };
        var cached = Letter(Anchor + """ <a data-spoke-link="1">Order</a>""",
            formattedLinks: new[] { Target(0, Url + "1"), Target(1) }, webLinks: plain, body: Url)
            with { ContentVersion = "body", Revision = "r2", Pictures = old.Pictures! with { Version = "updated" } };
        int calls = 0;
        await using var store = new Mail(new Script().On("loadMessage", request =>
        {
            calls++;
            That(request.GetProperty("messageRevision").GetString() == old.Revision, "Refresh the displayed receipt");
            return new { more = false, changed = 0, readerImageVersion = "updated" };
        }));
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(store, key, new SearchSession(), reader)!;
        That(Mail.CanRefreshHtml(owner, key, old) && !reader.RequestHtml(here, old) && reader.Hydrating(here, old) == null,
            "A preview can display the saved layout without refreshing it");
        reader.Open(key);
        foreach (var current in new[] { old with { NeedsHtmlRefresh = false }, old with { CanRequestHtml = false }, cached })
            That(!Mail.CanRefreshHtml(owner, key, current) && !reader.RequestHtml(here, current, expanded: true) &&
                reader.Hydrating(here, current) == null, "Neither flag alone can refresh unversioned HTML");
        That(reader.RequestHtml(here, old), "Opening the old layout queues a refresh");
        reader.Take(key);
        reader.Loaded(key, [old]);
        var links = ReaderMessages.Prepare([old], _ => false).BodyAt(0)!.Formatted!.Links;
        That(calls == 0 && reader.PendingHtml(here, old) == MessageLoadReason.Automatic &&
            links.Resolve(old, old, 0)?.OriginalString == Url && links.Resolve(old, old, 1)?.OriginalString == Url + "1",
            "The pending panel keeps the text and formatted destinations until activation");
        var first = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        That(!reader.RequeueHtml(here, first, cached) && reader.RequeueHtml(here, first, old),
            "A redraw before dispatch can resume only the incomplete layout");
        var hydration = reader.Hydrating(here, old)!;
        var attempt = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        var result = await store.LoadMessage(owner, key, old, "synthetic", attempt: attempt);
        That(calls == 1 && !reader.RequeueHtml(here, attempt, old) && !reader.RequestHtml(here, old, expanded: true),
            "A completed request cannot repeat on expansion");
        reader.RememberHydrated(hydration, here, result.ReaderImageVersion);
        reader.Loaded(key, [cached]);
        var updated = Read(cached)!.Links;
        That(reader.IncludeHydrated(here, cached) && !reader.HasPendingHtml && !reader.RequestHtml(here, cached, expanded: true) &&
            links.Resolve(old, cached, 1) == null && updated.IndexFor(1) == 0 && updated.Resolve(cached, cached, 0)?.OriginalString == Url,
            "A cache hit supplies the matching pictures and new link without carrying over a stale review");
    }

    private static async Task ManualLayout(int htmlVersion)
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        const string table = "<table><tr><td>Collect</td><td>Tea</td></tr></table>";
        var old = Letter(table, canRequestHtml: true, htmlVersion: htmlVersion);
        That(old.HtmlVersion == htmlVersion && !Wire.Encode(old).Contains("htmlVersion") && Mail.CanRefreshHtml(owner, key, old) &&
            Read(old) is { Blocks: [Table], Links.Count: 0 }, "A saved table with no known destination can be refreshed manually");
        int calls = 0;
        await using var store = new Mail(new Script().On("loadMessage", request =>
        {
            That(request.GetProperty("messageId").GetString() == old.Id &&
                request.GetProperty("messageRevision").GetString() == old.Revision, "Load the displayed revision");
            if (++calls == 1) throw new MailException("unavailable");
            return new { more = false, changed = 1, readerImageVersion = "updated" };
        }));
        var reader = new ReaderVisit();
        var results = new SearchSession();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(store, key, results, reader)!;
        foreach (var version in new object?[] { null, -1, 0, 4, 99, "1", "2", "3", 1.5, new { value = 1 } })
        {
            var other = Letter(table, canRequestHtml: true, htmlVersion: version);
            That(!Mail.CanRefreshHtml(owner, key, other) && reader.BeginHtml(here, other, MessageLoadReason.Manual) == null &&
                Read(other) is { Blocks: [Table] }, "Only numeric versions 1 through 3 allow manual recovery without a refresh hint");
        }
        That(!Mail.CanRefreshHtml(owner, key, old with { CanRequestHtml = false }) &&
            !Mail.CanRefreshHtml(owner, key, old with { CanRequestHtml = false, NeedsHtmlRefresh = true }) &&
            !reader.RequestHtml(here, old) && !reader.RequestHtml(here, old, expanded: true) &&
            !reader.RequestHtml(here, old, senderRule: true), "Opening, expanding and sender actions leave the layout alone");
        var plain = old with { ReaderHtml = null, CanRequestHtml = false, FormatSender = "orders@example.org" };
        That(reader.RequestHtml(here, plain, senderRule: true) && reader.PendingHtml(here, old) == null,
            "A queued sender rule cannot download a newly revealed manual-only layout");
        reader.Loaded(key, [old]);
        var confirmed = old with { NeedsHtmlRefresh = true };
        That(!reader.HasPendingHtml && reader.RequestHtml(here, confirmed), "Both flags still allow an automatic refresh");
        reader.Loaded(key, [old]);
        That(!reader.HasPendingHtml && reader.BeginHtml(here, old, MessageLoadReason.Automatic) == null &&
            reader.BeginHtml(here, old, MessageLoadReason.SenderRule) == null && calls == 0,
            "A local reread clears queued downloads when only manual recovery remains");

        var first = reader.BeginHtml(here, old, MessageLoadReason.Manual) ?? throw new InvalidOperationException("Expected a manual refresh");
        That(!reader.RequeueHtml(here, first, old), "A redraw cannot replay the click");
        await Fails("unavailable", () => store.LoadMessage(owner, key, old, "synthetic", attempt: first));
        var failed = old with { HtmlRefreshIssue = "unavailable" };
        reader.Loaded(key, [failed]);
        That(calls == 1 && Read(failed) is { Blocks: [Table] } && Mail.CanRefreshHtml(owner, key, failed) &&
            !reader.RequestHtml(here, failed, expanded: true), "Failure preserves the table and waits for a retry");
        var hydration = reader.Hydrating(here, failed) ?? throw new InvalidOperationException("Expected the opened receipt");
        var retry = reader.BeginHtml(here, failed, MessageLoadReason.Manual) ?? throw new InvalidOperationException("Expected a retry");
        var result = await store.LoadMessage(owner, key, failed, "synthetic", attempt: retry);
        var cached = Letter(table.Replace("Collect", Anchor), formattedLinks: new[] { Target(0) }, htmlVersion: 4)
            with { Revision = "r2", Pictures = old.Pictures! with { Version = "updated" } };
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [cached]);
        var now = ConversationVisit.Of(store, key, results, reader)!;
        reader.RememberHydrated(hydration, now, result.ReaderImageVersion);
        That(calls == 2 && !reader.IncludeHydrated(now, cached) && reader.BeginHtml(here, failed, MessageLoadReason.Manual) == null &&
            !Mail.CanRefreshHtml(owner, key, cached) && Read(cached)!.Links.Resolve(cached, cached, 0)?.OriginalString == Url,
            "The updated link works, but a new visit accepts neither the previous click nor its image permissions");
    }

    private static async Task QueuedFormatting()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        var flagged = old with { Revision = "r2", Starred = !old.Starred };
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        int calls = 0;
        var limit = TimeSpan.FromSeconds(10);
        await using var mail = new Mail(new Script().On("sync", _ =>
        {
            started.SetResult();
            That(release.Wait(limit), "The first account pull was released");
            return new SyncPage(false, 0);
        }).On("loadMessage", request =>
        {
            calls++;
            That(request.GetProperty("messageRevision").GetString() == "r2", "The download uses the latest revision");
            return new SyncPage(false, 1);
        }));
        var reader = new ReaderVisit();
        var list = new SearchSession();
        ConversationVisit Here() => ConversationVisit.Of(mail, key, list, reader)!;
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        That(reader.RequestHtml(Here(), old), "An explicit open requests the original body");
        reader.Take(key);
        var sync = mail.Sync(owner.Id, "synthetic");
        try
        {
            await started.Task.WaitAsync(limit);
            var first = reader.BeginHtml(Here(), old, MessageLoadReason.Automatic)!;
            using var panel = new CancellationTokenSource();
            var queued = mail.LoadMessage(owner, key, old, "synthetic", panel.Token, first);
            reader.Loaded(key, [flagged]);
            panel.Cancel();
            await Canceled(queued.WaitAsync(limit));
            That(calls == 0 && !reader.RequeueHtml(Here() with { Selection = 7 }, first, flagged) &&
                !reader.RequeueHtml(Here(), first, flagged with { Id = "other" }) &&
                !reader.RequeueHtml(Here(), first, flagged with { ContentVersion = "other" }),
                "A canceled request cannot move to another selection, letter or replacement");
            That(reader.RequeueHtml(Here(), first, flagged), "A flag change before dispatch can resume");
            var next = reader.BeginHtml(Here(), flagged, MessageLoadReason.Automatic)!;
            That(!reader.RequeueHtml(Here(), first, flagged), "The old panel cannot release the newer request");
            release.Set();
            await mail.LoadMessage(owner, key, flagged, "synthetic", attempt: next).WaitAsync(limit);
            That(calls == 1 && !reader.RequeueHtml(Here(), next, flagged) && !reader.HasPendingHtml,
                "A request that reached the engine cannot repeat");
        }
        finally { release.Set(); }
        await sync.WaitAsync(limit);
    }

    private static async Task InterruptedFormatting()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        using var panel = new CancellationTokenSource();
        using var next = new CancellationTokenSource();
        int calls = 0;
        await using var mail = new Mail(new Script().On("loadMessage", _ =>
        {
            (++calls == 1 ? panel : next).Cancel();
            throw new OperationCanceledException();
        }));
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(here, old), "The original receipt is open");
        var attempt = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        await Canceled(mail.LoadMessage(owner, key, old, "synthetic", panel.Token, attempt));
        That(!reader.RequeueHtml(here, attempt, old with { ContentVersion = "different" }) &&
            !reader.RequeueHtml(here, attempt, old with { NeedsHtmlRefresh = false }) &&
            reader.RequeueHtml(here, attempt, old), "Only the interrupted layout can resume after leaving the panel");
        var retry = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        await Canceled(mail.LoadMessage(owner, key, old, "synthetic", next.Token, retry));
        That(calls == 2 && !reader.RequeueHtml(here, retry, old) && !reader.HasPendingHtml,
            "Repeated redraws do not start a download loop");
    }

    private static async Task RecoverFormatting(string failure, string again)
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var other = owner with { Id = "b", Email = "other@example.org" };
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        var flagged = old with { Revision = "r2", Starred = true };
        var clock = new Clock(1_800_000_000);
        var status = new MailStatus(0, false, false, false, 0, null);
        int calls = 0;
        Func<object> page = () => new SyncPage(false, 1);
        await using var mail = new Mail(new Script()
            .On("sync", _ => page())
            .On("status", _ => status)
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("loadMessage", request =>
            {
                That(request.GetProperty("messageRevision").GetString() == (++calls == 1 ? old.Revision : flagged.Revision),
                    "Retry uses the latest flags of the same receipt");
                throw new MailException(calls == 1 ? failure : again);
            }));
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("synthetic"), clock);
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(here, old), "The original receipt is open");
        reader.Take(key);
        var first = reader.BeginHtml(here, old, MessageLoadReason.Automatic, owner)!;
        async Task Redraw()
        {
            // This read reached the engine before the failure. Its status arrives afterwards.
            if (calls != 0) return;
            await Fails(failure, () => mail.LoadMessage(owner, key, old, "synthetic", attempt: first));
            That(reader.WaitForHtmlRead(here, first, old, owner, pump, failure), "No offline status is needed");
            reader.Loaded(key, [flagged]);
        }
        Task Check(Account account)
        {
            pump.RequestRefresh([account]);
            return pump.Run([account], Redraw, default);
        }
        int ready = 0;
        pump.MailboxChecked += id =>
        {
            if (id == owner.Id && reader.PendingHtml(here, flagged, owner) == MessageLoadReason.Automatic) ready++;
        };
        await Check(owner);
        page = () => new SyncPage(false, 0);
        await Check(other);
        That(reader.PendingHtml(here, flagged, owner) == null, "A different mailbox cannot release the request");
        await Check(owner with { Email = "replacement@example.org" });
        page = () => throw new MailException("offline");
        await Check(owner);
        page = () => new { more = false, changed = 0, partial = true };
        await Check(owner);
        page = () => new SyncPage(false, 0);
        status = status with { Offline = true };
        await Check(owner);
        page = () => new SyncPage(false, 0, Incomplete: true);
        status = status with { Offline = false, RetryAfter = clock.Now + 30 };
        await Check(owner);
        That(pump.PausedUntil(owner.Id) != null && ready == 0 && calls == 1 &&
            !reader.RequestHtml(here, flagged, expanded: true) &&
            reader.BeginHtml(here, flagged, MessageLoadReason.Automatic, owner) == null,
            "A stale, unrelated, failed, partial, offline or paused read cannot retry");
        clock.Now += 30;
        That(reader.PendingHtml(here, flagged, owner) == null, "Expiry alone does not prove recovery");
        status = status with { RetryAfter = null, Incomplete = true, HistoryPending = true };
        await Check(owner);
        That(ready == 1 && reader.PendingHtml(here, flagged, other) == null &&
            reader.PendingHtml(here, flagged, owner with { Email = "replacement@example.org" }) == null &&
            reader.PendingHtml(here with { Selection = 12 }, flagged, owner) == null,
            "A healthy import releases only the original mailbox and visit");
        var retry = reader.BeginHtml(here, flagged, MessageLoadReason.Automatic, owner)!;
        await Fails(again, () => mail.LoadMessage(owner, key, flagged, "synthetic", attempt: retry));
        That(!reader.WaitForHtmlRead(here, retry, flagged, owner, pump, again), "Both errors share one retry");
        await Check(owner);
        That(ready == 1 && calls == 2 && !reader.HasPendingHtml, "Further reads cannot loop");
    }

    private static async Task ReaderCheckOrder()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var clock = new Clock(1_800_000_000);
        var page = new SyncPage(false, 0);
        ReminderAlert[] mailboxes = [new(owner.Id, true, new string('a', 32), new string('1', 32), true)];
        bool offline = false;
        await using var mail = new Mail(new Script()
            .On("accounts", _ => new[] { owner })
            .On("reminderAlerts", _ => new { mailboxes })
            .On("checkReplies", _ => { offline = true; throw new MailException("offline"); })
            .On("sync", _ => page)
            .On("status", _ => new MailStatus(0, false, false, offline, 0, null))
            .On("deliverySchedule", _ => new Dictionary<string, long>()));
        Func<Account, bool>? ready = null;
        SyncPump pump = null!;
        pump = new SyncPump(mail, (_, _) =>
        {
            // The receipt can hit an outage while a prior check is still getting its token.
            ready ??= pump.AfterHealthyRead(owner);
            return Task.FromResult("synthetic");
        }, clock) { Interval = TimeSpan.FromMinutes(5) };
        Task Check()
        {
            pump.RequestRefresh([owner]);
            return pump.Run([owner], () => Task.CompletedTask, default);
        }
        await Check();
        That(ready != null && !ready(owner), "The check began before the reader failed");
        page = new SyncPage(false, 0, Incomplete: true, ResumeAt: clock.Now + 12);
        await Check();
        clock.Now += 12;
        That(!ready!(owner), "A budget deadline alone does not demonstrate recovery");
        page = new SyncPage(false, 0, Incomplete: true);
        await Check();
        That(ready(owner), "The next healthy read can release the receipt");
        // A covered window can miss its chance to load before going offline again.
        clock.Now += 90;
        pump.AwaitReplies([owner.Id]);
        await pump.Run([owner], () => Task.CompletedTask, default);
        That(offline, "The follow-up check actually ran");
        That(!ready(owner), "The newer failed reply check supersedes the earlier successful read");
        offline = false;
        await Check();
        That(ready(owner), "The next healthy read still releases the unspent request");
    }

    private static async Task RecoveryScope()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        await using var mail = new Mail(new Script());
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("synthetic"));
        var reader = new ReaderVisit();
        foreach (var changed in new[] { old with { NeedsHtmlRefresh = false }, old with { ContentVersion = "replacement" },
            old with { ContentVersion = null, Revision = "body" },
            old with { HtmlRefreshIssue = "tooLarge" }, old with { ReaderHtml = "<p>Cached</p>" } })
        {
            reader.Start(key);
            reader.Loaded(key, [old]);
            var here = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
            That(!reader.RequestHtml(here, old), "Selection alone does not queue formatting");
            reader.Open(key);
            That(reader.RequestHtml(here, old), "Open queues the receipt");
            reader.Take(key);
            var attempt = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
            That(!reader.WaitForHtmlRead(here, attempt, old, owner, pump, "unauthorized") &&
                !reader.WaitForHtmlRead(here, attempt, changed, owner, pump, "rateLimited") &&
                reader.WaitForHtmlRead(here, attempt, old, owner, pump, "rateLimited"), "Only the eligible copy can wait");
            reader.Loaded(key, [changed]);
            reader.Loaded(key, [old]);
            That(!reader.HasPendingHtml, "Restoring a removed permission or replaced copy cannot resurrect a retry");
            reader.Cancel();
            That(!reader.WaitForHtmlRead(here, attempt, old, owner, pump, "offline"), "The old visit has ended");
        }
        reader.Start(key);
        reader.Loaded(key, [old]);
        var current = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(current, old, expanded: true), "Explicit disclosure also qualifies");
        var expanded = reader.BeginHtml(current, old, MessageLoadReason.Automatic)!;
        That(reader.WaitForHtmlRead(current, expanded, old, owner, pump, "offline"), "The disclosed letter can wait");
        reader.Start(key);
        reader.Loaded(key, [old]);
        current = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(!reader.HasPendingHtml, "Returning to the same thread starts a fresh visit");
        var manual = reader.BeginHtml(current, old, MessageLoadReason.Manual)!;
        That(!reader.WaitForHtmlRead(current, manual, old, owner, pump, "offline") && !reader.HasPendingHtml,
            "Manual attempts stay manual");
    }

    private static async Task ChangedFormatting()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        var fresh = old with { Revision = "r2", Starred = !old.Starred };
        int calls = 0;
        await using var mail = new Mail(new Script().On("loadMessage", request =>
        {
            That(request.GetProperty("messageRevision").GetString() == (++calls == 1 ? old.Revision : fresh.Revision),
                "The second request uses the updated revision");
            throw new MailException("conflict");
        }));
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(here, old), "The original receipt is open");
        var attempt = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        await Fails("conflict", () => mail.LoadMessage(owner, key, old, "synthetic", attempt: attempt));
        reader.Loaded(key, [fresh]);
        That(!reader.RequeueHtml(here, attempt, old) &&
            !reader.RequeueHtml(here, attempt, fresh with { ContentVersion = null }) &&
            !reader.RequeueHtml(here, attempt, fresh with { ContentVersion = "other" }) &&
            !reader.RequeueHtml(here, attempt, fresh with { HtmlRefreshIssue = "tooLarge" }) &&
            reader.RequeueHtml(here, attempt, fresh), "A flag change can resume only the original copy");
        var retry = reader.BeginHtml(here, fresh, MessageLoadReason.Automatic)!;
        await Fails("conflict", () => mail.LoadMessage(owner, key, fresh, "synthetic", attempt: retry));
        That(calls == 2 && !reader.RequeueHtml(here, retry, fresh with { Revision = "r3" }) && !reader.HasPendingHtml,
            "Repeated flag changes cannot cause unbounded downloads");
    }

    private static async Task CompletedFormatting()
    {
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var key = new ThreadKey("a", "t");
        var old = Letter(null, true) with { ContentVersion = "body" };
        using var panel = new CancellationTokenSource();
        await using var mail = new Mail(new Script().On("loadMessage", _ =>
        {
            panel.Cancel();
            return new { more = false, changed = 1, readerImageVersion = "invoice" };
        }));
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        var here = ConversationVisit.Of(mail, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(here, old), "The original receipt is open");
        var attempt = reader.BeginHtml(here, old, MessageLoadReason.Automatic)!;
        var result = await mail.LoadMessage(owner, key, old, "synthetic", panel.Token, attempt);
        That(result.ReaderImageVersion == "invoice" && !reader.RequeueHtml(here, attempt, old),
            "Removing the old panel after dispatch keeps the saved version and cannot start a second download");
    }

    private static async Task HydratedImages()
    {
        var key = new ThreadKey("a", "t");
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        var old = Letter(null, true) with { Pictures = null };
        var fresh = Letter("<p>Receipt</p>") with { Revision = "new" };
        var neighbor = fresh with { Id = "neighbor" };
        await using var store = new Mail(new Script().On("loadMessage", request =>
        {
            That(request.GetProperty("messageId").GetString() == old.Id, "Fetch the requested UID");
            return new { changed = 1, more = false, readerImageVersion = "v" };
        }));
        await using var otherStore = new Mail(new Script());
        var reader = new ReaderVisit();
        var results = new SearchSession();
        ConversationVisit Here() => ConversationVisit.Of(store, key, results, reader)!;
        reader.Start(key);
        reader.Loaded(key, [old]);
        That(reader.Hydrating(Here(), old) == null, "A list preview cannot pass on an open");
        reader.Open(key);
        That(reader.RequestHtml(Here(), old) && reader.BeginHtml(Here(), old, MessageLoadReason.Automatic) != null,
            "The opened receipt needs formatting");
        reader.Take(key);
        var origin = Here();
        var request = reader.Hydrating(origin, old)!;
        var version = (await store.LoadMessage(owner, key, old, "synthetic")).ReaderImageVersion;
        reader.RememberHydrated(request, Here(), version);
        That(version == "v" && !reader.IncludeHydrated(Here(), fresh), "Wait for the reread");
        reader.Loaded(key, [fresh, neighbor]);
        foreach (var wrong in new[] { origin with { Store = otherStore }, origin with { List = 1 }, origin with { Selection = 1 },
            origin with { Thread = new("a", "other") }, origin with { Thread = new("b", "t") } })
            That(!reader.IncludeHydrated(wrong, fresh), "A different workspace, list or selection cannot inherit the open");
        foreach (var wrong in new[] { neighbor, fresh with { AccountId = "b" }, fresh with { ThreadId = "other" },
            fresh with { Pictures = null }, fresh with { Pictures = fresh.Pictures! with { Version = "V" } } })
            That(!reader.IncludeHydrated(Here(), wrong), "Require the exact account, thread, UID and layout");
        var images = new PictureRequest();
        That(!images.Sends(new(true, false), true, active: false) && !reader.Includes(key, fresh) &&
            reader.IncludeHydrated(Here(), fresh) && reader.Includes(key, fresh) && !reader.Includes(key, neighbor),
            "After focus loss only the late matching receipt joins the open on return");
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        request = reader.Hydrating(Here(), old)!;
        reader.Loaded(key, [fresh, neighbor]);
        foreach (var wrong in new string?[] { null, "", "V", "v " })
        {
            reader.RememberHydrated(request, Here(), wrong);
            That(!reader.IncludeHydrated(Here(), fresh), "No fallback when the engine omits or changes the version");
        }
        reader.RememberHydrated(request, Here(), version);
        That(reader.IncludeHydrated(Here(), fresh) && !reader.Includes(key, neighbor), "The local read may finish first");
        bool Sends(ReaderImagePolicy? policy, bool active = true) =>
            images.Sends(policy, reader.Reads(key) && reader.Includes(key, fresh), active);
        That(Sends(new(true, false)) && !Sends(null) && !Sends(new(false, false)) && !Sends(new(true, true)) &&
            !Sends(new(true, false), false), "The active window and automatic image policy still apply");
        var replaced = fresh with { Pictures = fresh.Pictures! with { Version = "next" } };
        reader.Loaded(key, [replaced]);
        That(!reader.Includes(key, replaced) && !reader.IncludeHydrated(Here(), fresh),
            "A later replacement stays blocked and the superseded layout cannot be readmitted");
        reader.Cancel();
        reader.RememberHydrated(request, Here(), version);
        That(!reader.IncludeHydrated(Here(), fresh), "Leaving ends the request");
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [old]);
        reader.Loaded(key, [fresh]);
        reader.RememberHydrated(request, Here(), version);
        That(!reader.IncludeHydrated(Here(), fresh) && !reader.Includes(key, fresh),
            "Reopening the same conversation cannot adopt the earlier result");
    }

    private static async Task RefreshIssues()
    {
        var key = new ThreadKey("a", "t");
        var owner = new Account("a", "gmail", "sam@example.org", "Sam", [], "", false);
        int retries = 0;
        await using var store = new Mail(new Script().On("loadMessage", _ =>
        {
            retries++;
            return new { more = false, changed = 0 };
        }));
        foreach (var (issue, reason) in new[] { ("notFound", "found"), ("tooLarge", "too large"), ("unavailable", "unavailable") })
        {
            var old = Letter(null, true, htmlRefreshIssue: issue);
            var reader = new ReaderVisit();
            reader.Start(key);
            reader.Open(key);
            reader.Loaded(key, [old]);
            That(old.Body == "Text receipt" && Mail.HtmlRefreshReason(old.HtmlRefreshIssue).Contains(reason) &&
                !Wire.Encode(old).Contains("htmlRefreshIssue"), "Keep the saved text and explain the failure locally");
            var here = ConversationVisit.Of(store, key, new SearchSession(), reader);
            That(!reader.RequestHtml(here, old) && !reader.RequestHtml(here, old, expanded: true) &&
                Mail.CanRefreshHtml(owner, key, old), "Neither open nor expansion retries a permanent failure");
            That((await store.LoadMessage(owner, key, old, "synthetic")).ReaderImageVersion == null,
                "A manual retry is allowed, with no implied picture version");
        }
        That(retries == 3, "One manual request per issue");
    }

    private static async Task Sender()
    {
        var key = new ThreadKey("a", "t");
        const string address = "Orders+Tea@example.org";
        var message = Letter(null, formatSender: address) with { Pictures = null, From = "other@example.org" };
        That(Mail.FormattingAddress(key, message) == address && !Wire.Encode(message).Contains(address),
            "Keep the exact eligible address even without pictures");
        foreach (var wrong in new[] { message with { FormatSender = null }, message with { FormatSender = " " },
            message with { AccountId = "b" }, message with { ThreadId = "other" }, message with { ReaderHtml = "<p>Ready</p>" },
            message with { Folder = "drafts" }, message with { Labels = ["spoke:body-unavailable"] } })
            That(Mail.FormattingAddress(key, wrong) == null, "No exception offered for unrelated, incomplete or already formatted mail");
        await using var store = new Mail(new Script());
        var reader = new ReaderVisit();
        reader.Start(key);
        reader.Open(key);
        reader.Loaded(key, [message]);
        var here = ConversationVisit.Of(store, key, new SearchSession(), reader)!;
        That(reader.RequestHtml(here, message, senderRule: true) && reader.PendingHtml(here, message) == null,
            "Wait for the rule to expose the saved layout or download eligibility");
        var eligible = message with { FormatSender = null, CanRequestHtml = true };
        var neighbor = eligible with { Id = "other" };
        reader.Loaded(key, [eligible, neighbor]);
        That(reader.PendingHtml(here, eligible) == MessageLoadReason.SenderRule && reader.PendingHtml(here, neighbor) == null &&
            reader.PendingHtml(here, eligible with { Revision = "different" }) == null &&
            reader.BeginHtml(here, neighbor, MessageLoadReason.SenderRule) == null,
            "A rule opens only the clicked letter, even if neither copy has strong formatting hints");
        var first = reader.BeginHtml(here, eligible, MessageLoadReason.SenderRule)!;
        That(first != null && reader.BeginHtml(here, eligible, MessageLoadReason.SenderRule) == null &&
            reader.RequeueHtml(here, first, eligible) && reader.PendingHtml(here, eligible) == MessageLoadReason.SenderRule &&
            reader.BeginHtml(here, eligible, MessageLoadReason.SenderRule) != null,
            "A saved sender rule survives a redraw even though the reader no longer offers to save it");
        var complete = eligible with { CanRequestHtml = false };
        foreach (var current in new[] { complete, eligible, complete with { NeedsHtmlRefresh = true } })
        {
            That(reader.RequestHtml(here, message, senderRule: true), "Another click can use a cached layout");
            var cached = current with { ReaderHtml = "<p>Cached</p>" };
            reader.Loaded(key, [cached]);
            That(!reader.HasPendingHtml && reader.BeginHtml(here, cached, MessageLoadReason.SenderRule) == null,
                "A cached layout clears the sender request even if one flag remains");
        }
    }
}
