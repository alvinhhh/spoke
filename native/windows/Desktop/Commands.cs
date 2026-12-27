using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.System;
using Windows.UI.Core;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private static bool Down(VirtualKey key) =>
        InputKeyboardSource.GetKeyStateForCurrentThread(key).HasFlag(CoreVirtualKeyStates.Down);

    private bool Within(Func<DependencyObject, bool> match)
    {
        if (root.XamlRoot == null) return false;
        for (var element = FocusManager.GetFocusedElement(root.XamlRoot) as DependencyObject; element != null; element = VisualTreeHelper.GetParent(element))
            if (match(element)) return true;
        return false;
    }
    private bool HasFocus(DependencyObject pane) => Within(e => e == pane);
    private bool Typing() => Within(e => e is TextBox or PasswordBox or RichEditBox or AutoSuggestBox or ComboBox);
    private bool MailShown => split.Visibility == Visibility.Visible;
    // The editor covers the page, or it has the focus beside the list. Letters are text there, never commands.
    private bool Writing => composer is Editing open && (!panes || HasFocus(open.Pane));

    private async void Key(object sender, KeyRoutedEventArgs e)
    {
        // Capture the gesture before it can request focus. Escape can start
        // reloading the inbox in this very handler, before its first await.
        windowInput++;
        listFocus = FocusState.Keyboard;
        if (dialog != null || closing || e.Handled || e.KeyStatus.WasKeyDown || !stage.Children.Contains(desk)) return;
        bool ctrl = Down(VirtualKey.Control), shift = Down(VirtualKey.Shift), alt = Down(VirtualKey.Menu);
        if (Down(VirtualKey.LeftWindows) || Down(VirtualKey.RightWindows)) return;
        // The scroll viewer can hand Tab to the toolbar if its content fits.
        // Start at the search result or the first folded message. Once
        // inside the conversation, use normal tab order in both directions.
        if (e.Key == VirtualKey.Tab && !ctrl && !shift && !alt && MailShown &&
            Equals(FocusManager.GetFocusedElement(root.XamlRoot), reading))
        {
            if (composer != null)
            {
                if (composer.HistoryRead != null && FocusManager.FindFirstFocusableElement(reader) is Control first)
                    e.Handled = first.Focus(FocusState.Keyboard);
                return;
            }
            var earlier = Found?.Fold ?? reader.Children.OfType<History>().FirstOrDefault()?.Toggle ??
                          reader.Children.OfType<Letter>().FirstOrDefault()?.Fold;
            if (earlier?.Focus(FocusState.Keyboard) == true) { e.Handled = true; return; }
        }
        if (Shortcut(e.Key, ctrl, shift, alt) is not Func<Task> run) return;
        draftReads.Cancel();
        e.Handled = true;
        await Run(run);
    }

    private async void MouseBack(object sender, PointerRoutedEventArgs e)
    {
        windowInput++;
        listFocus = FocusState.Pointer;
        if (dialog != null || closing || !stage.Children.Contains(desk)) return;
        if (e.GetCurrentPoint(root).Properties.PointerUpdateKind != PointerUpdateKind.XButton1Pressed) return;
        if (StepBack() is not Func<Task> run) return;
        draftReads.Cancel();
        e.Handled = true;
        await Run(run);
    }

    // Esc, Alt+Left and the mouse's back button all go one step back from whatever is open.
    private Func<Task>? StepBack()
    {
        if (OverlayOpen) return Do(CloseSidebarOverlays);
        if (composer is { HistoryRead: not null } open && (!panes || HasFocus(reading) || HasFocus(open.Pane)))
            return ShowConversation;
        if (Writing || (composer != null && HasFocus(reading))) return SaveAndClose;
        if (!MailShown) return CloseSettings;
        if (detail && !panes) return Do(Return);
        return searching ? CloseSearch : null;
    }

    private Func<Task>? Shortcut(VirtualKey key, bool ctrl, bool shift, bool alt)
    {
        if (composer is { Session.DiscardPending: true } pending)
            return key == VirtualKey.Escape ? Do(() => RetryDiscard(pending)) : null;
        if (alt) return key == VirtualKey.Left ? StepBack() : null;
        if (ctrl) return (key, shift) switch
        {
            (VirtualKey.B, false) when MailShown && !Typing() && !Writing => Do(ToggleMailboxSidebar),
            ((VirtualKey)190, false) when MailShown && !Typing() && !Writing => Do(ToggleContextSidebar), // VK_OEM_PERIOD
            (VirtualKey.K, false) => Palette,
            (VirtualKey.K, true) when composer != null => InsertSnippet,
            (VirtualKey.O, true) when composer?.Session.Current.ThreadId != null => ShowOriginal,
            (VirtualKey.H, true) when composer?.Session.Current.ThreadId != null => ShowConversation,
            (VirtualKey.L, true) when composer != null && WindowsWriter.Packaged => WriteOnDevice,
            (VirtualKey.M, true) when composer?.Account.Sample == true => AskModel,
            (VirtualKey.F, false) when !Writing => OpenSearch,
            (VirtualKey.Enter, false) when composer != null => Send,
            (VirtualKey.Z, false) when !Typing() => Undo,
            _ => null
        };
        if (key == VirtualKey.F5) return Refresh;
        if (key == VirtualKey.F6 && MailShown) return Do(() => NextPane(shift));
        // An open list of suggestions closes first, by itself.
        if (key == VirtualKey.Escape)
            return searching && search.IsSuggestionListOpen && HasFocus(search) ? null : StepBack();
        // Reading a quote above a draft is part of composing. In split view
        // the row commands would otherwise act on a different conversation.
        if (Typing() || Writing || !MailShown || composer != null && HasFocus(reading)) return null;
        if (key == VirtualKey.Enter) return FocusedRow is Entry row ? () => OpenEntry(row) : null;
        if (key == VirtualKey.Down && !shift) return Selected == null && FocusedRow != null ? () => Navigate(1) : null;
        if (key == VirtualKey.Delete) return HasFocus(list) || HasFocus(readerPane) ? Trash : null;
        if ((int)key == 191) return shift ? Palette : OpenSearch;
        if (shift) return null;
        return key switch
        {
            VirtualKey.C => () => Compose(ComposeMode.New),
            VirtualKey.R => () => Compose(ComposeMode.Reply),
            VirtualKey.A => () => Compose(ComposeMode.ReplyAll),
            VirtualKey.F => () => Compose(ComposeMode.Forward),
            VirtualKey.J => () => Navigate(1),
            VirtualKey.K => () => Navigate(-1),
            VirtualKey.E => Archive,
            VirtualKey.H => SnoozeUntil,
            VirtualKey.S => ToggleStar,
            VirtualKey.U => ToggleRead,
            VirtualKey.Z => Undo,
            VirtualKey.G => Do(ShowFolders),
            VirtualKey.P => TogglePane,
            _ => null
        };
    }

    private static Func<Task> Do(Action action) => () => { action(); return Task.CompletedTask; };

    private void ShowFolders() => folders.ShowAt(detail && !panes ? back : menu);

    private void NextPane(bool backward)
    {
        var stops = new List<(DependencyObject Area, Action Enter)>();
        if (listPane.Visibility == Visibility.Visible)
        {
            stops.Add((toolbar, () => menu.Focus(FocusState.Keyboard)));
            stops.Add((list, () => FocusList()));
        }
        if (composer is Editing open) stops.Add((open.Pane, () => open.Body.Focus(FocusState.Keyboard)));
        else if (readerPane.Visibility == Visibility.Visible)
        {
            var first = panes ? commands.PrimaryCommands.OfType<AppBarButton>().FirstOrDefault(b => b.Visibility == Visibility.Visible && b.IsEnabled) : (Control)back;
            if (first != null) stops.Add((commands, () => first.Focus(FocusState.Keyboard)));
        }
        if (readerPane.Visibility == Visibility.Visible && reading.Visibility == Visibility.Visible)
            stops.Add((reading, () => reading.Focus(FocusState.Keyboard)));
        if (notice is { IsOpen: true, ActionButton: Button button }) stops.Add((notice, () => button.Focus(FocusState.Keyboard)));
        foreach (var view in new[] { mailboxView, contextView })
            if (view.IsPaneOpen && FocusManager.FindFirstFocusableElement(view.Pane) is Control target)
                stops.Add((view.Pane, () => target.Focus(FocusState.Keyboard)));
        int current = stops.FindIndex(s => HasFocus(s.Area));
        stops[current < 0 ? 0 : (current + (backward ? stops.Count - 1 : 1)) % stops.Count].Enter();
    }

    // On the page this opens the next message in place. In the list it moves the selection.
    private async Task Navigate(int by)
    {
        var rows = Rows.ToArray();
        if (rows.Length == 0) return;
        bool page = detail && !panes;
        int at = Array.FindIndex(rows, r => r.Key == (page ? shown : Selected)?.Key);
        // The open message left the list, and the selected row took its place. Forward goes to that one.
        if (page && at < 0) at = by > 0 ? list.SelectedIndex - 1 : list.SelectedIndex;
        int next = Math.Clamp(at + by, 0, rows.Length - 1);
        if (page)
        {
            if (rows[next].Key != shown?.Key) await OpenEntry(rows[next]);
            return;
        }
        Choose(rows[next]);
        FocusList();
    }

    private async Task Palette()
    {
        var rows = Targets;
        var check = CheckSelection(rows);
        var undoStep = last;
        var commands = new List<(string Name, string Keys, Func<Task> Run)>
        {
            ("New message", "C", () => Compose(ComposeMode.New)), ("New message from another address", "", () => Compose(ComposeMode.New, true)),
            (ReplyLabel(rows, compact: false), "R", () => Compose(ComposeMode.Reply)), (ReplyLabel(rows, all: true, compact: false), "A", () => Compose(ComposeMode.ReplyAll)),
            ("Forward", "F", () => Compose(ComposeMode.Forward)),
            ("Reply from another address…", "", () => Compose(ComposeMode.Reply, true)),
            ("Reply all from another address…", "", () => Compose(ComposeMode.ReplyAll, true)),
            ("Forward from another address…", "", () => Compose(ComposeMode.Forward, true)),
            ("Archive", "E", Archive), ("Move to trash", "Delete", Trash), (StarLabel(rows), "S", ToggleStar), (ReadLabel(rows), "U", ToggleRead),
            ("Undo", "Z", () => Undo(undoStep)), ("Snooze…", "H", SnoozeUntil), ("Add a label…", "", () => Label(true)), ("Remove a label…", "", () => Label(false)),
            ("Auto-label rules…", "", () => OpenTool(ShowRules)), ("Local labels and exceptions…", "", LocalLabels),
            ("Sender cleanup…", "", CleanupSender), ("Inbox achievements…", "", () => OpenTool(ShowAchievements)),
            ("Image loads and read receipts…", "", () => OpenTool(ShowTracking)), ("Tracked images…", "", () => OpenTool(ShowImages)),
            ("Writing style…", "", () => OpenTool(ShowStyle)), ("Prepared replies…", "", () => OpenTool(ShowPreparedReplies)),
            ("Next message", "J", () => Navigate(1)), ("Previous message", "K", () => Navigate(-1)),
            ("Back", "Esc", () => StepBack()?.Invoke() ?? Task.CompletedTask), ("Next area of the window", "F6", Do(() => NextPane(false))),
            ("Search", "/", OpenSearch), ("Search filters…", "", ChooseFilters), ("Save this search…", "", SaveSearch),
            ("Folders", "G", Do(ShowFolders)), (look.ReadingPane ? "Hide reading pane" : "Show reading pane", "P", TogglePane),
            ("Refresh", "F5", Refresh), ("Summarize", "", Summarize), ("Settings", "", ShowSettings)
        };
        if (MailShown)
        {
            commands.Add((look.ShowShortcuts ? "Hide shortcut bar" : "Show shortcut bar", "",
                () => Restyle(look with { ShowShortcuts = !look.ShowShortcuts })));
            commands.Add((mailboxView.IsPaneOpen ? HideMailbox : ShowMailboxPane, "Ctrl+B", Do(ToggleMailboxSidebar)));
            commands.Add((contextView.IsPaneOpen ? HideContext : ShowContextPane, "Ctrl+.", Do(ToggleContextSidebar)));
        }
        if (composer != null)
        {
            commands.Insert(0, ("Send this draft", "Ctrl+Enter", Send));
            commands.Insert(1, ("Insert a snippet…", "Ctrl+Shift+K", InsertSnippet));
            if (composer.Session.Current.ThreadId != null)
            {
                commands.Insert(1, ("Show original", "Ctrl+Shift+O", ShowOriginal));
                commands.Insert(2, (composer.HistoryRead == null ? "Show conversation" : "Back to draft", "Ctrl+Shift+H", ShowConversation));
            }
            if (WindowsWriter.Packaged) commands.Insert(2, ("Write on this PC…", "Ctrl+Shift+L", WriteOnDevice));
            if (composer.Account.Sample) commands.Insert(2, ("Ask a model…", "Ctrl+Shift+M", AskModel));
            commands.Insert(2, ("Read receipt and tracked image", "", Do(composer.ShowChoices)));
        }
        else if (DraftCommand(rows) is { } open)
            commands.Insert(1, ("Open draft", "", open));
        if (composer == null && rows is [{ Source: Row { FollowUp: not null } }])
            commands.InsertRange(0, new (string Name, string Keys, Func<Task> Run)[] {
                ("Done with reminder", "", FinishFollowUp),
                ("Later – in one hour", "", FollowUpInOneHour),
                ("Later – tomorrow at 9 AM", "", FollowUpTomorrow),
                ("Later – choose a time…", "", ChooseFollowUpTime)
            });
        commands.AddRange(Places.Select(p => ("Go to " + p.Name, "", (Func<Task>)(() => Go(p)))));
        // Match the sidebar label while retaining the existing Reminders command and automation name.
        commands.AddRange(Places.Where(p => p.Kind == Kind.Reminders)
            .Select(p => ("Go to Follow-ups", "", (Func<Task>)(() => Go(p)))));
        var filter = Input("Find a command");
        var choices = new ListView { MaxHeight = 360, IsItemClickEnabled = true, SelectionMode = ListViewSelectionMode.Single };
        AutomationProperties.SetName(choices, "Commands");
        var matches = commands;
        var form = new ContentDialog
        {
            Title = "Commands", Content = Column(8, filter, choices), PrimaryButtonText = "Run",
            CloseButtonText = "Close", DefaultButton = ContentDialogButton.Primary
        };
        Func<Task>? chosen = null;
        bool CanRun() => choices.SelectedIndex >= 0 && choices.SelectedIndex < matches.Count;
        void Choose(int index)
        {
            if (index < 0 || index >= matches.Count || chosen != null) return;
            chosen = matches[index].Run;
            form.Hide();
        }
        void Filter()
        {
            matches = commands.Where(c => PaletteSearch.Matches(c.Name, filter.Text)).ToList();
            choices.ItemsSource = matches.Select(c => c.Keys.Length > 0 ? $"{c.Name}  ({c.Keys})" : c.Name).ToArray();
            choices.SelectedIndex = matches.Count > 0 ? 0 : -1;
            form.IsPrimaryButtonEnabled = CanRun();
            if (CanRun()) choices.ScrollIntoView(choices.SelectedItem);
        }
        choices.SelectionChanged += (_, _) => form.IsPrimaryButtonEnabled = CanRun();
        choices.ItemClick += (_, e) => Choose(choices.Items.IndexOf(e.ClickedItem));
        choices.PreviewKeyDown += (_, e) =>
        {
            if (Down(VirtualKey.Control) || Down(VirtualKey.Menu) || Down(VirtualKey.Shift)) return;
            if (e.Key == VirtualKey.Enter)
            {
                e.Handled = true;
                if (!e.KeyStatus.WasKeyDown) Choose(choices.SelectedIndex);
            }
            else if (e.Key == VirtualKey.Up && choices.SelectedIndex <= 0)
                e.Handled = filter.Focus(FocusState.Keyboard);
        };
        form.PrimaryButtonClick += (_, e) =>
        {
            if (!CanRun()) { e.Cancel = true; return; }
            chosen = matches[choices.SelectedIndex].Run;
        };
        form.Opened += (_, _) => filter.Focus(FocusState.Keyboard);
        filter.TextChanged += (_, _) => Filter();
        Filter();
        Steer(filter, choices);
        await Show(form);
        if (chosen != null && check()) await chosen();
    }

    // The arrow keys move the selection of a list while the focus stays in the field that filters it.
    private static void Steer(TextBox field, ListView choices) => field.PreviewKeyDown += (_, e) =>
    {
        if (Down(VirtualKey.Control) || Down(VirtualKey.Menu) || Down(VirtualKey.Shift)) return;
        if (e.Key is not (VirtualKey.Up or VirtualKey.Down) || choices.Items.Count == 0) return;
        choices.SelectedIndex = choices.SelectedIndex < 0 ? (e.Key == VirtualKey.Up ? choices.Items.Count - 1 : 0) :
            Math.Clamp(choices.SelectedIndex + (e.Key == VirtualKey.Up ? -1 : 1), 0, choices.Items.Count - 1);
        choices.ScrollIntoView(choices.SelectedItem);
        e.Handled = true;
    };
}
