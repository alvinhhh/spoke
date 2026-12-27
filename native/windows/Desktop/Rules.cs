using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private sealed record MailboxTool(Mail Store, Account Account, Func<bool> Current)
    {
        public string Id => Account.Id;
        public string Email => Account.Email;
    }

    // A store switch, mailbox removal or navigation can finish while a dialog is loading.
    private bool openingTool;
    private async Task OpenTool(Func<MailboxTool, Task> show, Account? account = null, ThreadKey? thread = null)
    {
        if (openingTool || dialog != null || acting || !opening.IsCompleted || !removing.IsCompleted) return;
        openingTool = true;
        var (store, page, scope, location, query) = (mail, MailShown, AccountId, place, Query);
        bool Current() => !closing && opening.IsCompleted && removing.IsCompleted &&
            store == mail && page == MailShown && scope == AccountId && location == place && query == Query &&
            (thread == null || thread == Conversation) && (account == null || accounts.Contains(account));
        try
        {
            if (account == null)
            {
                var options = Scope.ToArray();
                account = options.Length == 1 ? options[0] : await Pick("Choose a mailbox", options, a => a.Email, "Continue");
            }
            if (account != null && Current()) await show(new(store, account, Current));
        }
        catch (Exception) when (!Current()) { }
        finally { openingTool = false; }
    }

    private static ListView ToolList(string name, bool multi = false)
    {
        var list = new ListView
        {
            MaxHeight = 340, IsSynchronizedWithCurrentItem = false,
            SelectionMode = multi ? ListViewSelectionMode.Multiple : ListViewSelectionMode.Single
        };
        AutomationProperties.SetName(list, name);
        return list;
    }

    private static ListViewItem ToolRow(string title, string detail, int index)
    {
        var main = Theme.Text(title);
        var note = Theme.Text(detail, Theme.Secondary);
        main.TextWrapping = note.TextWrapping = TextWrapping.Wrap;
        var row = new ListViewItem { Content = Column(2, main, note), Padding = new(8, 6, 8, 6), Tag = index };
        AutomationProperties.SetName(row, $"{title}, {detail}");
        return row;
    }

    // Only the rows scroll. The selection count and the action stay in view.
    private Grid ToolContent(FrameworkElement intro, ListView rows, FrameworkElement footer)
    {
        var content = new Grid { RowSpacing = 8, MinWidth = DialogWidth };
        content.RowDefinitions.Add(new() { Height = GridLength.Auto });
        content.RowDefinitions.Add(new());
        content.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Place(content, intro, 0);
        Place(content, rows, 1);
        Place(content, footer, 2);
        return content;
    }

    private static string Conditions(LabelRule rule) => string.Join(" · ", new[]
    {
        rule.Sender == null ? null : "From " + rule.Sender,
        rule.Domain == null ? null : "Domain " + rule.Domain,
        rule.Recipient == null ? null : "To or Cc " + rule.Recipient,
        rule.Subject == null ? null : $"Subject contains “{rule.Subject}”",
        rule.HasAttachment switch { true => "With files", false => "Without files", _ => null }
    }.OfType<string>());

    private async Task ShowRules(MailboxTool tool)
    {
        string? current = null;
        string feedback = "";
        while (tool.Current())
        {
            var rules = await tool.Store.Rules(tool.Id);
            if (!tool.Current()) return;
            var rows = ToolList("Saved rules and suggestions");
            var choices = rules.Rules.Concat(rules.Suggestions).ToArray();
            for (int i = 0; i < choices.Length; i++)
            {
                var rule = choices[i];
                string state = i >= rules.Rules.Length ? "Suggestion" : rule.Enabled ? "On" : "Off";
                rows.Items.Add(ToolRow($"{rule.Label}   ·   {state}", Conditions(rule), i));
            }
            rows.SelectedIndex = choices.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(choices, r => r.Id == current && current != null));
            var form = new ContentDialog
            {
                Title = "Auto-label rules", PrimaryButtonText = "New rule", CloseButtonText = "Done"
            };
            void Select()
            {
                form.SecondaryButtonText = rows.SelectedIndex < 0 ? "" : rows.SelectedIndex < rules.Rules.Length ? "Edit rule" : "Use suggestion";
            }
            Select();
            rows.SelectionChanged += (_, _) => Select();
            form.Opened += (_, _) => { if (rows.SelectedItem != null) rows.ScrollIntoView(rows.SelectedItem); };
            bool history = false;
            var footer = Column(6, Theme.Text("Search with label:\"Work receipts\". Provider labels can match too.", Theme.Secondary));
            if (rules.Undo.Length > 0)
                footer.Children.Add(Action("Undo applied labels…", Do(() => { history = true; form.Hide(); }), quiet: true));
            var intro = Column(6, Theme.Text(tool.Email, Theme.Strong),
                Theme.Text("Rules add local labels on this device. They leave folders, read status and provider labels unchanged.", Theme.Secondary));
            if (feedback.Length > 0) intro.Children.Add(Theme.Text(feedback, "InkTextStyle"));
            form.Content = ToolContent(intro, rows, footer);
            var result = await Show(form);
            if (!tool.Current()) return;
            feedback = "";
            if (history)
            {
                var entry = await Pick("Undo applied labels", rules.Undo,
                    x => $"{x.Label} · {x.Count} · {When(x.At)}", "Undo");
                if (entry == null || !tool.Current()) continue;
                int count;
                try { count = await tool.Store.UndoLabels(tool.Id, entry.Receipt); }
                catch (MailException e)
                {
                    if (!tool.Current()) return;
                    feedback = e.Message;
                    continue;
                }
                if (!tool.Current()) return;
                if (lastLabelUndo == (tool.Id, entry.Receipt))
                {
                    last = null;
                    lastLabelUndo = null;
                    if (notice.ActionButton is Button { Content: "Undo" }) notice.IsOpen = false;
                    UpdateCommands();
                }
                feedback = count == 1 ? "1 label removed." : $"{count} labels removed.";
                await Load();
                continue;
            }
            if (result == ContentDialogResult.None) return;
            var original = result == ContentDialogResult.Primary || rows.SelectedIndex < 0 ? new LabelRule("") : choices[rows.SelectedIndex];
            if (result == ContentDialogResult.Secondary && rows.SelectedIndex >= rules.Rules.Length)
                original = original with { Id = null, Enabled = false };
            (current, feedback) = await EditRule(tool, original);
        }
    }

    private async Task<(string?, string)> EditRule(MailboxTool tool, LabelRule draft)
    {
        var label = Input("Local label");
        var from = Input("Sender address");
        var domain = Input("Exact sender domain");
        var recipient = Input("To or Cc address");
        var subject = Input("Subject contains");
        var files = new ComboBox
        {
            Header = "Attachments", ItemsSource = new[] { "Either", "With attachments", "Without attachments" },
            SelectedIndex = draft.HasAttachment switch { true => 1, false => 2, _ => 0 }
        };
        var enabled = new CheckBox { Content = "Label newly synced mail", IsChecked = draft.Enabled };
        label.Text = draft.Label;
        from.Text = draft.Sender ?? "";
        domain.Text = draft.Domain ?? "";
        recipient.Text = draft.Recipient ?? "";
        subject.Text = draft.Subject ?? "";
        domain.PlaceholderText = "example.org";
        var note = DialogNote();
        var fields = Column(8, Theme.Text(tool.Email, Theme.Secondary), label,
            Theme.Text("Match all conditions", "InkTextStyle"), Theme.Text("Use a sender address or a domain. Subdomains need their own rule.", Theme.Secondary),
            from, domain, recipient, subject, files, enabled,
            Theme.Text("Turning this off keeps existing labels.", Theme.Secondary),
            Theme.Text("Includes newly downloaded history. Preview lets you label existing messages without saving or enabling the rule.", Theme.Secondary));
        var form = new ContentDialog
        {
            Title = draft.Id == null ? "New auto-label rule" : "Edit auto-label rule",
            PrimaryButtonText = "Save", SecondaryButtonText = "Preview", CloseButtonText = "Cancel",
            Content = Column(8, new ScrollViewer { Content = fields, MaxHeight = 400, MinWidth = DialogWidth }, note)
        };
        form.Opened += (_, _) => label.Focus(FocusState.Programmatic);
        bool delete = false;
        if (draft.Id != null) fields.Children.Add(Action("Delete rule…", Do(() => { delete = true; form.Hide(); }), quiet: true));
        static string? Optional(TextBox box) => box.Text.Trim() is { Length: > 0 } value ? value : null;
        LabelRule ReadForm() => new(label.Text.Trim(), Optional(from), Optional(domain), Optional(recipient), Optional(subject),
            files.SelectedIndex switch { 1 => true, 2 => false, _ => null }, enabled.IsChecked == true, draft.Id);
        bool Validate()
        {
            var rule = ReadForm();
            string error = rule.Label.Length == 0 ? "Enter a label." :
                rule.Domain != null && rule.Sender != null ? "Use either the sender address or the domain." :
                Conditions(rule).Length == 0 ? "Add at least one condition." : "";
            if (error.Length == 0) return true;
            Say(note, error, InfoBarSeverity.Error);
            (rule.Label.Length == 0 ? label : from).Focus(FocusState.Programmatic);
            return false;
        }
        form.PrimaryButtonClick += (_, e) => e.Cancel = !Validate();
        form.SecondaryButtonClick += (_, e) => e.Cancel = !Validate();
        while (tool.Current())
        {
            delete = false;
            var result = await Show(form);
            if (!tool.Current()) break;
            try
            {
                if (delete && draft.Id != null)
                {
                    if (!await Ask($"Delete “{draft.Label}” rule?", "Existing labels stay on the messages.", "Delete", safe: false)) continue;
                    if (!tool.Current()) break;
                    await tool.Store.DeleteRule(tool.Id, draft.Id);
                    return (null, "Rule deleted.");
                }
                if (result == ContentDialogResult.None) break;
                var rule = ReadForm();
                if (result == ContentDialogResult.Primary)
                {
                    var saved = await tool.Store.SaveRule(tool.Id, rule);
                    return (saved.Id, saved.Enabled ? "Rule saved and enabled." : "Rule saved. Automatic labeling is off.");
                }
                var page = await tool.Store.PreviewRule(tool.Id, rule);
                if (!tool.Current()) break;
                if (page.Matches.Count == 0) { Say(note, "No matching messages need this label."); continue; }
                var selected = await ReviewMatches(tool, page);
                if (selected.Length == 0 || !tool.Current()) continue;
                var applied = await tool.Store.ApplyRule(page, selected);
                if (!tool.Current()) break;
                string status = $"“{rule.Label}” applied to {applied.Count} " + (applied.Count == 1 ? "message." : "messages.");
                Say(note, status);
                if (applied.Count > 0)
                {
                    Offer(status, async () =>
                    {
                        await tool.Store.UndoLabels(tool.Id, applied.Receipt);
                        if (!closing && tool.Store == mail) await Load();
                    }, account: tool.Id);
                    lastLabelUndo = (tool.Id, applied.Receipt);
                    await Load();
                }
            }
            catch (MailException e)
            {
                if (!tool.Current()) break;
                Say(note, e.Code switch
                {
                    "invalid" => "Check the addresses and domain. Use up to 80 characters without quotes for the label and 512 bytes for the subject.",
                    "conflict" => "The matches changed. Preview again before applying.",
                    _ => e.Message
                }, InfoBarSeverity.Error);
            }
        }
        return (draft.Id, "");
    }
}
