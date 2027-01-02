using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Shapes;
using Windows.UI.Text;
using Hyperlink = Microsoft.UI.Xaml.Documents.Hyperlink;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private StackPanel FormattedReader(Letter row, List<FormattedBody.Block> blocks, LetterPictures? pictures, ReaderLinks links)
    {
        var panel = Column(6);
        foreach (var block in blocks)
        {
            switch (block)
            {
                case FormattedBody.Paragraph paragraph:
                    var style = paragraph.Style;
                    var text = Theme.Text("");
                    text.IsTextSelectionEnabled = true;
                    text.TextWrapping = TextWrapping.Wrap;
                    text.TextAlignment = style.Align switch
                    {
                        "right" => TextAlignment.Right, "center" => TextAlignment.Center,
                        "justify" => TextAlignment.Justify, _ => TextAlignment.Left
                    };
                    text.Margin = new(12 * style.Indent, style.Heading > 0 ? 6 : 0, 0, 0);
                    if (style.Heading > 0) AutomationProperties.SetHeadingLevel(text, (AutomationHeadingLevel)style.Heading);
                    Hyperlink? link = null;
                    int? previous = null;
                    foreach (var part in paragraph.Parts)
                    {
                        var run = BodyPart(part.Text, part.Style.Flags);
                        run.FontSize = part.Style.Size;
                        if (part.Style.Underline) run.TextDecorations |= TextDecorations.Underline;
                        if (part.Style.Strike) run.TextDecorations |= TextDecorations.Strikethrough;
                        if (part.Style.LinkIndex != previous)
                        {
                            previous = part.Style.LinkIndex;
                            link = previous is int index ? ReviewLink(row, text, links, index) : null;
                            if (link != null) text.Inlines.Add(link);
                        }
                        (link?.Inlines ?? text.Inlines).Add(run);
                    }
                    panel.Children.Add(text);
                    break;
                case FormattedBody.Picture picture:
                    // The layout never carries a source. The same slot and permission checks serve both views.
                    var slot = pictures!.Slots[picture.Index];
                    string alt = picture.Fallback(slot.Item.Alt);
                    slot.Place(alt.Length == 0 && picture.LinkIndex is int imageLink ? $"Review link to {links[imageLink].Host}" : alt);
                    slot.DeclaredSize = (picture.Width, picture.Height);
                    slot.Host.HorizontalAlignment = picture.Align switch
                    {
                        "right" => HorizontalAlignment.Right, "center" => HorizontalAlignment.Center, _ => HorizontalAlignment.Left
                    };
                    if (picture.LinkIndex is int target)
                    {
                        string name = $"Review link to {links[target].Host}";
                        Button button = null!;
                        button = Action(name, () => ReviewLinks(row, button, links, target), quiet: true);
                        button.Content = slot.Host;
                        button.Padding = new(0);
                        button.HorizontalAlignment = slot.Host.HorizontalAlignment;
                        button.UseSystemFocusVisuals = true;
                        AutomationProperties.SetName(button, alt.Length == 0 ? name : $"{alt}. {name}");
                        AutomationProperties.SetHelpText(button, links[target].Url);
                        ToolTipService.SetToolTip(button, $"{name}\n{links[target].Url}");
                        panel.Children.Add(button);
                    }
                    else panel.Children.Add(slot.Host);
                    break;
                case FormattedBody.Blank:
                    panel.Children.Add(new Border { Height = 14 });
                    break;
                case FormattedBody.Rule:
                    panel.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle") });
                    break;
                case FormattedBody.Table table:
                    panel.Children.Add(ReceiptTable(row, table, pictures, links));
                    break;
            }
        }
        return panel;
    }

    private Grid ReceiptTable(Letter row, FormattedBody.Table table, LetterPictures? pictures, ReaderLinks links)
    {
        var grid = new Grid { ColumnSpacing = 8, RowSpacing = 6 };
        var widths = table.CompactWidths();
        // Tab and automation traversal follow the same children as the stacked layout.
        // The wide grid still uses each cell's original row and column.
        var cells = table.ReadingOrder();
        foreach (var cell in cells)
            grid.Children.Add(FormattedReader(row, cell.Content, pictures, links));

        bool stacked = false;
        double scale = display.TextScaleFactor;
        int minimum = widths.Sum(w => w == 0 ? 112 : w) + 8 * (widths.Length - 1);
        ArrangeCells();
        grid.SizeChanged += (_, e) =>
        {
            if (e.NewSize.Width <= 0) return;
            bool narrow = e.NewSize.Width < minimum * display.TextScaleFactor;
            if (narrow == stacked && scale == display.TextScaleFactor) return;
            stacked = narrow;
            scale = display.TextScaleFactor;
            ArrangeCells();
        };
        return grid;

        void ArrangeCells()
        {
            grid.ColumnDefinitions.Clear();
            grid.RowDefinitions.Clear();
            if (!stacked)
                foreach (int width in widths)
                    grid.ColumnDefinitions.Add(width == 0 ? new ColumnDefinition() :
                        new ColumnDefinition { Width = GridLength.Auto, MaxWidth = width * scale });
            int rows = stacked ? cells.Count : table.Rows;
            for (int i = 0; i < rows; i++) grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
            for (int i = 0; i < cells.Count; i++)
            {
                var cell = cells[i];
                var child = (FrameworkElement)grid.Children[i];
                Grid.SetRow(child, stacked ? i : cell.Row);
                Grid.SetRowSpan(child, stacked ? 1 : cell.Rows);
                Grid.SetColumn(child, stacked ? 0 : cell.Column);
                Grid.SetColumnSpan(child, stacked ? 1 : cell.Columns);
            }
        }
    }
}
