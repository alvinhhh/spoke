using System.Globalization;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;

namespace Spoke.Desktop;

// Only the core's regenerated fragment is accepted. The layout contains text, numbers and
// picture and link ordinals. No markup, resource address or sender-supplied type reaches WinUI.
internal sealed class FormattedBody
{
    private const string SuperscriptDigits = "⁰¹²³⁴⁵⁶⁷⁸⁹";
    private const string SubscriptDigits = "₀₁₂₃₄₅₆₇₈₉";
    internal enum WhiteSpace { Normal, PreLine, PreWrap }
    internal readonly record struct Style(int Flags, int Size, string Align, WhiteSpace Spacing = WhiteSpace.Normal,
        bool Underline = false, bool Strike = false, int Heading = 0, int Indent = 0, int? LinkIndex = null,
        (string Digits, int Size)? Script = null);
    internal abstract record Block;
    internal sealed record Span(string Text, Style Style);
    internal sealed record Paragraph(List<Span> Parts, Style Style) : Block;
    internal sealed record Picture(int Index, int Width, int? Height, string Align, int? LinkIndex) : Block
    {
        internal string? AdjacentTitle { get; set; }

        internal string Fallback(string? alt)
        {
            string label = alt?.Trim() ?? "";
            return LinkIndex == null && AdjacentTitle != null && Spaces.Replace(label, " ") == AdjacentTitle
                ? "" : label;
        }
    }
    internal sealed record Rule : Block;
    internal sealed record Blank : Block;
    internal sealed record Cell(int Row, int Column, int Rows, int Columns, List<Block> Content,
        bool Header = false, bool Footer = false);
    internal sealed record ReceiptColumns(string[] Labels, int TotalsStart)
    {
        internal string? Label(int index, Cell cell) =>
            index >= Labels.Length && index < TotalsStart ? Labels[cell.Column] : null;

        // Each detail occupies one pair. Totals supply both halves themselves.
        internal (int Row, int Column)? Position(int index, bool beside)
        {
            if (index < Labels.Length) return null;
            int details = TotalsStart - Labels.Length;
            int offset = index - TotalsStart;
            int line = offset < 0 ? index - Labels.Length : details + offset / 2;
            int column = offset < 0 ? 1 : offset % 2;
            return beside ? (line, column) : (line * 2 + column, 0);
        }
    }
    internal enum TableMode { Wide, Stacked, SideBySide }
    internal sealed record Table(int Rows, int Columns, List<Cell> Cells) : Block
    {
        private List<Cell>? grouped;
        internal IReadOnlyList<Cell> ReadingOrder() => grouped ?? Cells;
        internal ReceiptColumns? Receipt { get; private set; }

        internal TableMode Mode(double width, double scale, int minimum) =>
            width >= minimum * scale ? TableMode.Wide :
            Receipt != null && width >= 200 * scale ? TableMode.SideBySide : TableMode.Stacked;

