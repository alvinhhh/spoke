using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private (string Account, string Receipt)? lastLabelUndo;

    private async Task<int[]> ReviewMatches(MailboxTool tool, RulePreview page)
    {
        bool cleanup = page.Sender != null;
        string kind = cleanup ? "conversation" : "message";
        if (page.Matches.Count != 1) kind += "s";
        var rows = ToolList($"Matching {kind}", multi: true);
        foreach (var match in page.Matches)
            rows.Items.Add(ToolRow(Named(match.Subject), $"{match.Sender} · {When(match.At)}", rows.Items.Count));
        var count = Theme.Text("", "InkTextStyle");
        AutomationProperties.SetLiveSetting(count, AutomationLiveSetting.Polite);
        var intro = Column(6, Theme.Text(tool.Email, Theme.Secondary),
            Theme.Text(cleanup ? $"From {page.Sender}" : Conditions(page.Rule!)), count);
        if (page.HasMore) intro.Children.Add(Theme.Text("More matches remain. Preview again after this selection.", Theme.Secondary));
        var form = new ContentDialog
        {
            Title = cleanup ? "Sender cleanup" : $"Apply “{page.Rule!.Label}”",
            Content = ToolContent(intro, rows, Line(Action("Select all shown", Do(rows.SelectAll), quiet: true),
                Action("Clear selection", Do(rows.SelectedItems.Clear), quiet: true))),
            PrimaryButtonText = cleanup ? "Review selection" : "Apply label", CloseButtonText = "Back"
        };
        void UpdateCount()
        {
            count.Text = $"{rows.SelectedItems.Count} of {rows.Items.Count} {kind} selected";
            form.IsPrimaryButtonEnabled = rows.SelectedItems.Count > 0;
            FrameworkElementAutomationPeer.FromElement(count)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }
        rows.SelectionChanged += (_, _) => UpdateCount();
        UpdateCount();
        if (await Show(form) != ContentDialogResult.Primary) return [];
        return [.. rows.SelectedItems.Cast<ListViewItem>().Select(row => (int)row.Tag)];
    }

    private Task CleanupSender() => Conversation is ThreadKey key
        ? OpenTool(async tool =>
        {
            var messages = await tool.Store.Thread(key);
            if (tool.Current()) await Cleanup(tool, messages.LastOrDefault()?.From ?? "");
        }, Owner(key.AccountId), key)
        : OpenTool(tool => Cleanup(tool));

    private async Task Cleanup(MailboxTool tool, string address = "")
    {
        var sender = Input("Exact sender address");
        sender.Text = address;
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = "Sender cleanup", PrimaryButtonText = "Preview", CloseButtonText = "Cancel",
            Content = Column(8, Theme.Text(tool.Email, Theme.Secondary), sender,
                Theme.Text("Only inbox conversations from this sender alone, at least seven days old. Starred, snoozed and active conversations stay.", Theme.Secondary), note)
        };
        while (tool.Current() && await Show(form) == ContentDialogResult.Primary && tool.Current())
        {
            RulePreview page;
            try { page = await tool.Store.PreviewCleanup(tool.Id, sender.Text.Trim()); }
            catch (MailException e) when (e.Code == "invalid")
            {
                Say(note, "Enter a complete sender address without a display name.", InfoBarSeverity.Error);
                continue;
            }
            if (!tool.Current()) return;
            if (page.Matches.Count == 0) { Say(note, "No eligible conversations from this sender."); continue; }
            var selected = await ReviewMatches(tool, page);
            if (!tool.Current() || selected.Length == 0) continue;
            string amount = selected.Length == 1 ? "1 conversation" : $"{selected.Length} conversations";
            string effect = tool.Account.Sample || tool.Account.Kind == Provider.Pop3 ? "This affects only this device." :
                "Spoke will archive these conversations with the provider.";
            if (!await Ask($"Mark {amount} as done?", $"Remove the selected conversations from {page.Sender} from the Inbox in {tool.Email}? {effect}",
                "Mark done", safe: false)) continue;
            if (!tool.Current() || acting) return;
            Receipt receipt;
            acting = true;
            try { receipt = await tool.Store.ArchiveCleanup(page, selected); }
            catch (MailException e) when (e.Code is "invalid" or "conflict" or "unavailable")
            {
                Say(note, "These conversations changed. Preview again before marking done.", InfoBarSeverity.Error);
                continue;
            }
            finally { acting = false; }
            // A refresh can move the selection as soon as the archive commits. Keep its undo in the same store.
            if (closing || tool.Store != mail || !accounts.Contains(tool.Account)) return;
            if (receipt.Changed == 0) { Say(note, "No conversations were marked done. Preview again."); continue; }
            ThreadKey[] keys = [.. selected.Select(i => new ThreadKey(tool.Id, page.Matches[i].ThreadId))];
            OfferChange(receipt, keys, "archived");
            if (tool.Current() && !panes && detail && shown?.Thread is ThreadKey key && keys.Contains(key)) Return();
            await Load(reread: true);
            return;
        }
    }

    private Task LocalLabels()
    {
        if (Conversation is ThreadKey key) return OpenTool(tool => CorrectLabels(tool, key), Owner(key.AccountId), key);
        Notify("Select one conversation first.");
        return Task.CompletedTask;
    }

    private async Task CorrectLabels(MailboxTool tool, ThreadKey key)
    {
        var messages = await tool.Store.Thread(key);
        if (!tool.Current()) return;
        var states = await tool.Store.Labels(key);
        if (!tool.Current()) return;
        var rows = ToolList("Local labels and exceptions");
        var options = new List<(string Id, string Label, bool Restore)>();
        foreach (var message in messages.Reverse())
        {
            if (states.FirstOrDefault(s => s.MessageId == message.Id) is not MessageLabels state) continue;
            foreach (bool restore in new[] { false, true })
            foreach (var label in restore ? state.Exceptions : state.Labels)
            {
                rows.Items.Add(ToolRow(label + (restore ? " · Removed" : " · Applied"),
                    $"{message.From} · {When(message.At)}\n{Named(message.Subject)}", options.Count));
                options.Add((message.Id, label, restore));
            }
        }
        if (options.Count == 0)
        {
            await Show(new() { Title = "Local labels", Content = Theme.Text("No local labels or exceptions in this conversation."), CloseButtonText = "Done" });
            return;
        }
        var form = new ContentDialog
        {
            Title = "Local labels", CloseButtonText = "Cancel",
            Content = ToolContent(Theme.Text(tool.Email, Theme.Secondary), rows,
                Theme.Text("Removing a label blocks all rules from adding it to this message until you restore it.", Theme.Secondary))
        };
        void Select()
        {
            form.IsPrimaryButtonEnabled = rows.SelectedIndex >= 0;
            if (rows.SelectedIndex >= 0) form.PrimaryButtonText = options[rows.SelectedIndex].Restore ? "Restore label" : "Remove label";
        }
        rows.SelectionChanged += (_, _) => Select();
        rows.SelectedIndex = 0;
        Select();
        if (await Show(form) != ContentDialogResult.Primary || !tool.Current() || rows.SelectedIndex < 0) return;
        var (id, name, restoreLabel) = options[rows.SelectedIndex];
        bool changed = await tool.Store.CorrectLabel(tool.Id, id, name, restoreLabel);
        if (!tool.Current()) return;
        if (changed) Offer($"“{name}” " + (restoreLabel ? "restored." : "removed."), async () =>
        {
            await tool.Store.CorrectLabel(tool.Id, id, name, !restoreLabel);
            await Load();
        });
        else Notify("The label already changed.");
        await Load();
    }
}
