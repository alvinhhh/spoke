using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Shapes;
using Windows.System;

namespace Spoke.Desktop;

// Within the sidebars a conversation replaces the list or opens next to it.
internal sealed partial class Workspace
{
    private enum Kind { Mail, Reminders, Drafts, Outbox }
    private sealed record Location(string Name, View View, Kind Kind = Kind.Mail);

    private static readonly Location Inbox = new("Inbox", View.Inbox);
    // A folder selection keeps the account and clears search. A nonempty query searches all mail.
    private static readonly Location UnreadInbox = new("Unread inbox", View.UnreadInbox);
    private static readonly Location[][] Folders =
    [
        [Inbox, new("Starred", View.Starred), new("Snoozed", View.Snoozed),
            new("Follow-ups", View.Reminders, Kind.Reminders), new("Done", View.Archive)],
        [new("Drafts", View.All, Kind.Drafts), new("Outbox", View.All, Kind.Outbox),
            new("Sent", View.Sent), new("All mail", View.All)],
        [new("Trash", View.Trash)]
    ];
    private static readonly Location[] Categories =
        [new("Important", View.Important), new("Needs reply", View.NeedsReply), new("Waiting", View.Waiting), new("Newsletters", View.Newsletters)];
    private static IEnumerable<Location> Places => Folders.SelectMany(f => f).Concat(Categories);

    private const double ListWidth = 1140, PageWidth = 760;

    // A grid of its own only so the pointer can show that the edge moves.
    private sealed partial class Divider : Grid
    {
        public Divider() => ProtectedCursor = InputSystemCursor.Create(InputSystemCursorShape.SizeWestEast);
    }