        // Only repeat plain column names. Keep the original controls for every
        // value and for the label and amount of each trailing summary.
        internal void IdentifyReceipt()
        {
            if (Columns is < 3 or > 6 || Cells.Count <= Columns || !Cells[0].Header) return;
            static string? ShortText(Cell cell)
            {
                Paragraph? line = null;
                foreach (var block in cell.Content)
                {
                    if (block is Blank || block is Paragraph space &&
                        space.Parts.All(part => string.IsNullOrWhiteSpace(part.Text))) continue;
                    if (block is not Paragraph p || line != null || p.Parts.Any(part => part.Style.LinkIndex != null))
                        return null;
                    line = p;
                }
                if (line == null || line.Parts.Sum(part => part.Text.Length) > 64) return null;
                string text = string.Concat(line.Parts.Select(part => part.Text)).Trim();
                if (text.Length is 0 or > 32 || text.Any(char.IsControl)) return null;
                return Spaces.Replace(text.Replace('\u00a0', ' '), " ");
            }
            static string? ShortLabel(Cell cell) =>
                ShortText(cell) is { } text && text.Any(char.IsLetter) ? text : null;

            var labels = new string[Columns];
            for (int i = 0; i < Columns; i++)
            {
                var cell = Cells[i];
                if (!cell.Header || cell.Footer || cell.Row != Cells[0].Row || cell.Column != i || cell.Columns != 1 ||
                    ShortLabel(cell) is not { } label || labels.Contains(label, StringComparer.OrdinalIgnoreCase)) return;
                labels[i] = label;
            }

            static bool TotalLabel(string? text) => text?.TrimEnd(':', ' ').ToLowerInvariant() is
                "total" or "subtotal" or "grand total" or "shipping" or "handling" or "tax" or "sales tax";

            var numeric = new bool[Columns];
            var commonAmounts = Enumerable.Repeat(true, Columns).ToArray();
            int totals = Cells.Count;
            bool hasAmount = false;
            for (int start = Columns; start < Cells.Count;)
            {
                int end = start + 1;
                while (end < Cells.Count && Cells[end].Row == Cells[start].Row) end++;
                var first = Cells[start];
                var last = Cells[end - 1];
                // A statement can leave the date empty for the next debit or
                // credit. Only treat padding as a total with evidence from
                // the earlier quantities and amounts, or explicit markup.
                var label = end - start == 2 ? ShortLabel(first) : null;
                bool summary = first.Columns > 1 || first.Header || first.Footer ||
                    (last.Column == Columns - 1 && TotalLabel(label) &&
                     (first.Column == 0 ? numeric.AsSpan(1, Columns - 2).Contains(true) : numeric[first.Column]));
                if (label != null && summary && commonAmounts[last.Column] && (!last.Header || last.Footer) &&
                    (Classify(last, null) == Caption.Amount ||
                        string.Equals(ShortText(last), "Free", StringComparison.OrdinalIgnoreCase)))
                {
                    totals = Math.Min(totals, start);
                }
                else
                {
                    if (totals != Cells.Count || end - start < 2) return;
                    bool priced = false, described = false;
                    bool continuation = first.Column > 0 && numeric[first.Column] && numeric[last.Column];
                    // Keep a heading for each amount when rows alternate
                    // between separate Debit and Credit columns.
                    int column = 0;
                    for (int i = start; i < end; i++)
                    {
                        var cell = Cells[i];
                        if ((cell.Header && !cell.Footer) || cell.Columns != 1 || cell.Content.Any(b => b is Table or Rule)) return;
                        while (column < cell.Column) commonAmounts[column++] = false;
                        column++;
                        var kind = Classify(cell, null);
                        if (kind == Caption.Amount)
                        {
                            numeric[cell.Column] = priced = hasAmount = true;
                            continue;
                        }
                        string? text = ShortText(cell);
                        if (i == end - 1 && string.Equals(text, "Free", StringComparison.OrdinalIgnoreCase))
                        {
                            priced = true;
                            continue;
                        }
                        commonAmounts[cell.Column] = false;
                        if (decimal.TryParse(text?.Replace(',', '.'), NumberStyles.AllowDecimalPoint,
                            CultureInfo.InvariantCulture, out _)) numeric[cell.Column] = true;
                        else if (numeric[cell.Column] && commonAmounts[last.Column] && TotalLabel(text)) return;
                        else if (kind.HasFlag(Caption.Name) || cell.Content.Any(b => b is Picture)) described = true;
                    }
                    while (column < Columns) commonAmounts[column++] = false;
                    if (!priced || (!described && !continuation)) return;
                }
                start = end;
            }
            if (hasAmount) Receipt = new(labels, totals);
        }

        // Keep the original picture for loading and accessibility. Only an
        // exact match with a visible item name can replace its fallback.
        internal void PairTitles()
        {
            static void Pair(Picture photo, IEnumerable<Block> blocks)
            {
                if (photo.LinkIndex != null || blocks.FirstOrDefault(b => b is not Blank) is not Paragraph title) return;
                string text = string.Concat(title.Parts.Select(part => part.Text)).Trim();
                if (text.Length is 0 or > 512 || !text.Any(char.IsLetter)) return;
                photo.AdjacentTitle = Spaces.Replace(text, " ");
            }

            if (grouped != null)
            {
                for (int i = 0; i + 1 < grouped.Count; i++)
                    if (Photo(grouped[i]) is { } photo) Pair(photo, grouped[i + 1].Content);
                return;
            }
            if (Columns is < 2 or > 4) return;
            foreach (var row in Cells.GroupBy(c => c.Row))
            {
                var first = row.First();
                if (first.Column != 0 || first.Content is not [Picture picture, ..] ||
                    row.Count() != Columns || row.Any(c => c.Rows != 1 || c.Columns != 1) ||
                    Classify(row.Last(), null) != Caption.Amount) continue;
                if (first.Content.Count > 1) Pair(picture, first.Content.Skip(1));
                else if (Columns > 2) Pair(picture, row.ElementAt(1).Content);
            }
        }

