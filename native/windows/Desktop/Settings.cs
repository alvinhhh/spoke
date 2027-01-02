using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    // Mailboxes the user opened or closed on the page.
    private readonly Dictionary<string, bool> mailboxFolds = [];
    private Action<string?>? refreshMailboxSettings;
    private bool rereadAfterSettings;

    private static readonly Uri PrivacyPage = new("https://spoke.alvinhua.ng/privacy");
    private static readonly Uri SupportPage = new("https://spoke.alvinhua.ng/support");

    private static Flow HelpLinks(params UIElement[] more)
    {
        var links = Line([new HyperlinkButton { Content = "Privacy", NavigateUri = PrivacyPage },
            new HyperlinkButton { Content = "Support", NavigateUri = SupportPage }, .. more]);
        links.Margin = QuietEdge;
        return links;
    }

    // Also called after a change, to show what is now in effect.
    private async Task ShowSettings()
    {
        if (!await Leave()) return;
        var owner = mail;
        // Without the package there is no Windows model. Phones paired earlier can still be removed.
        bool pairing = WindowsWriter.Packaged || await owner.Pairing().Kept();
        if (owner != mail || closing) return;
        var close = IconButton("\uE72B", "Back", "Esc");
        close.Click += async (_, _) => await Run(CloseSettings);
        var name = Theme.Text("Settings", Theme.Heading);
        name.VerticalAlignment = VerticalAlignment.Center;
        var page = Column(32, Line(close, name));
        page.Padding = new(16, 8, 16, 32);
        // The visible page can still accept a switch change while this one loads.
        var sections = new List<UIElement>();
        var updates = new Dictionary<string, Action>();
        CancellationToken preferencesChanged;
        do
        {
            preferencesChanged = alerts?.PreferencesChanged ?? default;
            sections.Clear();
            updates.Clear();
            var listed = accounts;
            foreach (var account in listed)
            {
                sections.Add(await MailboxSettings(account, updates));
                if (owner != mail || closing || listed != accounts) return;
                if (preferencesChanged.IsCancellationRequested) break;
            }
        } while (preferencesChanged.IsCancellationRequested);
        page.Children.Add(Column(12,
            Setting("Undo send", "", UndoDelay()),
            Setting("Keyboard shortcuts", "Ctrl+K or ? in the message list",
                Action("View commands", "View commands and keyboard shortcuts", Palette))));
        page.Children.Add(Column(8, [Theme.Text("Mailboxes", Theme.Strong), .. sections]));
        if (!sample) page.Children.Add(Connections());
        if (pairing) page.Children.Add(Column(12, Theme.Text("Devices", Theme.Strong),
            Setting("Paired phones", WindowsWriter.Packaged ? "Draft replies for your phone with the Windows language model." : "Remove phones or turn off pairing.",
                Action("Manage", "Manage paired phones", ShowPairing))));
        page.Children.Add(Column(12, Theme.Text("View", Theme.Strong),
            Toggle("Reading pane beside the list", look.ReadingPane, on => Restyle(look with { ReadingPane = on }), "Shown when the window is wide enough."),
            Toggle("Mark as read when opened", look.MarkReadWhenOpened, on =>
            {
                look = look with { MarkReadWhenOpened = on };
                return SaveLook();
            }),
            Toggle("Compact list", look.Compact, on => Restyle(look with { Compact = on })),
            Toggle("Keyboard shortcuts below the list", look.ShowShortcuts, on => Restyle(look with { ShowShortcuts = on }))));
        if (saved.Length > 0)
        {
            var section = Column(12, Theme.Text("Saved searches", Theme.Strong));
            foreach (var row in saved)
                section.Children.Add(Setting(row.Title, row.Query,
                    Action("Remove", "Remove search " + row.Title, () => RemoveSavedSearch(row))));
            page.Children.Add(section);
        }
        page.Children.Add(Column(4, Theme.Text("About", Theme.Strong),
            Setting("Spoke " + InstalledVersion, "", Action(DirectUpdates && !sample ? "Updates and what’s new" : "What’s new", ShowUpdates, quiet: true)),
            Theme.Text(App.CopyrightNotice, Theme.Secondary),
            HelpLinks(Action("Third-party notices", ShowNotices, quiet: true))));
        var focused = MailShown ? null : FocusedSetting();
        double offset = MailShown ? 0 : settings.VerticalOffset;
        AutomationProperties.SetName(settings, "Settings");
        // Sync may have finished while another section was loading.
        refreshMailboxSettings = id =>
        {
            if (id == null) { foreach (var update in updates.Values) update(); }
            else if (updates.TryGetValue(id, out var refresh)) refresh();
        };
        refreshMailboxSettings(null);
        settings.Content = page;
        settings.Visibility = Visibility.Visible;
        split.Visibility = Visibility.Collapsed;
        Title = "Settings - Spoke";
        Arrange();
        // The page takes the focus as a whole, so rebuilding it after a change does not scroll it.
        Enter(settings);
        settings.ChangeView(null, offset, null, true);
        // Once it is back in place, the control that was used gets the focus again, unless the user has moved on.
        if (focused is var (mailbox, control)) DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (closing || MailShown || dialog != null || !ReferenceEquals(settings.Content, page) || root.XamlRoot == null ||
                !Equals(FocusManager.GetFocusedElement(root.XamlRoot), settings)) return;
            FindSetting(page, mailbox, control)?.Focus(FocusState.Programmatic);
        });
    }

    // Some names repeat between mailboxes, so a control is known by its mailbox and its name.
    private (string? Mailbox, string Control)? FocusedSetting()
    {
        if (root.XamlRoot == null || !HasFocus(settings) ||
            FocusManager.GetFocusedElement(root.XamlRoot) is not Control control || control == settings) return null;
        return SettingName(control) is { Length: > 0 } name ? (MailboxOf(control), name) : null;
    }

    private static string SettingName(Control control) =>
        AutomationProperties.GetName(control) is { Length: > 0 } name ? name : (control as ContentControl)?.Content as string ?? "";

    private static string? MailboxOf(DependencyObject element)
    {
        for (DependencyObject? e = element; e != null; e = VisualTreeHelper.GetParent(e))
            if (e is Expander { Tag: string id }) return id;
        return null;
    }

    private static Control? FindSetting(DependencyObject parent, string? mailbox, string name)
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is Control { IsTabStop: true } control && SettingName(control) == name && MailboxOf(control) == mailbox) return control;
            if (FindSetting(child, mailbox, name) is Control inside) return inside;
        }
        return null;
    }

    private async Task SaveSignature(Account account, string signature)
    {
        var owner = mail;
        if (closing || !accounts.Any(a => Mailboxes.SameMailbox(a, account))) return;
        var saved = await owner.SetSignature(account.Id, signature);
        if (owner != mail || closing) return;
        // Only Reload may change which mailboxes the open search covers.
        if (Mailboxes.WithSignature(accounts, account, saved) is not { } updated) return;
        accounts = updated;
        await LoadSearches();
        if (!MailShown && !closing && owner == mail) await ShowSettings();
    }

    private async Task CloseSettings()
    {
        refreshMailboxSettings = null;
        settings.Visibility = Visibility.Collapsed;
        split.Visibility = Visibility.Visible;
        if (shown == null) detail = false;
        Arrange();
        bool returnToMessage = detail && !panes;
        var version = results.FocusVersion;
        bool reread = rereadAfterSettings;
        rereadAfterSettings = false;
        await Load(focus: !returnToMessage, reread: reread);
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

    // The next message uses it. One already waiting keeps the delay it was sent with.
    private ComboBox UndoDelay()
    {
        var choices = Appearance.UndoChoices;
        var box = new ComboBox
        {
            ItemsSource = choices.Select(seconds => $"{seconds} seconds").ToArray(),
            SelectedIndex = choices.TakeWhile(seconds => seconds != look.UndoSeconds).Count()
        };
        AutomationProperties.SetName(box, "Undo send");
        box.SelectionChanged += async (_, _) =>
        {
            if (box.SelectedIndex < 0 || choices[box.SelectedIndex] == look.UndoSeconds) return;
            look = look with { UndoSeconds = choices[box.SelectedIndex] };
            await Run(SaveLook);
        };
        return box;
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
        var row = new Grid { ColumnSpacing = 16 };
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.RowDefinitions.Add(new() { Height = GridLength.Auto });
        row.RowDefinitions.Add(new() { Height = GridLength.Auto });
        var text = Column(0, Theme.Text(title));
        if (detail.Length > 0) text.Children.Add(Theme.Text(detail, Theme.Secondary));
        text.VerticalAlignment = VerticalAlignment.Center;
        Place(row, text, 0);
        var buttons = Line(actions);
        buttons.VerticalAlignment = VerticalAlignment.Center;
        Place(row, buttons, 0, 1);
        // Wide actions go below in a narrow window or with large text, so they do not squeeze the description.
        row.SizeChanged += (_, e) =>
        {
            bool below = buttons.DesiredSize.Width > e.NewSize.Width * 0.45;
            if (below == (Grid.GetRow(buttons) == 1)) return;
            Grid.SetColumnSpan(text, below ? 2 : 1);
            Grid.SetColumnSpan(buttons, below ? 2 : 1);
            Grid.SetColumn(buttons, below ? 0 : 1);
            Grid.SetRow(buttons, below ? 1 : 0);
            row.RowSpacing = below ? 8 : 0;
        };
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

    private static StackPanel SettingGroup(string title, params UIElement[] rows)
    {
        var name = Theme.Text(title, Theme.Secondary);
        name.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        AutomationProperties.SetHeadingLevel(name, AutomationHeadingLevel.Level4);
        return Column(12, [name, .. rows]);
    }

    // One line for each mailbox, with its state. What needs a decision comes first inside, then the settings by task.
    private async Task<Expander> MailboxSettings(Account account, Dictionary<string, Action> updates)
    {
        var state = await mail.Status(account.Id);
        var change = state.AddressChange?.Fits(account, Now) == true ? state.AddressChange : null;
        var connection = new SyncPump.MailboxConnection(pump, account, state, change != null);
        var status = connection.Read(pump, accounts);
        string Summary(MailStatus snapshot, string note)
        {
            var notes = new List<string>
            {
                account.Sample ? "Sample mail" : account.Kind switch
                {
                    Provider.Gmail => "Google", Provider.Graph => "Microsoft", Provider.Imap => "IMAP", Provider.Pop3 => "POP3", _ => account.Provider
                }
            };
            if (!account.Sample)
            {
                notes.Add(note);
                long now = Now;
                if (snapshot.LastSyncNote(account, now, CultureInfo.CurrentCulture) is string synced) notes.Add(synced);
                if (snapshot.HistoryNote(now, CultureInfo.CurrentCulture, pump.PausedUntil(account.Id) != null, account.Kind) is string progress)
                    notes.Add(progress);
                else if (snapshot.Incomplete) notes.Add("Some mail may be missing on this device");
                if (account.Standard) notes.Add(account.Kind == Provider.Pop3 ? "drafts and changes stay on this device" : "drafts stay on this device");
            }
            if (snapshot.Pending > 0) notes.Add(snapshot.Pending == 1 ? "1 change waiting" : $"{snapshot.Pending} changes waiting");
            if (snapshot.Failed > 0) notes.Add(snapshot.Failed == 1 ? "1 change failed" : $"{snapshot.Failed} changes failed");
            return string.Join(", ", notes);
        }

        var access = new List<UIElement>();
        Button? refresh = account.Sample ? null : Action("Refresh", RefreshMailbox(account), quiet: true);
        if (refresh != null)
        {
            refresh.AllowFocusWhenDisabled = true;
            AutomationProperties.SetName(refresh, "Refresh " + account.Email);
            access.Add(refresh);
        }
        Button? signIn = account.Sample || account.Kind == null ? null
            : Action("Sign in again", "Sign in to " + account.Email + " again", () =>
                connection.IsCurrent(pump, accounts) ? FindAddress(() => SignInAgain(account)) : Task.CompletedTask);
        bool signedOut = signIn != null && status?.NeedsSignIn == true;
        var signInNeeded = Theme.Text("Sign-in needed");
        signInNeeded.VerticalAlignment = VerticalAlignment.Center;
        signInNeeded.Visibility = Shown(signedOut);
        var urgent = Column(12);
        if (change != null) urgent.Children.Add(AddressReview(account, change));
        // Keep the same button in the tree even if it has keyboard focus when sync finishes.
        if (signedOut) urgent.Children.Add(Line(signInNeeded, signIn!));
        else if (signIn != null)
        {
            access.Add(signInNeeded);
            access.Add(signIn);
        }
        if (state.LostEdits > 0)
            urgent.Children.Add(Setting(state.LostEdits == 1 ? "One change couldn’t be verified" : $"{state.LostEdits} changes couldn’t be verified",
                state.LostEdits == 1 ? "The message moved or disappeared." : "Messages moved or disappeared.",
                Action("Dismiss notice", "Dismiss notice for " + account.Email, async () =>
                {
                    await mail.DismissLostEdits(account.Id);
                    await ShowSettings();
                })));
        if (state.Failed > state.LostEdits)
        {
            int failed = state.Failed - state.LostEdits;
            urgent.Children.Add(Setting(failed == 1 ? "One change failed" : $"{failed} changes failed", "",
                Action("Retry failed changes", "Retry failed changes in " + account.Email, async () =>
                {
                    var store = mail;
                    await outboxEdits.Retry(store, account.Id);
                    if (closing || store != mail) return;
                    pump.Request();
                    await Sync();
                    await ShowSettings();
                })));
        }
        if (ProviderAccess.For(account) is { Length: > 0 } pages) access.Add(AccessButton(account, pages));
        if (!account.Sample) access.Add(Action("Remove", "Remove " + account.Email, () => Remove(account)));

        // The list shows how a longer signature begins. Editing shows all of it.
        var signature = account.Signature.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        var writing = SettingGroup("Writing and sending",
            Setting("Signature", signature.Length == 0 ? "None" : signature.Length == 1 ? signature[0] : signature[0] + " …",
                Action("Edit", "Edit signature", async () =>
                {
                    var box = Input("Text", lines: true);
                    box.Text = account.Signature;
                    if (!await Ask("Signature for " + account.Email, box, "Save")) return;
                    await SaveSignature(account, box.Text.ReplaceLineEndings("\n").Trim());
                })),
            Setting("Snippets", "Texts you insert often. Only this mailbox uses them.",
                Action("Edit", "Edit snippets for " + account.Email, () => ShowSnippets(account))),
            await TrackingSetting(account),
            await WritingSettings(account, state.LocalAI));
        if (WindowsWriter.Packaged) writing.Children.Add(await OnDeviceSetting(account));
        writing.Children.Add(await EndpointSetting(account));
        if (Mail.ChatGptClient.Offered(account)) writing.Children.Add(ChatGptSetting(account));

        var inbox = SettingGroup("Inbox");
        if (alerts != null) inbox.Children.Add(await AlertSetting(alerts, account));
        inbox.Children.Add(Setting("Auto-label rules", "Preview matches, label messages and undo changes.",
            Action("Manage", "Manage auto-label rules for " + account.Email, () => OpenTool(ShowRules, account))));
        inbox.Children.Add(Setting("Sender cleanup", "Review older inbox conversations before archiving.",
            Action("Choose sender", "Choose a sender in " + account.Email, () => OpenTool(tool => Cleanup(tool), account))));
        inbox.Children.Add(Setting("Inbox achievements", "Track days with an empty inbox.",
            Action("View", "View inbox achievements for " + account.Email, () => OpenTool(ShowAchievements, account))));

        bool otherAttention = change != null || state.Failed > 0 || state.LostEdits > 0;
        bool attention = signedOut || otherAttention;
        var content = Column(24);
        if (attention) content.Children.Add(urgent);
        content.Children.Add(inbox);
        content.Children.Add(await ImageSettings(account));
        content.Children.Add(writing);
        if (access.Count > 0) content.Children.Add(SettingGroup("Account", Line([.. access])));

        var address = Theme.Text(account.Email);
        address.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        var summary = Theme.Text(Summary(state, status?.Note ?? ""), Theme.Secondary);
        summary.TextWrapping = TextWrapping.Wrap;
        if (attention) summary.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        var header = Column(2, address, summary);
        header.Margin = new(0, 12, 0, 12);
        var row = new Expander
        {
            Header = header, Content = content, Tag = account.Id,
            // A notice sends the user here to review a new address, so that is never folded away.
            IsExpanded = change != null || (mailboxFolds.TryGetValue(account.Id, out bool open) ? open
                : attention || accounts.Length == 1 || account.Id == AccountId),
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch
        };
        // The whole row is the heading.
        AutomationProperties.SetName(row, $"{account.Email}, {summary.Text}");
        AutomationProperties.SetHeadingLevel(row, AutomationHeadingLevel.Level3);
        if (!account.Sample) updates.Add(account.Id, () =>
        {
            if (connection.Read(pump, accounts) is not { } next) return;
            if (refresh != null)
            {
                var progress = RefreshStatus(account);
                var label = progress ?? "Refresh";
                if (refresh.Content as string != label)
                {
                    refresh.Content = label;
                    refresh.IsEnabled = progress == null;
                    AutomationProperties.SetName(refresh, "Refresh " + account.Email +
                        (progress == null ? "" : ", " + progress));
                }
            }
            if (next != status)
            {
                status = next;
                summary.FontWeight = change != null || next.State.Failed > 0 || next.State.LostEdits > 0 || next.NeedsSignIn
                    ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
                signInNeeded.Visibility = Shown(next.NeedsSignIn);
            }
            // A pause can end or return after a clock change with the same cached status.
            var text = Summary(next.State, next.Note);
            if (summary.Text == text) return;
            summary.Text = text;
            AutomationProperties.SetName(row, $"{account.Email}, {summary.Text}");
        });
        row.Expanding += (_, _) => mailboxFolds[account.Id] = true;
        row.Collapsed += (_, _) => mailboxFolds[account.Id] = false;
        return row;
    }

    private StackPanel Connections()
    {
        var section = Column(12);
        Button add = null!;
        add = Action("Add account", Do(Expand));
        section.Children.Add(add);
        return section;

        void Expand()
        {
            var (fields, waiting, address) = AccountForm(Cancel);
            var form = Column(12, Theme.Text("Add account", Theme.Strong), fields, waiting);
            form.Width = SignInWidth * display.TextScaleFactor;
            form.HorizontalAlignment = HorizontalAlignment.Left;
            section.Children.Clear();
            section.Children.Add(form);
            Enter(address);
        }

        void Cancel()
        {
            section.Children.Clear();
            section.Children.Add(add);
            Enter(add);
        }
    }
}