    private readonly Grid desk = new(), split = new(), listPane = new(), readerPane = new();
    private readonly Grid toolbar = new() { ColumnSpacing = 4, MinHeight = 48 }, title = new() { ColumnSpacing = 12 };
    private readonly ColumnDefinition listColumn = new(), dividerColumn = new(), readerColumn = new();
    private readonly Divider readerDivider = new() { Visibility = Visibility.Collapsed };
    private readonly ScrollViewer settings = new() { Visibility = Visibility.Collapsed, IsTabStop = true };
    private readonly TextBlock heading = Theme.Text("Inbox", Theme.Heading), mailboxNote = Theme.Text("", Theme.Secondary);
    private readonly TextBlock chooserScope = Theme.Text("", Theme.Secondary);
    // Always as wide as the space for the note, whatever its text.
    private readonly Grid noteSlot = new();
    private readonly Dictionary<TextBlock, (string Full, double Width, double TextScale, Account[] Accounts)> fittedAddresses = [];
    private readonly TextBlock commandsKey = Theme.Text("Ctrl+K", "CaptionTextBlockStyle");
    private readonly MenuFlyout folders = new() { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
    private readonly CommandBar tools = Toolbar();
    private Button menu = null!, outbox = null!, shortcuts = null!;
    private AppBarButton find = null!, pane = null!, newMessage = null!, settingsCommand = null!;
    private Appearance look = new();
    private Location place = Inbox;
    private bool UnreadOnly => place == UnreadInbox && !searching;
    private string? chosen;
    private Dictionary<string, int> pendingByAccount = [];
    private Dictionary<ThreadKey, (string Text, Outgoing? Item)> queuedReplies = [];
    private readonly QuerySlot outboxReads = new();
    private int unsent => Scope.Sum(account => pendingByAccount.GetValueOrDefault(account.Id));
    // Panes: list and message side by side. Detail: otherwise, the message is on screen and not the list.
    private bool panes, detail;
    private (double Width, double TextScale) arrangedAt;
    private bool multipleMailboxes;

    private string? AccountId => accounts.Length > 1 ? chosen : null;
    // The only connected mailbox counts as selected. Null in the combined view.
    private Account? CurrentMailbox => accounts.Length == 1 ? accounts[0] : accounts.FirstOrDefault(a => a.Id == AccountId);
    private string MailboxAddress => CurrentMailbox?.Email ?? (AccountId == null ? "All accounts" : "Account unavailable");
    private IEnumerable<Account> Scope => accounts.Where(a => AccountId == null || a.Id == AccountId);

    private void BuildInbox()
    {
        BuildToolbar();
        BuildList();
        BuildReader();
        split.ColumnDefinitions.Add(listColumn);
        split.ColumnDefinitions.Add(dividerColumn);
        split.ColumnDefinitions.Add(readerColumn);
        Place(split, listPane, 0);
        BuildDivider();
        Place(split, readerDivider, 0, 1);
        Place(split, readerPane, 0, 2);
        BuildSidebars();
        desk.Children.Add(settings);
    }

    private static string Hint(string label, string keys) => keys.Length > 0 ? $"{label} ({keys})" : label;

    private static Button IconButton(string glyph, string name, string keys = "")
    {
        var button = new Button { Content = Theme.Icon(glyph), Style = Theme.Get<Style>(Theme.Subtle), Width = 40, Height = 36, Padding = new(0) };
        Name(button, name, keys);
        return button;
    }

    private static void Name(Button button, string name, string keys)
    {
        AutomationProperties.SetName(button, name);
        AutomationProperties.SetAcceleratorKey(button, keys);
        ToolTipService.SetToolTip(button, Hint(name, keys));
    }

    private static CommandBar Toolbar() => new()
    {
        DefaultLabelPosition = CommandBarDefaultLabelPosition.Right, IsDynamicOverflowEnabled = false,
        VerticalAlignment = VerticalAlignment.Center, VerticalContentAlignment = VerticalAlignment.Center
    };

    private AppBarButton Command(string label, string glyph, string keys, Func<Task> run)
    {
        var button = new AppBarButton { Label = label, Icon = Theme.Icon(glyph), KeyboardAcceleratorTextOverride = keys };
        button.Click += async (_, _) => await Run(run);
        return button;
    }

    // Buttons in the bar show only their icon, so a tooltip names them and their key. Those in the menu show both themselves.
    private static void Fill(CommandBar bar, AppBarButton[] icons, AppBarButton[] menu)
    {
        foreach (var button in icons)
        {
            (button.Width, button.LabelPosition) = (44, CommandBarLabelPosition.Collapsed);
            ToolTipService.SetToolTip(button, Hint(button.Label, button.KeyboardAcceleratorTextOverride));
            bar.PrimaryCommands.Add(button);
        }
        foreach (var button in menu) bar.SecondaryCommands.Add(button);
    }

    private static void Relabel(AppBarButton button, string label)
    {
        if (button.Label == label) return;
        button.Label = label;
        if (button.LabelPosition == CommandBarLabelPosition.Collapsed)
            ToolTipService.SetToolTip(button, Hint(label, button.KeyboardAcceleratorTextOverride));
    }

    private MenuFlyoutItem Choice(string label, Func<Task> run, string keys = "")
    {
        var item = new MenuFlyoutItem { Text = label, KeyboardAcceleratorTextOverride = keys };
        item.Click += async (_, _) => await Run(run);
        return item;
    }

    private RadioMenuFlyoutItem Radio(string label, string group, bool on, Func<Task> run)
    {
        var item = new RadioMenuFlyoutItem { Text = label, GroupName = group, IsChecked = on };
        item.Click += async (_, _) => await Run(run);
        return item;
    }

    // Update open menu rows in place so a background check never moves keyboard focus.
    private event Action? openChoicesChanged;
    private void RefreshOpenChoices() => openChoicesChanged?.Invoke();

    private void TrackChoice(FrameworkElement item, Action update)
    {
        update();
        item.Loaded += (_, _) =>
        {
            openChoicesChanged += update;
            update();
        };
        item.Unloaded += (_, _) => openChoicesChanged -= update;
    }

    private RadioMenuFlyoutItem MailboxRadio(Account? account, string group, bool on, Func<Task> run)
    {
        var item = Radio(account?.Email ?? "All accounts", group, on, run);
        if (account == null) return item;
        var provider = Mailboxes.PickerProvider(account);
        item.Height = double.NaN;
        AutomationProperties.SetName(item, provider == null ? account.Email : $"{account.Email}, {provider}");
        TrackChoice(item, () =>
        {
            var page = AccountId == null || account.Id == AccountId ? CurrentCoveragePage : null;
            var note = pump.MailboxNote(account, page, coverageRevision);
            if (pump.RefreshingMailbox(account)) note = note == null ? "Updating…" : "Updating…\n" + note;
            var detail = provider == null ? note : note == null ? provider : $"{provider} · {note}";
            string label = detail == null ? account.Email : account.Email + "\n" + detail;
            if (item.Text == label) return;
            item.Text = label;
            AutomationProperties.SetHelpText(item, note ?? "");
            ToolTipService.SetToolTip(item, label);
        });
        return item;
    }

    private Func<Task> RefreshMailbox(Account account)
    {
        var owner = pump;
        return Do(() =>
        {
            if (sample || owner != pump || !accounts.Any(a => ReferenceEquals(a, account))) return;
            if (!owner.RequestMailbox(account)) return;
            UpdateMailboxCaption();
            if (!MailShown) refreshMailboxSettings?.Invoke(account.Id);
            // Each row updates on MailboxChecked, even if another mailbox is still waiting.
            _ = Run(Sync);
        });
    }

    private string? RefreshStatus(Account account) => pump.PausedUntil(account.Id) is DateTimeOffset until
        ? $"Paused until {until.ToLocalTime():t}" : pump.CheckingMailbox(account) ? "Checking…" : null;

    private void AddMailboxActions(MenuFlyout menu)
    {
        if (sample) return;
        Task Reconnect(Account target)
        {
            CloseSidebarOverlays();
            return FindAddress(() => SignInAgain(target));
        }

        var items = new List<MenuFlyoutItem>();
        var reconnect = new List<MenuFlyoutItem>();
        foreach (var account in accounts.Where(a => !a.Sample))
        {
            if (pump.MailboxSignIn(account, Reconnect) is { } signIn)
            {
                var provider = Mailboxes.PickerProvider(account);
                var label = provider == null ? "Sign in again" : $"Sign in again · {provider}";
                var action = Choice(label + "\n" + account.Email, () => signIn(pump, accounts));
                action.Height = double.NaN;
                var name = $"Sign in to {account.Email} again";
                AutomationProperties.SetName(action, provider == null ? name : $"{name} with {provider}");
                ToolTipService.SetToolTip(action, action.Text);
                reconnect.Add(action);
            }
            var item = Choice(account.Email, RefreshMailbox(account));
            AutomationProperties.SetName(item, "Refresh " + account.Email);
            item.Height = double.NaN;
            TrackChoice(item, () =>
            {
                var status = RefreshStatus(account);
                string label = status == null ? account.Email : account.Email + "\n" + status;
                if (item.Text != label) item.Text = label;
                item.IsEnabled = status == null && accounts.Any(a => ReferenceEquals(a, account));
                AutomationProperties.SetHelpText(item, status ?? "");
            });
            items.Add(item);
        }
        if (items.Count == 0) return;
        menu.Items.Add(new MenuFlyoutSeparator());
        foreach (var action in reconnect) menu.Items.Add(action);
        menu.Items.Add(Submenu("Refresh account", [.. items]));
    }

    private void BuildToolbar()
    {
        var arrow = Theme.Icon("\uE70D");
        arrow.FontSize = 12;
        arrow.VerticalAlignment = VerticalAlignment.Center;
        var location = new Grid { ColumnSpacing = 9 };
        location.ColumnDefinitions.Add(new());
        location.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var caption = new StackPanel();
        caption.Children.Add(heading);
        caption.Children.Add(chooserScope);
        Place(location, caption, 0);
        Place(location, arrow, 0, 1);
        chooserScope.Visibility = Visibility.Collapsed;
        menu = new Button
        {
            Content = location, Style = Theme.Get<Style>(Theme.Subtle), Flyout = folders,
            Padding = new(11, 0, 11, 0), MinHeight = 40, MinWidth = 40
        };
        Name(menu, "Folders", "G");
        shortcuts = Action("", Palette, quiet: true);
        var command = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        command.Children.Add(Theme.Text("Commands", "CaptionTextBlockStyle"));
        command.Children.Add(commandsKey);
        shortcuts.Content = command;
        Name(shortcuts, "Commands and shortcuts", "Ctrl+K");
        folders.Opening += (_, _) => FillFolders();
        foreach (var note in new[] { heading, mailboxNote, chooserScope })
        {
            note.TextWrapping = TextWrapping.NoWrap;
            note.TextTrimming = TextTrimming.CharacterEllipsis;
            note.VerticalAlignment = VerticalAlignment.Center;
        }
        outbox = Action("", () => Go(Kind.Outbox), quiet: true);
        outbox.Visibility = Visibility.Collapsed;
        find = Command("Search", "\uE721", "/", OpenSearch);
        AutomationProperties.SetName(find, "Search");
        AutomationProperties.SetAcceleratorKey(find, "/");
        pane = Command("Show reading pane", "\uE90D", "P", TogglePane);
        newMessage = Command("New message", "\uE70F", "C", () => Compose(ComposeMode.New));
        settingsCommand = Command("Settings", "\uE713", "", ShowSettings);
        updateCommand = Command("Update Spoke", "\uE896", "", ShowUpdates);
        updateCommand.Visibility = Visibility.Collapsed;
        Fill(tools, [find, newMessage, pane],
        [
            Command("New message from another address…", "\uE70F", "", () => Compose(ComposeMode.New, true)),
            Command("Refresh", "\uE72C", "F5", Refresh), Command("Search filters…", "\uE71C", "", ChooseFilters),
            Command("Commands and shortcuts", "\uE765", "Ctrl+K", Palette), updateCommand, settingsCommand
        ]);
        toolbar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        toolbar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        toolbar.ColumnDefinitions.Add(new());
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        title.ColumnDefinitions.Add(new());
        title.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        title.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        noteSlot.Children.Add(mailboxNote);
        noteSlot.SizeChanged += (_, _) => UpdateMailboxCaption();
        Place(title, noteSlot, 0);
        Place(title, outbox, 0, 1);
        Place(title, shortcuts, 0, 2);
        Place(toolbar, menu, 0);
        Place(toolbar, title, 0, 1);
        Place(toolbar, BuildSearch(), 0, 1);
        Place(toolbar, tools, 0, 2);
    }

    private readonly Grid guide = new() { Visibility = Visibility.Collapsed }, paneGuide = new();
    private readonly StackPanel listKeys = KeyGroup(), moreKeys = KeyGroup(), editKeys = KeyGroup(), resultKeys = KeyGroup();
    private readonly TextBlock replyHint = Theme.Text("Reply", Theme.Secondary);
    private bool includeReplyAccount;
    private readonly TextBlock submitLabel = Theme.Text("Results", Theme.Secondary);
    private StackPanel openKey = null!;
    private Button paletteKey = null!;

    private static StackPanel KeyGroup() => new() { Orientation = Orientation.Horizontal, Spacing = 20 };

    private void ShowGuideKeys(bool editing)
    {
        if (guide.Visibility != Visibility.Visible) return;
        listKeys.Visibility = Shown(!searching || !editing);
        editKeys.Visibility = Shown(searching && editing);
        resultKeys.Visibility = Shown(searching && !editing);
        if (searching && editing)
        {
            string next = Query != "" && Scope.Any(a => a.SearchesOnline) ? "Search server" : "Results";
            if (submitLabel.Text != next) submitLabel.Text = next;
        }
    }

    private Grid BuildShortcutGuide()
    {
        static StackPanel KeyHint(string key, string action, TextBlock? label = null)
        {
            var pair = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 5 };
            var letter = Theme.Text(key, Theme.Secondary);
            letter.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
            pair.Children.Add(letter);
            pair.Children.Add(label ?? Theme.Text(action, Theme.Secondary));
            return pair;
        }
        var keys = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 20, Margin = new(40, 4, 40, 4),
            HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center
        };
        listKeys.Children.Add(KeyHint("J", "Next"));
        listKeys.Children.Add(KeyHint("K", "Previous"));
        openKey = KeyHint("Enter", "Open");
        listKeys.Children.Add(openKey);
        listKeys.Children.Add(KeyHint("R", "", replyHint));
        var doneHint = KeyHint("E", "Done");
        AutomationProperties.SetAutomationId(doneHint.Children[1], "ArchiveShortcut");
        listKeys.Children.Add(doneHint);
        moreKeys.Children.Add(KeyHint("H", "Snooze"));
        moreKeys.Children.Add(KeyHint("Z", "Undo"));
        listKeys.Children.Add(moreKeys);
        // Keep the command list discoverable when it no longer fits beside the folder.
        paletteKey = Action("", Palette, quiet: true);
        paletteKey.Content = KeyHint("Ctrl+K", "Commands");
        paletteKey.Padding = new(4, 0, 4, 0);
        Name(paletteKey, "Commands and shortcuts", "Ctrl+K");
        listKeys.Children.Add(paletteKey);
        editKeys.Children.Add(KeyHint("Enter", "", submitLabel));
        editKeys.Children.Add(KeyHint("Esc", "Close search"));
        resultKeys.Children.Add(KeyHint("Esc", "Close search"));
        editKeys.Visibility = resultKeys.Visibility = Visibility.Collapsed;
        keys.Children.Add(listKeys);
        keys.Children.Add(editKeys);
        keys.Children.Add(resultKeys);
        var hide = IconButton("\uE711", "Hide keyboard shortcuts");
        hide.HorizontalAlignment = HorizontalAlignment.Right;
        hide.AllowFocusOnInteraction = false;
        hide.Click += async (_, _) =>
        {
            if (searching && !HasFocus(list)) Enter(search);
            else FocusList();
            await Run(() => Restyle(look with { ShowShortcuts = false }));
        };
        guide.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle"), VerticalAlignment = VerticalAlignment.Top });
        guide.Children.Add(keys);
        guide.Children.Add(hide);
        paneGuide.Children.Add(guide);
        split.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) => PlaceGuide());
        return paneGuide;
    }

    // The notice stays in the window even when the list gives way to a message or settings.
    // In split view keep the shortcuts under the list, independent of the reader.
    private void PlaceGuide()
    {
        bool showingList = (panes || !detail) && MailShown && stage.Children.Contains(desk);
        footerGuide.Visibility = Shown(showingList);
        var host = panes || HasInlineSidebar ? paneGuide : footerGuide;
        if (guide.Parent is not Grid current || current == host) return;
        var focused = guide.XamlRoot != null && HasFocus(guide)
            ? FocusManager.GetFocusedElement(guide.XamlRoot) as Control : null;
        current.Children.Remove(guide);
        host.Children.Add(guide);
        if (showingList && focused != null)
        {
            if (!focused.Focus(FocusState.Keyboard)) FocusList(tryRealized: true);
        }
    }

    private void FillFolders()
    {
        MenuFlyoutItem Folder(Location next) => Radio(next.Kind == Kind.Outbox && unsent > 0 ? $"{next.Name} ({unsent})" : next.Name,
            "folder", next == place, () => Go(next));
        folders.Items.Clear();
        foreach (var group in Folders)
        {
            foreach (var next in group)
            {
                folders.Items.Add(Folder(next));
                if (next == Inbox) folders.Items.Add(Folder(UnreadInbox));
            }
            folders.Items.Add(new MenuFlyoutSeparator());
        }
        folders.Items.Add(Submenu("Categories", [.. Categories.Select(Folder)]));
        if (accounts.Length < 2) return;
        folders.Items.Add(new MenuFlyoutSeparator());
        folders.Items.Add(MailboxRadio(null, "mailbox", chosen == null, () => ShowMailbox(null)));
        foreach (var account in accounts)
            folders.Items.Add(MailboxRadio(account, "mailbox", chosen == account.Id, () => ShowMailbox(account.Id)));
        AddMailboxActions(folders);
    }

    private static MenuFlyoutSubItem Submenu(string label, MenuFlyoutItem[] items)
    {
        var menu = new MenuFlyoutSubItem { Text = label };
        foreach (var item in items) menu.Items.Add(item);
        return menu;
    }

    private void BuildDivider()
    {
        var thumb = new Thumb { Style = Theme.Get<Style>("DividerStyle") };
        AutomationProperties.SetName(thumb, "List width. Use the left and right arrow keys.");
        thumb.DragDelta += (_, e) => Resize(e.HorizontalChange);
        thumb.DragCompleted += async (_, _) => await Run(SaveLook);
        thumb.KeyDown += async (_, e) =>
        {
            if (e.Key is not (VirtualKey.Left or VirtualKey.Right)) return;
            e.Handled = true;
            Resize(e.Key == VirtualKey.Left ? -24 : 24);
            await Run(SaveLook);
        };
        readerDivider.Children.Add(thumb);
    }

    private void Resize(double by)
    {
        double total = listColumn.ActualWidth + readerColumn.ActualWidth;
        if (!panes || total <= 0) return;
        look = look with { ListShare = Math.Clamp((listColumn.ActualWidth + by) / total, 0.25, 0.6) };
        Arrange();
    }

    private Task appearanceWrite = Task.CompletedTask;

    private Task SaveLook()
    {
        // A later click must win even when an earlier disk write is slow or failed.
        var next = look;
        return appearanceWrite = appearanceWrite.ContinueWith(
            _ => vault.SaveAppearance(next), TaskScheduler.Default);
    }

    private async Task TogglePane()
    {
        if (pane.Visibility != Visibility.Visible) return;
        LeaveConfirmation();
        var focused = FocusedRow;
        look = look with { ReadingPane = !look.ReadingPane };
        Arrange();
        if (!panes && composer == null) Return();
        else if (panes && focused != null) FocusList(Rows.FirstOrDefault(r => r.Key == focused.Key));
        await SaveLook();
    }

    // Widths grow with the Windows text size, because the text needs the room. Two panes need enough of it for both.
    private void Arrange()
    {
        double width = root.ActualWidth, scale = display.TextScaleFactor;
        if (width <= 0) return;
        arrangedAt = (width, scale);
        bool room = width >= 900 * scale, before = panes;
        pane.Visibility = Shown(room);
        Relabel(pane, look.ReadingPane ? "Hide reading pane" : "Show reading pane");
        panes = look.ReadingPane && room;
        // A full-page message can outlive its list row. Drop it before split
        // view exposes commands for the replacement, even if Load fails.
        if (!before && panes && composer == null && !ReaderMatchesSelection)
        {
            detail = false;
            threads.Cancel();
            ClearReader();
        }
        // Only a single selected message can follow focus into a full page.
        if (before && !panes) detail = composer != null || (ReaderMatchesSelection && HasFocus(readerPane));
        ArrangeSidebars(width, scale);
        // In single-pane mode both pages occupy the same column. Opening
        // and closing a message only needs to swap their visibility.
        Grid.SetColumn(readerPane, panes ? 2 : 0);
        listColumn.Width = new(panes ? look.ListShare : 1, GridUnitType.Star);
        readerColumn.Width = panes ? new(1 - look.ListShare, GridUnitType.Star) : new(0);
        PlacePanes();
        if (before != panes) UpdateCommands();
        // A zero-width Thumb is still a keyboard target when a row is recycled.
        readerDivider.Visibility = Shown(panes);
        dividerColumn.Width = new(panes ? 9 : 0);
        listColumn.MinWidth = panes ? 280 : 0;
        readerColumn.MinWidth = panes ? 380 : 0;
        back.Visibility = Shown(!panes);
        // A page needs no frame around it. Of two panes, the frame shows which one the keys move.
        reading.UseSystemFocusVisuals = panes;
        reader.MaxWidth = PageWidth * scale;
        if (settings.Content is FrameworkElement page) page.MaxWidth = reader.MaxWidth + 32;
        commands.MaxWidth = reader.MaxWidth + 32;
        AutomationProperties.SetLandmarkType(listPane, panes ? AutomationLandmarkType.Navigation : AutomationLandmarkType.Main);
        ArrangeList();
        ArrangeComposer();
        RefreshVisibleContext();
        if (panes && !before && composer == null && mail != null) _ = Run(() => Load(reread: true));
        DropViewedRow();
    }

    // The list fills its pane, so the wheel and the scroll bar work across the window. Its padding centers the rows.
    private void ArrangeList()
    {
        double width = listPane.ActualWidth, scale = display.TextScaleFactor;
        if (width <= 0) return;
        double side = Math.Max(width < 641 * scale ? 0 : 12, (width - ListWidth * scale) / 2);
        // Align the folder with the first sender. Keep the menu reachable while searching.
        toolbar.Margin = new(side + (searching ? 4 : 20), 0, side, 0);
        double units = (width - 2 * side) / scale;
        tools.Visibility = Shown(!searching || units >= 545);
        guide.Margin = new(side, 0, side, 0);
        bool showGuide = look.ShowShortcuts && (searching || place == Inbox || place == UnreadInbox) && units >= 480;
        // Keep Ctrl+K reachable after hiding the shortcut guide in a narrower list.
        shortcuts.Visibility = Shown(units >= 760 || !showGuide && units >= 485);
        commandsKey.Visibility = Shown(units >= 760);
        bool moveFocus = !showGuide ? HasFocus(guide) : (searching || units >= 760) && HasFocus(paletteKey);
        guide.Visibility = Shown(showGuide);
        moreKeys.Visibility = Shown(!searching && units >= 760);
        paletteKey.Visibility = Shown(!searching && units < 760);
        openKey.Visibility = Shown(!panes && units >= (searching ? 650 : 600));
        // Reserve the key guide first. A narrow pane already names the
        // mailbox in its reader, next to the reply control.
        bool room = !panes && units >= (searching ? 795 : 650) + labelWidth;
        if (room != includeReplyAccount)
        {
            includeReplyAccount = room;
            UpdateReplyHint(Targets);
        }
        ShowGuideKeys(searching && HasFocus(search));
        notes.Margin = new(side + 32, 0, side + 16, 0);
        list.Padding = new(side, 0, side, 24);
        UseLayout(look.Layout(units));
        if (moveFocus && listPane.Visibility == Visibility.Visible && MailShown && dialog == null)
            FocusList(tryRealized: true);
        ArrangeMailbox(units, scale);
        UpdateMailboxScope();
    }

    private void ArrangeMailbox(double units, double scale)
    {
        multipleMailboxes = accounts.Length > 1;
        bool stacked = multipleMailboxes && !searching && units < 485;
        // Keep the same keyboard stop. In a split pane the account fits under
        // the folder, even when there is no room for a separate address.
        mailboxNote.Visibility = Shown(!stacked);
        chooserScope.Visibility = Shown(stacked || searching && (multipleMailboxes || units >= 545));
        heading.MaxWidth = stacked ? 120 * scale : double.PositiveInfinity;
        // Reserve the caption, chevron, padding and gaps before fitting icons.
        bool compactTools = !searching && units < 485;
        tools.IsDynamicOverflowEnabled = compactTools;
        tools.MaxWidth = compactTools ? Math.Max(44, (units - 120) * scale - 72) : double.PositiveInfinity;
        ArrangeSearchOpener(units);

        // Give the input the full line when sharing it with the chooser would
        // leave little space after the filter and Cancel buttons.
        bool below = searching && multipleMailboxes && units < 340;
        Position(title, stacked); // Only the pending Outbox button can remain.
        Position(finder, below);
        double reserve = units >= 545 ? 456 : 270;
        chooserScope.MaxWidth = (stacked ? 120 : below ? 172 : Math.Clamp(units - reserve, 68, 172)) * scale;

        static void Position(Grid item, bool secondLine)
        {
            Grid.SetRow(item, secondLine ? 1 : 0);
            Grid.SetColumn(item, secondLine ? 0 : 1);
            Grid.SetColumnSpan(item, secondLine ? 3 : 1);
        }
    }

    private void ArrangeSearchOpener(double units)
    {
        // Keep one command and focus target as the list resizes. The bar places
        // its label beside the icon and measures it at the Windows text size.
        // With the sidebar folded, leave space for the address, Compose and any pending Outbox.
        double reserve = (MailboxInline ? 0 : 96) + (outbox.Visibility == Visibility.Visible ? 112 : 0);
        bool labelled = units >= 550 + reserve;
        if (labelled == (find.LabelPosition == CommandBarLabelPosition.Default)) return;
        find.LabelPosition = labelled ? CommandBarLabelPosition.Default : CommandBarLabelPosition.Collapsed;
        find.Width = labelled ? double.NaN : 44;
        find.Label = labelled ? "Search mail\u2003/" : "Search";
    }

    private void UpdateMailboxScope()
    {
        RefreshMailboxSidebar();
        ShowSync();
        // A reload can add or remove an account without resizing the pane.
        if (multipleMailboxes != (accounts.Length > 1) && listPane.ActualWidth > 0)
        {
            double scale = display.TextScaleFactor;
            ArrangeMailbox((listPane.ActualWidth - 2 * toolbar.Margin.Right) / scale, scale);
        }
        UpdateMailboxCaption();
    }

    private void UpdateMailboxCaption()
    {
        if (accounts.Length == 0 || closing) return;
        RefreshOpenChoices();
        var pending = sample ? null : pump.RefreshCaption(Scope);
        bool unified = accounts.Length > 1 && AccountId == null;
        string address = MailboxAddress;
        string Caption(string label) => pending ?? (unified && MailboxInline
            ? sample ? "Sample mail" : ""
            : sample ? label + " · Sample mail" : label);
        string wide = Caption(sample && AccountId is string key ? labels.GetValueOrDefault(key, address) : address);
        if (ShowAddress(mailboxNote, wide, noteSlot.ActualWidth))
            ToolTipService.SetToolTip(mailboxNote, mailboxNote.Text == wide ? null : wide);
        if (chooserScope.Visibility != Visibility.Visible) return;
        // Beside "Sample mail" there is room only for the short name of a sample mailbox.
        string compact = sample && !searching && AccountId is string selected
            ? compactLabels.GetValueOrDefault(selected, address) : address;
        // Keep the search scope visible while the two accounts finish independently.
        string scope = searching ? compact : Caption(compact);
        ShowAddress(chooserScope, scope, chooserScope.MaxWidth);
    }

    // Shortens only the address at the start of the text. Screen readers always get all of it.
    // False if nothing changed since the last call.
    private bool ShowAddress(TextBlock label, string full, double width)
    {
        var next = (full, width, display.TextScaleFactor, accounts);
        if (fittedAddresses.TryGetValue(label, out var last) && last == next) return false;
        fittedAddresses[label] = next;
        string text = full;
        if (CurrentMailbox is { } account && width > 0 && double.IsFinite(width) &&
            full.StartsWith(account.Email, StringComparison.Ordinal))
        {
            string rest = full[account.Email.Length..];
            var measure = new TextBlock
            {
                Style = label.Style, FontSize = label.FontSize, FontWeight = label.FontWeight, TextWrapping = TextWrapping.NoWrap
            };
            text = Mailboxes.FitAddress(account.Email, accounts.Select(a => a.Email), shortened =>
            {
                measure.Text = shortened + rest;
                measure.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
                return measure.DesiredSize.Width + 1 <= width;
            }) + rest;
        }
        if (label.Text != text) label.Text = text;
        AutomationProperties.SetName(label, full);
        return true;
    }

    private static Visibility Shown(bool visible) => visible ? Visibility.Visible : Visibility.Collapsed;

    private void PlacePanes()
    {
        bool revealList = listPane.Visibility == Visibility.Collapsed && (panes || !detail);
        listPane.Visibility = Shown(panes || !detail);
        readerPane.Visibility = Shown(panes || detail);
        if (revealList) RefreshDoneActions();
        PlaceGuide();
    }

    private bool SameReaderLayout => composer == null && shown?.Thread != null && arrangedAt.Width > 0 &&
        arrangedAt == (root.ActualWidth, display.TextScaleFactor);

    private void ShowDetail(bool show)
    {
        detail = show;
        // Opening a thread at the current size does not change the toolbar,
        // list layout or editor. Keep the hidden list out of the tab order.
        if (show && SameReaderLayout)
        {
            if (!panes) PlacePanes();
            RefreshVisibleContext();
            return;
        }
        Arrange();
    }

    private void Return()
    {
        draftReads.Cancel();
        threads.Cancel();
        viewed.Cancel();
        bool returning = !panes && detail && SameReaderLayout;
        if (returning)
        {
            detail = false;
            PlacePanes();
            // Account labels and list settings can change during a read.
            ArrangeList();
        }
        else ShowDetail(false);
        DropViewedRow();
        // Returning from a reply can replace the original entry during the reload.
        if (Selected == null && shown != null && Rows.FirstOrDefault(row => row.Key == shown.Key) is Entry current)
            Quietly(() => Choose(current));
        // A resize while the list was hidden may still replace its template.
        FocusList(tryRealized: returning && listPane.ActualWidth == split.ActualWidth);
        RefreshVisibleContext();
    }

    private void FocusList(Entry? row = null, bool tryRealized = false)
    {
        // A simple move into the inbox or search results needs a target for
        // R and E. Explicit focus moves and Ctrl selections stay independent.
        if (!panes && !detail && composer == null && dialog == null && MailShown &&
            listPane.Visibility == Visibility.Visible &&
            results.ShouldSelectFirst(searching, place == Inbox || place == UnreadInbox, row != null, list.SelectedItems.Count) &&
            Rows.FirstOrDefault() is Entry { Source: Row } first)
            Choose(first);

        // Triage leaves the pane in place. The next message may already be
        // visible. Check both directions in case WinUI recycled its container.
        if (tryRealized && (row ?? Selected ?? Rows.FirstOrDefault()) is Entry current &&
            listPane.ActualWidth > 0 && list.ContainerFromItem(current) is ListViewItem { IsLoaded: true } realized &&
            list.ItemFromContainer(realized) is Entry visible && visible.Key == current.Key &&
            realized.Focus(listFocus) && FocusedRow?.Key == current.Key) return;

        // A navigation or resize may still have to swap the row template.
        listPane.UpdateLayout();
        if ((row ?? Selected ?? Rows.FirstOrDefault()) is not Entry entry)
        {
            menu.Focus(FocusState.Programmatic);
            return;
        }
        var target = list.ContainerFromItem(entry) as ListViewItem;
        if (target == null)
        {
            list.ScrollIntoView(entry);
            list.UpdateLayout();
            target = list.ContainerFromItem(entry) as ListViewItem;
        }
        if (target?.Focus(listFocus) == true && FocusedRow?.Key == entry.Key) return;

        // The list can still be realizing its containers after the reader collapsed.
        // Don't take focus back from a control the user has moved to since then.
        if (root.XamlRoot is not XamlRoot host) return;
        var oldFocus = FocusManager.GetFocusedElement(host);
        var position = (windowInput, results.Position(listInput));
        DispatcherQueue.TryEnqueue(() =>
        {
            if (closing || position != (windowInput, results.Position(listInput)) || dialog != null || !MailShown ||
                listPane.Visibility != Visibility.Visible || !Equals(root.XamlRoot, host) ||
                !Equals(oldFocus, FocusManager.GetFocusedElement(host))) return;
            // The same container can now hold a different row. Only repair a
            // mismatch for the single selection this gesture was focusing.
            if (FocusedRow is Entry focused && (focused.Key == entry.Key ||
                list.SelectedItems.Count != 1 || Selected?.Key != entry.Key)) return;
            if (Rows.FirstOrDefault(r => r.Key == entry.Key) is not Entry rowToFocus) return;
            list.ScrollIntoView(rowToFocus);
            list.UpdateLayout();
            if (list.ContainerFromItem(rowToFocus) is ListViewItem item &&
                list.ItemFromContainer(item) is Entry bound && bound.Key == entry.Key) item.Focus(listFocus);
        });
    }

    private void Enter(Control control)
    {
        control.UpdateLayout();
        // A dialog on top keeps the focus.
        if (dialog == null) control.Focus(FocusState.Programmatic);
    }

    private void ResetInbox()
    {
        chosen = null;
        shown = null;
        RefreshLabels();
        reader.Children.Clear();
        Select(Inbox);
        FillFolders();
    }

    private void Select(Location next)
    {
        LeaveConfirmation();
        place = next;
        detail = false;
        Searching(false);
        settings.Visibility = Visibility.Collapsed;
        split.Visibility = Visibility.Visible;
        Arrange();
    }

    private async Task Go(Location next, Func<bool>? current = null)
    {
        if (!await Leave(current) || current?.Invoke() == false) return;
        var previous = searching ? RestoreSearchMailbox() : null;
        var sameFolder = next == place;
        Select(next);
        await Load(reset: true, focus: true, position: sameFolder ? previous : null);
    }

    private Task Go(View view, Func<bool>? current = null) => Go(Places.First(p => p.View == view && p.Kind == Kind.Mail), current);
    private Task Go(Kind kind) => Go(Places.First(p => p.Kind == kind));

    // Picking the account shown by a saved search makes that choice permanent.
    private Task PickMailbox(string? id) =>
        AccountId == id && !FromAllAccounts ? Task.CompletedTask : ShowMailbox(id);

    private async Task ShowMailbox(string? id)
    {
        var scope = SearchMailbox;
        bool Current() => !closing && scope == SearchMailbox && (id == null || accounts.Any(a => a.Id == id));
        if (!Current() || !await Leave(Current) || !Current()) return;
        var position = searching && Query.Length != 0 ? SelectedPosition(id) : null;
        savedOrigin = null;
        SelectMailbox(id);
        if (searching) Enter(search);
        await Load(reset: true, focus: !searching, position: position);
    }

    private void SelectMailbox(string? id)
    {
        chosen = id;
        if (searching) UpdateSearchScope();
        RefreshOpenActivityScope();
        ForgetOtherAccountUndo(chosen);
        ShowDetail(false);
    }

    private Task<bool> CountOutbox() => CountOutbox(completingEdit: false);

    private async Task<bool> CountOutbox(bool completingEdit)
    {
        var store = mail;
        var request = outboxReads.Start();
        try
        {
            var outgoing = await store.Outbox();
            if (store != mail || (closing && !completingEdit) || !outboxReads.Active(request)) return false;
            pendingByAccount = outgoing.Where(o => o.State != "submitted").GroupBy(o => o.AccountId).ToDictionary(g => g.Key, g => g.Sum(o => o.Messages));
            // Leave the Undo button in place. A new notice would steal its focus and restart its timer.
            if (!closing && notice.IsOpen && notice.Severity == InfoBarSeverity.Informational &&
                notice.ActionButton is Button { Tag: Reversal { Send: { } undo } receipt } &&
                ReferenceEquals(last, receipt) && undo.Store == store && MatchesMailbox(receipt) && undo.UpdateSignIn(outgoing))
                notice.Message = undo.Notice(When) + receipt.RefreshIssue;
            var previous = queuedReplies;
            queuedReplies = Outgoing.ReaderReplies(outgoing, When, Now);
            // Outbox changes can leave the conversation and its container untouched.
            if (previous.Count != 0 || queuedReplies.Count != 0)
                foreach (var (item, entry) in realized)
                    if (entry.Thread is { } key && previous.ContainsKey(key) != queuedReplies.ContainsKey(key))
                        Fill(item, entry);
            if (!closing) UpdateQueuedReplies();
            ShowOutboxCount();
            return true;
        }
        finally { outboxReads.Finish(request); }
    }

    private void ShowOutboxCount()
    {
        int count = unsent;
        var visible = Shown(!MailboxInline && count > 0 && place.Kind != Kind.Outbox);
        if (outbox.Visibility != visible)
        {
            outbox.Visibility = visible;
            if (listPane.ActualWidth > 0)
                ArrangeSearchOpener((listPane.ActualWidth - 2 * toolbar.Margin.Right) / display.TextScaleFactor);
        }
        string badge = count > 0 ? count.ToString() : "";
        if (badge == outboxCount.Text) return;
        outbox.Content = $"{count} in Outbox";
        outboxCount.Text = badge;
        AutomationProperties.SetName(folderLinks[Places.First(p => p.Kind == Kind.Outbox)].Button,
            count > 0 ? $"Outbox ({count})" : "Outbox");
    }
}