        // Commit the alternative traversal only if the entire grid consists of
        // complete product bands. A trailing summary can change the meaning of a row.
        internal void GroupPhotos(string?[] names)
        {
            if (Rows < 2 || Columns < 2 || Photo(Cells[0]) == null) return;
            var rows = Cells.GroupBy(c => c.Row).Select(group => group.ToArray()).ToArray();
            if (rows.Length != Rows) return;
            for (int i = 0; i < rows.Length; i++)
            for (int j = 0; j < rows[i].Length; j++)
            {
                var cell = rows[i][j];
                if (cell.Rows != 1 || cell.Columns != 1 || cell.Row != i || cell.Column != j) return;
            }

            var order = new List<Cell>(Cells.Count);
            for (int row = 0; row < rows.Length;)
            {
                var photos = rows[row++];
                if (row >= rows.Length) return;
                var captions = rows[row++];
                var prices = row < rows.Length && Photo(rows[row][0]) == null ? rows[row++] : null;
                // Empty cells were removed during parsing. Only the last band
                // can have fewer products, with the same trailing gap on every row.
                if ((photos.Length != Columns && row != rows.Length) || photos.Length != captions.Length ||
                    (prices != null && photos.Length != prices.Length)) return;
                // Require one interpretation shared by every column. In particular,
                // a bare amount can never pair with a label, even one containing digits.
                var common = prices != null ? Caption.Name : Caption.Product | Caption.PricedName | Caption.Amount;
                for (int column = 0; column < photos.Length; column++)
                {
                    var photo = photos[column];
                    var caption = captions[column];
                    if (Photo(photo) is not { } picture) return;
                    // Order details often share one destination across the row.
                    int? link = picture.LinkIndex;
                    if (link != null && photos.Count(cell => Photo(cell)?.LinkIndex == link) != 1) link = null;
                    common &= Classify(caption, names[picture.Index], link);
                    if (common == Caption.Invalid) return;
                    order.Add(photo);
                    order.Add(caption);
                    if (prices != null)
                    {
                        var price = prices[column];
                        if (Classify(price, null) != Caption.Amount) return;
                        order.Add(price);
                    }
                }
            }
            grouped = order;
        }

        private static Picture? Photo(Cell cell)
        {
            Picture? photo = null;
            foreach (var block in cell.Content)
            {
                if (block is Blank) continue;
                if (block is not Picture picture || photo != null) return null;
                photo = picture;
            }
            return photo;
        }

        // Arbitrary three-letter prefixes also match labels such as "TAX 2".
        private const string Code = @"(?:USD|CAD|AUD|NZD|EUR|GBP|CHF|JPY|CNY|INR|HKD|SGD|SEK|NOK|DKK|MXN|PLN|BRL|ZAR|CZK|KRW|TWD|kr|zł|Kč)";
        private const string Symbol = @"[A-Z]{0,2}\p{Sc}";
        private const string RaisedDigit = "[" + SuperscriptDigits + "]";
        private const string Fraction = @"(?:\d\d|" + RaisedDigit + "{2})" + RaisedDigit + "?";
        // Whole prices can have a footnote too. Require a currency or a decimal separator.
        private const string NumberText = @"\d+(?:[.,'’ \u00a0\u202f]\d{2,3})*(?:[., \u00a0\u202f]?" +
            RaisedDigit + "{2})?" + RaisedDigit + "?";
        private static readonly Regex Price = new(
            $@"(?:\A|\s)[-+−(]?(?:{Symbol}\s*[-+−]?{NumberText}(?:\s*{Code})?|{Code}\s*{NumberText}|{NumberText}\s*(?:{Symbol}|{Code})|\d+[.,]{Fraction})\)?\z",
            RegexOptions.NonBacktracking);

