using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using System.Text;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;
using Hyperlink = Microsoft.UI.Xaml.Documents.Hyperlink;
using Path = System.IO.Path;
using TextRun = Microsoft.UI.Xaml.Documents.Run;

namespace Spoke.Desktop;

// The message: a centered page in place of the list, or the pane beside it.
internal sealed partial class Workspace
{
    private readonly CommandBar commands = Toolbar();
    private readonly StackPanel reader = new() { Spacing = 16, MaxWidth = 760 };
    private readonly ScrollViewer reading = new()
    {
        Padding = new(16, 12, 16, 32), IsTabStop = true, UseSystemFocusVisuals = true,
        HorizontalScrollMode = ScrollMode.Disabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
    };
    private readonly Rectangle edge = new() { Style = Theme.Get<Style>("LineStyle"), VerticalAlignment = VerticalAlignment.Top };
    private readonly RowDefinition composeRow = new() { Height = new(0) }, readingRow = new();
    private readonly QuerySlot threads = new(), previews = new(), draftReads = new();
    private Button back = null!;
    private sealed record ReplyControls(Flow Panel, Button Reply, Button Forward)
    {
        public Button? ReplyAll { get; set; }
    }

    private ReplyControls? ActiveReplies => reader.Children.Count > 0 && reader.Children[^1] is Letter last ? last.Actions : null;
    private AppBarButton replyButton = null!, replyAll = null!, openDraft = null!, star = null!, unread = null!, undo = null!;
    private AppBarButton stopFollowUp = null!, laterFollowUp = null!, readerReminders = null!;
    private AppBarButton doneConversation = null!, moveToInbox = null!, showNewMessage = null!;
    private Row? readerRow;
    private ComposeTarget? renderedTarget;
    private bool readerHasNewMessage;
    private ThreadKey? replyAllThread;
    private AppBarButton[] conversation = [], single = [];
    private Entry? shown;
    private bool ReaderMatchesSelection => shown != null && list.SelectedItems.Count == 1 && Selected?.Key == shown.Key;
    private DateTime readerDate = DateTime.Today;
    private readonly ReaderVisit viewed = new();
    private Task viewedWrite = Task.CompletedTask;
    private Func<bool>? overflowSelection;
    private ComposeTarget? overflowTarget;

    private Func<bool> ToolbarSelection()
    {
        var rows = Targets;
        if (rows.Length == 0 || rows.Length == 1 && ReaderTarget(rows) == null) return () => false;
        var check = CheckSelection(rows, readerAction: true);
        return () => MailShown && (panes || detail) && commands.Visibility == Visibility.Visible &&
            readerPane.Visibility == Visibility.Visible && composer == null && check();
    }

    // Click runs inside release. A separate keyboard or automation invocation
    // must not inherit a pointer press that left the button without clicking.
    private sealed partial class ReaderCommandButton : AppBarButton
    {
        public Func<Func<bool>> Capture = null!;
        private Func<bool>? pressed, space;
        public Func<bool>? Releasing { get; private set; }

        protected override void OnPointerPressed(PointerRoutedEventArgs e)
        {
            pressed = Capture();
            base.OnPointerPressed(e);
        }

        protected override void OnPointerReleased(PointerRoutedEventArgs e)
        {
            Releasing = pressed ?? (() => false);
            pressed = null;
            try { base.OnPointerReleased(e); }
            finally { Releasing = null; }
        }

        protected override void OnKeyDown(KeyRoutedEventArgs e)
        {
            if (e.Key == VirtualKey.Space && !e.KeyStatus.WasKeyDown) space = Capture();
            base.OnKeyDown(e);
        }

        protected override void OnKeyUp(KeyRoutedEventArgs e)
        {
            if (e.Key == VirtualKey.Space) (Releasing, space) = (space, null);
            try { base.OnKeyUp(e); }
            finally { Releasing = null; }
        }
    }

    private AppBarButton ReaderCommand(string label, string glyph, string keys, Func<Task> run, bool primary = false, bool compose = false)
    {
        Func<bool> Capture()
        {
            var check = primary ? ToolbarSelection() : overflowSelection ?? ToolbarSelection();
            if (!compose) return check;
            var target = overflowSelection != null ? overflowTarget : renderedTarget;
            return () => target == renderedTarget && check();
        }
        var button = new ReaderCommandButton
        {
            Label = label, Icon = Theme.Icon(glyph), KeyboardAcceleratorTextOverride = keys,
            Capture = Capture
        };
        button.Click += async (_, _) =>
        {
            var check = button.Releasing ?? button.Capture();
            if (check()) await Run(run);
        };
        return button;
    }

    private void BuildReader()
    {
        AutomationProperties.SetName(readerPane, "Message");
        AutomationProperties.SetLandmarkType(readerPane, AutomationLandmarkType.Main);
        replyButton = ReaderCommand("Reply", "\uE97A", "Enter or R", () => Compose(ComposeMode.Reply), compose: true);
        AutomationProperties.SetAutomationId(replyButton, "ReaderToolbarReply");
        replyAll = ReaderCommand("Reply all", "\uE8C2", "A", () => Compose(ComposeMode.ReplyAll), compose: true);
        openDraft = Command("Open draft", "\uE70F", "", OpenConversationDraft);
        AutomationProperties.SetName(openDraft, "Open draft");
        AutomationProperties.SetAutomationId(openDraft, "OpenConversationDraft");
        var forward = ReaderCommand("Forward", "\uEE35", "F", () => Compose(ComposeMode.Forward), compose: true);
        var replyFrom = ReaderCommand("Reply from another address…", "\uE97A", "", () => Compose(ComposeMode.Reply, true), compose: true);
        commands.Opened += (_, _) => (overflowSelection, overflowTarget) = (ToolbarSelection(), renderedTarget);
        commands.Closed += (_, _) => (overflowSelection, overflowTarget) = (null, null);
        var archive = doneConversation = ReaderCommand("Done", "\uE73E", "E", Archive, primary: true);
        AutomationProperties.SetAutomationId(archive, "DoneConversation");
        AutomationProperties.SetHelpText(archive, "Archive this conversation. Undo restores it.");
        var trash = ReaderCommand("Move to trash", "\uE74D", "Delete", Trash);
        stopFollowUp = Command(FollowUp.StopLabel, "\uE711", "", StopFollowUp);
        AutomationProperties.SetName(stopFollowUp, FollowUp.StopLabel);
        laterFollowUp = Choices("Later", "\uEA8F", LaterChoices);
        readerReminders = ReminderMenu();
        star = ReaderCommand("Star", "\uE734", "S", ToggleStar);
        unread = ReaderCommand("Mark as read", "\uE8C3", "U", ToggleRead);
        var snooze = Choices("Snooze", "\uE708", SnoozeChoices);
        snooze.KeyboardAcceleratorTextOverride = "H";
        var category = Choices("Category", "\uE8FD", CategoryChoices);
        var label = Choices("Label", "\uE8EC", LabelChoices);
        var cleanup = ReaderCommand("Sender cleanup…", "\uE8C6", "", CleanupSender);
        var inbox = moveToInbox = ReaderCommand("Move to Inbox", "\uE715", "", ToInbox, primary: true);
        AutomationProperties.SetAutomationId(inbox, "MoveConversationToInbox");
        AutomationProperties.SetName(inbox, "Move to Inbox");
        AutomationProperties.SetHelpText(inbox, "Move this conversation to Inbox. Undo restores it.");
        var summarize = ReaderCommand("Summarize", "\uE8D2", "", Summarize);
        undo = Command("Undo", "\uE7A7", "Z", Undo);
        // Reply stays in reach when search opens a long thread at an earlier match.
        // On a narrow pane it moves back into More before the mailbox action.
        commands.IsDynamicOverflowEnabled = true;
        replyButton.DynamicOverflowOrder = 1;
        commands.PrimaryCommands.Add(replyButton);
        ToolTipService.SetToolTip(archive, "Done");
        commands.PrimaryCommands.Add(archive);
        commands.PrimaryCommands.Add(inbox);
        ToolTipService.SetToolTip(inbox, "Move to Inbox");
        showNewMessage = Command("Show new message", "\uE70D", "", () =>
        {
            ShowNewest();
            readerHasNewMessage = false;
            if (shown?.Thread is ThreadKey key) viewed.Include(key);
            RefreshPictures();
            UpdateCommands();
            return Task.CompletedTask;
        });
        AutomationProperties.SetAutomationId(showNewMessage, "ShowNewConversationMessage");
        ToolTipService.SetToolTip(showNewMessage, "Show new message");
        commands.PrimaryCommands.Add(showNewMessage);
        Fill(commands, [openDraft], [replyAll, forward, replyFrom, stopFollowUp, laterFollowUp,
            readerReminders, snooze, star, unread, category, label, cleanup, summarize, trash, undo]);
        conversation = [replyButton, replyFrom, forward, archive, trash, star, unread, snooze, category, label, cleanup, inbox, summarize];
        single = [replyButton, replyAll, replyFrom, forward, cleanup, summarize];
        back = IconButton("\uE72B", "Back to the list", "Esc");
        back.Click += (_, _) => Return();
        commands.Content = back;

        // This is a keyboard stop even when the current message fits without scrolling.
        AutomationProperties.SetAccessibilityView(reading, AccessibilityView.Control);
        AutomationProperties.SetAutomationId(reading, "ConversationReader");
        // A short, unfolded message must still hand Tab to its controls, even
        // when the ScrollViewer has no scroll range of its own.
        reading.PreviewKeyDown += (_, e) =>
        {
            if (e.Handled || e.Key != VirtualKey.Tab || Down(VirtualKey.Control) || Down(VirtualKey.Shift) || Down(VirtualKey.Menu) ||
                composer != null || ActiveReplies is not { } bar ||
                !Equals(FocusManager.GetFocusedElement(root.XamlRoot), reading)) return;
            var first = FocusManager.FindFirstFocusableElement(reader) as Control ?? bar.Reply;
            e.Handled = first.Focus(FocusState.Keyboard);
        };
        reading.Content = reader;
        reading.ViewChanged += (_, e) => { if (!e.IsIntermediate) ResumeVisibleLoads(); };
        reading.SizeChanged += (_, _) =>
        {
            ResumeVisibleLoads();
            // Reflow can move a button onto a new line without changing focus.
            if (!reading.IsLoaded || readerPane.Visibility != Visibility.Visible || ActiveReplies is not { } bar) return;
            foreach (var action in bar.Panel.Children.OfType<Button>())
                if (action.IsLoaded && action.FocusState is FocusState.Keyboard or FocusState.Programmatic)
                    action.StartBringIntoView(new() { AnimationDesired = false });
        };
        reading.RegisterPropertyChangedCallback(Control.PaddingProperty, (_, _) => FitPage());
        FitPage();
        readerPane.RowDefinitions.Add(new() { Height = GridLength.Auto });
        readerPane.RowDefinitions.Add(readingRow);
        readerPane.RowDefinitions.Add(composeRow);
        Place(readerPane, commands, 0);
        Place(readerPane, reading, 1);
        Place(readerPane, edge, 2);
        WatchPictures();
        UpdateCommands();
    }

