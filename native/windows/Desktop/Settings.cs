using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private static UIElement HelpLinks()
    {
        const string docs = "https://github.com/alvinhhh/spoke/blob/main/docs/";
        return Line(new HyperlinkButton { Content = "Privacy", NavigateUri = new Uri(docs + "privacy.md") },
            new HyperlinkButton { Content = "Support", NavigateUri = new Uri(docs + "support.md") });
    }

    // Also called after a change, to show what is now in effect.
    private async Task ShowSettings()
    {
        if (!await Leave()) return;
        var owner = mail;
        var close = IconButton("\uE72B", "Back", "Esc");
        close.Click += async (_, _) => await Run(CloseSettings);
        var name = Theme.Text("Settings", Theme.Heading);
        name.VerticalAlignment = VerticalAlignment.Center;
        var page = Column(28, Line(close, name));
        page.Padding = new(16, 8, 16, 32);
        // The visible page can still accept a switch change while this one loads.
        var sections = new List<StackPanel>();
        CancellationToken preferencesChanged;
        do
        {
            preferencesChanged = alerts?.PreferencesChanged ?? default;
            sections.Clear();
            foreach (var account in accounts)
            {
                sections.Add(await MailboxSettings(account));
                if (owner != mail || closing) return;
                if (preferencesChanged.IsCancellationRequested) break;
            }
        } while (preferencesChanged.IsCancellationRequested);
        foreach (var mailbox in sections) page.Children.Add(mailbox);
        page.Children.Add(Connections());
        page.Children.Add(Column(8, Theme.Text("View", Theme.Strong),
            Toggle("Reading pane beside the list", look.ReadingPane, on => Restyle(look with { ReadingPane = on }), "Shown when the window is wide enough."),
            Toggle("Compact list", look.Compact, on => Restyle(look with { Compact = on })),
            Toggle("Keyboard shortcuts below the list", look.ShowShortcuts, on => Restyle(look with { ShowShortcuts = on }))));
        if (saved.Count > 0)
        {
            var section = Column(8, Theme.Text("Saved searches", Theme.Strong));
            foreach (var (label, query) in saved.OrderBy(s => s.Key)) section.Children.Add(Setting(label, query, Action("Remove", "Remove search " + label, async () =>
            {
                foreach (var account in Scope.ToArray()) await mail.SaveSearch(account.Id, label, null);
                await LoadSearches();
                await ShowSettings();
            })));
            page.Children.Add(section);
        }
        page.Children.Add(HelpLinks());
        page.Children.Add(Action("Third-party notices", ShowNotices));
        double offset = MailShown ? 0 : settings.VerticalOffset;
        AutomationProperties.SetName(settings, "Settings");
        settings.Content = page;
        settings.Visibility = Visibility.Visible;
        split.Visibility = Visibility.Collapsed;
        Title = "Settings - Spoke";
        Arrange();
        // The page takes the focus as a whole, so rebuilding it after a change does not scroll it.
        Enter(settings);
        settings.ChangeView(null, offset, null, true);
    }

    private async Task CloseSettings()
    {
        settings.Visibility = Visibility.Collapsed;
        split.Visibility = Visibility.Visible;
        if (shown == null) detail = false;
        Arrange();
        bool returnToMessage = detail && !panes;
        var version = results.FocusVersion;
        await Load(focus: !returnToMessage);
        if (returnToMessage && version == results.FocusVersion && detail && !panes && MailShown)
            Enter(reading);
    }

    private Task Restyle(Appearance next)
    {
        look = next;
        Arrange();
        Redraw();
        return SaveLook();
    }

    // For a label that is clear only next to its text on screen.
    private Button Action(string label, string spoken, Func<Task> run)
    {
        var button = Action(label, run);
        AutomationProperties.SetName(button, spoken);
        return button;
    }

    private static Grid Setting(string title, string detail, params UIElement[] actions)
    {
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var text = Column(0, Theme.Text(title));
        if (detail.Length > 0) text.Children.Add(Theme.Text(detail, Theme.Secondary));
        text.VerticalAlignment = VerticalAlignment.Center;
        Place(row, text, 0);
        var buttons = Line(actions);
        buttons.VerticalAlignment = VerticalAlignment.Center;
        Place(row, buttons, 0, 1);
        return row;
    }

    private Grid Toggle(string title, bool on, Func<bool, Task> set, string detail = "") =>
        Toggle(title, new ToggleSetting(on, set), detail);

    private Grid Toggle(string title, ToggleSetting setting, string detail, Action<bool>? settled = null)
    {
        var toggle = new ToggleSwitch { IsOn = setting.Saved, MinWidth = 0 };
        AutomationProperties.SetName(toggle, title);
        bool resetting = false;
        toggle.Toggled += async (_, _) =>
        {
            if (resetting) return;
            var requested = toggle.IsOn;
            await Run(() => setting.Set(requested));
            if (setting.Saving) return;
            settled?.Invoke(setting.Saved);
            if (toggle.IsOn == setting.Saved) return;
            resetting = true;
            toggle.IsOn = setting.Saved;
            resetting = false;
        };
        return Setting(title, detail, toggle);
    }

    private async Task ReviewAccess(ProviderAccess access)
    {
        try
        {
            if (await Windows.System.Launcher.LaunchUriAsync(access.Page)) return;
        }
        catch (Exception) { }
        Notify($"Couldn’t open the browser. Go to {access.Page} to review access.", InfoBarSeverity.Error);
    }

    private Button AccessButton(Account account, ProviderAccess[] pages)
    {
        const string label = "Review provider access";
        var spoken = label + " for " + account.Email;
        if (pages.Length == 1) return Action(label, spoken, () => ReviewAccess(pages[0]));
        var menu = new MenuFlyout();
        foreach (var page in pages) menu.Items.Add(Choice(page.Label, () => ReviewAccess(page)));
        var button = new DropDownButton { Content = label, Flyout = menu };
        AutomationProperties.SetName(button, spoken);
        return button;
    }

    private async Task<StackPanel> MailboxSettings(Account account)
    {
        var state = await mail.Status(account.Id);
        var change = state.AddressChange?.Fits(account, Now) == true ? state.AddressChange : null;
        var notes = new List<string>
        {
            account.Sample ? "Sample mail" : account.Kind switch
            {
                Provider.Gmail => "Google", Provider.Graph => "Microsoft", Provider.Imap => "IMAP", Provider.Pop3 => "POP3", _ => account.Provider
            }
        };
        if (!account.Sample)
        {
            notes.Add(change != null ? "New address to review" : pump.Problem(account.Id) is string code ? new MailException(code).Message : state.Offline ? "Offline" : "Connected");
            if (state.Incomplete) notes.Add("older mail is still loading");
            if (account.Standard) notes.Add(account.Kind == Provider.Pop3 ? "drafts and changes stay on this device" : "drafts stay on this device");
        }
        if (state.Pending > 0) notes.Add(state.Pending == 1 ? "1 change waiting" : $"{state.Pending} changes waiting");
        if (state.Failed > 0) notes.Add(state.Failed == 1 ? "1 change failed" : $"{state.Failed} changes failed");
        var section = Column(8, Column(0, Theme.Text(account.Email, Theme.Strong), Theme.Text(string.Join(", ", notes), Theme.Secondary)));
        section.Children.Add(Theme.Text("Spoke reads, organizes and sends mail, and keeps a copy on this device."));
        if (change != null) section.Children.Add(AddressReview(account, change));
        var actions = new List<UIElement>();
        if (state.LostEdits > 0)
        {
            section.Children.Add(Theme.Text(state.LostEdits == 1
                ? "One change couldn’t be verified. The message moved or disappeared."
                : $"{state.LostEdits} changes couldn’t be verified. Messages moved or disappeared.", Theme.Secondary));
            actions.Add(Action("Dismiss notice", "Dismiss notice for " + account.Email, async () =>
            {
                await mail.DismissLostEdits(account.Id);
                await ShowSettings();
            }));
        }
        if (state.Failed > state.LostEdits) actions.Add(Action("Retry failed changes", "Retry failed changes in " + account.Email, async () =>
        {
            await mail.Retry(account.Id);
            pump.Request();
            await Sync();
            await ShowSettings();
        }));
        if (!account.Sample && account.Kind != null) actions.Add(Action("Sign in again", "Sign in to " + account.Email + " again", () => FindAddress(() => SignInAgain(account))));
        if (ProviderAccess.For(account) is { Length: > 0 } pages) actions.Add(AccessButton(account, pages));
        if (!account.Sample) actions.Add(Action("Remove", "Remove " + account.Email, () => Remove(account)));
        if (actions.Count > 0) section.Children.Add(Line([.. actions]));

        section.Children.Add(Setting("Signature", account.Signature.Length > 0 ? account.Signature : "None", Action("Edit", "Edit signature", async () =>
        {
            var box = Input("Text", lines: true);
            box.Text = account.Signature;
            if (!await Ask("Signature for " + account.Email, box, "Save")) return;
            await mail.SetSignature(account.Id, box.Text.ReplaceLineEndings("\n").Trim());
            accounts = await mail.Accounts();
            await ShowSettings();
        })));

        section.Children.Add(Setting("Snippets", "Texts you insert often. Only this mailbox uses them.",
            Action("Edit", "Edit snippets for " + account.Email, () => ShowSnippets(account))));
        section.Children.Add(await TrackingSetting(account));
        if (alerts != null) section.Children.Add(await AlertSetting(alerts, account));

        section.Children.Add(Setting("Auto-label rules", "Preview matches, label messages and undo changes.",
            Action("Manage", "Manage auto-label rules for " + account.Email, () => OpenTool(ShowRules, account))));
        section.Children.Add(Setting("Sender cleanup", "Review older inbox conversations before archiving.",
            Action("Choose sender", "Choose a sender in " + account.Email, () => OpenTool(tool => Cleanup(tool), account))));
        section.Children.Add(Setting("Inbox achievements", "Track days with an empty inbox.",
            Action("View", "View inbox achievements for " + account.Email, () => OpenTool(ShowAchievements, account))));

        section.Children.Add(await WritingSettings(account, state.LocalAI));
        if (WindowsWriter.Packaged) section.Children.Add(await OnDeviceSetting(account));
        if (account.Sample) section.Children.Add(await EndpointSetting(account));
        if (account.Sample) section.Children.Add(ChatGptSetting(account));
        return section;
    }

    private StackPanel Connections()
    {
        var section = Column(8, Theme.Text(sample ? "Sample inbox" : "Add a mailbox", Theme.Strong));
        if (sample)
        {
            section.Children.Add(Setting("Paired phones", "Review sample replies using the Windows language model.",
                Action("Manage", "Manage paired phones", ShowPairing)));
            section.Children.Add(Setting("Leave the sample inbox", "Sample drafts are kept for next time.", Action("Leave", "Leave the sample inbox", () => Open(false))));
            return section;
        }
        section.Children.Add(Theme.Text("Spoke reads, organizes and sends mail, and keeps a copy on this device."));
        var actions = new List<UIElement>();
        if (Accounts.Configured(Provider.Gmail)) actions.Add(Action("Connect Google", () => FindAddress(() => SignIn(Provider.Gmail))));
        if (Accounts.Configured(Provider.Graph)) actions.Add(Action("Connect Microsoft", () => FindAddress(() => SignIn(Provider.Graph))));
        actions.Add(Action("Connect by email address", () => FindAddress(ConnectOther)));
        actions.Add(Action("Try sample inbox", () => Open(true)));
        section.Children.Add(Line([.. actions]));
        return section;
    }
}