        [Flags]
        private enum Caption { Invalid = 0, Name = 1, Product = 2, PricedName = 4, Amount = 8 }

        private static Caption Classify(Cell cell, string? alt, int? photoLink = null)
        {
            var text = new System.Text.StringBuilder();
            int linkedLetter = -1;
            foreach (var block in cell.Content)
            {
                if (block is Blank) continue;
                if (block is not Paragraph paragraph) return Caption.Invalid;
                if (text.Length > 0) text.Append(' ');
                foreach (var part in paragraph.Parts)
                {
                    if (part.Text.Length > 512 - text.Length) return Caption.Invalid;
                    if (linkedLetter < 0 && photoLink != null && part.Style.LinkIndex == photoLink)
                    {
                        for (int i = 0; i < part.Text.Length; i++)
                            if (char.IsLetter(part.Text[i])) { linkedLetter = text.Length + i; break; }
                    }
                    text.Append(part.Text);
                }
            }
            string value = text.ToString().TrimEnd();
            var price = Price.Match(value);
            int end = price.Success ? price.Index : value.Length;
            string title = value[..end].Trim();
            if (title.Length == 0) return price.Success ? Caption.Amount : Caption.Invalid;
            if (!title.Any(char.IsLetter)) return Caption.Invalid;
            // A currency conversion is still an amount, not a product name.
            if (price.Success && Price.Match(title.TrimEnd(' ', '/', '|', '·')) is { Success: true, Index: 0 })
                return Caption.Invalid;
            var kind = Caption.Name;
            if (price.Success) kind |= Caption.PricedName;
            if ((linkedLetter >= 0 && linkedLetter < end) ||
                (title.Count(char.IsLetter) >= 2 && title.Equals(alt?.Trim(), StringComparison.OrdinalIgnoreCase)))
                kind |= Caption.Product;
            return kind;
        }

        // Short labels, quantities, thumbnails and prices can use their natural width.
        // Leave at least one flexible track for descriptions and spanning headings.
        internal int[] CompactWidths()
        {
            var widths = new int[Columns];
            var labels = new bool[Columns];
            foreach (var cell in Cells.Where(c => c.Columns == 1))
            {
                foreach (var block in cell.Content)
                {
                    if (block is Paragraph text && text.Style.Align != "right" &&
                        text.Parts.Any(part => part.Text.Any(char.IsLetter)))
                        labels[cell.Column] = true;
                    int width = block switch
                    {
                        Paragraph p => 12 + p.Style.Indent * 12 + p.Parts.Sum(part => part.Text.Length * part.Style.Size * 2 / 3),
                        Picture picture => picture.Width,
                        Blank => 0,
                        _ => 180
                    };
                    widths[cell.Column] = Math.Max(widths[cell.Column], width);
                }
            }
            if (widths.All(w => w is > 0 and < 180))
            {
                int flexible = 0;
                for (int i = 1; i < Columns; i++)
                    if (labels[i] != labels[flexible] ? labels[i] : widths[i] > widths[flexible]) flexible = i;
                widths[flexible] = 0;
            }
            return [.. widths.Select(w => w >= 180 ? 0 : w)];
        }
    }

    private static readonly Regex Voids = new("<(br|hr|img [^<>]*)>", RegexOptions.NonBacktracking);
    private static readonly Regex Spaces = new(@"[ \r\n\t]+", RegexOptions.NonBacktracking);
    private static readonly Regex HorizontalSpaces = new(@"[ \t]+", RegexOptions.NonBacktracking);
    private readonly HashSet<int> placed = [];
    private bool visible;
    internal List<Block> Blocks { get; } = [];

    internal ReaderLinks Links { get; }

    private FormattedBody(Message message, uint slots)
    {
        Links = new(message, slots);
    }

