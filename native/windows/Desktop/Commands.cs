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
    private bool Writing => composer is Editing open && (!panes || HasFocus(open.Pane) || HasFocus(open.Sources));

    private readonly MailShortcuts mailKeys = new();
    private readonly QuerySlot replyChecks = new();
    private bool composingText;

    private void CancelShortcuts()
    {
        mailKeys.InvalidateContext();
        replyChecks.Cancel();
    }

    private void WatchShortcuts()
    {
        // Composer shortcuts such as Ctrl+Enter must also wait for IME commit.
        void Start(TextBox sender, TextCompositionStartedEventArgs args) => composingText = true;
        void End(TextBox sender, TextCompositionEndedEventArgs args) => composingText = false;
        root.GotFocus += (_, e) =>
        {
            CancelShortcuts();
            if (e.OriginalSource is not TextBox box) return;
            box.TextCompositionStarted += Start;
            box.TextCompositionEnded += End;
        };
        root.LostFocus += (_, e) =>
        {
            CancelShortcuts();
            if (e.OriginalSource is not TextBox box) return;
            composingText = false;
            box.TextCompositionStarted -= Start;
            box.TextCompositionEnded -= End;
        };
        list.SelectionChanged += (_, _) => CancelShortcuts();
        desk.Unloaded += (_, _) => CancelShortcuts();
        split.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) => CancelShortcuts());
        Activated += (_, _) => CancelShortcuts();
        AppWindow.Closing += (_, _) => CancelShortcuts();

        Name(menu, "Folders", MailShortcuts.Hint(MailShortcut.Folders));
        Name(shortcuts, "Commands and shortcuts", "Ctrl+K or ?");
        Name(paletteKey, "Commands and shortcuts", "Ctrl+K or ?");
        settingsCommand.KeyboardAcceleratorTextOverride = "Ctrl+,";
    }

    private async void Key(object sender, KeyRoutedEventArgs e)
    {
        // Capture the gesture before it can request focus. Escape can start
        // reloading the inbox in this very handler, before its first await.
        windowInput++;
        listFocus = FocusState.Keyboard;
        replyChecks.Cancel();
        // VK_PROCESSKEY and VK_PACKET can carry an IME or Unicode input instead of a shortcut.
        if (dialog != null || closing || e.Handled || composingText || composing || !stage.Children.Contains(desk) ||
            (int)e.OriginalKey is 229 or 231 || (int)e.Key is 229 or 231 ||
            Down(VirtualKey.LeftWindows) || Down(VirtualKey.RightWindows))
        {
            mailKeys.Cancel();
            return;
        }
        bool ctrl = Down(VirtualKey.Control), shift = Down(VirtualKey.Shift), alt = Down(VirtualKey.Menu);
        bool editing = Typing() || Writing || composer != null && HasFocus(reading);
        var action = mailKeys.Route((ConsoleKey)e.Key, Environment.TickCount64, ctrl, shift, alt,
            blocked: editing || !MailShown && !ctrl || composer is { Session.DiscardPending: true },
            repeat: e.KeyStatus.WasKeyDown, page: results.Generation);
        // Keep Ctrl+A native in text, the reader and other lists. A held key
        // must not fall through to ListView and extend a capped selection.
        if (ctrl && !alt && e.Key == VirtualKey.A && !editing && HasFocus(list) && ConversationList)
        {
            e.Handled = true;
            if (!e.KeyStatus.WasKeyDown && CanSelectLoaded)
            {
                if (shift) await Run(Do(list.SelectedItems.Clear));
                else if (LoadedRows() is { } loaded) await Run(Do(() => SelectLoaded(loaded)));
            }
            return;
        }
        if (action == MailShortcut.Consume) { e.Handled = true; return; }
        if (e.KeyStatus.WasKeyDown)
        {
            // Do not let a held Enter fall through to ListView's own activation.
            if (!editing && e.Key == VirtualKey.Enter && FocusedRow != null) e.Handled = true;
            return;
        }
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
        if (Shortcut(e.Key, ctrl, shift, alt, action, editing) is not Func<Task> run) return;
        if (e.Key is VirtualKey.Enter or VirtualKey.R) mailKeys.ClaimActivation((ConsoleKey)e.Key);
        draftReads.Cancel();
        e.Handled = true;
        await Run(run);
    }

    private async void MouseBack(object sender, PointerRoutedEventArgs e)
    {
        windowInput++;
        listFocus = FocusState.Pointer;
        CancelShortcuts();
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
        if (composer is { HistoryRead: not null } && (Writing || HasFocus(reading)))
            return ShowConversation;
        if (Writing || (composer != null && HasFocus(reading))) return SaveAndClose;
        if (!MailShown) return CloseSettings;
        if (detail && !panes) return Do(Return);
        if (searching) return CloseSearch;
        return place == UnreadInbox ? () => Go(Inbox) : null;
    }

    private Func<Task>? Shortcut(VirtualKey key, bool ctrl, bool shift, bool alt, MailShortcut action, bool editing)
    {
        if (composer is { Session.DiscardPending: true } pending)
            return key == VirtualKey.Escape && !ctrl && !shift && !alt ? Do(() => RetryDiscard(pending)) : null;
        if (alt) return !ctrl && !shift && key == VirtualKey.Left ? StepBack() : null;
        if (editing && composer is Editing reply)
        {
            var command = MailShortcuts.ReplyReader((ConsoleKey)key, ctrl, shift, alt);
            if (command == MailShortcut.BackToReply && ReadingReply) return () => BackToReply(reply);
            if (command == MailShortcut.Commands && ReadingReply) return Palette;
        }
        // A draft can remain open beside a search field. Its send and writing commands belong to the draft.
        if (ctrl && composer is Editing draft && Typing() && !HasFocus(draft.Pane)) return null;
        if (ctrl && action == MailShortcut.None) return (key, shift) switch
        {
            (VirtualKey.B, false) when MailShown && !editing => Do(ToggleMailboxSidebar),
            ((VirtualKey)190, false) when MailShown && !editing => Do(ToggleContextSidebar), // VK_OEM_PERIOD
            (VirtualKey.C, true) when Writing && composer is Editing open => Do(() => open.AddCopies(false)),
            (VirtualKey.B, true) when Writing && composer is Editing open => Do(() => open.AddCopies(true)),
            (VirtualKey.K, true) when composer != null => InsertSnippet,
            (VirtualKey.O, true) when composer?.Session.Current.ThreadId != null => ShowOriginal,
            (VirtualKey.H, true) when composer?.Session.Current.ThreadId != null => ShowConversation,
            (VirtualKey.L, true) when composer != null && WindowsWriter.Packaged => WriteOnDevice,
            (VirtualKey.M, true) when composer != null => AskModel,
            (VirtualKey.Enter, false) when composer != null => Send,
            (VirtualKey.Enter, true) when composer?.Session.CanSendAndDone == true => SendAndDone,
            _ => null
        };
        if (key == VirtualKey.F5 && !shift) return Refresh;
        if (key == VirtualKey.F6 && MailShown) return Do(() => NextPane(shift));
        // An open list of suggestions closes first, by itself.
        if (key == VirtualKey.Escape && !shift)
            return searching && search.IsSuggestionListOpen && HasFocus(search) ? null : StepBack();
        if (editing || !MailShown && !ctrl) return null;
        if (key == VirtualKey.Down && !shift) return Selected == null && FocusedRow != null ? () => Navigate(1) : null;
        if (key == VirtualKey.Delete && !shift) return HasFocus(list) || HasFocus(readerPane) ? Trash : null;
        if (action == MailShortcut.Open)
        {
            var row = FocusedRow;
            action = MailShortcuts.Enter(row != null, ReaderSurface, ReadingConversation, row?.Thread == shown?.Thread);
            if (action == MailShortcut.Open && row != null) return () => OpenEntry(row);
        }
        return action switch
        {
            MailShortcut.New => () => Compose(ComposeMode.New),
            MailShortcut.Reply when Conversation != null => () => Compose(ComposeMode.Reply),
            MailShortcut.ReplyAll when Conversation != null => () => ReplyToAll(),
            MailShortcut.Forward when Conversation != null => () => Compose(ComposeMode.Forward),
            MailShortcut.Next => () => Navigate(1),
            MailShortcut.Previous => () => Navigate(-1),
            MailShortcut.Select when FocusedRow is Entry row => Do(() => ToggleSelection(row)),
            MailShortcut.Done => Archive,
            MailShortcut.Snooze => SnoozeUntil,
            MailShortcut.Star => ToggleStar,
            MailShortcut.Move => MoveOrLabel,
            MailShortcut.Read => ToggleRead,
            MailShortcut.Undo when MailShown => Undo,
            MailShortcut.Search => OpenSearch,
            MailShortcut.Commands => Palette,
            MailShortcut.Settings when MailShown => ShowSettings,
            MailShortcut.Folders => Do(ShowFolders),
            MailShortcut.Pane => TogglePane,
            MailShortcut.None => null,
            _ => Places.FirstOrDefault(p => Destination(p) == action) is Location next ? () => Go(next) : null
        };
    }

    // Enter on a button, link or disclosure belongs to that control.
    private bool ReaderSurface
    {
        get
        {
            var focus = FocusManager.GetFocusedElement(root.XamlRoot);
            return Equals(focus, reading) || (focus is TextBlock or RichTextBlock) && HasFocus(reader);
        }
    }

    private bool ReadingReply => MailShown && composer is { Session.Current.ThreadId: not null } &&
        reading.Visibility == Visibility.Visible && ReaderSurface;

    private Task BackToReply(Editing open)
    {
        if (composer != open || !MailShown || open.Session.Current.ThreadId == null || open.Session.DiscardPending || !open.Pane.IsEnabled)
            return Task.CompletedTask;
        if (open.HistoryRead != null) return ShowConversation();
        Enter(open.EditingField);
        return Task.CompletedTask;
    }

    private bool ReadingConversation => MailShown && composer == null && (panes || detail) &&
        readerPane.Visibility == Visibility.Visible && reading.Visibility == Visibility.Visible && Conversation is ThreadKey thread &&
        shown?.Thread == thread && readerRow?.Key == thread;

    private static MailShortcut Destination(Location location) => (location.Kind, location.View) switch
    {
        (Kind.Drafts, _) => MailShortcut.Drafts,
        (Kind.Outbox, _) => MailShortcut.Outbox,
        (Kind.Reminders, _) => MailShortcut.Reminders,
        (Kind.Mail, View.Inbox) => MailShortcut.Inbox,
        (Kind.Mail, View.Archive) => MailShortcut.DoneFolder,
        (Kind.Mail, View.All) => MailShortcut.AllMail,
        (Kind.Mail, View.Sent) => MailShortcut.Sent,
        (Kind.Mail, View.Starred) => MailShortcut.Starred,
        _ => MailShortcut.None
    };

    private void ToggleSelection(Entry row)
    {
        if (list.SelectedItems.Contains(row)) list.SelectedItems.Remove(row);
        else list.SelectedItems.Add(row);
    }

    private async Task ReplyToAll(bool chooseSender = false)
    {
        if (Conversation is not ThreadKey thread) return;
        if (ReadingConversation)
        {
            if (replyAllThread != thread) return;
        }
        else
        {
            // A list row does not carry the recipients. Check the latest message just as the reader does.
            var check = CheckSelection(Targets);
            var source = replyChecks.Start();
            try
            {
                var messages = await mail.Thread(thread, source.Token);
                int latest = Newest(messages);
                if (!replyChecks.Active(source) || dialog != null || !check() ||
                    latest < 0 || !MailShortcuts.CanReplyAll(messages[latest])) return;
            }
            finally { replyChecks.Finish(source); }
        }
        await Compose(ComposeMode.ReplyAll, chooseSender);
    }

    private async Task MoveOrLabel()
    {
        var rows = Targets;
        if (rows.Length == 0 || rows.Any(row => row.Thread == null)) return;
        var check = CheckSelection(rows, readerAction: true);
        var options = new Dictionary<string, Func<Task>>();
        if (CanFinish(rows)) options.Add("Done", () => Archive(rows));
        if (rows.Any(row => row.Source is Row { InInbox: false })) options.Add("Move to Inbox", () => ToInbox(rows));
        options.Add("Add a label…", () => Label(true));
        options.Add("Remove a label…", () => Label(false));
        options.Add("Move to trash", () => Trash(rows));
        if (await Pick("Move or label", options.Keys.ToArray(), name => name, "Continue") is string choice && check())
            await options[choice]();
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
        int focused = !page && at < 0 && FocusedRow is Entry focus ? Array.FindIndex(rows, r => r.Key == focus.Key) : -1;
        int next = MailShortcuts.NextIndex(rows.Length, at, focused, by);
        if (page)
        {
            if (rows[next].Key != shown?.Key) await OpenEntry(rows[next]);
            return;
        }
        if (panes && rows[next].Key != Selected?.Key) viewed.Open(rows[next].Thread);
        Choose(rows[next]);
        FocusList();
    }

    private async Task Palette()
    {
        var rows = Targets;
        var check = CheckSelection(rows);
        var readerTarget = ReaderTarget(rows);
        Func<Task> ReaderChoice(Func<Task> run) => () =>
        {
            if (readerTarget == null || readerTarget == ReaderTarget(Targets)) return run();
            Notify("The conversation changed. Choose the message again.");
            return Task.CompletedTask;
        };
        var undoStep = last;
        bool readingNow = ReadingConversation, inReply = ReadingReply;
        var commands = new List<(string Name, string Keys, Func<Task> Run)>
        {
            ("New message", "C", () => Compose(ComposeMode.New)), ("New message from another address", "", () => Compose(ComposeMode.New, true)),
            ("Move or label…", "V or L", ReaderChoice(MoveOrLabel)), ("Move to trash", "Delete", ReaderChoice(Trash)),
            (StarLabel(rows), "S", ReaderChoice(ToggleStar)), (ReadLabel(rows), "U", ReaderChoice(ToggleRead)),
            ("Undo", "Z or Ctrl+Z", () => Undo(undoStep)), ("Snooze…", "H", ReaderChoice(SnoozeUntil)), ("Add a label…", "", () => Label(true)), ("Remove a label…", "", () => Label(false)),
            ("Auto-label rules…", "", () => OpenTool(ShowRules)), ("Local labels and exceptions…", "", LocalLabels),
            ("Sender cleanup…", "", CleanupSender), ("Inbox achievements…", "", () => OpenTool(ShowAchievements)),
            ("Image loads and read receipts…", "", () => OpenTool(ShowTracking)), ("Tracked images…", "", () => OpenTool(ShowImages)),
            ("Writing style…", "", () => OpenTool(ShowStyle)), ("Prepared replies…", "", () => OpenTool(ShowPreparedReplies)),
            ("Next message", "J", () => Navigate(1)), ("Previous message", "K", () => Navigate(-1)),
            ("Back", "Esc", () => StepBack()?.Invoke() ?? Task.CompletedTask), ("Next area of the window", "F6", Do(() => NextPane(false))),
            ("Search", "/ or Ctrl+F", OpenSearch), ("Search filters…", "", ChooseFilters), ("Save this search…", "", SaveSearch),
            (look.ReadingPane ? "Hide reading pane" : "Show reading pane", "P", TogglePane),
            ("Refresh", "F5", Refresh), ("Settings", "Ctrl+,", ShowSettings)
        };
        // Settings covers the selected conversation.
        if (MailShown) commands.Insert(commands.Count - 1, ("Summarize", "", Summarize));
        Task FileRows(Func<Entry[], Task> file)
        {
            // CheckSelection guards the keys. A sync can also replace the contents of the same thread.
            if (FilingSelection.Matches(rows.Select(r => r.Source).OfType<Row>(), Targets.Select(r => r.Source).OfType<Row>()))
                return file(rows);
            Notify("The conversation changed. Choose the message again.");
            return Task.CompletedTask;
        }
        if (!inReply && rows is [{ Thread: not null }])
        {
            commands.InsertRange(2, new (string Name, string Keys, Func<Task> Run)[] {
                (ReplyLabel(rows, compact: false), readingNow ? "Enter or R" : "R", ReaderChoice(() => Compose(ComposeMode.Reply))),
                ("Forward", "F", ReaderChoice(() => Compose(ComposeMode.Forward))),
                ("Reply from another address…", "", ReaderChoice(() => Compose(ComposeMode.Reply, true))),
                ("Forward from another address…", "", ReaderChoice(() => Compose(ComposeMode.Forward, true)))
            });
        }
        if (CanFinish(rows)) commands.Insert(6, ("Done", "E", ReaderChoice(() => FileRows(Archive))));
        if (rows.Any(row => row.Source is Row { InInbox: false })) commands.Insert(6, ("Move to Inbox", "", ReaderChoice(() => FileRows(ToInbox))));
        if (!inReply && rows is [{ Thread: ThreadKey thread }] && (!readingNow || replyAllThread == thread))
        {
            commands.Insert(5, ("Reply all from another address…", "", ReaderChoice(() => ReplyToAll(true))));
            commands.Insert(3, (ReplyLabel(rows, all: true, compact: false), "A or Shift+R", ReaderChoice(() => ReplyToAll())));
        }
        // The palette takes keyboard focus. Selection can be empty after the
        // command, or span many rows, so keep the original cursor separately.
        var anchor = FocusedRow ?? Selected;
        bool fromReader = HasFocus(readerPane);
        Entry? Current() => anchor == null ? null : Rows.FirstOrDefault(r => r.Key == anchor.Key);
        Func<Task> SelectionCommand(Action change) => Do(() =>
        {
            change();
            if (!fromReader && MailShown && listPane.Visibility == Visibility.Visible &&
                !OverlayOpen && dialog == null && composer == null &&
                (anchor == null ? Selected : Current()) is Entry row)
                FocusList(row, tryRealized: true);
        });
        if (MailShown && listPane.Visibility == Visibility.Visible && anchor is Entry target)
        {
            if (!readingNow || target.Thread != shown?.Thread)
                commands.Add(("Open message", "Enter", () => Current() is Entry row ? OpenEntry(row) : Task.CompletedTask));
            commands.Add((list.SelectedItems.Contains(target) ? "Deselect row" : "Select row", "X",
                SelectionCommand(() => { if (Current() is Entry row) ToggleSelection(row); })));
        }
        if (CanSelectLoaded && LoadedRows() is { } loaded)
        {
            long generation = results.Generation;
            commands.Add((loaded.Label, "Ctrl+A", SelectionCommand(() =>
            {
                if (CanSelectLoaded && generation == results.Generation &&
                    loaded.Matches(list.Items.Count, Rows.Select(row => row.Thread))) SelectLoaded(loaded);
                else Notify("The conversation list changed. Select again.");
            })));
            if (rows.Length > 0)
                commands.Add(("Clear selection", "Ctrl+Shift+A", SelectionCommand(() =>
                {
                    if (CanSelectLoaded && generation == results.Generation) list.SelectedItems.Clear();
                })));
        }
        if (MailShown)
        {
            commands.Add((accounts.Length > 1 ? "Folders and accounts" : "Folders", MailShortcuts.Hint(MailShortcut.Folders), Do(ShowFolders)));
            commands.Add((look.ShowShortcuts ? "Hide shortcut bar" : "Show shortcut bar", "",
                () => Restyle(look with { ShowShortcuts = !look.ShowShortcuts })));
            commands.Add((mailboxView.IsPaneOpen ? HideMailbox : ShowMailboxPane, "Ctrl+B", Do(ToggleMailboxSidebar)));
            commands.Add((contextView.IsPaneOpen ? HideContext : ShowContextPane, "Ctrl+.", Do(ToggleContextSidebar)));
        }
        if (composer != null)
        {
            commands.Insert(0, (composer.Session.SendLabel() + " this draft", "Ctrl+Enter", Send));
            if (composer.Session.CanSendAndDone) commands.Insert(1, (composer.Session.SendLabel(true), "Ctrl+Shift+Enter", SendAndDone));
            commands.Insert(1, ("Insert a snippet…", "Ctrl+Shift+K", InsertSnippet));
            var open = composer;
            commands.Insert(2, ("Add Cc", "Ctrl+Shift+C", Do(() => open.AddCopies(false))));
            commands.Insert(3, ("Add Bcc", "Ctrl+Shift+B", Do(() => open.AddCopies(true))));
            commands.Insert(4, (open.Session.Current.SendAt == null ? "Send later…" : "Change send time…", "", ScheduleSending));
            commands.Insert(5, ("Remind me if nobody replies…", "", ScheduleReminder));
            if (composer.Session.Current.ThreadId != null)
            {
                commands.Insert(1, ("Show original", "Ctrl+Shift+O", ShowOriginal));
                if (open.HistoryRead == null)
                    commands.Insert(2, ("Show conversation", "Ctrl+Shift+H", ShowConversation));
                else if (!inReply)
                    commands.Insert(2, ("Back to draft", "Ctrl+Shift+H", () => BackToReply(open)));
                // The default action from the original must never send or start another reply.
                if (inReply) commands.Insert(0, ("Back to reply", "Enter or R", () => BackToReply(open)));
            }
            if (WindowsWriter.Packaged) commands.Insert(2, ("Write on this PC…", "Ctrl+Shift+L", WriteOnDevice));
            if (Mail.ChatGptClient.Writes(composer.Account)) commands.Insert(2, ("Ask ChatGPT…", "", AskChatGpt));
            commands.Insert(2, (AskModelLabel(composer.Account) + "…", "Ctrl+Shift+M", AskModel));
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
        // A search for "unread" should offer navigation before changing the selected message.
        bool filtered = UnreadOnly && composer == null;
        if (filtered)
            commands.Insert(1, ("Show full inbox", MailShortcuts.Hint(MailShortcut.Inbox), () => Go(Inbox)));
        else if (place == Inbox && !searching && composer == null)
            commands.Insert(1, ("Show unread mail", "", () => Go(UnreadInbox)));
        foreach (var p in Places)
            if (!filtered || p != Inbox) commands.Add(("Go to " + p.Name, MailShortcuts.Hint(Destination(p)), () => Go(p)));
        var filter = Input("Find a command");
        var choices = new ListView { MaxHeight = 360, IsItemClickEnabled = true, SelectionMode = ListViewSelectionMode.Single };
        AutomationProperties.SetName(choices, "Commands");
        var matches = commands;
        var help = Theme.Text(inReply ? "Enter returns to the open reply." :
            $"Enter opens a row or replies while reading. {MailShortcuts.Hint(MailShortcut.DoneFolder)} opens Done.", Theme.Secondary);
        help.TextWrapping = TextWrapping.Wrap;
        var form = new ContentDialog
        {
            Title = "Commands", Content = Column(8, filter, choices, help), PrimaryButtonText = "Run",
            CloseButtonText = "Close", DefaultButton = ContentDialogButton.Primary
        };
        Func<Task>? chosen = null;
        bool enteringText = false;
        bool CanRun() => !enteringText && choices.SelectedIndex >= 0 && choices.SelectedIndex < matches.Count;
        void Choose(int index)
        {
            if (enteringText || index < 0 || index >= matches.Count || chosen != null) return;
            chosen = matches[index].Run;
            form.Hide();
        }
        void Filter()
        {
            var result = PaletteSearch.Filter(commands, c => c.Name, filter.Text, hasTarget: rows.Length > 0 || composer != null);
            matches = result.Matches;
            choices.ItemsSource = matches.Select(c => c.Keys.Length > 0 ? $"{c.Name}  ({c.Keys})" : c.Name).ToArray();
            choices.SelectedIndex = result.SelectedIndex;
            form.IsPrimaryButtonEnabled = CanRun();
            if (CanRun()) choices.ScrollIntoView(choices.SelectedItem);
        }
        filter.TextCompositionStarted += (_, _) => { enteringText = true; form.IsPrimaryButtonEnabled = false; };
        filter.TextCompositionEnded += (_, _) => { enteringText = false; form.IsPrimaryButtonEnabled = CanRun(); };
        form.PreviewKeyDown += (_, e) =>
        {
            if (e.Key != VirtualKey.Enter || enteringText) return;
            if (e.KeyStatus.WasKeyDown || Down(VirtualKey.Control) || Down(VirtualKey.Menu) || Down(VirtualKey.Shift))
                e.Handled = true;
            else mailKeys.ClaimActivation(ConsoleKey.Enter);
        };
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