    // Padding below the viewer cuts off scrolled text. The page carries that space instead, so a message is read down to the
    // edge of the window. Above a draft there is no padding above or below, and the page has none either.
    private void FitPage()
    {
        var padding = reading.Padding;
        if (padding.Bottom > 0)
        {
            reader.Margin = new(0, 0, 0, padding.Bottom);
            reading.Padding = new(padding.Left, padding.Top, padding.Right, 0);
        }
        else if (padding.Top == 0) reader.Margin = new(0);
    }

    private AppBarButton Choices(string label, string glyph, Func<MenuChoice, MenuFlyoutItem[]> choices)
    {
        var flyout = new MenuFlyout();
        flyout.Opening += (_, _) =>
        {
            flyout.Items.Clear();
            foreach (var item in choices(ForSelection(overflowSelection ?? ToolbarSelection()))) flyout.Items.Add(item);
        };
        flyout.Closed += (_, _) => flyout.Items.Clear();
        return new() { Label = label, Icon = Theme.Icon(glyph), Flyout = flyout };
    }

    private static string ReplyAction(Entry[] rows, bool all = false)
    {
        string action = all ? "Reply all" : "Reply";
        return rows is [{ Match.Earlier: true }] ? action + " to latest" : action;
    }

    private string ReplyLabel(Entry[] rows, bool all = false, bool compact = true)
    {
        string action = ReplyAction(rows, all);
        if (accounts.Length < 2 || rows is not [{ Thread: ThreadKey thread }] ||
            !labels.TryGetValue(thread.AccountId, out var mailbox) || string.IsNullOrWhiteSpace(mailbox)) return action;

        if (compact) mailbox = compactLabels.GetValueOrDefault(thread.AccountId, mailbox);
        return $"{action} · {mailbox}";
    }

    private void UpdateReplies(Entry[] rows)
    {
        // The conversation's mailbox is known before composing. The sender may be an alias.
        string help = rows is [{ Thread: ThreadKey thread }] && accounts.Length > 1 &&
            accounts.FirstOrDefault(a => a.Id == thread.AccountId) is Account owner ? $"Mailbox {owner.Email}" : "";

        void Update(AppBarButton button, bool all)
        {
            string label = ReplyLabel(rows, all);
            if (button.Label == label && AutomationProperties.GetHelpText(button) == help) return;
            button.Label = label;
            AutomationProperties.SetName(button, ReplyLabel(rows, all, compact: false));
            AutomationProperties.SetHelpText(button, help);
            string hint = Hint(label, button.KeyboardAcceleratorTextOverride);
            ToolTipService.SetToolTip(button, help.Length == 0 ? hint : $"{hint}\n{help}");
        }
        Update(replyButton, all: false);
        Update(replyAll, all: true);
        void Inline(Button button, string label, string name, string keys)
        {
            if (!Equals(button.Content, label)) button.Content = label;
            Name(button, name, keys);
            AutomationProperties.SetHelpText(button, help);
            if (help.Length > 0) ToolTipService.SetToolTip(button, $"{Hint(name, keys)}\n{help}");
        }
        if (ActiveReplies is not { } bar) return;
        Inline(bar.Reply, ReplyAction(rows), ReplyLabel(rows, compact: false), "Enter or R");
        if (bar.ReplyAll is { } all)
            Inline(all, ReplyAction(rows, all: true), ReplyLabel(rows, all: true, compact: false), "A");
        Inline(bar.Forward, "Forward", "Forward", "F");
    }