    internal static FormattedBody? Read(Message message)
    {
        if (message.ReaderHtml is not { Length: > 0 } html || string.IsNullOrWhiteSpace(message.Folder) ||
            message.Folder.Equals("drafts", StringComparison.OrdinalIgnoreCase) ||
            message.Folder.Equals("outbox", StringComparison.OrdinalIgnoreCase) ||
            message.Labels?.Contains("spoke:body-unavailable") == true) return null;
        try
        {
            // Rust escapes text and attributes and balances every tag except the three void elements.
            var root = new XElement("div");
            var parent = root;
            using var xml = XmlReader.Create(new StringReader(Voids.Replace(html, "<$1/>")), new XmlReaderSettings
            {
                ConformanceLevel = ConformanceLevel.Fragment, DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null
            });
            int nodes = 0;
            while (xml.Read())
            {
                if (++nodes > 65536 || xml.Depth > 64 || xml.NamespaceURI.Length != 0) return null;
                switch (xml.NodeType)
                {
                    case XmlNodeType.Element:
                        var tag = xml.Name;
                        if (tag is not ("a" or "div" or "p" or "span" or "h1" or "h2" or "h3" or "h4" or "h5" or "h6" or
                            "blockquote" or "ul" or "ol" or "li" or "dl" or "dt" or "dd" or "pre" or "code" or "kbd" or
                            "samp" or "b" or "strong" or "i" or "em" or "s" or "del" or "u" or "sub" or "sup" or "small" or
                            "table" or "caption" or "thead" or "tbody" or "tfoot" or "tr" or "td" or "th" or "br" or "hr" or "img")) return null;
                        var element = new XElement(tag);
                        while (xml.MoveToNextAttribute())
                        {
                            if (tag == "a" ? xml.Name != "data-spoke-link" :
                                tag == "img" ? xml.Name is not ("src" or "alt" or "width" or "height") :
                                xml.Name != "style" && !(tag is "td" or "th" && xml.Name is "colspan" or "rowspan")) return null;
                            element.SetAttributeValue(xml.Name, xml.Value);
                        }
                        xml.MoveToElement();
                        parent.Add(element);
                        if (!xml.IsEmptyElement) parent = element;
                        break;
                    case XmlNodeType.EndElement:
                        parent = parent.Parent!;
                        break;
                    case XmlNodeType.Text or XmlNodeType.Whitespace or XmlNodeType.SignificantWhitespace:
                        parent.Add(new XText(xml.Value));
                        break;
                    default: return null;
                }
            }
            var body = new FormattedBody(message, LinkSlots(root, html));
            var names = message.ReaderPictures()?.Items.Select(item => item.Alt).ToArray() ?? [];
            body.Flow(root, new(0, 15, "left"), body.Blocks, names);
            // Formatting tags and wrapper tables cost little once flattened. Bound
            // the actual native layout separately from the input document.
            int remaining = 8192;
            CheckLayout(body.Blocks, 0, ref remaining);
            return body.visible ? body : null;
        }
        catch (Exception e) when (e is XmlException or InvalidDataException) { return null; }
    }

    private static void CheckLayout(List<Block> blocks, int depth, ref int remaining)
    {
        if (depth > 10) throw new InvalidDataException();
        foreach (var block in blocks)
        {
            remaining -= block switch
            {
                Paragraph p => 1 + p.Parts.Count,
                Table t => 1 + t.Rows + t.Columns + t.Cells.Count,
                _ => 1
            };
            if (remaining < 0) throw new InvalidDataException();
            if (block is Table table)
                foreach (var cell in table.Cells) CheckLayout(cell.Content, depth + 1, ref remaining);
        }
    }

