using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private async Task ShowSettings()
    {
        if (!await Leave())
        {
            rebuilding = true;
            Select(place);
            rebuilding = false;
            return;
        }
        var page = Column(28, Theme.Text("Settings", Theme.Heading));
        page.Padding = new(24, 16, 24, 32);
        page.MaxWidth = 720;
        page.HorizontalAlignment = HorizontalAlignment.Left;
        foreach (var account in accounts) page.Children.Add(await MailboxSettings(account));
        page.Children.Add(Connections());
        page.Children.Add(Toggle("Compact list", compact, on =>
        {
            compact = on;
            return Task.CompletedTask;
        }));
        if (saved.Count > 0)
        {
            var section = Column(8, Theme.Text("Saved searches", Theme.Strong));
            foreach (var (name, query) in saved.OrderBy(s => s.Key)) section.Children.Add(Row(name, query, Action("Remove", async () =>
            {
                foreach (var account in Scope.ToArray()) await mail.SaveSearch(account.Id, name, null);
                await LoadSearches();
                await ShowSettings();
            })));
            page.Children.Add(section);
        }
        settings.Content = page;
        settings.Visibility = Visibility.Visible;
        split.Visibility = Visibility.Collapsed;
        Title = "Settings - Spoke";
    }

    private static Grid Row(string title, string detail, params UIElement[] actions)
    {
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var text = Column(0, Theme.Text(title));
        if (detail.Length > 0) text.Children.Add(Theme.Text(detail, Theme.Secondary));
        Place(row, text, 0);
        var buttons = Line(actions);
        buttons.VerticalAlignment = VerticalAlignment.Center;
        Place(row, buttons, 0, 1);
        return row;
    }

    private Grid Toggle(string title, bool on, Func<bool, Task> set, string detail = "")
    {
        var toggle = new ToggleSwitch { IsOn = on, MinWidth = 0 };
        AutomationProperties.SetName(toggle, title);
        bool resetting = false;
        toggle.Toggled += async (_, _) =>
        {
            if (resetting) return;
            bool done = false;
            await Run(async () => { await set(toggle.IsOn); done = true; });
            if (done) return;
            // Show what is really in effect.
            resetting = true;
            toggle.IsOn = !toggle.IsOn;
            resetting = false;
        };
        return Row(title, detail, toggle);
    }

    private async Task<StackPanel> MailboxSettings(Account account)
    {
        var state = await mail.Status(account.Id);
        var provider = account.Provider == "graph" ? Provider.Graph : Provider.Gmail;
        var notes = new List<string> { account.Sample ? "Sample mailbox" : provider == Provider.Graph ? "Microsoft" : "Google" };
        if (!account.Sample)
        {
            notes.Add(pump.Problem(account.Id) is string code ? new MailException(code).Message : state.Offline ? "Offline" : "Connected");
            if (state.Incomplete) notes.Add("older mail is still loading");
        }
        if (state.Pending > 0) notes.Add(state.Pending == 1 ? "1 change waiting" : $"{state.Pending} changes waiting");
        if (state.Failed > 0) notes.Add(state.Failed == 1 ? "1 change failed" : $"{state.Failed} changes failed");
        var address = Theme.Text(account.Email, Theme.MailboxStyle(account));
        var section = Column(8, address, Theme.Text(string.Join(", ", notes), Theme.Secondary));
        var actions = new List<UIElement>();
        if (state.Failed > 0) actions.Add(Action("Retry failed changes", async () =>
        {
            await mail.Retry(account.Id);
            pump.Request();
            await Sync();
            await ShowSettings();
        }));
        if (!account.Sample) actions.Add(Action("Sign in again", () => SignIn(provider, account)));
        if (!account.Sample) actions.Add(Action("Remove", () => Remove(account)));
        if (actions.Count > 0) section.Children.Add(Line([.. actions]));
        section.Children.Add(Toggle("Local suggestions", state.LocalAI, async on =>
        {
            if (!on) suggestions.Cancel();
            await mail.SetLocalAI(account.Id, on);
        }, "Reads the open conversation and draft text on this device. No attachments, no cloud model."));

        bool useSample = sample;
        var snippets = await Task.Run(() => vault.Snippets(account.Id, useSample));
        async Task Store(string[] next)
        {
            await Task.Run(() => vault.SaveSnippets(account.Id, useSample, next));
            await ShowSettings();
        }
        section.Children.Add(Row("Snippets", snippets.Length == 0 ? "Text you insert often" : "", Action("Add", async () =>
        {
            var box = Input("Text", lines: true);
            if (await Ask("New snippet", box, "Save") && box.Text.Trim().Length > 0)
                await Store([.. snippets.Append(box.Text.ReplaceLineEndings("\n")).Distinct()]);
        })));
        foreach (var snippet in snippets)
        {
            var remove = Action("Remove", () => Store([.. snippets.Where(s => s != snippet)]));
            AutomationProperties.SetName(remove, "Remove snippet " + snippet);
            section.Children.Add(Row(snippet, "", remove));
        }
        return section;
    }

    private StackPanel Connections()
    {
        var section = Column(8, Theme.Text(sample ? "Sample inbox" : "Add a mailbox", Theme.Strong));
        if (sample)
        {
            section.Children.Add(Row("Leave the sample inbox", "Sample drafts stay on this device.", Action("Leave", () => Open(false))));
            return section;
        }
        var actions = new List<UIElement>();
        if (Accounts.Configured(Provider.Gmail)) actions.Add(Action("Connect Google", () => SignIn(Provider.Gmail)));
        if (Accounts.Configured(Provider.Graph)) actions.Add(Action("Connect Microsoft", () => SignIn(Provider.Graph)));
        actions.Add(Action("Open sample inbox", () => Open(true)));
        section.Children.Add(Line([.. actions]));
        return section;
    }
}