    private Button InlineReply(Flow panel, string label, ComposeMode mode, string keys, string id)
    {
        Func<bool>? pressed = null;
        Func<bool> Current()
        {
            var store = mail;
            var thread = shown?.Thread;
            var target = renderedTarget;
            var selection = CheckSelection(Targets, readerAction: true);
            return () => thread != null && store == mail && composer == null && MailShown &&
                readerPane.Visibility == Visibility.Visible && shown?.Thread == thread && Conversation == thread &&
                ActiveReplies?.Panel == panel && target == renderedTarget && selection();
        }
        var button = Action(label, () =>
        {
            var check = pressed ?? Current();
            pressed = null;
            return check() ? Compose(mode) : Task.CompletedTask;
        });
        button.MinHeight = 34;
        button.Padding = new(12, 6, 12, 6);
        button.UseSystemFocusVisuals = true;
        Name(button, label, keys);
        AutomationProperties.SetAutomationId(button, id);
        // A search match can be several screens above the reply controls.
        // Tab and assistive technology must reveal the button that took focus.
        button.GotFocus += (_, _) =>
        {
            if (button.FocusState != FocusState.Pointer && ActiveReplies?.Panel == panel)
                button.StartBringIntoView(new() { AnimationDesired = false });
        };
        button.PreviewKeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Space && !e.KeyStatus.WasKeyDown) pressed = Current();
        };
        button.LostFocus += (_, _) => pressed = null;
        button.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, _) => pressed = Current()), true);
        button.AddHandler(UIElement.PointerCanceledEvent, new PointerEventHandler((_, _) => pressed = null), true);
        return button;
    }

    // Keep a panel with the letter that owns it. A disconnected WinUI element
    // can report a null Parent while it still belongs to its old collection.
    private ReplyControls NewReplyActions()
    {
        var panel = new Flow { Margin = new(0, 16, 0, 0) };
        var reply = InlineReply(panel, "Reply", ComposeMode.Reply, "Enter or R", "ConversationReply");
        var forward = InlineReply(panel, "Forward", ComposeMode.Forward, "F", "ConversationForward");
        panel.Children.Add(reply);
        panel.Children.Add(forward);
        AutomationProperties.SetName(panel, "Conversation actions");
        AutomationProperties.SetAutomationId(panel, "ConversationActions");
        AutomationProperties.SetAccessibilityView(panel, AccessibilityView.Control);
        var actions = new ReplyControls(panel, reply, forward);
        SetReplyAll(actions, shown?.Thread is ThreadKey key && key == replyAllThread);
        return actions;
    }

    // A sync can change the recipient list while this letter stays on screen.
    private void SetReplyAll(ReplyControls bar, bool show)
    {
        if (show && bar.ReplyAll == null)
        {
            bar.ReplyAll = InlineReply(bar.Panel, "Reply all", ComposeMode.ReplyAll, "A", "ConversationReplyAll");
            bar.Panel.Children.Insert(1, bar.ReplyAll);
        }
        else if (!show && bar.ReplyAll is { } all)
        {
            bool focused = HasFocus(all);
            bar.Panel.Children.Remove(all);
            bar.ReplyAll = null;
            if (focused) bar.Reply.Focus(FocusState.Keyboard);
        }
    }

    private (bool Any, bool One, bool Group, bool Reminder, bool Undo)? commandState;

    private void UpdateReplyHint(Entry[] rows)
    {
        string action = includeReplyAccount ? ReplyLabel(rows) : ReplyAction(rows);
        if (replyHint.Text != action) replyHint.Text = action;
    }

    private void UpdateCommands()
    {
        RefreshQuickActions();
        RefreshDoneActions();
        RefreshVisibleContext();
        var targets = Targets;
        var rows = targets.Where(r => r.Thread != null).ToArray();
        UpdateReplyHint(rows);
        // The single-pane inbox shows the shortcut hint but no reader toolbar.
        // OpenEntry and Arrange refresh the controls when revealing the reader.
        if (!panes && !detail) return;
        UpdateQueuedReplies();
        var draft = Shown(DraftConversation(targets) != null);
        if (openDraft.Visibility != draft) openDraft.Visibility = draft;
        // Reading a selection and applying its flags both refresh the commands.
        // Keep unchanged commands out of the overflow menu's layout work.
        bool any = rows.Length > 0, one = rows.Length == 1, reminder = rows is [{ Source: Row { FollowUp: not null } }], canUndo = last != null;
        bool group = one && rows[0].Thread == replyAllThread;
        if (commandState?.Any != any)
            foreach (var button in conversation) button.Visibility = Shown(any);
        bool restore = rows.Any(row => row.Source is Row { InInbox: false });
        doneConversation.Visibility = Shown(any && !restore);
        doneConversation.IsEnabled = CanFinish(rows);
        moveToInbox.Visibility = Shown(restore);
        showNewMessage.Visibility = Shown(readerHasNewMessage);
        if (commandState?.One != one)
            foreach (var button in single) button.IsEnabled = one;
        if (commandState?.Group != group) replyAll.Visibility = Shown(group);
        if (ActiveReplies is { } bar)
        {
            bool enabled = one && shown?.Thread == rows[0].Thread;
            bar.Reply.IsEnabled = bar.Forward.IsEnabled = enabled;
            SetReplyAll(bar, enabled && group);
        }
        if (commandState?.Reminder != reminder) stopFollowUp.Visibility = laterFollowUp.Visibility = Shown(reminder);
        UpdateReminderMenu(targets);
        if (commandState?.Undo != canUndo) undo.IsEnabled = canUndo;
        commandState = (any, one, group, reminder, canUndo);
        UpdateReplies(rows);
        Relabel(star, StarLabel(rows));
        Relabel(unread, ReadLabel(rows));
    }

    // The row becomes the selection, its message opens, and the focus moves there.
    private async Task OpenEntry(Entry row, Func<bool>? current = null)
    {
        LeaveConfirmation();
        viewed.Open(row.Thread);
        bool open = composer is Editing editing
            ? row.Source is DraftRow && (editing.Session.Current.AccountId, editing.Session.Current.Id) == row.Key
            : panes && ReaderMatchesSelection && shown?.Key == row.Key;
        if (!open)
        {
            if (list.SelectedItems.Count != 1 || !ReferenceEquals(Selected, row))
            {
                results.SelectionChanged();
                Quietly(() => Choose(row));
            }
            if (!await Read(row, deferStart: true) || current?.Invoke() == false) return;
        }
        bool fromList = !panes && !detail;
        ShowDetail(true);
        // A full-page reader acts on the loaded messages, whose flags may
        // already differ from the row that opened them.
        if (!panes) UpdateCommands();
        MarkViewed();
        if (composer != null) Enter(composer.Body);
        else
        {
            if (!open && row.Thread != null)
            {
                // A new page normally starts at zero with only folded mail
                // above the latest letter. Let WinUI arrange it with the frame.
                if (fromList && !panes && dialog == null && shown?.Match?.Earlier != true &&
                    reading.VerticalOffset == 0 && reader.Children.Count > 0 &&
                    reader.Children[^1] is Letter { Message.Folder: not "drafts" } latest &&
                    reading.Focus(FocusState.Programmatic))
                {
                    StartOnLayout(latest);
                    return;
                }
                // A previous offset or an earlier match needs its position
                // before moving focus. Also retry focus after layout if needed.
                ShowStart();
                // Only force another layout if focus could not move there.
                if (dialog != null || reading.Focus(FocusState.Programmatic)) return;
            }
            Enter(reading);
        }
    }

    // Marks what the person opened as read, without a notice or an Undo step.
    private void MarkViewed()
    {
        if (!MailShown || !(panes || detail) || shown?.Thread is not ThreadKey key || !ReadingThread(mail, key)) return;
        RefreshPictures();
        var opened = shown.Match?.Earlier == true ? Found :
            reader.Children.OfType<Letter>().LastOrDefault(row => row.Message.Folder != "drafts");
        if (opened?.RefreshHtml != null) RefreshOpenedHtml(opened);
        var messages = viewed.Take(key);
        if (messages.Length == 0 || !look.MarkReadWhenOpened) return;
        var store = mail;
        viewed.Keep(key, results.Generation);
        // U means unread from here on. The refresh corrects this if nothing was marked.
        shown = shown with { Unread = false };
        UpdateCommands();
        var write = Store();
        viewedWrite = viewedWrite.IsCompleted ? write : Task.WhenAll(viewedWrite, write);
        _ = Run(async () =>
        {
            await write;
            // A later edit refreshes the list itself.
            await pages.RefreshWhenIdle(() => !closing && store == mail && !changes.Busy, () => Load(reread: shown?.Thread == key));
        });

        async Task Store()
        {
            // A failure leaves the mail unread and doesn't interrupt reading.
            try { await store.MarkViewedRead(key, messages); }
            catch (Exception) { viewed.Release([key]); }
        }
    }

    private void ClearReader()
    {
        shown = null;
        readerRow = null;
        renderedTarget = null;
        readerHasNewMessage = false;
        replyAllThread = null;
        readerFollowUps = null;
        followUpReads.Cancel();
        draftReads.Cancel();
        reader.Children.Clear();
        reading.ClearValue(AutomationProperties.NameProperty);
    }

    // False means that an unsaved draft stays open instead, or that a later row took over.
    private async Task<bool> Read(Entry? entry, bool deferStart = false)
    {
        if (!await Leave())
        {
            viewed.Cancel();
            if (panes) Quietly(() => list.SelectedItem = Rows.FirstOrDefault(r => r.Key == shown?.Key));
            return false;
        }
        var source = threads.Start();
        Task<ReaderMessages>? opening = null;
        try
        {
            // The selection count is a summary, never an open copy of the first row.
            int selected = list.SelectedItems.Count;
            if (panes && selected > 1) entry = null;
            // A refresh keeps what is unfolded. Coming back from the list is a new visit and starts at the newest message, or at
            // the older one that a search found.
            // A new match within the same conversation only moves the highlight.
            // Keep the current scroll position, disclosures and text selection.
            bool same = entry != null && shown != null && entry.Key == shown.Key && (panes || detail) &&
                (entry.Thread == null || reader.Children.FirstOrDefault() is StackPanel { Tag: ReaderHeading heading } &&
                    heading.Thread == entry.Thread);
            // Snapshot only message records before starting the worker. No XAML crosses threads.
            // A full panel with the same details will keep its body and selection on application.
            if (entry is { Thread: ThreadKey requested, Source: not (DraftRow or Outgoing) })
            {
                Message[] reusable = same ? [.. reader.Children.OfType<Letter>().Where(l => l.Fold == null).Select(l => l.Message)] : [];
                // Start the local read before dismantling the old XAML tree.
                // An open conversation can be marked while it is read again. A new visit has nothing to mark yet and doesn't wait.
                opening = same ? ReaderVisit.Fresh(() => viewedWrite, () => Messages(requested, reusable, source.Token), source.Token)
                    : Messages(requested, reusable, source.Token);
            }
            if (same) followUpReads.Cancel();
            else
            {
                ClearReader();
                viewed.Start(entry?.Thread);
            }
            shown = entry;
            readerRow = null;
            if (panes || detail) UpdateCommands();
            if (entry == null)
            {
                reader.Children.Add(Theme.Text(selected > 1 ? $"{selected} selected" : "Nothing selected", Theme.Secondary));
                return false;
            }
            else if (entry.Source is DraftRow row)
                await Edit(await mail.OpenDraft(row.AccountId, row.Id, Seen(row.AccountId, row.Id, row.Revision), source.Token), source: source);
            else if (entry.Source is Outgoing item) ShowOutgoing(item);
            else if (entry.Thread is ThreadKey key && opening is { } fetching)
            {
                opening = null;
                var loaded = await fetching;
                if (!threads.Active(source) || composer != null) return false;
                var messages = loaded.Items;
                readerRow = entry.Source is Row opened ? opened with
                {
                    At = Math.Max(opened.At, messages.Select(message => message.At).DefaultIfEmpty(opened.At).Max()),
                    Count = Math.Max(opened.Count, messages.Length)
                } : null;
#if SPOKE_BENCHMARK
                BenchmarkCall.ApplyingReader(messages);
#endif
                // The result page can finish before the conversation does.
                if (shown != null && shown.Key == entry.Key && shown.Thread == key) entry = shown;
                // Restore or Undo can leave the full-page reader open after the
                // thread stops matching. Only then is there no current row to
                // supply inbox membership. The latest message alone may be sent.
                if (!panes && detail && (Query != "" || place.View == View.Archive) &&
                    entry.Source is Row previous && messages.Length > 0 && !Rows.Any(row => row.Thread == key))
                    entry = entry with { Source = previous with { InboxMembership = messages.Any(m => m.Folder == "inbox") } };
                shown = entry with { Unread = messages.Any(m => m.Unread), Starred = messages.Any(m => m.Starred) };
                // Even when search opens an earlier match, replies go to the latest non-draft.
                int newest = loaded.Newest;
                var target = ComposeTarget.Rendered(key, messages, newest);
                replyAllThread = target?.CanReplyAll == true ? key : null;
                ShowThread(messages, newest, Note(entry), prepared: loaded);
                // A refresh preserves the scroll position. The replacement may be offscreen,
                // even when the provider reused the same message ID.
                if (same && target != null && target.Source != renderedTarget?.Source) readerHasNewMessage = true;
                renderedTarget = target;
                viewed.Loaded(key, messages);
                if (messages.Length > 0) QueueReaderFollowUps(key);
                else readerFollowUps = null;
                if (panes || detail) UpdateCommands();
                if (!same)
                {
                    if (entry.Match?.Earlier == true) UnfoldMatch();
                    if (!deferStart && (panes || detail)) ShowStart();
                }
                // From the list, OpenEntry does this once the page is up.
                MarkViewed();
            }
            return threads.Active(source);
        }
        catch (Exception) when (!threads.Active(source)) { return false; }
        // The row shows an older version. Once the list is up to date, the draft can be opened from it.
        catch (MailException e) when (e.Code == "changed" && entry?.Source is DraftRow)
        {
            shown = null;
            await Load();
            throw;
        }
        catch
        {
            viewed.Cancel();
            throw;
        }
        finally
        {
            // If setup threw before the await, cancel and observe the read.
            // Preserve the setup exception and finish the slot on this dispatcher.
            if (opening != null)
            {
                source.Cancel();
                await ((Task)opening).ConfigureAwait(ConfigureAwaitOptions.ContinueOnCapturedContext | ConfigureAwaitOptions.SuppressThrowing);
            }
            threads.Finish(source);
        }
    }

    private async Task<ReaderMessages> Messages(ThreadKey key, Message[] reusable, CancellationToken ct = default)
    {
        try
        {
            ReaderMessages? loaded = null;
            await mail.Thread(key, ct, messages => loaded = ReaderMessages.Prepare(messages,
                message => reusable.Any(previous => previous.AccountId == message.AccountId && previous.Id == message.Id &&
                    SameDetails(previous, message)), ct)).ConfigureAwait(false);
            return loaded ?? throw new InvalidOperationException("The thread read did not prepare its result.");
        }
        // The engine answers this way for a conversation it no longer has.
        catch (MailException e) when (e.Code == "unavailable") { return new([], -1, []); }
    }

    private string Note(Entry entry) => entry.Source switch
    {
        Row { FollowUp: { } item } => $"{item.To} · {entry.Heading} {item.Timing(Now, When(item.Due))}{item.Extra}",
        Row row when Categories.Contains(place) && Query == "" => row.Reason,
        _ => ""
    };

    // A saved draft can answer an older message. Never start a reply to discover it.
    private static ThreadKey? DraftThread(Entry[] targets) =>
        targets is [{ Thread: ThreadKey key, Source: Row { HasDraft: true } row }] && row.Key == key ? key : null;

    private ThreadKey? DraftConversation(Entry[] targets) =>
        (panes || detail) && DraftThread(targets) is ThreadKey key && shown?.Thread == key &&
        reader.Children.FirstOrDefault() is StackPanel { Tag: ReaderHeading heading } && heading.Thread == key ? key : null;

    // Capture the row before showing the menu. A refresh can replace it without
    // changing the selection version, even when the thread key stays the same.
    private Func<Task>? DraftCommand(Entry[] targets)
    {
        if (!MailShown || composer != null || DraftThread(targets) is not ThreadKey key) return null;
        if (!panes && detail) return DraftConversation(targets) == key ? OpenConversationDraft : null;
        var selected = Selected;
        var visit = (results.Generation, results.SelectionVersion, panes, detail);
        bool Current() => visit == (results.Generation, results.SelectionVersion, panes, detail) &&
            listPane.Visibility == Visibility.Visible && list.SelectedItems.Count == 1 &&
            ReferenceEquals(Selected, selected) && ReferenceEquals(selected?.Source, targets[0].Source) &&
            DraftThread(Targets) == key;
        return Current() ? () => OpenConversationDraft(key, Current) : null;
    }

    private Task OpenConversationDraft() => DraftConversation(Targets) is ThreadKey key
        ? OpenConversationDraft(key, null) : Task.CompletedTask;

    private async Task OpenConversationDraft(ThreadKey key, Func<bool>? currentRow)
    {
        if (preparing || composer != null || currentRow?.Invoke() == false) return;
        var store = mail;
        var owner = Scope.FirstOrDefault(a => a.Id == key.AccountId);
        if (owner == null) return;
        var selection = (results.Generation, results.SelectionVersion, Selected?.Key, list.SelectedItems.Count);
        // Refreshing this thread can continue independently. A different visit invalidates this read.
        var source = draftReads.Start();
        var visibility = UIElement.VisibilityProperty;
        var mailbox = split.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
        var pane = readerPane.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
        UIElement target = currentRow == null ? openDraft : listPane;
        var action = target.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
        bool Here() => !closing && MailShown && dialog == null && composer == null && store == mail && draftReads.Active(source) &&
            selection == (results.Generation, results.SelectionVersion, Selected?.Key, list.SelectedItems.Count) &&
            results.Matches(store, accounts, AccountId, Query) && Scope.Contains(owner) &&
            (currentRow?.Invoke() ?? DraftConversation(Targets) == key);
        bool Current(DraftRow row) => Here() && Seen(key.AccountId, row.Id, row.Revision) == row.Revision;
        string? reviewedSender = null;
        async Task<bool> ReviewDraft(ReplyStart start)
        {
            var saved = start.Draft;
            reviewedSender = start.ReplyContext?.Sender ?? await store.Identity(saved);
            return Here() && Seen(key.AccountId, saved.Id, saved.Revision) == saved.Revision &&
                await CheckDraftRecipients(start, reviewedSender);
        }
        try
        {
            if (!Here()) return;
            var draft = await Composition.ThreadDraft(store, key,
                (page, offset) => Here() ? PickConversationDraft(page, offset) : Task.FromResult<(DraftRow?, int)>((null, 0)),
                ReviewDraft, Current, source.Token);
            if (draft != null && Here())
                await Edit(draft, Under, here: () => Here() && Seen(key.AccountId, draft.Id, draft.Revision) == draft.Revision,
                    stored: true, sender: reviewedSender);
        }
        catch (Exception) when (composer == null && !Here()) { }
        catch (MailException e) when (composer == null && e.Code is "changed" or "conflict" or "unavailable" or "uncertain")
        {
            var answer = await Show(new()
            {
                Title = "Can’t open this draft",
                Content = Theme.Text("Check Drafts for changes and Outbox for a pending send."),
                PrimaryButtonText = "Open Drafts", SecondaryButtonText = "Open Outbox", CloseButtonText = "Cancel"
            });
            if (Here() && answer != ContentDialogResult.None)
                await Go(answer == ContentDialogResult.Primary ? Kind.Drafts : Kind.Outbox);
        }
        finally
        {
            split.UnregisterPropertyChangedCallback(visibility, mailbox);
            readerPane.UnregisterPropertyChangedCallback(visibility, pane);
            target.UnregisterPropertyChangedCallback(visibility, action);
            draftReads.Finish(source);
        }
    }

    private async Task<(DraftRow? Selected, int Move)> PickConversationDraft(DraftPage page, int offset)
    {
        static TextBlock Summary(string text, string style, int lines = 1)
        {
            var label = Theme.Text(text, style);
            label.MaxLines = lines;
            label.TextWrapping = TextWrapping.Wrap;
            label.TextTrimming = TextTrimming.CharacterEllipsis;
            label.IsTextTrimmedChanged += (_, _) => ToolTipService.SetToolTip(label, label.IsTextTrimmed ? text : null);
            return label;
        }
        var subject = page.Rows[0].Subject;
        // Matching 500-character projections may conceal different subject endings.
        bool shared = subject.EnumerateRunes().Count() < 500 && page.Rows.All(row => row.Subject == subject);
        var choices = ToolList("Conversation drafts");
        choices.MaxHeight = Math.Clamp(root.ActualHeight - 300, 160, 460);
        choices.SingleSelectionFollowsFocus = true;
        AutomationProperties.SetAutomationId(choices, "ConversationDrafts");
        var culture = System.Globalization.CultureInfo.CurrentCulture;
        var minutes = page.Rows.ToLookup(row => row.Updated / 60);
        foreach (var row in page.Rows)
        {
            var line = DraftLine.Of(row with { HasCc = false, HasBcc = false }, "", DateTime.Today, culture);
            var to = "To  " + (string.IsNullOrWhiteSpace(row.To) ? "(none)" : Flat(row.To));
            var header = new Grid { ColumnSpacing = 8 };
            header.ColumnDefinitions.Add(new());
            header.ColumnDefinitions.Add(new() { Width = GridLength.Auto, MaxWidth = DialogWidth * .45 });
            Place(header, Summary(to, Theme.Body, 2), 0);
            var time = line.Time.Length == 0 ? line.Edited : Soon(row.Updated);
            if (line.Time.Length > 0 && minutes[row.Updated / 60].Skip(1).Any() && Timeline.Local(row.Updated, culture) is DateTime at)
                time = at.ToString(at.Date == DateTime.Today ? "T" : "G", culture);
            Place(header, Summary(time, Theme.Secondary, 2), 0, 1);
            var content = Column(2, header);
            var details = new List<string> { to };
            void Add(string text, string style = Theme.Secondary, int lines = 1)
            {
                details.Add(text);
                content.Children.Add(Summary(text, style, lines));
            }
            if (row.HasCc) Add("Cc  " + (row.CcPreview == null ? "See review" : Flat(row.CcPreview)), lines: 2);
            if (row.HasBcc) Add("Bcc  " + (row.BccPreview == null ? "See review" : Flat(row.BccPreview)), lines: 2);
            if (!shared) Add(Named(row.Subject), Theme.Body);
            if (line.Detail.Length > 0) Add(line.Detail, lines: 2);
            if (row.HasAttachments) Add("Attachment");
            details.Add(line.Time.Length == 0 ? line.Edited : "Edited " + time);
            var item = new ListViewItem { Content = content, Padding = new(8, 6, 8, 6), HorizontalContentAlignment = HorizontalAlignment.Stretch };
            AutomationProperties.SetName(item, string.Join(", ", details));
            AutomationProperties.SetAutomationId(item, $"ConversationDraft{choices.Items.Count + 1}");
            choices.Items.Add(item);
        }
        choices.SelectedIndex = 0;
        var form = new ContentDialog
        {
            Title = "Choose a draft", PrimaryButtonText = "Open", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        int move = 0;
        bool enter = false;
        choices.PreviewKeyDown += (_, e) =>
        {
            if (e.Key != VirtualKey.Enter || choices.SelectedIndex < 0) return;
            e.Handled = true;
            enter = true;
            form.Hide();
        };
        var contentPanel = Column(8);
        if (shared) contentPanel.Children.Add(Summary(Named(subject), Theme.Body, 2));
        contentPanel.Children.Add(choices);
        contentPanel.MinWidth = DialogWidth;
        if (offset > 0 || page.More)
        {
            var previous = Action("Previous", Do(() => { move = -1; form.Hide(); }));
            var next = Action("Next", Do(() => { move = 1; form.Hide(); }));
            previous.IsEnabled = offset > 0;
            next.IsEnabled = page.More && offset < Composition.LastDraftOffset;
            contentPanel.Children.Add(Line(previous, Theme.Text($"{offset + 1}–{offset + page.Rows.Length}"), next));
        }
        form.Content = contentPanel;
        form.Opened += (_, _) => ((ListViewItem)choices.Items[0]).Focus(FocusState.Keyboard);
        var result = await Show(form);
        return (enter || result == ContentDialogResult.Primary) && choices.SelectedIndex >= 0
            ? (page.Rows[choices.SelectedIndex], 0) : (null, move);
    }

    private Task<bool> CheckDraftRecipients(ReplyStart start, string sender)
    {
        var draft = start.Draft;
        var lines = Column(10);
        if (start.ReplyContext?.ParentVerified == false)
            lines.Children.Add(Theme.Text("Couldn’t compare recipients with the latest message."));
        else if (start.RecipientsChanged)
            lines.Children.Add(Theme.Text("A new reply may go to different addresses."));
        var fields = new Grid { ColumnSpacing = 12, RowSpacing = 6 };
        fields.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        fields.ColumnDefinitions.Add(new());
        foreach (var (label, value) in new[] { ("From", sender), ("To", draft.To), ("Cc", draft.Cc), ("Bcc", draft.Bcc),
            ("Subject", draft.Subject) })
        {
            int index = fields.RowDefinitions.Count;
            fields.RowDefinitions.Add(new() { Height = GridLength.Auto });
            var name = Theme.Text(label, Theme.Secondary);
            var text = Theme.Text(value.Length == 0 ? "(none)" : value);
            text.TextWrapping = TextWrapping.Wrap;
            text.IsTextSelectionEnabled = true;
            AutomationProperties.SetLabeledBy(text, name);
            Place(fields, name, index);
            Place(fields, text, index, 1);
        }
        lines.Children.Add(fields);
        if (start.ReplyContext?.Preview is { Length: > 0 } preview)
        {
            var excerpt = Theme.Text(preview);
            excerpt.TextWrapping = TextWrapping.Wrap;
            excerpt.IsTextSelectionEnabled = true;
            lines.Children.Add(Column(2, Theme.Text("Saved text", Theme.Secondary), excerpt));
        }
        return Ask("Check draft recipients", new ScrollViewer
        {
            Content = lines, MinWidth = DialogWidth, MaxHeight = Math.Clamp(root.ActualHeight - 240, 160, 500), IsTabStop = true
        }, "Edit draft", safe: false);
    }

    // Fold a short history one message at a time. Group longer histories behind a single disclosure.
    private const int LeastFolded = 3;

    // The newest mail. Only a draft counts for less, wherever its date puts it.
    private static int Newest(Message[] messages) => ReaderMessages.NewestIndex(messages);

    // Shown again after a sync, this changes only what differs. What was in full view stays in full view, so new mail folds nothing away.
    private void ShowThread(Message[] messages, int newest, string note = "", bool below = false, ReaderMessages? prepared = null)
    {
        bool fresh = reader.Children.Count == 0;
        bool inside = !fresh && HasFocus(reader);
        var focus = inside ? FocusManager.GetFocusedElement(root.XamlRoot) : null;
        var next = new List<UIElement>();
        if (messages.Length == 0) next.Add(Theme.Text("This conversation is no longer on this device.", Theme.Secondary));
        else
        {
            // Reused message headers need the date again after midnight.
            var previous = readerDate;
            readerDate = DateTime.Today;
            bool TimeChanged(Message message) => previous != readerDate &&
                Timeline.Local(message.At, System.Globalization.CultureInfo.CurrentCulture) is DateTime local &&
                (local.Date == previous || local.Date == readerDate);
            AutomationProperties.SetName(reading, Named(messages[^1].Subject));
            // Below a reply, the subject is already in the reply.
            if (!below) next.Add(Header(messages[^1].Subject, Owner(messages[^1].AccountId), note, shown?.Thread));
            var letters = fresh ? null : reader.Children.OfType<Letter>().ToDictionary(l => (l.Message.AccountId, l.Message.Id));
            int first = letters is not { Count: > 0 } ? -1 : Array.FindIndex(messages, m => letters.ContainsKey((m.AccountId, m.Id)));
            first = first >= 0 ? Math.Min(first, newest) : newest >= LeastFolded ? newest : 0;
            // A sync can remove either end of the link while the result is still selected.
            var match = !below && shown is { Thread: ThreadKey key, Match: { Earlier: true } hit }
                ? hit.Source(key, messages) : null;
            if (match == messages[newest]) match = null;
            if (first > 0)
            {
                // A new visit starts with an empty reader. Only a refresh
                // has an existing disclosure whose expanded rows can survive.
                History? history = fresh ? null : reader.Children.OfType<History>().FirstOrDefault();
                if (history != null)
                {
                    var ids = messages.Select(m => (m.AccountId, m.Id)).ToHashSet();
                    if (!history.Earlier.Any(m => ids.Contains((m.AccountId, m.Id)))) history = null;
                }
                history ??= new(this);
                history.Update(messages[..first], match);
                if (previous != readerDate)
                    foreach (var row in history.Rows)
                        if (TimeChanged(row.Message)) Draw(row, row.Fold is { Expanded: true });
                next.Add(history);
            }
            for (var i = first; i < messages.Length; i++)
            {
                var message = messages[i];
                var letter = letters?.GetValueOrDefault((message.AccountId, message.Id));
                if (letter?.Fold != null && i < newest)
                {
                    if (TimeChanged(message) || !Same(letter.Message, message))
                    {
                        RefreshFolded(letter, message);
                    }
                }
                else if (letter == null && i < newest)
                {
                    letter = Folded(message);
                }
                else
                {
                    if (next.LastOrDefault() is Letter { Fold: null })
                        next.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle") });
                    // The expanded panel shows the letter and its files, not its
                    // flags. Keep the text selection and preview across flag syncs.
                    if (letter is { Fold: null } && SameDetails(letter.Message, message))
                    {
                        letter.Message = message;
                        if (TimeChanged(message)) letter.Children[0] = Head(message, Soon(message.At));
                    }
                    else letter = MessagePanel(message, prepared?.BodyAt(i),
                        letter is { DetailsExpanded: true } && letter.Message.ContentVersion == message.ContentVersion);
                }
                // A previous latest message can still be open in full after
                // a sync. Its lack of a disclosure says nothing about its date.
                LinkMessages(letter, message == match ? ReadingLink.Earlier :
                    match != null && i == newest ? ReadingLink.Latest : ReadingLink.None);
                next.Add(letter);
            }
        }
        // A sync may leave the old last letter on screen above the new reply target.
        var target = !below && composer == null && newest >= 0 && messages[newest].Folder != "drafts" &&
            shown?.Thread != null ? next.LastOrDefault() as Letter : null;
        if (!fresh && reader.Children[^1] is Letter { Actions: { } bar } previousLetter && previousLetter != target)
        {
            previousLetter.Children.Remove(bar.Panel);
            previousLetter.Actions = null;
        }
        if (target is { Actions: null })
        {
            var actions = NewReplyActions();
            target.Children.Add(actions.Panel);
            target.Actions = actions;
        }
        Put(reader, next);
        if (inside && (!HasFocus(reader) || !Equals(FocusManager.GetFocusedElement(root.XamlRoot), focus))) Enter(reading);
    }

    private void StartOnLayout(Letter latest)
    {
        // Focus can itself have arranged the new page.
        var input = windowInput;
        if (latest.ActualHeight > 0) Position();
        else reading.LayoutUpdated += Arranged;

        void Arranged(object? sender, object args)
        {
            reading.LayoutUpdated -= Arranged;
            // A sync can replace the letter before this layout pass.
            if (closing || input != windowInput || !detail || panes || !MailShown || composer != null ||
                dialog != null || shown?.Match?.Earlier == true || reader.Children.Count == 0 ||
                reader.Children[^1] != latest) return;
            Position();
        }

        void Position()
        {
            if (reading.VerticalOffset != 0 || reading.ScrollableHeight == 0) return;
            double offset = NewestOffset(latest, folded: true);
            if (offset > 0) reading.ChangeView(null, offset, null, true);
        }
    }

    // A conversation opens at its newest message. What is above it stays in view too when it takes little room.
    private void ShowNewest()
    {
        reading.UpdateLayout();
        // Short conversations already fit. Avoid queuing a scroll back to
        // zero, but always reset a nonzero offset left by the prior thread.
        if (reading.ViewportHeight > 0 && reading.ScrollableHeight == 0 && reading.VerticalOffset == 0) return;
        var letters = reader.Children.OfType<Letter>().ToArray();
        int latest = Newest([.. letters.Select(l => l.Message)]);
        bool folded = letters.Take(latest).All(l => l.Fold is { Expanded: false });
        reading.ChangeView(null, latest < 0 ? 0 : NewestOffset(letters[latest], folded), null, true);
    }

    private double NewestOffset(Letter latest, bool folded)
    {
        double top = latest.TransformToVisual(reader).TransformPoint(default).Y;
        double allowance = reading.ViewportHeight * (folded ? 0.60 : 0.33);
        return top <= allowance ? 0 : top;
    }

    private Letter? Found => reader.Children.OfType<Letter>().Concat(reader.Children.OfType<History>().SelectMany(h => h.Rows))
        .FirstOrDefault(l => l.Navigation?.Kind == ReadingLink.Earlier);

    // The heading stays first on both messages. Keep the action in place across folds and flag refreshes.
    private void LinkMessages(Letter row, ReadingLink kind)
    {
        UpdateHighlight(row);
        if (row.Navigation is { } old)
        {
            if (old.Kind == kind) return;
            row.Children.Remove(old.Line);
            row.Navigation = null;
        }
        if (kind == ReadingLink.None) return;
        bool earlier = kind == ReadingLink.Earlier;
        var label = Theme.Text(earlier ? "Earlier match" : "Latest", Theme.Secondary);
        label.FontWeight = FontWeights.SemiBold;
        label.VerticalAlignment = VerticalAlignment.Center;
        var jump = Action(earlier ? "Go to latest" : "Back to match", Do(() => JumpFrom(row, kind)), quiet: true);
        var line = Line(label, jump);
        row.Navigation = (kind, line, jump);
        row.Children.Insert(1, line);
    }

    private Letter? UnfoldMatch()
    {
        var row = Found ?? reader.Children.OfType<History>().FirstOrDefault()?.ReachMatch();
        if (row?.Fold is { Expanded: false } fold)
        {
            fold.Expanded = true;
            Draw(row);
        }
        return row;
    }

    private void JumpFrom(Letter origin, ReadingLink kind)
    {
        if (origin.Navigation?.Kind != kind || dialog != null || composer != null || !MailShown || !(panes || detail) ||
            (panes && (list.SelectedItems.Count != 1 || Selected?.Key != shown?.Key)) ||
            !results.Matches(mail, accounts, AccountId, Query)) return;
        var latest = reader.Children.OfType<Letter>().FirstOrDefault(l => l.Navigation?.Kind == ReadingLink.Latest);
        if (latest?.Navigation is not { } link) return;
        // A queued invocation from a previous selection must not move this reader.
        if (origin == latest)
        {
            if (UnfoldMatch() is not { Navigation: { } earlier } match) return;
            Enter(match.Fold ?? earlier.Jump);
            ShowMatch(match);
        }
        else if (origin == Found)
        {
            Enter(link.Jump);
            ShowNewest();
        }
    }

    private void ShowStart()
    {
        if (shown?.Match?.Earlier == true && Found is Letter found) ShowMatch(found);
        else ShowNewest();
    }

    private void ShowMatch(Letter found)
    {
        reading.UpdateLayout();
        double top = found.TransformToVisual(reader).TransformPoint(default).Y;
        reading.ChangeView(null, top <= reading.ViewportHeight * 0.33 ? 0 : Math.Min(top, reading.ScrollableHeight), null, true);
    }

    private sealed record ReaderHeading(ThreadKey? Thread, string Title, string Address, string Note)
    {
        public override string ToString() => nameof(ReaderHeading);
    }

    private void UpdateQueuedReplies()
    {
        if (reader.Children.FirstOrDefault() is not StackPanel { Tag: ReaderHeading { Thread: ThreadKey key } } header) return;
        var line = header.Children.LastOrDefault() as Flow;
        if (!queuedReplies.TryGetValue(key, out var notice) || !ReadingThread(mail, key) || Conversation != key)
        {
            if (line != null) header.Children.Remove(line);
            return;
        }
        var store = mail;
        var owner = Scope.First(a => a.Id == key.AccountId);
        var visit = (results.Generation, results.SelectionVersion, AccountId, panes, detail);
        var item = notice.Item is { } reply && reply.Due > Now && !string.IsNullOrWhiteSpace(owner.Email) ? reply : null;
        var tag = (store, owner, visit, item);
        if (line != null && Equals(line.Tag, tag))
        {
            if (line.Children[0] is TextBlock note && note.Text != notice.Text) note.Text = notice.Text;
            return;
        }
        var focused = line != null && HasFocus(line) ? FocusManager.GetFocusedElement(root.XamlRoot) as Button : null;
        if (line != null) header.Children.Remove(line);
        var summary = Theme.Text(notice.Text, Theme.Secondary);
        AutomationProperties.SetLiveSetting(summary, AutomationLiveSetting.Polite);
        summary.TextWrapping = TextWrapping.Wrap;
        summary.VerticalAlignment = VerticalAlignment.Center;
        line = Line(summary);
        line.Tag = tag;
        header.Children.Add(line);
        bool Here() => ReadingThread(store, key, completingEdit: true) && MailShown && (panes || detail) && dialog == null && !preparing &&
            visit == (results.Generation, results.SelectionVersion, AccountId, panes, detail) && Conversation == key &&
            results.Matches(store, accounts, AccountId, Query) && Scope.Contains(owner) && reader.Children.FirstOrDefault() == header;
        bool Attached() => Here() && line.IsLoaded && header.Children.Contains(line);
        if (item == null)
        {
            var open = Action("Open Outbox", () => Attached() ? Go(Kind.Outbox) : Task.CompletedTask, quiet: true);
            line.Children.Add(open);
            if (focused != null) open.Focus(FocusState.Keyboard);
            return;
        }
        bool busy = false;
        var change = Action("Change time", () => Manage(true), quiet: true);
        var cancel = Action("Cancel and edit", () => Manage(false), quiet: true);
        line.Children.Add(change);
        line.Children.Add(cancel);
        if (focused != null) (Equals(focused.Content, cancel.Content) ? cancel : change).Focus(FocusState.Keyboard);

        async Task Manage(bool move)
        {
            if (closing || busy || !Attached()) return;
            busy = true;
            var source = draftReads.Start();
            var visibility = UIElement.VisibilityProperty;
            var mailbox = split.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
            var pane = readerPane.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
            // A successful withdrawal removes the line. The visit must still own any editor we open.
            bool Current() => draftReads.Active(source) && Here();
            bool Pending() => draftReads.Active(source) && Attached() && item.Due > Now && queuedReplies.GetValueOrDefault(key).Item == item;
            async Task<bool> Verify() =>
                await outboxReads.RefreshWhenIdle(Pending, () => CountOutbox(completingEdit: true)) && Pending();
            try
            {
                if (move && Pending()) await ChangeTime(item, Verify);
                else if (!move) await Reopen(item, Current, Verify);
                else
                {
                    UpdateQueuedReplies();
                    SendUnchanged(store, item, move);
                }
            }
            catch (MailException e) when (!move && e.Code is "conflict" or "uncertain")
            {
                SendUnchanged(store, item, move);
                if (!closing && store == mail) await CountOutbox();
            }
            catch (Exception) when (closing || store != mail || !Scope.Contains(owner)) { }
            finally
            {
                split.UnregisterPropertyChangedCallback(visibility, mailbox);
                readerPane.UnregisterPropertyChangedCallback(visibility, pane);
                draftReads.Finish(source);
                busy = false;
            }
        }
    }

    private StackPanel Header(string subject, Account owner, string note = "", ThreadKey? thread = null)
    {
        var address = owner.Sample ? $"{owner.Email}  ·  {labels.GetValueOrDefault(owner.Id)}  ·  Sample"
            : accounts.Length > 1 ? owner.Email : "";
        if (thread != null && address.Length > 0) address = $"Mailbox {address}";
        var next = new ReaderHeading(thread, Named(subject), address, note);
        if (thread != null && reader.Children.FirstOrDefault() is StackPanel { Tag: ReaderHeading old } current && old == next)
            return current;
        var name = Theme.Text(next.Title, Theme.Heading);
        name.IsTextSelectionEnabled = true;
        name.TextWrapping = TextWrapping.Wrap;
        var header = Column(4, name);
        header.Tag = next;
        if (address.Length > 0) header.Children.Add(ReaderMetadata(address));
        if (note.Length > 0) header.Children.Add(ReaderMetadata(note));
        return header;
    }

    private Letter MessagePanel(Message message, ReaderBody? body = null, bool detailsExpanded = false)
    {
        var panel = new Letter(message) { Spacing = 4, DetailsExpanded = detailsExpanded };
        panel.Children.Add(Head(message, Soon(message.At)));
        foreach (var part in Details(panel, body)) panel.Children.Add(part);
        return panel;
    }

    private static string Sender(Message message) => message.SenderName.Length > 0 && message.SenderName != message.From
        ? $"{message.SenderName} <{message.From}>" : message.From;

    private static Grid Head(Message message, string time, bool replyTarget = false)
    {
        var head = new Grid { ColumnSpacing = 12 };
        head.ColumnDefinitions.Add(new());
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var sender = Sender(message);
        var identity = Theme.Text(replyTarget ? "Replying to " + sender : sender, Theme.Strong);
        identity.TextWrapping = TextWrapping.Wrap;
        identity.IsTextSelectionEnabled = true;
        Place(head, identity, 0);
        var timestamp = Theme.Text(time, Theme.Secondary);
        timestamp.VerticalAlignment = VerticalAlignment.Top;
        var full = When(message.At);
        AutomationProperties.SetName(timestamp, full);
        ToolTipService.SetToolTip(timestamp, full);
        Place(head, timestamp, 0, 1);
        return head;
    }

    private static TextBlock ReaderMetadata(string text)
    {
        var block = Theme.Text(text, Theme.Secondary);
        block.TextWrapping = TextWrapping.Wrap;
        block.IsTextSelectionEnabled = true;
        return block;
    }

    private static FrameworkElement ReaderRecipients(Letter letter, StackPanel? formatting)
    {
        var message = letter.Message;
        var to = ReaderMetadata("To " + string.Join(", ", message.To));
        var details = message.TrackingDetails();
        if (details.Length == 0 && formatting == null) return to;

        var row = new Grid { ColumnSpacing = 8 };
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        to.VerticalAlignment = VerticalAlignment.Center;
        Place(row, to, 0);
        if (formatting != null)
        {
            var toggle = new Disclosure { Expanded = letter.DetailsExpanded };
            toggle.ShowIconOnly("Message details");
            AutomationProperties.SetAutomationId(toggle, "MessageDetails");
            if (details.Length > 0) formatting.Children.Insert(0, ReaderMetadata(details));
            formatting.Visibility = Shown(toggle.Expanded);
            toggle.Click += (_, _) =>
            {
                letter.DetailsExpanded = toggle.Expanded = !toggle.Expanded;
                formatting.Visibility = Shown(toggle.Expanded);
            };
            Place(row, toggle, 0, 1);
            return row;
        }
        var info = IconButton("\uE946", "Image privacy details");
        info.Width = info.Height = 28;
        info.VerticalAlignment = VerticalAlignment.Top;
        AutomationProperties.SetAutomationId(info, "ImagePrivacyDetails");
        AutomationProperties.SetHelpText(info, details);
        info.Flyout = new Flyout { Content = ReaderMetadata(details) };
        Place(row, info, 0, 1);
        return row;
    }

    // Everything below the sender and the time.
    private IEnumerable<UIElement> Details(Letter row, ReaderBody? body = null)
    {
        var message = row.Message;
        var key = composer == null && !sample ? shown?.Thread : null;
        var owner = key == null ? null : Scope.FirstOrDefault(a => a.Id == key.AccountId);
        var refresh = owner != null && key != null && message.ReaderHtml != null && !message.NeedsHtmlRefresh &&
            Mail.CanRefreshHtml(owner, key, message) ? LoadMessageAction(row, key, LoadPart.Formatting) : null;
        yield return ReaderRecipients(row, refresh);
        if (message.Cc.Length > 0) yield return ReaderMetadata("Cc " + string.Join(", ", message.Cc));
        if (message.Bcc is { Length: > 0 } hidden) yield return ReaderMetadata("Bcc " + string.Join(", ", hidden));
        foreach (var note in message.SourceNotes()) yield return ReaderMetadata(note);
        if (refresh != null) yield return refresh;
        var set = row.Pictures = composer == null && message.ReaderPictures() is { } layout ? new LetterPictures(layout) : null;
        var notice = message.PrivacyNotice();
        if (notice.Length > 0)
        {
            var privacy = Theme.Text(notice, Theme.Secondary);
            privacy.TextWrapping = TextWrapping.Wrap;
            if (set != null) set.Privacy = privacy;
            yield return privacy;
        }
        var formatted = composer != null || message.ReaderHtml == null ? null :
            body != null && ReferenceEquals(body.Message, message) ? body.Formatted : FormattedBody.Read(message);
        ReaderLinks? links;
        if (formatted != null)
        {
            links = formatted.Links;
            var panel = FormattedReader(row, formatted.Blocks, set, links);
            panel.Margin = BodyMargin;
            row.Body = panel;
            if (set != null)
            {
                WatchPictureBody(row, set, panel);
                if (set.Slots.Any(slot => slot.Item.Remote && slot.Waiting)) panel.Children.Insert(0, OfferImages(row, set));
            }
            yield return PlainTextToggle(row, panel, set, body);
        }
        else
        {
            if (composer == null && message.ReaderHtml != null)
                yield return ReaderMetadata("This layout couldn’t be displayed. Showing plain text.");
            row.Body = set != null ? PictureBody(row, set, out links, body) : BodyText(message, composer == null ? row : null, out links, body);
            if (set != null)
            {
                WatchPictureBody(row, set, row.Body);
                if (set.Slots.Any(slot => slot.Item.Remote && slot.Waiting)) yield return OfferImages(row, set);
            }
        }
        UpdateHighlight(row);
        yield return row.Body;
        if (owner != null && key != null)
        {
            if (Mail.CanLoadMessage(owner, key, message)) yield return LoadMessageAction(row, key);
            else if (refresh == null && Mail.CanRefreshHtml(owner, key, message)) yield return LoadMessageAction(row, key, LoadPart.Formatting);
            else if (Mail.CanFindImages(owner, key, message)) yield return LoadMessageAction(row, key, LoadPart.Images);
            if (Mail.FormattingAddress(key, message) is string address) yield return FormatSenderButton(row, key, address);
        }
        if (composer == null && links is { Count: > 0 })
            yield return ReviewLinksButton(row, links);
        foreach (var attachment in AttachmentRows(message)) yield return attachment;
    }

    private IEnumerable<UIElement> AttachmentRows(Message message, Func<bool>? current = null)
    {
        foreach (var (file, index) in message.Attachments.Select((a, i) => (a, i)))
        {
            var row = new Grid { ColumnSpacing = 8, Margin = new(0, 6, 0, 0) };
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new());
            row.RowDefinitions.Add(new() { Height = GridLength.Auto });
            row.RowDefinitions.Add(new() { Height = GridLength.Auto });
            var clip = Theme.Icon("\uE723");
            clip.VerticalAlignment = VerticalAlignment.Center;
            AutomationProperties.SetAccessibilityView(clip, AccessibilityView.Raw);
            Place(row, clip, 0);

            var name = Theme.Text(file.Name);
            name.FontWeight = FontWeights.SemiBold;
            name.TextWrapping = TextWrapping.NoWrap;
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            var part = message.FileAt(index);
            var size = Theme.Text(part is { } attachment ? Size(attachment.Bytes) : "Unavailable", Theme.Secondary);
            size.TextWrapping = TextWrapping.Wrap;
            var fileInfo = Column(2, name, size);
            if (part is { CanPreviewText: true })
            {
                Button preview = null!;
                preview = Action(file.Name, "Preview " + file.Name, () => PreviewText(preview, message, index, current));
                preview.Style = Theme.Get<Style>(Theme.Subtle);
                preview.Content = fileInfo;
                preview.Padding = new(6, 4, 6, 4);
                preview.MinHeight = 40;
                preview.UseSystemFocusVisuals = true;
                preview.FocusVisualMargin = new(0);
                preview.HorizontalContentAlignment = HorizontalAlignment.Stretch;
                AutomationProperties.SetHelpText(preview, size.Text);
                ToolTipService.SetToolTip(preview, "Preview " + file.Name);
                Place(row, preview, 0, 1);
            }
            else
            {
                ToolTipService.SetToolTip(name, file.Name);
                Place(row, fileInfo, 0, 1);
            }
            if (part != null)
            {
                row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                var save = SaveAttachment(message, index, current);
                Place(row, save, 0, 2);
                // Keep the filename readable at large text sizes in a narrow pane.
                row.SizeChanged += (_, e) =>
                {
                    bool below = e.NewSize.Width < 240 * display.TextScaleFactor;
                    Grid.SetRow(save, below ? 1 : 0);
                    Grid.SetColumn(save, below ? 1 : 2);
                };
            }
            yield return row;
        }
    }

    private Button SaveAttachment(Message message, int index, Func<bool>? current)
    {
        string label = "Save " + message.Attachments[index].Name;
        var save = Action("Save", label, () => Download(message, index, current));
        save.Style = Theme.Get<Style>(Theme.Subtle);
        save.MinHeight = 32;
        save.UseSystemFocusVisuals = true;
        save.FocusVisualMargin = new(0);
        save.VerticalAlignment = VerticalAlignment.Center;
        ToolTipService.SetToolTip(save, label);
        return save;
    }

    // Keep one selectable body. The original shown in a composer has no review actions.
    private TextBlock BodyText(Message message) => BodyText(message, null, out _);

    private TextBlock BodyText(Message message, Letter? row, out ReaderLinks? links, ReaderBody? prepared = null)
    {
        var body = Theme.Text("");
        body.IsTextSelectionEnabled = true;
        body.TextWrapping = TextWrapping.Wrap;
        body.FontSize = BodySize;
        body.LineHeight = BodyLine;
        body.Margin = BodyMargin;
        Hyperlink? link = null;
        int? previous = null;
        var parts = ReaderBody.PartsFor(message, row != null, prepared, out bool canReview);
        links = canReview ? new(message) : null;
        foreach (var (text, style, index) in parts)
        {
            if (index == null && style == 0 && text == message.Body)
            {
                body.Text = text;
                return body;
            }
            // One focus target per URL, including URLs spanning several styled runs.
            if (index != previous)
            {
                previous = index;
                link = index is int i && row != null ? ReviewLink(row, body, links!, i) : null;
                if (link != null) body.Inlines.Add(link);
            }
            (link?.Inlines ?? body.Inlines).Add(BodyPart(text, style));
        }
        return body;
    }

    private const double BodySize = 15, BodyLine = 24;
    private static readonly Thickness BodyMargin = new(0, 10, 0, 4);
    private FontFamily? code, quote;

    private TextRun BodyPart(string text, int style)
    {
        var run = new TextRun { Text = text };
        if ((style & BodyRun.Heading) != 0)
        {
            run.FontSize = BodySize * 1.25;
            run.FontWeight = FontWeights.SemiBold;
        }
        if ((style & BodyRun.Bold) != 0) run.FontWeight = FontWeights.Bold;
        if ((style & BodyRun.Italic) != 0) run.FontStyle = Windows.UI.Text.FontStyle.Italic;
        if ((style & BodyRun.Monospace) != 0) run.FontFamily = code ??= new FontFamily("Consolas");
        else if ((style & BodyRun.Quote) != 0) run.FontFamily = quote ??= new FontFamily("Georgia");
        return run;
    }

    private MatchRange? BodyMatch(Message message) => shown?.Thread is ThreadKey key ? shown.Match?.InBody(key, message) : null;

    // Search offsets describe the canonical text only. Keep the formatted layout
    // by default and build a contiguous selectable text view on request.
    private Button PlainTextToggle(Letter row, StackPanel formatted, LetterPictures? pictures, ReaderBody? prepared)
    {
        string Label() => BodyMatch(row.Message) == null ? "Show plain text" : "Show match in plain text";
        Button button = null!;
        button = Action(Label(), Do(() =>
        {
            if (!button.IsLoaded || !row.Children.Contains(button) || row.Body == null || composer != null || dialog != null) return;
            int at = row.Children.IndexOf(row.Body);
            if (at < 0) return;
            bool plain = row.Body == formatted;
            var next = plain ? (FrameworkElement)BodyText(row.Message, row, out _, prepared) : formatted;
            row.Pictures = plain ? null : pictures;
            row.Highlight = null;
            row.Body = next;
            row.Children[at] = next;
            UpdateHighlight(row);
            button.Content = plain ? "Show formatted email" : Label();
        }), quiet: true);
        button.HorizontalAlignment = HorizontalAlignment.Left;
        AutomationProperties.SetAutomationId(button, "TogglePlainText");
        return button;
    }

    private void UpdateHighlight(Letter row)
    {
        var highlighters = row.Body is TextBlock plain ? plain.TextHighlighters : (row.Body as RichTextBlock)?.TextHighlighters;
        if (highlighters == null) return;
        var match = BodyMatch(row.Message);
        if (row.Highlight == match) return;
        row.Highlight = match;
        highlighters.Clear();
        if (match is { } hit)
        {
            var highlight = new Microsoft.UI.Xaml.Documents.TextHighlighter();
            var (start, length) = row.Pictures is { } set ? PictureLayout.Highlight(set.Placed, hit.Start, hit.Length) : (hit.Start, hit.Length);
            highlight.Ranges.Add(new() { StartIndex = start, Length = length });
            highlighters.Add(highlight);
        }
    }

    private void ShowOutgoing(Outgoing item)
    {
        Button edit = Action(item.State == "queued" ? "Cancel and edit" : "Edit message", () => Reopen(item)),
            sent = Action("Open Sent", () => Go(View.Sent)),
            again = Action("Edit again…", () => Abandon(item)),
            retry = Action("Try again", async () =>
            {
                var store = mail;
                await outboxEdits.Retry(store, item.AccountId);
                if (closing || store != mail) return;
                pump.Request();
                await Sync();
                await Load(reread: true);
            });
        // Only a send with a ticket can be moved. Rows from before tickets can still be withdrawn and edited.
        Button[] waiting = string.IsNullOrWhiteSpace(item.Ticket) ? [edit] : [edit, Action("Change time…", () => ChangeTime(item))];
        var (text, actions) = item.State switch
        {
            // The original draft is checked first. Either the copies get rows of their own or this one is held.
            "sending" when item.IsSeparate => ($"Preparing {item.SeparateNote}…", [Action("Refresh", () => Load(reread: true))]),
            "failed" when item.HeldNote is string held => (held, [edit, sent]),
            "uncertain" when item.HeldNote is string held => (held, [sent, again]),
            "queued" => (item.WaitingText(When, Now), waiting),
            "sending" => ("Sending…", []),
            "uncertain" => ("Delivery unconfirmed. Check Sent before trying again.", [sent, again]),
            "failed" => ("The mail provider rejected this message.", [edit, retry]),
            "submitted" => ("Accepted by the mail provider.", [sent]),
            _ => (item.State, Array.Empty<Button>())
        };
        bool inside = HasFocus(reader);
        reader.Children.Clear();
        AutomationProperties.SetName(reading, Named(item.Subject));
        reader.Children.Add(Header(item.Subject, Owner(item.AccountId)));
        var status = Theme.Text(item.FilingNote.Length == 0 ? text : $"{text} · {item.FilingNote}");
        status.TextWrapping = TextWrapping.Wrap;
        reader.Children.Add(status);
        if (item.IsSeparate && item.State == "queued")
        {
            var separate = Theme.Text(item.SeparateNote + ", each with one person in To. Canceling or changing the time applies to all of them.");
            separate.TextWrapping = TextWrapping.Wrap;
            reader.Children.Add(separate);
        }
        // Below the delivery state, which matters more. Not selectable, so an address can't be copied from here.
        foreach (var line in new[] { item.ToLine, item.FromLine }.Where(s => s.Length > 0))
        {
            var address = Theme.Text(line, Theme.Secondary);
            address.TextWrapping = TextWrapping.Wrap;
            reader.Children.Add(address);
        }
        if (actions.Length > 0) reader.Children.Add(Line(actions));
        if (inside) Enter(reading);
    }

    // Even if the user chooses Keep open, the old ticket can no longer be used.
    private void RetireSendTicket(Outgoing item)
    {
        if (notice.ActionButton is Button { Tag: Reversal { Send: { } named } } && named.Matches(item))
            notice.IsOpen = false;
        if (last is Reversal { Send: { } send } && send.Matches(item))
        {
            last = null;
            UpdateCommands();
        }
    }

    private async Task Reopen(Outgoing item, Func<bool>? here = null, Func<Task<bool>>? verify = null)
    {
        var store = mail;
        var editor = composer;
        bool withdrawn = false;
        try
        {
            await outboxEdits.Cancel(store, item, verify, async draft =>
            {
                withdrawn = true;
                if (store != mail) return;
                RetireSendTicket(item);
                if (!closing) await Rewrite(store, editor, draft, here == null ? null : (item, here));
            });
        }
        catch (MailException e) when (item.IsSeparate && !withdrawn && e.Code is "conflict" or "uncertain")
        {
            if (closing || store != mail) return;
            await CountOutbox();
            await Load(reread: true);
            Notify("Nothing was canceled. Some of these messages may already be sending. Check Outbox and Sent.", InfoBarSeverity.Warning);
        }
    }

    private void SendUnchanged(Mail store, Outgoing item, bool move)
    {
        if (closing || store != mail || !Scope.Any(a => a.Id == item.AccountId)) return;
        Notify(move ? "Send time not changed. Check Outbox and Sent." : "Couldn’t cancel send. Check Outbox and Sent.",
            InfoBarSeverity.Warning);
    }

    // The message stays queued under its ticket while the time is chosen. Only a confirmed time is written, and the
    // engine refuses it if the ticket is no longer the current one or delivery has begun.
    private async Task ChangeTime(Outgoing item, Func<Task<bool>>? verify = null)
    {
        var store = mail;
        Outgoing? moved = null;
        string refusal = "";
        try
        {
            moved = await outboxEdits.ChangeTime(store, item,
                () => ChooseTime("Change send time", item.Due, Mail.RescheduleLead, sending: true), verify);
            if (moved == null) return;
        }
        catch (MailException e) when (e.Code is "conflict" or "uncertain" or "invalid")
        {
            refusal = OutboxEdits.TimeIssue(e);
        }
        if (store != mail) return;
        if (moved != null) RetireSendTicket(item);
        if (closing) return;
        if (moved == null)
        {
            if (Scope.Any(a => a.Id == item.AccountId)) Notify(refusal, InfoBarSeverity.Warning);
        }
        else
        {
            // Said only while the mailbox of this message is still the one on screen.
            if (Scope.Any(a => a.Id == moved.AccountId))
                Notify(moved.MovedNotice(When));
        }
        await CountOutbox();
        // Keep the reader and selection in place when the action came from a conversation.
        if (closing || store != mail || verify != null) return;
        // The row and the open message show the new time, or whatever became of a send that could not be moved.
        await Load(reread: place.Kind == Kind.Outbox && shown?.Source is Outgoing);
    }

    // The provider may have the message already, so nothing here happens without a warning.
    private async Task Abandon(Outgoing item)
    {
        var store = mail;
        var editor = composer;
        var issues = await store.DeliveryIssues(item.AccountId);
        if (closing || store != mail || !ReferenceEquals(composer, editor)) return;
        if (issues.Uncertain.FirstOrDefault(s => s.DraftId == item.DraftId) is not UncertainSend send)
        {
            await Load(reread: true);
            Notify("The delivery state of this message just changed.");
            return;
        }
        await outboxEdits.Abandon(store, item, send.InternetId, async () =>
            await Ask("Edit this message again?", item.HeldNote ??
                "The provider may already have delivered it. Check Sent first. Sending it again can deliver a second copy.",
                "Edit again", safe: false) && store == mail && ReferenceEquals(composer, editor), async () =>
        {
            if (store != mail) return;
            RetireSendTicket(item);
            if (!closing) await Rewrite(store, editor, await store.OpenDraft(item.AccountId, item.DraftId));
        });
    }

    private async Task Rewrite(Mail store, Editing? editor, Draft draft, (Outgoing Item, Func<bool> Here)? reply = null)
    {
        if (closing || store != mail) return;
        // Undo can leave the editor that was open when clicked, but never a later one.
        bool superseded = reply is { } initial && !initial.Here();
        ThreadKey? withdrawn = null;
        bool Here()
        {
            superseded |= closing || store != mail || preparing || !ReferenceEquals(composer, editor) ||
                reply is { } pending && !pending.Here() || withdrawn != null && queuedReplies.ContainsKey(withdrawn) ||
                Seen(draft.AccountId, draft.Id, draft.Revision) != draft.Revision;
            return !superseded;
        }
        var origin = Under;
        try
        {
            bool refreshed = await outboxReads.RefreshWhenIdle(() => !closing && store == mail, CountOutbox);
            if (closing || store != mail) return;
            if (reply is { } canceled)
            {
                withdrawn = new(canceled.Item.AccountId, canceled.Item.ThreadId!);
                superseded |= !refreshed;
            }
            if (reply == null || Here()) await Load();
            string? sender = null;
            if (reply is { } inline && Here())
            {
                sender = await inline.Item.RestoredSender(store, draft, Here);
                superseded |= sender == null;
            }
            if (Here()) await Edit(draft, origin, here: Here, sender: sender);
        }
        catch (Exception) when (reply != null && ReferenceEquals(composer, editor))
        {
            // Cancellation already succeeded. A failed refresh or sender check must not hide the saved draft.
            superseded = true;
        }
        if (closing || store != mail || !superseded && !ReferenceEquals(composer, editor)) return;

        // Leave reports save and attachment failures itself. Keep Undo's generic confirmation
        // from replacing that feedback or the location of a draft we skipped opening.
        if (superseded && (reply == null || Scope.Any(a => a.Id == draft.AccountId)))
            Notify("Check Drafts for the message.", action: "Open Drafts", run: () => Go(Kind.Drafts));
        throw new OperationCanceledException();
    }

    // Reads the same version of the file that Save would. Nothing is written, and the message or dialog it belongs to must still be open.
    private async Task PreviewText(Button opener, Message message, int index, Func<bool>? current)
    {
        var store = mail;
        var host = dialog;
        var source = previews.Start();
        bool Active() => previews.Active(source) && !closing && store == mail && dialog == host && opener.IsLoaded &&
            (host != null || MailShown && readerPane.Visibility == Visibility.Visible) && (current?.Invoke() ?? composer == null);
        try
        {
            if (!Active()) return;
            var listed = message.Attachments[index];
            string? text = null;
            var note = "This file isn’t plain UTF-8 text, so Spoke can’t show it. You can still save it.";
            try
            {
                text = (await store.PreviewAttachment(message, index, source.Token)).Text;
                if (message.FileAt(index) is { } part) note = Size(part.Bytes);
            }
            catch (MailException e) when (e.Code == "invalid") { }
            // Said in the preview, because a notice would be behind a dialog.
            catch (MailException e) { note = e.Message; }
            if (!Active()) return;
            PlainTextPreview.Show(opener, listed.Name, text, note, display.TextScaleFactor).Closed += (_, _) =>
            {
                // A refresh can replace the row below the preview, and the focus would have nowhere to return to.
                if (opener.IsLoaded || closing || dialog != null || !MailShown || readerPane.Visibility != Visibility.Visible) return;
                Enter(composer is Editing open ? open.EditingField : (Control)reading);
            };
        }
        finally { previews.Finish(source); }
    }

    // Known document types keep their extension and Windows is told where they came from. Anything else is saved as plain data.
    private static readonly HashSet<string> Documents = new(StringComparer.OrdinalIgnoreCase)
    {
        ".pdf", ".txt", ".csv", ".ics", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".docx", ".xlsx", ".pptx", ".odt", ".ods", ".zip"
    };

    private async Task Download(Message message, int index, Func<bool>? current)
    {
        // Resolve the selected version before creating or replacing the destination.
        var store = mail;
        bool Active() => !closing && store == mail && (current?.Invoke() ?? true);
        if (!Active()) return;
        var attachment = await store.Attachment(message, index);
        if (!Active()) return;
        var name = string.Concat(attachment.Name.Split(Path.GetInvalidFileNameChars()));
        var extension = Path.GetExtension(name);
        var type = Documents.Contains(extension) ? extension : ".bin";
        var picker = new FileSavePicker { SuggestedFileName = Path.GetFileNameWithoutExtension(name) is { Length: > 0 } stem ? stem : "Attachment" };
        picker.FileTypeChoices.Add(type == ".bin" ? "Binary file" : type[1..].ToUpperInvariant() + " file", new List<string> { type });
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        if (await picker.PickSaveFileAsync() is not StorageFile file) return;
        var bytes = await Task.Run(() => Convert.FromBase64String(attachment.Data));
        if (!Active()) return;
        await FileIO.WriteBytesAsync(file, bytes);
        try { await File.WriteAllTextAsync(file.Path + ":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n"); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException) { }
        Notify("Attachment saved.");
    }
}
