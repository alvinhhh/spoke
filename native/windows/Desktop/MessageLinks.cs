using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;
using Hyperlink = Microsoft.UI.Xaml.Documents.Hyperlink;
using InlineCollection = Microsoft.UI.Xaml.Documents.InlineCollection;
using Paragraph = Microsoft.UI.Xaml.Documents.Paragraph;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private Button ReviewLinksButton(Letter row, ReaderLinks links)
    {
        string label = links.Count == 1 ? links[0].Host : $"Review {links.Count} links";
        var icon = Theme.Icon("\uE71B");
        icon.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetAccessibilityView(icon, AccessibilityView.Raw);
        var text = Theme.Text(label);
        text.TextWrapping = TextWrapping.Wrap;
        var face = new Grid { ColumnSpacing = 6 };
        face.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        face.ColumnDefinitions.Add(new());
        Place(face, icon, 0);
        Place(face, text, 0, 1);
        Button button = null!;
        button = Action(label, () => ReviewLinks(row, button, links), quiet: true);
        button.Style = Theme.Get<Style>(Theme.Subtle);
        button.Content = face;
        button.HorizontalAlignment = HorizontalAlignment.Left;
        button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        button.Padding = new(6, 4, 6, 4);
        button.MinHeight = 32;
        button.UseSystemFocusVisuals = true;
        button.FocusVisualMargin = new(0);
        AutomationProperties.SetName(button, links.Count == 1 ? $"Review link to {label}" : label);
        ToolTipService.SetToolTip(button, links.Count == 1 ? $"Review link to {label}" : label);
        return button;
    }

    private Hyperlink ReviewLink(Letter row, FrameworkElement body, ReaderLinks links, int index)
    {
        var link = links[index];
        var inline = new Hyperlink { IsTabStop = true };
        AutomationProperties.SetName(inline, $"Review link {index + 1} to {link.Host}");
        AutomationProperties.SetHelpText(inline, link.Url);
        ToolTipService.SetToolTip(inline, $"Review link to {link.Host}\n{link.Url}");
        inline.Click += async (_, _) => await ReviewLinks(row, body, links, index, inline);
        return inline;
    }

    private static InlineCollection? BodyInlines(FrameworkElement body) => body switch
    {
        TextBlock text => text.Inlines,
        RichTextBlock { Blocks: [Paragraph text, ..] } => text.Inlines,
        _ => null
    };

    private async Task ReviewLinks(Letter row, FrameworkElement opener, ReaderLinks links, int? target = null, Hyperlink? inline = null)
    {
        // A flag refresh can preserve the button and text selection but change the revision.
        // Review the version on screen at click time and check it again for each action.
        var reviewed = row.Message;
        var store = mail;
        var selection = (results.Generation, results.SelectionVersion, shown?.Key);
        bool SameReader() => !closing && store == mail && composer == null && MailShown && (panes || detail) &&
            stage.Children.Contains(desk) && readerPane.Visibility == Visibility.Visible &&
            selection == (results.Generation, results.SelectionVersion, shown?.Key) &&
            (!panes || list.SelectedItems.Count == 1 && Selected?.Key == shown?.Key) &&
            results.Matches(store, accounts, AccountId, Query) && Scope.Any(a => a.Id == reviewed.AccountId) &&
            shown?.Thread is ThreadKey key && key.AccountId == reviewed.AccountId && key.ThreadId == reviewed.ThreadId;
        bool Here()
        {
            if (!SameReader() || !opener.IsLoaded || !(reader.Children.Contains(row) ||
                row.Parent is History history && reader.Children.Contains(history) && history.Children.Contains(row))) return false;
            if (target == null) return row.Children.Contains(opener);
            if (inline != null && BodyInlines(opener)?.Contains(inline) != true) return false;
            // Formatted paragraphs and picture buttons can sit inside nested table cells.
            for (FrameworkElement? element = opener; element != null; element = element.Parent as FrameworkElement)
                if (element == row.Body) return row.Children.Contains(element);
            return false;
        }
        if (dialog != null || !Here() || !links.Matches(reviewed) || links.Count == 0 ||
            target is int at && (uint)at >= links.Count) return;
        int[] indices = target is int selected ? [selected] : [.. Enumerable.Range(0, links.Count)];

        var warning = Theme.Text("Opening a link can tell the sender you visited it.", Theme.Secondary);
        warning.TextWrapping = TextWrapping.Wrap;
        var entries = Column(18, warning);
        // Keep focus on the viewport until a link is chosen. Draw its
        // outline outside the scrolling text, including between entries.
        entries.Margin = new(6, 4, 18, 4);
        var view = new ScrollViewer
        {
            Content = entries, IsTabStop = true, MaxWidth = 500,
            Margin = new(-6, 6, -6, 6), FocusVisualMargin = new(-4),
            MinWidth = Math.Clamp(root.ActualWidth - 120, 0, 420),
            MaxHeight = Math.Clamp(root.ActualHeight - 240, 160, 500),
            HorizontalScrollMode = ScrollMode.Disabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
        };
        AutomationProperties.SetName(view, "Link addresses");
        var form = new ContentDialog
        {
            Title = indices.Length == 1 ? "Review link" : "Review links", Content = view,
            CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.None
        };
        bool active = false, opening = false;
        TextBlock? copied = null;
        form.Opened += (_, _) =>
        {
            if (!Here()) { form.Hide(); return; }
            active = true;
            view.Focus(FocusState.Programmatic);
        };
        form.Closing += (_, _) => active = false;
        void Removed(object sender, RoutedEventArgs e)
        {
            if (active && dialog == form) form.Hide();
        }

        foreach (int index in indices)
        {
            var link = links[index];
            var host = Theme.Text(links.Count == 1 ? link.Host : $"{index + 1} of {links.Count}  ·  {link.Host}", Theme.Strong);
            var address = Theme.Text(link.Url);
            host.TextWrapping = address.TextWrapping = TextWrapping.Wrap;
            address.IsTextSelectionEnabled = true;
            host.FlowDirection = address.FlowDirection = FlowDirection.LeftToRight;
            var status = Theme.Text("", Theme.Secondary);
            status.TextWrapping = TextWrapping.Wrap;
            status.Visibility = Visibility.Collapsed;
            AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
            void Report(string text)
            {
                if (!active || dialog != form) return;
                status.Text = text;
                status.Visibility = Visibility.Visible;
                FrameworkElementAutomationPeer.FromElement(status)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
            }

            async Task Activate(bool open)
            {
                if (!active || dialog != form || opening) return;
                if (!Here()) { form.Hide(); return; }
                if (links.Resolve(reviewed, row.Message, index) is not Uri destination)
                {
                    Report("The message changed. Close this window and review the links again.");
                    return;
                }
                if (!open)
                {
                    if (copied != null)
                    {
                        copied.Visibility = Visibility.Collapsed;
                        copied = null;
                    }
                    try
                    {
                        var data = new DataPackage();
                        data.SetText(link.Url);
                        var options = new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false };
                        if (Clipboard.SetContentWithOptions(data, options))
                        {
                            copied = status;
                            Report("Link copied.");
                            return;
                        }
                    }
                    catch (Exception) { }
                    Report("Couldn’t copy the link. Try again.");
                    return;
                }

                // A launch can outlive the click that started it. Keep the
                // button focused, but guard every action in this review.
                opening = true;
                try
                {
                    if (await Launcher.LaunchUriAsync(destination))
                    {
                        if (active && dialog == form) form.Hide();
                        return;
                    }
                }
                catch (Exception) { }
                opening = false;
                if (copied == status) copied = null;
                Report("Couldn’t open the link. Check your default browser or copy the link.");
            }

            var copy = Action("Copy link", $"Copy link {index + 1} to {link.Host}", () => Activate(false));
            var open = Action("Open link", $"Open link {index + 1} to {link.Host}", () => Activate(true));
            entries.Children.Add(Column(6, host, address, Line(copy, open), status));
        }

        opener.Unloaded += Removed;
        try { await Show(form); }
        finally { opener.Unloaded -= Removed; }
        if (Here())
        {
            if (opener is Button button) Enter(button);
            else if (dialog == null && inline != null && !inline.Focus(FocusState.Programmatic)) Enter(reading);
        }
        else if (SameReader() && !HasFocus(reader)) Enter(reading);
    }
}