    // First occurrences follow the core's target order. Repeated anchors may
    // reuse a slot. A malformed mapping leaves all of the label content inert.
    private static uint LinkSlots(XElement root, string html)
    {
        uint slots = 0;
        int previous = -1, offset = 0;
        foreach (var anchor in root.Descendants("a"))
        {
            string? value = (string?)anchor.Attribute("data-spoke-link");
            if (!int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out int slot) ||
                slot is < 0 or >= 32 || value != slot.ToString(CultureInfo.InvariantCulture) ||
                anchor.Ancestors("a").Any() || (!anchor.Descendants("img").Any() && string.IsNullOrWhiteSpace(anchor.Value)))
                return 0;
            // XmlReader decodes character references. Require literal decimal digits on the wire too.
            offset = html.IndexOf("<a", offset, StringComparison.Ordinal);
            if (offset < 0 || !html.AsSpan(offset).StartsWith($"<a data-spoke-link=\"{value}\">", StringComparison.Ordinal))
                return 0;
            offset += 2;
            if ((slots & (1u << slot)) != 0) continue;
            if (slot <= previous) return 0;
            slots |= 1u << slot;
            previous = slot;
        }
        return slots;
    }

    // Keep the system palette and spacing so text stays legible in dark and high contrast themes.
    private Style Apply(XElement element, Style style)
    {
        string tag = element.Name.LocalName;
        style = tag switch
        {
            "a" => style with { LinkIndex = int.TryParse((string?)element.Attribute("data-spoke-link"),
                NumberStyles.None, CultureInfo.InvariantCulture, out int slot) ? Links.IndexFor(slot) : null },
            "h1" or "h2" or "h3" or "h4" or "h5" or "h6" => style with
                { Flags = style.Flags | BodyRun.Bold, Heading = tag[1] - '0', Size = Math.Max(16, 28 - 3 * (tag[1] - '0')) },
            "b" or "strong" or "th" or "dt" => style with { Flags = style.Flags | BodyRun.Bold },
            "em" or "i" => style with { Flags = style.Flags | BodyRun.Italic },
            "pre" or "code" or "kbd" or "samp" => style with
                { Flags = style.Flags | BodyRun.Monospace, Spacing = tag == "pre" ? WhiteSpace.PreWrap : style.Spacing },
            "blockquote" or "dd" or "ol" or "ul" => style with { Indent = Math.Min(4, style.Indent + 1) },
            "s" or "del" => style with { Strike = true },
            "u" => style with { Underline = true },
            "small" => style with { Size = 13 },
            // Script digits already sit above or below the baseline at the surrounding font size.
            "sup" or "sub" => style with
            {
                Script = (tag == "sup" ? SuperscriptDigits : SubscriptDigits, style.Script?.Size ?? style.Size),
                Size = 13
            },
            _ => style
        };
        if (element.Attribute("style") is not { } css) return style;
        foreach (string property in css.Value.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            int split = property.IndexOf(':');
            if (split < 0) continue;
            string value = property[(split + 1)..].Trim();
            style = (property[..split].Trim(), value) switch
            {
                ("text-align", "left" or "center" or "right" or "justify") => style with { Align = value },
                ("font-weight", "bold" or "600" or "700" or "800" or "900") => style with { Flags = style.Flags | BodyRun.Bold },
                ("font-weight", "normal" or "400" or "500") => style with { Flags = style.Flags & ~BodyRun.Bold },
                ("font-style", "italic") => style with { Flags = style.Flags | BodyRun.Italic },
                ("text-decoration", "underline") => style with { Underline = true },
                ("text-decoration", "line-through") => style with { Strike = true },
                ("white-space", "normal") => style with { Spacing = WhiteSpace.Normal },
                ("white-space", "pre-line") => style with { Spacing = WhiteSpace.PreLine },
                ("white-space", "pre" or "pre-wrap") => style with { Spacing = WhiteSpace.PreWrap },
                ("font-size", _) when value.EndsWith("px", StringComparison.Ordinal) &&
                    int.TryParse(value.AsSpan(0, value.Length - 2), NumberStyles.None, CultureInfo.InvariantCulture, out int size)
                    => style with { Size = Math.Clamp(size, 12, 40) },
                _ => style
            };
        }
        return style;
    }

    private static int Number(XElement element, string key, int fallback, int limit) =>
        int.TryParse((string?)element.Attribute(key), NumberStyles.None, CultureInfo.InvariantCulture, out int n)
            ? Math.Clamp(n, 1, limit) : fallback;

    private void Flow(XElement container, Style inherited, List<Block> blocks, string?[] names)
    {
        Paragraph? line = null;
        int inlineStart = blocks.Count;
        void Text(string text, Style style)
        {
            if (style.Spacing != WhiteSpace.PreWrap)
            {
                text = style.Spacing == WhiteSpace.PreLine
                    ? HorizontalSpaces.Replace(text, " ").Replace(" \n", "\n").Replace("\n ", "\n")
                    : Spaces.Replace(text, " ");
                if (line == null || line.Parts[^1].Text[^1] is ' ' or '\n') text = text.TrimStart(' ');
                // A preserved newline can follow a collapsible space in another inline run.
                if (text.StartsWith('\n') && line?.Parts[^1] is { } last &&
                    last.Style.Spacing != WhiteSpace.PreWrap && last.Text.EndsWith(' '))
                {
                    if (last.Text.Length == 1) line.Parts.RemoveAt(line.Parts.Count - 1);
                    else line.Parts[^1] = last with { Text = last.Text[..^1] };
                }
            }
            if (text.Length == 0) return;
            if (style.Script is { } script && text.Any(char.IsAsciiDigit))
            {
                var chars = text.ToCharArray();
                for (int i = 0; i < chars.Length; i++)
                    if (char.IsAsciiDigit(chars[i])) chars[i] = script.Digits[chars[i] - '0'];
                text = new string(chars);
                style = style with { Size = script.Size };
            }
            if (line == null) blocks.Add(line = new([], style));
            line.Parts.Add(new(text, style));
            visible |= !string.IsNullOrWhiteSpace(text);
        }

        void Visit(XElement parent, Style parentStyle)
        {
            int item = 0;
            foreach (var node in parent.Nodes())
            {
                if (node is XText text) { Text(text.Value, parentStyle); continue; }
                var element = (XElement)node;
                string tag = element.Name.LocalName;
                var style = Apply(element, parentStyle);
                if (tag is "a" or "span" or "b" or "strong" or "i" or "em" or "u" or "s" or "del" or "small" or "sup" or "sub" or "code" or "kbd" or "samp")
                {
                    Visit(element, style);
                    continue;
                }
                if (tag == "br")
                {
                    if (line == null && !(blocks is [.., Blank, Blank, Blank])) blocks.Add(new Blank());
                    line = null;
                    continue;
                }
                // A paragraph inside a list item shares its first line with the marker.
                if (!(tag is "div" or "p" && parent.Name == "li" && line?.Parts.Count == 1)) line = null;
                switch (tag)
                {
                    case "hr": blocks.Add(new Rule()); break;
                    case "img":
                        const string prefix = "spoke-image://local/";
                        string? source = (string?)element.Attribute("src");
                        if (element.Nodes().Any() || source == null || !source.StartsWith(prefix, StringComparison.Ordinal) ||
                            !int.TryParse(source.AsSpan(prefix.Length), NumberStyles.None, CultureInfo.InvariantCulture, out int index) ||
                            index >= names.Length || source != prefix + index.ToString(CultureInfo.InvariantCulture) || !placed.Add(index))
                            throw new InvalidDataException();
                        if ((string?)element.Attribute("alt") is { Length: > 0 } alt) names[index] = alt;
                        int? height = element.Attribute("height") == null ? null : Number(element, "height", 1024, 1024);
                        // Pictures already occupy separate lines. Keep repeated breaks and blank paragraphs.
                        if (blocks.Count >= inlineStart + 2 && blocks is [.., Picture, Blank])
                            blocks.RemoveAt(blocks.Count - 1);
                        blocks.Add(new Picture(index, Number(element, "width", 1024, 1024), height, style.Align, style.LinkIndex));
                        visible = true;
                        continue;
                    case "table":
                        Grid(element, style, blocks, names);
                        break;
                    default:
                        inlineStart = blocks.Count;
                        if (tag == "li") Text(parent.Name == "ol" ? $"{++item}. " : "• ", style);
                        Visit(element, style);
                        line = null;
                        break;
                }
                inlineStart = blocks.Count;
            }
        }
        Visit(container, inherited);
    }

    private void Grid(XElement table, Style style, List<Block> blocks, string?[] names)
    {
        // A rowspan reserves its columns in subsequent rows, including across row groups.
        int[] until = new int[32];
        int row = 0, width = 0;
        bool plainRows = true;
        bool receiptRows = true;
        List<Cell> cells = [];
        void Rows(XElement section, Style group)
        {
            foreach (var node in section.Nodes())
            {
                if (node is XText gap && string.IsNullOrWhiteSpace(gap.Value)) continue;
                if (node is not XElement child) throw new InvalidDataException();
                var next = Apply(child, group);
                switch (child.Name.LocalName)
                {
                    case "caption": Flow(child, next, blocks, names); break;
                    case "thead" or "tbody" or "tfoot":
                        if (child.Name != "tbody") plainRows = false;
                        Rows(child, next);
                        break;
                    case "tr":
                        int col = 0;
                        foreach (var entry in child.Nodes())
                        {
                            if (entry is XText space && string.IsNullOrWhiteSpace(space.Value)) continue;
                            if (entry is not XElement cell || cell.Name.LocalName is not ("td" or "th")) throw new InvalidDataException();
                            if (cell.Name == "th" || cell.Attribute("colspan") != null || cell.Attribute("rowspan") != null)
                                plainRows = false;
                            int across = Number(cell, "colspan", 1, 16), down = Number(cell, "rowspan", 1, 16);
                            while (col < until.Length && until[col] > row) col++;
                            if (col + across > until.Length) throw new InvalidDataException();
                            for (int i = col; i < col + across; i++)
                            {
                                if (until[i] > row) throw new InvalidDataException();
                                until[i] = row + down;
                            }
                            var content = new List<Block>();
                            Flow(cell, Apply(cell, next), content, names);
                            bool header = cell.Name == "th";
                            if (down != 1 || cell.Attribute("rowspan") is { Value: not "1" } ||
                                (cell.Attribute("colspan") is { } span && span.Value != across.ToString(CultureInfo.InvariantCulture)) ||
                                cell.Descendants("table").Any() || (header && cell.Descendants("a").Any()))
                                receiptRows = false;
                            cells.Add(new(row, col, down, across, content, header, section.Name == "tfoot"));
                            col += across;
                            width = Math.Max(width, col);
                        }
                        row++;
                        break;
                    default: throw new InvalidDataException();
                }
            }
        }
        // A centered table positions the receipt, not every item inside it.
        // Let individual rows and cells opt into their own alignment.
        Rows(table, style with { Align = "left" });
        // Check the source width before empty gutters and clipped spans disappear.
        plainRows &= cells.Count == row * width;
        // Resolve rowspans before removing gutters. A heading across the entire
        // table should not keep the empty padding cells beside its body.
        static bool Empty(Block block) => block is Blank ||
            block is Paragraph p && p.Parts.All(part => string.IsNullOrWhiteSpace(part.Text));
        // Explicit blanks are safe to omit. A short row could instead have lost a field.
        if (width >= 3 && receiptRows && cells.Exists(c => c.Header))
            receiptRows = cells.GroupBy(c => c.Row).All(r => r.Sum(c => c.Columns) == width ||
                r.All(c => c.Content.All(Empty)));
        else receiptRows = false;
        var keep = Enumerable.Repeat(true, width).ToArray();
        foreach (var cell in cells)
            if (cell.Content.All(Empty)) Array.Fill(keep, false, cell.Column, cell.Columns);
        cells.RemoveAll(cell => cell.Content.All(Empty));
        if (cells.Count == 0) return;
        foreach (var cell in cells.OrderBy(c => c.Columns))
            if (!keep.AsSpan(cell.Column, cell.Columns).Contains(true))
                Array.Fill(keep, true, cell.Column, cell.Columns);

        var offsets = new int[width + 1];
        for (int i = 0; i < width; i++) offsets[i + 1] = offsets[i] + (keep[i] ? 1 : 0);
        if (offsets[width] == 1)
        {
            foreach (var cell in cells) blocks.AddRange(cell.Content);
            return;
        }
        var grid = new Table(Math.Max(row, until.Max()), offsets[width], [.. cells.Select(cell => cell with
        {
            Column = offsets[cell.Column], Columns = offsets[cell.Column + cell.Columns] - offsets[cell.Column]
        })]);
        if (plainRows) grid.GroupPhotos(names);
        if (receiptRows && !cells.Any(c => c.Columns > 1 && offsets[c.Column + c.Columns] - offsets[c.Column] == 1))
            grid.IdentifyReceipt();
        grid.PairTitles();
        blocks.Add(grid);
    }
}
