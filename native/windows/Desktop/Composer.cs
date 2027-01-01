using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Windows.Storage.Pickers;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private sealed record Editing(DraftSession Session, Account Account, Entry? Origin, ScrollViewer Pane, Grid Layout, TextBox Body,
        StackPanel Trouble, DispatcherTimer Autosave, Action ShowDetails, InfoBar ModelProgress, Action ShowChoices, InfoBar SenderNote,
        Border Space, TextBox Subject, Action<bool> NameOriginal, Action<ReplySource?> NameConversation, Action<bool> ShowHistory, Action RefreshClose, TextBlock State,
        InfoBar FileProgress, Grid Sources, Border SourceFile, Action<bool> AddCopies)
    {
        public TextBox? LastField { get; set; }
        public Task<AddedFiles>? AddingFiles { get; set; }
        public TextBox EditingField => LastField is { IsLoaded: true, Visibility: Visibility.Visible, IsEnabled: true } active
            ? active : Body;
        // The message above the draft, whether the window has room for it, and whether someone hid it.
        public Answered? Answered { get; set; }
        public CancellationTokenSource? HistoryRead { get; set; }
        public Button? HistoryRefresh { get; set; }
        public long SourceLookup { get; set; }
        public bool Fits { get; set; }
        public bool Hidden { get; set; }
        public bool Placed { get; set; }
        public bool Submitting { get; set; }
    }
    private Editing? composer;
    private bool preparing, finishing;
    private ReplyRequest? pendingReply;
    // The last revision of each draft that was closed here. Its row in the list can still be from before.
    private readonly Dictionary<(string Account, string Id), long> seen = [];
    private long Seen(string accountId, string draftId, long revision) => Math.Max(revision, seen.GetValueOrDefault((accountId, draftId)));

    // The conversation whose page a new message was started from. Finishing the message returns there.
    private Entry? Under => composer != null ? composer.Origin : detail && !panes && shown?.Thread != null ? shown : null;

    private ComposeTarget? SelectedSource()
    {
        if (!MailShown || Targets is not [{ Thread: ThreadKey key, Source: Row row }] || row.Key != key) return null;
        bool useReader = composer == null && (panes || detail);
        long? cursor = !useReader && listPane.Visibility == Visibility.Visible && rowVersions.TryGetValue(row, out var version)
            ? version : null;
        return ComposeTarget.Select(row, useReader, ReadingConversation ? renderedTarget : null, readerHasNewMessage, cursor);
    }

    // Menus and the command palette can stay open across a sync.
    private Func<Task> ComposeCommand(ComposeMode mode, bool chooseSender = false)
    {
        var target = SelectedSource();
        return () => Compose(mode, chooseSender, target);
    }

    private Task Compose(ComposeMode mode, bool chooseSender = false) =>
        Compose(mode, chooseSender, mode == ComposeMode.New ? null : SelectedSource());

    private void ReplyTargetChanged()
    {
        // Leave a running Undo available while the reader shows the new message.
        if (!notice.IsOpen || notice.ActionButton == null)
            Notify(new MailException("replyTargetChanged").Message);
    }

    private async Task Compose(ComposeMode mode, bool chooseSender, ComposeTarget? target)
    {
        if (accounts.Length == 0 || preparing && pendingReply is not { Active: false }) return;
        if (mode != ComposeMode.New && target?.StillSelected(SelectedSource()) != true)
        {
            if (target == null || target.Thread == Conversation) ReplyTargetChanged();
            return;
        }
        var key = target?.Thread;
        draftReads.Cancel();
        var request = pendingReply = key != null ? new ReplyRequest(draftReads, key, composer?.Session) : null;
        preparing = true;
        var store = mail;
        try
        {
            if (!MailShown) await CloseSettings();
            var origin = Under;
            var scope = AccountId;
            bool SameScope()
            {
                if (closing || store != mail || AccountId != scope) return false;
                if (request == null) return true;
                if (!MailShown || dialog != null || !request.Current(Conversation, composer?.Session)) return false;
                if (target?.StillSelected(SelectedSource()) != true) throw new MailException("replyTargetChanged");
                return true;
            }
            var source = target;
            if (target is { Source: null })
            {
                var check = replyChecks.Start();
                try
                {
                    source = await target.Resolve(store, check.Token);
                    if (!replyChecks.Active(check) || !SameScope()) return;
                }
                finally { replyChecks.Finish(check); }
            }
            if (mode == ComposeMode.ReplyAll && source?.CanReplyAll != true) return;
            var account = key != null ? Owner(key.AccountId) : Scope.Count() == 1 ? Scope.Single() : null;
            string? sender = null;
            if (account == null || chooseSender || (mode == ComposeMode.New && account.LooksUpSenders))
            {
                // A reply or forward stays in the mailbox that has the message, whatever address it is sent from.
                var choices = await SenderChoice.For(store, key != null && account != null ? new[] { account } : Scope);
                if (!SameScope() || choices.Length == 0) return;
                var choice = choices.Length == 1 && !chooseSender ? choices[0]
                    : await Pick("Send from", choices, c => c.Label(choices), "Continue");
                if (choice == null || !SameScope()) return;
                // The primary address is a choice as well. Without it the engine would pick the address that received the message.
                (account, sender) = (choice.Account, choice.Address);
            }
            // The person may move on, or the mailbox or store may go, while the draft is prepared or a question is open.
            bool Here() => SameScope() && accounts.Any(a => a.Id == account.Id &&
                a.Email.Equals(account.Email, StringComparison.OrdinalIgnoreCase));
            async Task<string?> Choose(string[] addresses)
            {
                if (!Here()) return null;
                var result = await ChooseSender(addresses);
                return Here() ? sender = result : null;
            }
            if (!Here()) return;
            Draft? draft;
            bool stored = false;
            if (key != null && mode is ComposeMode.Reply or ComposeMode.ReplyAll)
            {
                // The engine finds only what is saved, so the reply that is open is saved first.
                if (composer?.Session is DraftSession writing && writing.Current.AccountId == key.AccountId && writing.Current.ThreadId == key.ThreadId)
                    await writing.Flush();
                if (!Here()) return;
                Kind? found = null;
                var start = await Composition.Reply(store, account, mode, key.ThreadId, sender, Choose, async () =>
                {
                    if (!Here()) return SavedReply.Cancel;
                    var answer = await AskSavedReply();
                    return Here() ? answer : SavedReply.Cancel;
                }, async warning =>
                {
                    if (!Here()) return false;
                    var answer = await AskAnotherReply(warning);
                    if (!Here()) return false;
                    if (answer == ContentDialogResult.Primary) found = warning.Outbox ? Kind.Outbox : Kind.Drafts;
                    return answer == ContentDialogResult.Secondary;
                }, source!.Source);
                (draft, stored) = (start?.Draft, start?.Resumed == true);
                if (found is Kind kind)
                {
                    // The list there has to include the mailbox of the other reply.
                    bool Listed() => Here() && Scope.Any(a => a.Id == account.Id);
                    if (Listed() && await Leave(Listed)) await Go(kind);
                    return;
                }
            }
            else draft = await Composition.Start(store, account, mode, key?.ThreadId, sender, Choose, source?.Source);
            if (draft == null || !Here()) return;
            // It may be the draft that is open. That stays, with what was typed since, unless the stored one is newer.
            if (composer is Editing open && (open.Account.Id, open.Session.Current.Id) == (draft.AccountId, draft.Id) &&
                open.Session.Current.Revision >= draft.Revision)
            {
                open.Session.VerifyChosen(sender);
                ShowDetail(true);
                Enter(open.Body);
            }
            else await Edit(draft, origin, here: Here, stored: stored, sender: sender, isNew: mode == ComposeMode.New);
        }
        catch (MailException error) when (error.Code == "replyTargetChanged" && request != null)
        {
            if (closing || !MailShown || store != mail || !request.Current(Conversation, composer?.Session)) return;
            ReplyTargetChanged();
            // The local store can be ahead of the page. Leave a newer navigation
            // alone and never retry the reply against the replacement message.
            if (composer == null && pages.IsIdle && target?.StillSelected(SelectedSource()) == true) await Load(reread: true);
        }
        finally
        {
            request?.Finish();
            // Back may already have allowed a second request to take over.
            if (pendingReply == request)
            {
                pendingReply = null;
                preparing = false;
            }
        }
    }

    private Task<string?> ChooseSender(string[] addresses) =>
        Pick("Send from", addresses, a => a, "Continue");

    private async Task<SavedReply> AskSavedReply() => await Show(new()
    {
        Title = "Continue saved reply?", Content = Theme.Text("The saved reply has different recipients. Check To, Cc and Bcc before sending."),
        PrimaryButtonText = "Continue draft", SecondaryButtonText = "New reply", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
    }) switch
    {
        ContentDialogResult.Primary => SavedReply.Continue,
        ContentDialogResult.Secondary => SavedReply.New,
        _ => SavedReply.Cancel
    };

    private Task<ContentDialogResult> AskAnotherReply(ReplyWarning warning) => Show(new()
    {
        Title = "Start another reply?", Content = Theme.Text(warning.Text), PrimaryButtonText = warning.Outbox ? "Open Outbox" : "Open Drafts",
        SecondaryButtonText = "New reply", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
    });

    // Opened by a row (source), the editor leaves the focus to it. Otherwise writing starts at once.
    // Only a draft that was just composed is not stored yet. A chosen address (sender) has to be the one the draft sends from.
    private async Task Edit(Draft draft, Entry? origin = null, CancellationTokenSource? source = null, Func<bool>? here = null, bool stored = true,
        string? sender = null, Editing? copying = null, Func<Task<bool>>? confirm = null, bool isNew = false)
    {
        var store = mail;
        var session = await DraftSession.Open(mail, draft, stored, sender, isNew);
        if (confirm != null && !await confirm()) return;
        // The store can also change while the open draft is being saved. A draft must not open over a store that is gone.
        bool Current() => !closing && store == mail && (source == null || threads.Active(source)) && here?.Invoke() != false;
        if (!Current() || !await Leave(Current, copying) || store != mail) return;
        var account = Owner(draft.AccountId);

        // Use the form padding for the reply border to preserve text width in narrow windows.
        bool card = draft.ThreadId != null;
        double gutter = card ? CardGutter : 0;
        var form = new Grid { ColumnSpacing = 12, Padding = new(16 - gutter, 4, 16 - gutter, card ? 4 : 16) };
        form.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        form.ColumnDefinitions.Add(new());
        form.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        for (int i = 0; i < 11; i++) form.RowDefinitions.Add(new() { Height = i == 6 ? new(1, GridUnitType.Star) : GridLength.Auto });
        // Fields stay flat under the pointer and while typing. The line below a field shows the focus.
        var clear = new SolidColorBrush(Colors.Transparent);
        form.Resources["TextControlBackgroundPointerOver"] = clear;
        form.Resources["TextControlBackgroundFocused"] = clear;
        form.Resources["TextControlBorderThemeThicknessFocused"] = new Thickness(0, 0, 0, 2);

        TextBlock Caption(string text, int row)
        {
            var label = Theme.Text(text, Theme.Secondary);
            label.VerticalAlignment = VerticalAlignment.Center;
            Place(form, label, row);
            return label;
        }
        TextBox Field(string name, int row, Func<Draft, string> get, Func<Draft, string, Draft> set, bool lines = false)
        {
            var box = new TextBox
            {
                Style = Theme.Get<Style>("FieldStyle"), AcceptsReturn = lines, TextWrapping = lines ? TextWrapping.Wrap : TextWrapping.NoWrap
            };
            AutomationProperties.SetName(box, name);
            session.Bind(() => box.Text, value => box.Text = value, get, set, lines);
            box.TextChanged += (_, _) => session.Capture();
            Place(form, box, row, lines ? 0 : 1, lines ? 3 : 2);
            return box;
        }
        var trouble = new StackPanel { Spacing = 4, Margin = new(0, 4, 0, 8), Visibility = Visibility.Collapsed };
        var senderNote = DialogNote();
        Place(form, Column(0, senderNote, trouble), 0, 0, 3);
        Caption("From", 1);
        var address = Theme.Text(session.FromLine(account));
        address.TextWrapping = TextWrapping.Wrap;
        var from = Line(address);
        if (SenderName(session, account) is { Length: > 0 } known)
        {
            var name = Theme.Text(known);
            (name.FontWeight, name.TextWrapping) = (card ? FontWeights.Normal : FontWeights.SemiBold, TextWrapping.Wrap);
            from.Children.Insert(0, name);
        }
        if (accounts.Length > 1 && labels.TryGetValue(account.Id, out var label) &&
            !string.IsNullOrWhiteSpace(label) && !label.Equals(account.Email, StringComparison.OrdinalIgnoreCase))
        {
            var mailbox = Theme.Text(label);
            mailbox.FontWeight = FontWeights.SemiBold;
            mailbox.VerticalAlignment = VerticalAlignment.Center;
            AutomationProperties.SetName(mailbox, "Mailbox " + label);
            from.Children.Add(mailbox);
        }
        from.Margin = new(0, 5, 0, 5);
        from.VerticalAlignment = VerticalAlignment.Center;
        Place(form, from, 1, 1, 2);

        Caption("To", 2);
        var to = Field("To", 2, d => d.To, (d, v) => d with { To = v });
        var copies = new Button { Content = "Cc, Bcc", Style = Theme.Get<Style>(Theme.Subtle) };
        Name(copies, "Add Cc and Bcc", "Ctrl+Shift+C");
        ToolTipService.SetToolTip(copies, "Add Cc (Ctrl+Shift+C) or Bcc (Ctrl+Shift+B)");
        AutomationProperties.SetHelpText(copies, "Moves to Cc. Ctrl+Shift+B moves to Bcc.");
        var recipient = new Grid { ColumnSpacing = 6 };
        recipient.ColumnDefinitions.Add(new());
        recipient.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        form.Children.Remove(to);
        Place(recipient, to, 0);
        Place(recipient, copies, 0, 1);
        Place(form, recipient, 2, 1, 2);
        TextBlock ccName = Caption("Cc", 3), bccName = Caption("Bcc", 4);
        var cc = Field("Cc", 3, d => d.Cc, (d, v) => d with { Cc = v });
        var bcc = Field("Bcc", 4, d => d.Bcc, (d, v) => d with { Bcc = v });
        AutomationProperties.SetAcceleratorKey(cc, "Ctrl+Shift+C");
        AutomationProperties.SetAcceleratorKey(bcc, "Ctrl+Shift+B");
        Caption("Subject", 5);
        var subject = Field("Subject", 5, d => d.Subject, (d, v) => d with { Subject = v });
        subject.FontSize = 16;
        subject.FontWeight = FontWeights.SemiBold;
        var original = Action("Show original", ToggleOriginal, quiet: true);
        Name(original, "Show original", "Ctrl+Shift+O");
        original.Content = Theme.Icon("");
        var conversation = Action("Conversation", ShowConversation, quiet: true);
        Name(conversation, "Show conversation", "Ctrl+Shift+H");
        var conversationText = new TextBlock { TextTrimming = TextTrimming.CharacterEllipsis, FontSize = 13 };
        var threadIcon = Theme.Icon("\uE8F2");
        threadIcon.FontSize = 14;
        var conversationFace = new Grid { ColumnSpacing = 7 };
        conversationFace.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        conversationFace.ColumnDefinitions.Add(new());
        Place(conversationFace, threadIcon, 0);
        Place(conversationFace, conversationText, 0, 1);
        conversation.Content = conversationFace;
        var sourceFile = new Border { HorizontalAlignment = HorizontalAlignment.Right };
        bool showingHistory = false;
        var close = IconButton("\uE8BB", session.CloseLabel, "Esc");
        AutomationProperties.SetAutomationId(close, "CloseComposer");
        var closeFace = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var closeText = Theme.Text("");
        var closeKey = Theme.Text("Esc", Theme.Secondary);
        closeText.VerticalAlignment = closeKey.VerticalAlignment = VerticalAlignment.Center;
        closeFace.Children.Add(Theme.Icon("\uE8BB"));
        closeFace.Children.Add(closeText);
        closeFace.Children.Add(closeKey);
        close.Content = closeFace;
        close.Width = double.NaN;
        close.MinWidth = 40;
        close.Padding = new(8, 0, 8, 0);
        close.Click += async (_, _) => await Run(showingHistory ? ShowConversation : SaveAndClose);
        void RefreshClose()
        {
            var label = session.CloseLabel;
            if (closeText.Text == label) return;
            closeText.Text = label;
            Name(close, label, "Esc");
        }
        ReplySource? sourceInfo = null;
        void NameConversation(ReplySource? source)
        {
            sourceInfo = source;
            var label = showingHistory ? "Back to draft" : source?.ConversationLabel ?? "Show conversation";
            if (conversationText.Text == label) return;
            conversationText.Text = label;
            var help = showingHistory ? "Return to the reply." : source?.ConversationHelp ?? "Opens the conversation, newest first.";
            Name(conversation, label, showingHistory ? "Esc" : "Ctrl+Shift+H");
            AutomationProperties.SetHelpText(conversation, help);
            ToolTipService.SetToolTip(conversation, Hint(help, showingHistory ? "Esc" : "Ctrl+Shift+H"));
        }
        void ShowHistory(bool show)
        {
            showingHistory = show;
            close.Visibility = Shown(!show);
            sourceFile.Visibility = Shown(!show && reading.Visibility == Visibility.Visible);
            threadIcon.Glyph = show ? "\uE72B" : "\uE8F2";
            original.Visibility = Shown(!show);
            NameConversation(sourceInfo);
        }
        NameConversation(null);
        // The conversation and its file belong to the message being answered.
        // Keep them above the original, outside the editable envelope.
        var sources = new Grid
        {
            ColumnSpacing = 4, Padding = new(8, 2, 8, 0), MinHeight = 34,
            Visibility = Shown(card)
        };
        sources.ColumnDefinitions.Add(new());
        sources.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        sources.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(sources, conversation, 0);
        Place(sources, sourceFile, 0, 1);
        Place(sources, original, 0, 2);
        sources.SizeChanged += (_, e) =>
        {
            sourceFile.MaxWidth = e.NewSize.Width * 0.4;
            FitOriginal();
        };
        // Always as tall as the free space, also while the text is limited to less.
        var space = new Border();
        Place(form, space, 6, 0, 3);
        var body = Field("Message", 6, d => d.Body, (d, v) => d with { Body = v }, lines: true);
        (body.MinHeight, body.BorderThickness) = (160, new(0));
        body.FontSize = 16;
        body.Padding = new(0, 12, 0, 4);
        if (draft.ThreadId != null) ReplyCue(form, body, session, account.Signature);
        foreach (var box in new[] { to, cc, bcc }) box.IsSpellCheckEnabled = false;
        foreach (var button in new[] { original, conversation, copies })
        {
            button.HorizontalAlignment = HorizontalAlignment.Right;
            button.Padding = new(8, 4, 8, 4);
            button.FontSize = 13;
        }
        conversation.HorizontalAlignment = HorizontalAlignment.Left;
        var sendKeys = new TextBlock { Text = "Ctrl+Enter", FontSize = 12, VerticalAlignment = VerticalAlignment.Center };
        void NameOriginal(bool visible)
        {
            sourceFile.Visibility = Shown(visible && !showingHistory);
            var name = visible ? "Hide original" : "Show original";
            if (AutomationProperties.GetName(original) == name) return;
            Name(original, name, visible ? "" : "Ctrl+Shift+O");
            original.Content = Theme.Icon(visible ? "" : "");
        }

        // Keep the sending and receiving addresses aligned even in a wide
        // reply. Nothing moves between rows when a recipient is edited.
        if (draft.ThreadId != null)
        {
            to.BorderThickness = subject.BorderThickness = new(0, 0, 0, 1);
            to.FontWeight = FontWeights.SemiBold;
            subject.FontSize = 14;
            subject.FontWeight = FontWeights.Normal;
            // The edge of the card shows this focus instead of a line across it.
            body.Resources["TextControlBorderThemeThicknessFocused"] = new Thickness(0);
        }
        void Copies(bool show)
        {
            foreach (var item in new FrameworkElement[] { ccName, cc, bccName, bcc }) item.Visibility = Shown(show);
            copies.Visibility = Shown(!show);
        }
        void AddCopies(bool blind)
        {
            // The parent disables the fields while the draft is being sent or discarded.
            if (!cc.IsEnabled) return;
            Copies(true);
            Enter(blind ? bcc : cc);
        }
        copies.Click += (_, _) => AddCopies(false);
        Copies(draft.Cc.Length + draft.Bcc.Length > 0);
        form.SizeChanged += (_, e) =>
        {
            double width = (e.NewSize.Width + 2 * gutter) / display.TextScaleFactor;
            closeKey.Visibility = Shown(width >= 720);
            closeText.Visibility = Shown(width >= 480);
            bool small = width < 500;
            if (small != (copies.Content is FontIcon)) copies.Content = small ? Theme.Icon("") : "Cc, Bcc";
        };

        var files = Column(4);
        var timing = Theme.Text("", Theme.Secondary);
        Place(form, files, 7, 0, 3);
        Place(form, timing, 8, 0, 3);
        var (choices, showChoices) = DraftChoices(session.Tracking);
        Place(form, choices, 9, 0, 3);
        // The gap belongs to each row, so one that is hidden takes no room from the text.
        foreach (var item in form.Children.OfType<FrameworkElement>())
            if (Grid.GetRow(item) is > 1 and not 6)
                item.Margin = new(item.Margin.Left, item.Margin.Top + 4, item.Margin.Right, item.Margin.Bottom);
        AppBarButton untimed = null!, schedule = null!;
        bool scheduleLabelled = false;
        void ShowDetails()
        {
            ShowFiles(session, files);
            ShowTimes();
        }
        void ShowTimes()
        {
            var now = session.Current;
            untimed.Visibility = Shown(now.SendAt != null && now.RemindAt != null);
            // With room the button shows the send time itself. Its spoken name has the time at any width.
            var time = now.SendAt is long at ? When(at) : null;
            var action = time == null ? "Schedule sending…" : "Change send time…";
            schedule.Label = scheduleLabelled && time != null ? time : action;
            (schedule.LabelPosition, schedule.Width) = scheduleLabelled
                ? (CommandBarLabelPosition.Default, double.NaN) : (CommandBarLabelPosition.Collapsed, 44);
            AutomationProperties.SetName(schedule, time == null ? action : $"Change send time, {time}");
            ToolTipService.SetToolTip(schedule, time == null ? "Choose when to send this message" : $"Change send time ({time})");
            SetNote(timing, string.Join(' ', new[]
            {
                time == null ? null : scheduleLabelled ? "Not scheduled." : $"Schedule for {time}.",
                now.RemindAt is long due ? $"Reminds you {When(due)} if nobody replies." : null,
                now.SendAt != null || now.RemindAt != null ? "Spoke must be open and online." : null
            }.OfType<string>()));
        }

        var state = Theme.Text(SavedState(session), Theme.Secondary);
        state.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLiveSetting(state, AutomationLiveSetting.Polite);
        var autosave = new DispatcherTimer();
        async Task Keep()
        {
            autosave.Stop();
            try
            {
                await session.Flush();
                if (!session.Dirty) state.Text = SavedState(session);
            }
            catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
            {
                if (session.RecoveryChanged)
                {
                    state.Text = "Not saved";
                    if (composer?.Session == session) OfferSeparateCopy(session);
                    return;
                }
                state.Text = "Not saved. Trying again…";
                autosave.Interval = TimeSpan.FromSeconds(5);
                // Not for an editor that closed meanwhile, such as one whose mailbox was removed.
                if (composer?.Autosave == autosave && !session.DiscardPending && !session.SendUncertain) autosave.Start();
            }
        }
        autosave.Tick += async (_, _) => await Run(Keep);
        session.Changed += () =>
        {
            autosave.Stop();
            if (session.RecoveryChanged) { state.Text = "Not saved"; return; }
            state.Text = "Saving…";
            // Every save carries the attachments, so large drafts are saved less often.
            autosave.Interval = TimeSpan.FromMilliseconds(Attachments.Size(session.Current) > 1_000_000 ? 3000 : 350);
            autosave.Start();
        };
        var bar = Toolbar();
        if (card)
        {
            bar.Margin = new(0, 0, 0, 2);
            // With room to spare the text stands further in, and the toolbar moves along with it.
            form.SizeChanged += (_, e) =>
            {
                double inner = (e.NewSize.Width + 2 * gutter) / display.TextScaleFactor >= PageWidth ? 20 : 16 - gutter;
                if (form.Padding.Left == inner) return;
                form.Padding = new(inner, 4, inner, 4);
                bar.Margin = new(inner - 12, 0, inner - 12, 2);
            };
        }
        // Let longer failure messages wrap beside the close button.
        var status = new Grid { ColumnSpacing = 8 };
        status.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        status.ColumnDefinitions.Add(new());
        Place(status, close, 0);
        Place(status, state, 0, 1);
        bar.Content = status;
        untimed = Command("Clear both times", "\uE894", "", Do(() =>
        {
            session.Edit(d => d with { SendAt = null, RemindAt = null });
            ShowDetails();
        }));
        var attach = Command("Attach files", "\uE723", "", Attach);
        schedule = Command("Schedule sending…", "\uE787", "", ScheduleSending);
        Fill(bar, [attach, schedule],
        [
            Command("Remind me if nobody replies…", "\uEA8F", "", ScheduleReminder), untimed,
            Command("Delivery options", "\uE9D5", "", Do(showChoices)),
            Command("Insert a snippet…", "\uE70B", "Ctrl+Shift+K", InsertSnippet), Command("Suggest text…", "\uE8D2", "", Suggest),
            Command("Discard draft", "\uE74D", "", Discard)
        ]);
        if (WindowsWriter.Packaged) bar.SecondaryCommands.Add(Command("Write on this PC…", "\uE70F", "Ctrl+Shift+L", WriteOnDevice));
        bar.SecondaryCommands.Add(Command(AskModelLabel(account) + "…", "\uE8BD", "Ctrl+Shift+M", AskModel));
        if (Mail.ChatGptClient.Writes(account)) bar.SecondaryCommands.Add(Command("Ask ChatGPT…", "\uE8BD", "", AskChatGpt));
        var handoff = Command("Hand off reply…", "\uE756", "", HandOff);
        if (Mail.DraftHandoff.Offered(account, draft)) bar.SecondaryCommands.Add(handoff);
        session.Copied += () =>
        {
            if (composer?.Session != session) return;
            ClearSourceCounts(composer);
            ShowDetails();
            state.Text = session.Dirty ? "Saving…" : SavedState(session);
            bool detached = draft.ThreadId != null && session.Current.ThreadId == null;
            if (detached)
            {
                body.PlaceholderText = "";
                sources.Visibility = Visibility.Collapsed;
                bar.SecondaryCommands.Remove(handoff);
                ArrangeComposer();
            }
            Notify(detached ? "Saved as a new message. Check Sent before sending."
                : "Draft changed elsewhere. You’re editing a separate copy.", InfoBarSeverity.Warning);
        };
        var sendText = new TextBlock { Text = session.SendLabel(), VerticalAlignment = VerticalAlignment.Center };
        var send = Action(sendText.Text, Send);
        send.Style = Theme.Get<Style>("AccentButtonStyle");
        send.Resources = (ResourceDictionary)XamlReader.Load(SendXaml);
        send.Padding = new(12, 2, 12, 2);
        Name(send, sendText.Text, "Ctrl+Enter");
        var face = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var sendIcon = Theme.Icon("\uE724");
        foreach (var part in new FrameworkElement[] { sendIcon, sendText, sendKeys }) face.Children.Add(part);
        send.Content = face;
        // Only a reply has a conversation to file, and only a new message to several people can go out as separate ones.
        // The arrow joins Send, so every way to send is in one place.
        var sendDone = Choice(session.SendLabel(true), () =>
        {
            // The flyout is outside the editor. Return focus before checking for a direct reply.
            if (composer?.Session != session) return Task.CompletedTask;
            body.Focus(FocusState.Programmatic);
            return SendAndDone();
        }, "Ctrl+Shift+Enter");
        var sendMenu = new MenuFlyout { Placement = FlyoutPlacementMode.TopEdgeAlignedRight };
        sendMenu.Items.Add(sendDone);
        var sendSeparately = Choice(session.SendSeparatelyLabel + "…", () =>
        {
            if (composer?.Session != session) return Task.CompletedTask;
            body.Focus(FocusState.Programmatic);
            return SendSeparately();
        });
        sendMenu.Items.Add(sendSeparately);
        var arrow = Theme.Icon("\uE70D");
        arrow.FontSize = 10;
        var sendMore = new Button
        {
            Content = arrow, Flyout = sendMenu, Style = Theme.Get<Style>("AccentButtonStyle"),
            Resources = (ResourceDictionary)XamlReader.Load(SendXaml), Width = 28, MinHeight = 0, Padding = new(0), CornerRadius = new(0, 4, 4, 0)
        };
        send.SizeChanged += (_, e) => sendMore.Height = e.NewSize.Height;
        var sendSlot = new AppBarElementContainer
        {
            Content = send, IsTabStop = false, Margin = new(4, 0, 4, 0), VerticalAlignment = VerticalAlignment.Center
        };
        var sendMoreSlot = new AppBarElementContainer
        {
            Content = sendMore, IsTabStop = false, Margin = new(1, 0, 4, 0), VerticalAlignment = VerticalAlignment.Center
        };
        void NameSendOptions()
        {
            sendDone.Text = session.SendLabel(true);
            sendSeparately.Text = session.SendSeparatelyLabel + "…";
            var help = sendDone.Text + " moves the conversation to Done after the reply is sent.";
            var separateHelp = session.SendSeparatelyLabel + " gives each person their own message, with only their address in To.";
            var menuHelp = session.OffersSeparateSend ? separateHelp : help;
            Name(sendMore, "More send options", "");
            ToolTipService.SetToolTip(sendMore, menuHelp);
            AutomationProperties.SetHelpText(sendMore, menuHelp);
            AutomationProperties.SetHelpText(sendDone, help);
            AutomationProperties.SetHelpText(sendSeparately, separateHelp);
        }
        NameSendOptions();
        // An untouched reply has nothing to send. Keep the reason on the message box too, because a disabled button takes no focus.
        bool? wasEmpty = null;
        (bool Joined, bool Separate)? offered = null;
        void AllowSend()
        {
            RefreshClose();
            if (sendText.Text != session.SendLabel())
            {
                sendText.Text = session.SendLabel();
                Name(send, sendText.Text, "Ctrl+Enter");
                NameSendOptions();
            }
            bool empty = session.Current.IsEmptyReply(account.Signature), joined = session.CanSendAndDone, separate = session.OffersSeparateSend;
            sendDone.IsEnabled = !empty && joined;
            sendMore.IsEnabled = !empty && (joined || separate);
            if (offered != (joined, separate))
            {
                offered = (joined, separate);
                bool more = joined || separate;
                sendDone.Visibility = Shown(joined);
                sendSeparately.Visibility = Shown(separate);
                sendMoreSlot.Visibility = Shown(more);
                send.CornerRadius = more ? new(4, 0, 0, 4) : new(4);
                sendSlot.Margin = new(4, 0, more ? 0 : 4, 0);
                NameSendOptions();
            }
            if (!empty && state.Text == NothingToSend) state.Text = session.Dirty ? "Saving…" : SavedState(session);
            // During recovery the parent disables all controls, including Send.
            if (wasEmpty == empty) return;
            wasEmpty = empty;
            send.IsEnabled = !empty;
            foreach (var item in new Control[] { send, body }) AutomationProperties.SetHelpText(item, empty ? NothingToSend : "");
        }
        AllowSend();
        session.Changed += AllowSend;
        session.Copied += AllowSend;
        // An accepted suggestion is stored first and then shown, without counting as an edit.
        body.TextChanged += (_, _) => AllowSend();
        bar.PrimaryCommands.Add(sendSlot);
        bar.PrimaryCommands.Add(sendMoreSlot);
        ShowDetails();
        // Schedule and Send stay in the bar at every width. Labels go first, then the saved state gets a line of its own,
        // and in the narrowest window Attach joins the menu.
        form.SizeChanged += (_, e) =>
        {
            double width = (e.NewSize.Width + 2 * gutter) / display.TextScaleFactor;
            sendKeys.Visibility = Shown(width >= 720);
            sendIcon.Visibility = Shown(width >= 480);
            bool showTime = width >= 620;
            if (scheduleLabelled != showTime)
            {
                scheduleLabelled = showTime;
                ShowTimes();
            }
            bool below = width < 480;
            if (below != form.Children.Contains(state))
            {
                (below ? status : form).Children.Remove(state);
                if (below) Place(form, state, 10, 0, 3);
                else Place(status, state, 0, 1);
                state.Margin = new(0, below ? 4 : 0, 0, 0);
                status.ColumnSpacing = below ? 0 : 8;
            }
            bool tight = width < 360;
            if (tight == bar.PrimaryCommands.Contains(attach))
            {
                bool focused = HasFocus(attach);
                if (tight) bar.PrimaryCommands.Remove(attach);
                else bar.SecondaryCommands.Remove(attach);
                attach.Width = tight ? double.NaN : 44;
                if (tight) bar.SecondaryCommands.Insert(0, attach);
                else bar.PrimaryCommands.Insert(0, attach);
                if (focused) body.Focus(FocusState.Programmatic);
            }
        };

        // The message box takes the free height and scrolls itself. The pane scrolls only when the window is too small for the form.
        var layout = new Grid();
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new());
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        InfoBar progress = DialogNote(), fileProgress = DialogNote();
        var notes = Column(0, progress, fileProgress);
        if (card)
        {
            // Padding counts toward the height that FitOriginal measures. A margin around the layout would not.
            layout.Padding = new(gutter, 4, gutter, 8);
            notes.Margin = new(8, 6, 8, 0);
            var surface = (Grid)XamlReader.Load(ReplyCardXaml);
            // A prepared reply adds a row and goes first among the children, so the card spans any rows and stays behind.
            Grid.SetRowSpan(surface, 10);
            Canvas.SetZIndex(surface, -1);
            layout.Children.Add(surface);
            var ring = surface.Children[1];
            body.GotFocus += (_, _) => ring.Opacity = 1;
            body.LostFocus += (_, _) => ring.Opacity = 0;
        }
        Place(layout, notes, 0);
        Place(layout, form, 1);
        Place(layout, bar, 2);
        var pane = new ScrollViewer { Content = layout };
        pane.SizeChanged += (_, e) =>
        {
            layout.MinHeight = e.NewSize.Height;
            FitOriginal();
        };
        // Recipients, files, notices and larger text all take room from the text and the original.
        layout.SizeChanged += (_, _) => FitOriginal();
        space.SizeChanged += (_, _) => FitOriginal();
        AutomationProperties.SetName(pane, "Message editor");
        var editing = composer = new(session, account, origin, pane, layout, body, trouble, autosave, ShowDetails, progress, showChoices, senderNote,
            space, subject, NameOriginal, NameConversation, ShowHistory, RefreshClose, state, fileProgress, sources, sourceFile, AddCopies);
        foreach (var field in new[] { to, cc, bcc, subject, body })
            field.GotFocus += (_, _) => editing.LastField = field;
        if (card) readerPane.Children.Insert(readerPane.Children.IndexOf(reading), sources);
        // Follow the original in both visual and keyboard order. The editor gets focus on open.
        Grid.SetRow(pane, 2);
        readerPane.Children.Insert(readerPane.Children.IndexOf(edge), pane);
        // Writing doesn't wait for this. The row reports a failure, and sending asks again.
        _ = Run(async () => { try { await session.Tracking.Load(); } catch (MailException) { } });
        _ = Run(() => OfferPrepared(editing));
        if (source == null)
        {
            ShowDetail(true);
            Enter(draft.To.Length == 0 ? to : body);
        }
        else Arrange();
        await ShowTrouble(editing);
    }

    // Empty for a new draft that was never written to the store. After a failed discard, the stored version may be another one.
    private static string SavedState(DraftSession session) => session.SavedInStore ? "Draft saved"
        : session.Stored && !session.Dirty ? "Save not confirmed" : "";

    // Disabled Send has an outline. High Contrast uses the system colors for both states.
    private const string SendXaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <SolidColorBrush x:Key="AccentButtonBackground" Color="#202125" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPointerOver" Color="#36373C" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPressed" Color="#45474E" />
              <SolidColorBrush x:Key="AccentButtonBackgroundDisabled" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonForeground" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundPointerOver" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundPressed" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundDisabled" Color="#9E000000" />
              <SolidColorBrush x:Key="AccentButtonBorderBrush" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPointerOver" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPressed" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushDisabled" Color="#37000000" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <SolidColorBrush x:Key="AccentButtonBackground" Color="#F4F4F5" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPointerOver" Color="#E1E2E5" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPressed" Color="#D0D1D5" />
              <SolidColorBrush x:Key="AccentButtonBackgroundDisabled" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonForeground" Color="#202125" />
              <SolidColorBrush x:Key="AccentButtonForegroundPointerOver" Color="#202125" />
              <SolidColorBrush x:Key="AccentButtonForegroundPressed" Color="#202125" />
              <SolidColorBrush x:Key="AccentButtonForegroundDisabled" Color="#C5FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonBorderBrush" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPointerOver" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPressed" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushDisabled" Color="#37FFFFFF" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="AccentButtonBackgroundDisabled" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="AccentButtonForegroundDisabled" Color="{ThemeResource SystemColorGrayTextColor}" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushDisabled" Color="{ThemeResource SystemColorGrayTextColor}" />
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>
        """;

    // The space between the card of a reply and the sides of the editor.
    private const double CardGutter = 4;

    // The surface of a reply, in the colors of Theme.Raised, and over it a stronger edge while the message has the focus.
    // The brushes belong to the parent, because an element can't look up its own resources while it is being read.
    private const string ReplyCardXaml = """
        <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
              xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" IsHitTestVisible="False">
          <Grid.Resources>
            <ResourceDictionary>
              <ResourceDictionary.ThemeDictionaries>
                <ResourceDictionary x:Key="Light">
                  <Thickness x:Key="ReplyFocusThickness">1</Thickness>
                  <SolidColorBrush x:Key="ReplyBrush" Color="#FFFFFF" />
                  <SolidColorBrush x:Key="ReplyEdgeBrush" Color="#20202125" />
                  <SolidColorBrush x:Key="ReplyFocusBrush" Color="#99686B74" />
                </ResourceDictionary>
                <ResourceDictionary x:Key="Dark">
                  <Thickness x:Key="ReplyFocusThickness">1</Thickness>
                  <SolidColorBrush x:Key="ReplyBrush" Color="#292A2E" />
                  <SolidColorBrush x:Key="ReplyEdgeBrush" Color="#20F4F4F5" />
                  <SolidColorBrush x:Key="ReplyFocusBrush" Color="#99A4A6AF" />
                </ResourceDictionary>
                <ResourceDictionary x:Key="HighContrast">
                  <Thickness x:Key="ReplyFocusThickness">2</Thickness>
                  <SolidColorBrush x:Key="ReplyBrush" Color="{ThemeResource SystemColorWindowColor}" />
                  <SolidColorBrush x:Key="ReplyEdgeBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
                  <SolidColorBrush x:Key="ReplyFocusBrush" Color="{ThemeResource SystemColorHighlightColor}" />
                </ResourceDictionary>
              </ResourceDictionary.ThemeDictionaries>
            </ResourceDictionary>
          </Grid.Resources>
          <Border CornerRadius="10" BorderThickness="1" Background="{ThemeResource ReplyBrush}" BorderBrush="{ThemeResource ReplyEdgeBrush}" />
          <Border CornerRadius="10" BorderThickness="{ThemeResource ReplyFocusThickness}" BorderBrush="{ThemeResource ReplyFocusBrush}" Opacity="0" />
        </Grid>
        """;

    // The message text in each state of its box. Written and Untouched are the WinUI primary and secondary text colors.
    // High Contrast has a single text color, so nothing is muted there.
    private const string MessageInkXaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <Color x:Key="Written">#E4000000</Color>
              <Color x:Key="Untouched">#9E000000</Color>
              <SolidColorBrush x:Key="TextControlForeground" Color="#E4000000" />
              <SolidColorBrush x:Key="TextControlForegroundPointerOver" Color="#E4000000" />
              <SolidColorBrush x:Key="TextControlForegroundFocused" Color="#E4000000" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Color x:Key="Written">#FFFFFFFF</Color>
              <Color x:Key="Untouched">#C5FFFFFF</Color>
              <SolidColorBrush x:Key="TextControlForeground" Color="#FFFFFFFF" />
              <SolidColorBrush x:Key="TextControlForegroundPointerOver" Color="#FFFFFFFF" />
              <SolidColorBrush x:Key="TextControlForegroundFocused" Color="#FFFFFFFF" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="TextControlForeground" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="TextControlForegroundPointerOver" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="TextControlForegroundFocused" Color="{ThemeResource SystemColorWindowTextColor}" />
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>
        """;

    private static void ReplyCue(Grid form, TextBox body, DraftSession session, string signature)
    {
        body.PlaceholderText = "Write a reply";
        // A signature occupies the same text box, so the box never shows its own placeholder. Only the exact initial body has
        // two lines reserved above it. Keep the hint out of the text, selection and accessibility tree.
        if (signature.Length == 0) return;
        var initial = "\n\n-- \n" + signature.ReplaceLineEndings("\n");
        if (session.Current.Body.ReplaceLineEndings("\n") != initial) return;

        // Bind has already put the signature in the control. Compare the text
        // as WinUI represents it, without renormalizing a long reply on scroll.
        var original = body.Text;
        body.Select(0, 0);
        var cue = Theme.Text(body.PlaceholderText, Theme.Secondary);
        cue.FontSize = body.FontSize;
        cue.IsHitTestVisible = false;
        cue.VerticalAlignment = VerticalAlignment.Top;
        // Starts just after the caret, which stays visible in front of it.
        cue.Margin = new(2, body.Padding.Top, 20, 0);
        cue.TextWrapping = TextWrapping.NoWrap;
        cue.Visibility = Visibility.Collapsed;
        AutomationProperties.SetAccessibilityView(cue, AccessibilityView.Raw);
        Place(form, cue, 6, 0, 3);

        // The signature is as quiet as the hint until something is written. From then on it is part of the message. Only the color
        // changes, so the text stays editable. The brushes change in place because a visual state keeps the one it started with.
        var ink = (ResourceDictionary)XamlReader.Load(MessageInkXaml);
        body.Resources.MergedDictionaries.Add(ink);
        bool muted = false;
        void Mute(bool mute)
        {
            if (muted == mute) return;
            muted = mute;
            foreach (var theme in new[] { "Light", "Dark" })
            {
                var colors = (ResourceDictionary)ink.ThemeDictionaries[theme];
                foreach (var state in new[] { "", "PointerOver", "Focused" })
                    ((SolidColorBrush)colors["TextControlForeground" + state]).Color = (Windows.UI.Color)colors[mute ? "Untouched" : "Written"];
            }
        }

        // Like a placeholder, it depends only on what is there now. Focus, a click, spelling marks and a selection
        // that comes and goes raise the same events as an edit, and must not remove it for good.
        ScrollViewer? scroll = null;
        bool composing = false, scrolled = false, pristine = true;
        void Update()
        {
            bool untouched = pristine && !composing && body.PlaceholderText.Length > 0;
            Mute(untouched);
            cue.Visibility = Shown(untouched && scroll != null && !scrolled && body.SelectionStart == 0 && body.SelectionLength == 0);
        }
        Update();
        // The template, and with it the scroller, exists once the box has a size.
        body.SizeChanged += (_, _) =>
        {
            if (scroll == null && ListScroller(body) is ScrollViewer found)
            {
                scroll = found;
                scrolled = found.VerticalOffset > 0;
                // A scroll can bring the signature up under the first line even without an edit.
                found.ViewChanging += (_, e) => { scrolled = e.NextView.VerticalOffset > 0; Update(); };
                found.ViewChanged += (_, _) => { scrolled = found.VerticalOffset > 0; Update(); };
            }
            Update();
        };
        body.TextChanging += (_, _) => { pristine = body.Text == original; Update(); };
        body.SelectionChanged += (_, _) => Update();
        body.TextCompositionStarted += (_, _) => { composing = true; Update(); };
        body.TextCompositionEnded += (_, _) => { composing = false; Update(); };
        // A reply that becomes a new message loses the hint.
        body.RegisterPropertyChangedCallback(TextBox.PlaceholderTextProperty, (_, _) => Update());
    }

    // The name that goes out with the message. Only the mailbox's own address has one. Any other address is sent without a name,
    // so none may show here either.
    private static string SenderName(DraftSession session, Account account) =>
        session.Sender.Equals(account.Email, StringComparison.OrdinalIgnoreCase) && account.Name.Trim() is var name &&
        !name.Equals(account.Email, StringComparison.OrdinalIgnoreCase) ? name : "";

    // What the provider did with this draft, and what can be done about it. Writing, sending and discarding go on as usual.
    // This also runs while the draft stays open, so newer mail shows up beside the message being answered.
    private async Task ShowTrouble(Editing open)
    {
        _ = Run(() => ShowAnswered(open));
        if (!open.Session.Stored) return;
        var id = open.Session.Current.Id;
        // A settings error must not hide a missing or already sent draft.
        _ = Run(() => ShowSender(open));
        var issues = await mail.DeliveryIssues(open.Account.Id);
        if (composer != open || id != open.Session.Current.Id) return;
        string text;
        Button[] actions = [];
        switch (issues.Draft(id))
        {
            case "missing":
                text = "The provider’s draft is missing. This copy is saved on this device. The other one may have been sent or deleted somewhere else.";
                actions = [Action("Upload again", () => Upload(open)), Action("Check Sent", () => CheckSent(open, id))];
                break;
            case "rejected":
                text = "The provider didn’t accept this draft. It’s saved on this device, and another edit may fix it.";
                break;
            case "conflict":
                text = "This draft was also changed somewhere else. Keep both versions, or discard this one.";
                actions = [Action("Keep both", () => KeepBoth(open))];
                break;
            default:
                text = AlreadySent(issues, id);
                break;
        }
        // Rewriting the same words would make a screen reader repeat them.
        if (open.Trouble.Children is [TextBlock before, ..] && before.Text == text) return;
        bool inside = HasFocus(open.Trouble);
        open.Trouble.Children.Clear();
        open.Trouble.Visibility = Shown(text.Length > 0);
        if (text.Length > 0)
        {
            var line = Theme.Text(text);
            AutomationProperties.SetLiveSetting(line, AutomationLiveSetting.Polite);
            open.Trouble.Children.Add(line);
        }
        if (actions.Length > 0) open.Trouble.Children.Add(Line(actions));
        if (inside) Enter(open.Body);
    }

    // A draft keeps its address when the mailbox may no longer send from it. Only a click here makes a copy with the primary address.
    private async Task ShowSender(Editing open)
    {
        var id = open.Session.Current.Id;
        bool gone = await open.Session.SenderGone(open.Account);
        // Showing the same words again would make a screen reader repeat them.
        if (composer != open || id != open.Session.Current.Id || gone == open.SenderNote.IsOpen) return;
        bool inside = HasFocus(open.SenderNote);
        Say(open.SenderNote, gone ? $"This mailbox can no longer send from {open.Session.Sender}." : "", InfoBarSeverity.Warning,
            gone ? Action("Copy to " + open.Account.Email, "Keep the original and copy without a schedule, reminder or tracking to " + open.Account.Email, () => CopyFromPrimary(open)) : null);
        if (inside && !gone) Enter(open.Body);
    }

    // Opens the copy for another look. Nothing is sent, and the original stays in Drafts with its address.
    private async Task CopyFromPrimary(Editing open)
    {
        if (finishing || composer != open || RefuseAttaching(open)) return;
        finishing = true;
        open.Pane.IsEnabled = false;
        var store = mail;
        var id = open.Session.Current.Id;
        bool Here() => !closing && store == mail && composer == open && open.Session.Current.Id == id;
        Draft? copy = null;
        try
        {
            copy = await open.Session.CopyFromPrimary(open.Account);
            if (!Here()) return;
            await Edit(copy, open.Origin, here: Here, sender: open.Account.Email, copying: open);
            if (composer?.Session.Current.Id == copy.Id)
                Notify($"This copy sends from {open.Account.Email}. It has no send time, reminder or tracking. The original is still in Drafts.");
            else if (Here()) Notify("The copy is in Drafts.");
        }
        catch (Exception ex) when (copy != null && Here() && ex is not (OperationCanceledException or ObjectDisposedException))
        {
            Notify("The copy is in Drafts, but couldn’t open. " + Explain(ex), InfoBarSeverity.Warning);
        }
        finally
        {
            finishing = false;
            if (composer == open)
            {
                open.Pane.IsEnabled = true;
                if (!closing) open.Body.Focus(FocusState.Programmatic);
            }
        }
    }

    // Sent once, returned to editing, and then found at the provider after all.
    private static string AlreadySent(DeliveryIssues issues, string draftId) =>
        issues.Earlier.FirstOrDefault(s => s.DraftId == draftId) is not EarlierSend sent ? ""
            : $"An earlier version of this message was sent{(sent.SentAt is long at ? " " + When(at) : "")}. Sending it again delivers a second copy.";

    private async Task Upload(Editing open)
    {
        await open.Session.Flush();
        await mail.RetryDraft(open.Account.Id, open.Session.Current.Id);
        pump.Request();
        await Sync();
        if (composer == open) await ShowTrouble(open);
    }

    private async Task KeepBoth(Editing open)
    {
        if (finishing || composer != open || RefuseAttaching(open)) return;
        finishing = true;
        // The kept draft has the same ID, so text typed from here on would be replaced by what was saved.
        open.Pane.IsEnabled = false;
        var store = mail;
        try
        {
            var kept = await open.Session.KeepBoth();
            var saved = open.Session.Current;
            bool Here() => !closing && store == mail && composer == open && open.Session.Current == saved;
            if (kept != null && Here()) await Edit(kept, open.Origin, here: Here, copying: open);
            if (closing || store != mail) return;
            // An editor with newer text stays, and only its warning goes.
            if (composer == open) _ = Run(() => ShowTrouble(open));
            Notify("Both versions are kept as separate drafts.");
        }
        finally
        {
            finishing = false;
            if (composer == open)
            {
                open.Pane.IsEnabled = true;
                if (!closing) open.Body.Focus(FocusState.Programmatic);
            }
        }
    }

    private void ArrangeComposer()
    {
        double scale = display.TextScaleFactor;
        bool open = composer != null;
        if (composer != null)
        {
            composer.Layout.MaxWidth = PageWidth * scale + (composer.Layout.Padding.Left > 0 ? 48 : 32);
            composer.Sources.MaxWidth = PageWidth * scale + 16;
        }
        commands.Visibility = Shown(!open);
        composeRow.Height = open ? new(1, GridUnitType.Star) : new(0);
        // The message above a draft takes only the height it needs. FitOriginal sets the most it may have.
        readingRow.Height = open ? GridLength.Auto : new(1, GridUnitType.Star);
        // Padding would cut off scrolled text, and here every line counts.
        reading.Padding = open ? new(16, 0, 16, 0) : new(16, 12, 16, 32);
        // Text that is cut off by scrolling still ends clear of the draft.
        reading.Margin = new(0, 0, 0, open ? OriginalGap : 0);
        // With two areas to write and read in, the frame shows which one the keys move.
        reading.UseSystemFocusVisuals = open || panes;
        // The card of the reply already marks where it begins.
        edge.Opacity = 0;
        if (open) { FitOriginal(); return; }
        (reading.Visibility, edge.Visibility, reading.MaxHeight) = (Visibility.Visible, Visibility.Collapsed, double.PositiveInfinity);
    }

    // Text is saved while it is typed, so leaving a draft keeps it. False means it could not be saved and stays open.
    private async Task<bool> Leave(Func<bool>? current = null, Editing? copying = null)
    {
        if (composer is not Editing open) return true;
        bool Here() => !closing && composer == open && (!finishing || open == copying) && current?.Invoke() != false;
        if (!Here()) return false;
        if (open.Session.DiscardPending) { RetryDiscard(open); return false; }
        if (RefuseAttaching(open)) return false;
        try
        {
            if (!await open.Session.FlushForClose(Here) || !Here())
            {
                // Files can be chosen while the text is being saved.
                if (Here()) RefuseAttaching(open);
                return false;
            }
        }
        catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
        {
            if (Here())
            {
                if (open.Session.DiscardPending) RetryDiscard(open);
                else if (open.Session.RecoveryChanged) OfferSeparateCopy(open.Session);
                else Notify("This draft couldn’t be saved, so it stays open. " + Explain(e), InfoBarSeverity.Error);
            }
            return false;
        }
        CloseComposer();
        return true;
    }

    private void CloseComposer()
    {
        modelWork.Cancel();
        suggestions.Cancel();
        handoffs.Cancel();
        originals.Cancel();
        StopHistory(composer!);
        composer!.Autosave.Stop();
        var session = composer.Session;
        session.CancelAttaching();
        ClearFileProgress(composer);
        if (session.Stored) seen[(session.Current.AccountId, session.Current.Id)] = session.Saved;
        readerPane.Children.Remove(composer.Pane);
        if (readerPane.Children.Contains(composer.Sources)) readerPane.Children.Remove(composer.Sources);
        composer = null;
        shown = null;
        reader.Children.Clear();
        reading.ClearValue(AutomationProperties.NameProperty);
        Arrange();
    }

    // Back to where the message was started: the conversation it answers, or the list.
    private async Task Finish(Entry? origin, string? message = null, bool reload = true, DraftReturn? saved = null)
    {
        // Coming back from a draft is not a new visit to the conversation.
        viewed.Cancel();
        if (!panes && origin != null)
        {
            if (await Read(origin))
            {
                ShowNewest();
                Enter(reading);
            }
            // An untouched reply made no list change. Keep its selection
            // and avoid racing a hidden reload against the Back action.
            if (reload) await Load();
        }
        else
        {
            // In split view selection opens the editor. In either layout a
            // missing saved row must not transfer selection to its neighbor.
            if (saved != null || panes && place.Kind == Kind.Drafts) Quietly(() => list.SelectedItem = null);
            ShowDetail(false);
            bool loaded = await Load(reread: true);
            if (saved == null) FocusList();
            else if (loaded && saved.Current(windowInput, listInput) && place.Kind == Kind.Drafts && Query == "" &&
                composer == null && dialog == null && MailShown && listPane.Visibility == Visibility.Visible)
            {
                if (Rows.FirstOrDefault(row => saved.Matches(row.Source)) is Entry target)
                {
                    if (!panes) Quietly(() => Choose(target));
                    list.ScrollIntoView(target);
                    // Show the focus outline even when Save was clicked.
                    listFocus = FocusState.Keyboard;
                    FocusList(target);
                    UpdateCommands();
                }
                else menu.Focus(FocusState.Programmatic);
            }
        }
        await CountOutbox();
        if (message != null) Notify(message);
    }

    private async Task SaveAndClose()
    {
        if (composer is not Editing open) return;
        if (!await Leave()) return;
        bool kept = open.Session.Stored;
        var saved = open.Session.SavedInStore && place.Kind == Kind.Drafts && Query == ""
            ? new DraftReturn(open.Session.Current, results, windowInput, listInput) : null;
        await Finish(open.Origin, open.Session.SavedInStore && place.Kind != Kind.Drafts ? DraftSaved : null, reload: kept, saved: saved);
    }

    private static readonly string NothingToSend = new MailException("emptyReply").Message;
    private const string MissingDraft = "The synced draft is missing. It may already have been sent elsewhere. Check Sent first.";

    private async Task CheckSent(Editing open, string draftId)
    {
        bool Here() => composer == open && open.Session.Current.Id == draftId &&
            open.Session.Current.AccountId == open.Account.Id && accounts.Any(a => a.Id == open.Account.Id);
        if (!Here() || !await Leave(Here)) return;
        chosen = open.Account.Id;
        ForgetOtherAccountUndo(chosen);
        Select(Places.First(p => p.Kind == Kind.Mail && p.View == View.Sent));
        await Load(reset: true, focus: true);
    }

    // Also reads text whose change event is still on its way. The reason appears beside the toolbar, so a notice with Undo stays.
    private static bool RefuseEmpty(Editing open)
    {
        open.Session.Capture();
        if (!open.Session.Current.IsEmptyReply(open.Account.Signature)) return false;
        open.State.Text = NothingToSend;
        return true;
    }

    private Task Send() => Send(false);
    private Task SendAndDone() => Send(true);
    private Task SendSeparately() => Send(false, separately: true);

    private async Task Send(bool sendAndDone, bool separately = false)
    {
        if (closing || finishing || composingText || composer is not Editing open || open.Submitting) return;
        // Claim this attempt before any provider or tracking checks can yield.
        open.Submitting = true;
        try { await SubmitReplyOrMessage(open, sendAndDone, separately); }
        finally { open.Submitting = false; }
    }

    private async Task SubmitReplyOrMessage(Editing open, bool sendAndDone, bool separately)
    {
        if (sendAndDone && !open.Session.CanSendAndDone) return;
        if (open.Session.DiscardPending) { RetryDiscard(open); return; }
        if (open.Session.RecoveryChanged) { OfferSeparateCopy(open.Session); return; }
        // Ctrl+Enter and the command list get here without the button.
        if (RefuseAttaching(open) || RefuseEmpty(open)) return;
        // To can change while the menu is open or the checks run. That never turns into one message to everybody.
        bool RefuseSeparate()
        {
            if (!separately || open.Session.SeparateSendIssue is not string issue) return false;
            Notify("Not sent. " + issue, InfoBarSeverity.Warning);
            return true;
        }
        if (RefuseSeparate()) return;
        var requested = open.Session.Current;
        int undoSeconds = look.UndoSeconds;
        bool fromEditor = HasFocus(open.Pane);
        var issues = await mail.DeliveryIssues(open.Account.Id);
        if (finishing || composer != open) return;
        TrackingSettings? asks;
        try { asks = await open.Session.Tracking.Settle(); }
        catch (MailException e)
        {
            if (composer == open) Notify("Not sent. " + e.Message, InfoBarSeverity.Error);
            return;
        }
        if (closing || finishing || composingText || composer != open) return;
        // The text or the last file may have been removed meanwhile, or more files chosen.
        if (RefuseAttaching(open) || RefuseEmpty(open) || RefuseSeparate()) return;
        if (separately && asks == null)
        {
            Notify("Not sent. " + new MailException("trackingUnknown").Message, InfoBarSeverity.Error);
            return;
        }
        var draft = open.Session.Current;
        var people = separately ? SeparateSend.Recipients(draft) : null;
        Attachments.Check(draft);
        bool RefuseTimes()
        {
            if (DraftSession.SendTimeIssue(draft, Now, undoSeconds) is not string warning) return false;
            Notify(warning, InfoBarSeverity.Warning);
            return true;
        }
        if (RefuseTimes()) return;
        var sendLabel = separately ? open.Session.SendSeparatelyLabel : open.Session.SendLabel(sendAndDone);
        var verb = open.Session.SendLabel();
        bool missing = issues.Draft(draft.Id) == "missing";
        bool checkSent = false;
        async Task<bool> ConfirmMissing(Draft refused)
        {
            if (closing || composer != open) return false;
            var summary = SendSummary(open, refused, asks, issues, sendAndDone, people);
            summary.Children.Insert(0, Theme.Text(MissingDraft));
            var result = await Show(new()
            {
                Title = $"{sendLabel} anyway?", Content = summary,
                PrimaryButtonText = sendAndDone || separately ? sendLabel : $"{verb} anyway",
                SecondaryButtonText = "Check Sent", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
            });
            checkSent = result == ContentDialogResult.Secondary;
            return result == ContentDialogResult.Primary && !closing && composer == open && !open.Session.DiscardPending;
        }
        // Enter cancels here, so that a habit never shows the addresses to everyone.
        async Task<bool> ConfirmGroup(Draft reviewed)
        {
            if (closing || composer != open) return false;
            var summary = SendSummary(open, reviewed, asks, issues, sendAndDone);
            summary.Children.Insert(0, Theme.Text(SeparateSend.GroupNote(open.Session)));
            return await Ask($"{verb} one message to everyone?", summary, SeparateSend.GroupLabel(open.Session, sendAndDone), safe: false)
                && !closing && composer == open && !open.Session.DiscardPending;
        }
        bool group = !separately && !missing && open.Session.NeedsGroupReview;
        bool direct = !separately && fromEditor && HasFocus(open.Pane) && (chosen == null || chosen == draft.AccountId)
            && open.Session.CanSendReplyDirectly(requested, asks, issues);
        if (group)
        {
            if (!await ConfirmGroup(draft)) return;
        }
        else if (!missing && !direct)
        {
            bool untitled = string.IsNullOrWhiteSpace(draft.Subject);
            var title = people != null ? $"{verb} {people.Length} separate messages{(untitled ? " without a subject" : "")}?"
                : untitled ? $"{verb} without a subject?" : $"{verb} this message?";
            if (!await Ask(title, SendSummary(open, draft, asks, issues, sendAndDone, people), sendLabel)) return;
        }
        if (closing || finishing || composer != open || open.Session.DiscardPending) return;
        finishing = true;
        open.Pane.IsEnabled = false;
        var store = mail;
        Outgoing? item = null;
        try { item = await open.Session.QueueWithMissingReview(draft, asks, missing, ConfirmMissing, sendAndDone, undoSeconds, separately,
            groupConfirmed: group, confirmGroup: ConfirmGroup); }
        catch (MailException) when (open.Session.SendUncertain) { }
        catch (Exception e)
        {
            if (composer != open) return;
            if (e is MailException { Code: "invalid" } && RefuseTimes()) return;
            if (e is MailException { Code: "draftMissing" })
            {
                Notify("Not queued. " + MissingDraft, InfoBarSeverity.Warning, "Check Sent", () => CheckSent(open, draft.Id));
                return;
            }
            if (e is MailException { Code: "deliveryChanged" })
            {
                // The next confirmation has to name what is stored now.
                try { await open.Session.Tracking.Reload(); }
                catch (MailException) { }
                if (composer == open) Notify("Not sent. " + e.Message, InfoBarSeverity.Warning);
                return;
            }
            if (separately && e is MailException { Code: "tooLarge" })
            {
                Notify("Not sent. Together, these separate messages are too large. Remove a file or some recipients.", InfoBarSeverity.Warning);
                return;
            }
            if (e is MailException { Code: "senderUnavailable" }) _ = Run(() => ShowSender(open));
            throw;
        }
        finally
        {
            finishing = false;
            if (composer == open && item == null && !open.Session.SendUncertain)
            {
                open.Pane.IsEnabled = true;
                open.Body.Focus(FocusState.Programmatic);
            }
        }
        if (composer != open) return;
        if (item == null && !open.Session.SendUncertain)
        {
            if (checkSent) await CheckSent(open, draft.Id);
            return;
        }
        CloseComposer();
        if (item == null)
        {
            // A lost acknowledgement is not permission to queue another copy.
            try { await Finish(open.Origin); }
            finally
            {
                Notify("Send status unknown. Check Outbox and Sent before sending again.", InfoBarSeverity.Warning,
                    "Open Outbox", () => OpenSendingOutbox(store, draft.AccountId));
            }
            return;
        }
        var undo = new SendUndo(store, item, open.Session.Current, () => Now, undoSeconds);
        Task? refresh = null;
        IUndoStep? step = null;
        // Undo is on its key before the list reloads. Until then Z would take back whatever was done before this message.
        if (undo.Offered && (chosen == null || chosen == item.AccountId))
        {
            Offer(undo.Notice(When), () => TakeBackSend(undo, refresh!), undo.Until,
                retryMessage: () => undo.CanRetry ? "Undo wasn’t confirmed. Check Drafts and Outbox." : null,
                noticeSeconds: undo.Seconds, send: undo);
            step = last;
        }
        // Done leaves the conversation, so its reply returns to the list.
        refresh = Finish(sendAndDone ? null : open.Origin);
        string? issue = null;
        try { await refresh; }
        catch (Exception e) { issue = " Couldn’t refresh the list. " + Explain(e); }
        if (closing || store != mail) return;
        if (step != null)
        {
            // Said again only while this Undo is still the next one and hasn't been used.
            if (issue != null && step is Reversal receipt && ReferenceEquals(last, receipt))
            {
                receipt.RefreshIssue = issue;
                NotifyUndo(undo.Notice(When) + issue, receipt, undo.Until, undo.Seconds);
            }
            return;
        }
        Notify(item.Due <= Now ? "Check Outbox and Sent for delivery status."
            : undo.Offered ? "Message queued in another account." : item.QueuedNotice(draft.SendAt != null, sendAndDone, When) + issue,
            action: "Open Outbox", run: () => OpenSendingOutbox(store, item.AccountId));
    }

    // Withdraws first, because the message leaves when its time is up. The editor opens once the list has settled.
    // Canceling keeps the generic confirmation away from a result that was already reported here.
    private async Task TakeBackSend(SendUndo undo, Task refresh)
    {
        var store = undo.Store;
        var editor = composer;
        if (closing || store != mail) throw new OperationCanceledException();
        bool withdrawn = false;
        async Task ReopenDraft(Draft draft)
        {
            withdrawn = true;
            if (store != mail) return;
            RetireSendTicket(undo.Item);
            if (closing) return;
            // The send reports a failed refresh itself.
            try { await refresh; }
            catch (Exception e) when (e is not ObjectDisposedException) { }
            await Rewrite(store, editor, draft);
        }
        try { await outboxEdits.Undo(undo, ReopenDraft); }
        catch (Exception e) when (!withdrawn && e is not (OperationCanceledException or ObjectDisposedException))
        {
            if (closing || store != mail) throw new OperationCanceledException();
            // Retry names the same ticket, so it can't reach a later send of this draft.
            if (undo.CanRetry) throw;
            Notify(OutboxEdits.UndoIssue(undo), InfoBarSeverity.Warning,
                "Open Outbox", () => OpenSendingOutbox(store, undo.Item.AccountId));
            throw new OperationCanceledException();
        }
    }

    private async Task OpenSendingOutbox(Mail store, string account)
    {
        if (closing || mail != store || !await Leave()) return;
        if (closing || mail != store || !accounts.Any(a => a.Id == account)) return;
        if (searching) RestoreSearchMailbox();
        if (chosen != null && chosen != account)
        {
            chosen = account;
            ForgetOtherAccountUndo(chosen);
        }
        Select(Places.First(p => p.Kind == Kind.Outbox));
        await Load(reset: true, focus: true);
    }

    private static StackPanel SendSummary(Editing open, Draft draft, TrackingSettings? asks, DeliveryIssues issues, bool sendAndDone = false,
        string[]? people = null)
    {
        var summary = Column(4, Theme.Text("From " + open.Session.FromLine(open.Account)),
            Theme.Text(people == null ? "To " + draft.To : $"To {people.Length} people:\n" + string.Join("\n", people)));
        if (people != null) summary.Children.Add(Theme.Text("Each person gets their own message, with only their address in To."));
        if (draft.Cc.Length > 0) summary.Children.Add(Theme.Text("Cc " + draft.Cc));
        if (draft.Bcc.Length > 0) summary.Children.Add(Theme.Text("Bcc " + draft.Bcc));
        summary.Children.Add(Theme.Text("Subject " + Named(draft.Subject)));
        foreach (var file in draft.Attachments) summary.Children.Add(Theme.Text("Attached " + file.Name));
        foreach (var request in people != null && asks != null ? new[] { SeparateSend.Delivery(asks) } : Requests(asks))
            summary.Children.Add(Theme.Text(request));
        summary.Children.Add(Theme.Text(draft.SendAt is long at ? $"Sends {When(at)}."
            : people != null ? "You can undo all of them for a few seconds." : "You can undo this for a few seconds.", Theme.Secondary));
        if (people != null && draft.RemindAt is long due)
            summary.Children.Add(Theme.Text($"Reminds you {When(due)} about each message that has no reply.", Theme.Secondary));
        if (sendAndDone) summary.Children.Add(Theme.Text("Original inbox messages will be archived after sending.", Theme.Secondary));
        if (AlreadySent(issues, draft.Id) is { Length: > 0 } earlier) summary.Children.Insert(0, Theme.Text(earlier));
        return summary;
    }

    private void OfferSeparateCopy(DraftSession session, OutboxEdits.Receipt receipt = default)
    {
        var reason = session.RecoveryFailure == "conflict"
            ? "The recovered draft changed or is no longer editable."
            : "Check the addresses, attachments and message size.";
        Notify(receipt.Message(reason + " Saving a new copy leaves existing drafts unchanged."),
            InfoBarSeverity.Warning, "Save a new copy", async () =>
            {
                if (composer?.Session != session || !session.RecoveryChanged || closing || finishing) return;
                var timer = composer.Autosave;
                try { await session.SaveSeparateCopy(); }
                finally
                {
                    if (composer is Editing open && open.Session == session)
                    {
                        if (session.Dirty) timer.Start();
                        else open.State.Text = SavedState(session);
                    }
                }
            });
    }

    private void RetryDiscard(Editing open, OutboxEdits.Receipt receipt = default)
    {
        open.Autosave.Stop();
        // The stored draft may be gone by now.
        open.State.Text = "";
        Notify(receipt.Message("Couldn’t confirm whether the draft was discarded."), InfoBarSeverity.Warning, "Retry discard",
            () => composer == open && open.Session.DiscardPending ? Discard() : Task.CompletedTask);
        notice.ActionButton?.Focus(FocusState.Programmatic);
    }

    private async Task Discard()
    {
        if (finishing || composer is not Editing open || RefuseAttaching(open)) return;
        open.Session.Capture();
        if (open.Session.RecoveryPending)
        {
            var local = open.Session.Current;
            if (!await Ask("Discard unsaved changes?", "This removes only the changes in this editor. Any saved copy stays where it is.",
                "Discard changes", safe: false) || composer != open || closing || finishing) return;
            await open.Session.DropLocalEdits(local);
            if (composer != open) return;
            CloseComposer();
            await Finish(open.Origin, "Unsaved changes discarded.", reload: true);
            return;
        }
        var store = mail;
        var (sender, asks) = (open.Session.Sender, open.Session.Tracking.Current);
        finishing = true;
        open.Pane.IsEnabled = false;
        try { await open.Session.Discard(); }
        catch
        {
            if (composer != open) return;
            if (open.Session.DiscardPending) { RetryDiscard(open); return; }
            if (open.Session.Dirty && !open.Session.RecoveryChanged) open.Autosave.Start();
            else if (!open.Session.Dirty) open.State.Text = SavedState(open.Session);
            open.Pane.IsEnabled = true;
            open.Body.Focus(FocusState.Programmatic);
            throw;
        }
        finally { finishing = false; }
        if (composer != open) return;
        var lost = new DiscardUndo(store);
        lost.Remember(open.Session.Current, sender, asks);
        CloseComposer();
        await AfterDiscard(store, lost, () => Finish(open.Origin), copy => copy == null ? Load() : Edit(copy, Under));
    }

    private void ShowFiles(DraftSession session, StackPanel files)
    {
        files.Children.Clear();
        files.Visibility = Shown(session.Current.Attachments.Length > 0);
        foreach (var file in session.Current.Attachments)
        {
            var remove = IconButton("\uE711", "Remove " + file.Name);
            remove.Click += (_, _) =>
            {
                session.Edit(d => d with { Attachments = d.Attachments.Where(f => !ReferenceEquals(f, file)).ToArray() });
                ShowFiles(session, files);
                composer?.Body.Focus(FocusState.Programmatic);
            };
            var row = Line(remove, Theme.Text(file.Name), Theme.Text(Size(Attachments.Size(file)), Theme.Secondary));
            foreach (var text in row.Children.OfType<TextBlock>()) text.VerticalAlignment = VerticalAlignment.Center;
            files.Children.Add(row);
        }
        files.Children.Add(Theme.Text($"{Size(Attachments.Size(session.Current))} of {Size(Attachments.Limit)}", Theme.Secondary));
    }

    private static string Size(long bytes) => bytes switch
    {
        1 => "1 byte",
        < 1000 => $"{bytes} bytes",
        < 1_000_000 => $"{bytes / 1000.0:0.#} KB",
        _ => $"{bytes / 1_000_000.0:0.#} MB"
    };

    private static readonly string StillAttaching = new MailException("attaching").Message;

    // Sending or closing now would leave out files that were already chosen.
    private bool RefuseAttaching(Editing open)
    {
        if (!open.Session.Attaching) return false;
        var batch = open.Session.FileBatch;
        // Keep the warning and its Cancel action with the files. An Outbox result can
        // arrive at the same time, and needs the workspace notice for the other message.
        Say(open.FileProgress, StillAttaching, InfoBarSeverity.Warning,
            Action("Cancel files", "Cancel adding files", Do(() => open.Session.CancelAttaching(batch))));
        open.FileProgress.StartBringIntoView();
        return true;
    }

    private bool ClearFileProgress(Editing open)
    {
        bool inside = HasFocus(open.FileProgress);
        open.FileProgress.IsOpen = false;
        open.FileProgress.IsClosable = false;
        return inside;
    }

    private async Task Attach()
    {
        if (closing || finishing || composer is not Editing open || RefuseAttaching(open)) return;
        var session = open.Session;
        var bar = open.FileProgress;
        // A canceled read may still be unwinding. Retire its buttons before opening the picker.
        if (ClearFileProgress(open)) Enter(open.Body);
        bool Here(long batch) => !closing && composer == open && session.FileBatch == batch;
        void Reading(long batch, IncomingFile[] left)
        {
            if (!Here(batch)) return;
            // Shows the files that are in the draft by now.
            open.ShowDetails();
            var text = $"Adding {left[0].Name}{(left.Length > 1 ? $" and {left.Length - 1} more" : "")}…";
            // Opening the bar again would take the focus from its button.
            if (bar.IsOpen && bar.Severity == InfoBarSeverity.Warning) return;
            if (bar.IsOpen) bar.Message = text;
            else Say(bar, text, action: Action("Cancel", "Cancel adding files", Do(() => session.CancelAttaching(batch))));
        }
        var pending = open.AddingFiles = session.AddFiles(PickFiles, Reading);
        var owner = session.FileBatch;
        AddedFiles added;
        try { added = await pending; }
        catch (Exception e)
        {
            if (composer != open || session.FileBatch != owner) return;
            added = new([], e);
        }
        finally
        {
            if (open.AddingFiles == pending) open.AddingFiles = null;
            if (composer == open && session.FileBatch == owner)
            {
                bool inside = ClearFileProgress(open);
                open.ShowDetails();
                if (inside && !closing) Enter(open.Body);
            }
        }
        if (composer != open || session.FileBatch != owner) return;
        if (added.Missing.Length == 0 && added.Failure == null) return;
        var result = added.Missing switch
        {
            [] => "Couldn’t choose files.",
            [var file] => $"{file.Name} wasn’t added.",
            _ => $"{added.Missing.Length} files weren’t added."
        };
        if (added.Failure is Exception failure)
        {
            bar.IsClosable = true;
            Say(bar, $"{result} {Explain(failure)}", InfoBarSeverity.Error);
            bar.StartBringIntoView();
        }
        else if (!closing) Notify(result);
    }

    private async Task<IncomingFile[]> PickFiles()
    {
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add("*");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        var files = await picker.PickMultipleFilesAsync();
        return files.Select(file => new IncomingFile(file.Name, string.IsNullOrEmpty(file.ContentType) ? "application/octet-stream" : file.ContentType,
            async ct => (long)Math.Min((await file.GetBasicPropertiesAsync().AsTask(ct)).Size, (ulong)Attachments.Limit + 1),
            _ => file.OpenStreamForReadAsync())).ToArray();
    }

    private async Task<long?> ChooseTime(string title, long? current = null, int lead = 0, bool sending = false) =>
        (await PickTime(title, current, lead, sending, canRemove: false)).Time;

    // Only a draft can drop its time here. A queued send requires a new time
    // or a separate Cancel and edit, which first withdraws it from the outbox.
    private async Task<(bool Accepted, long? Time)> PickTime(string title, long? current, int lead, bool sending, bool canRemove)
    {
        var now = DateTime.Now;
        var today = now.Date;
        var date = new CalendarDatePicker { Header = "Date", Date = today.AddDays(1), MinDate = today };
        var time = new TimePicker { Header = "Time", Time = TimeSpan.FromHours(sending ? 8 : 9) };
        AutomationProperties.SetName(date, "Date");
        AutomationProperties.SetName(time, "Time");
        DateTime? scheduled = null;
        if (current is long existing && Timeline.Local(existing, System.Globalization.CultureInfo.CurrentCulture) is DateTime was)
        {
            if (sending && !canRemove) scheduled = was;
            // A message that is overdue can only move to today or later.
            date.Date = new DateTimeOffset(was.Date > today ? was.Date : today);
            time.Time = new(was.Hour, was.Minute, 0);
            foreach (var field in new Control[] { date, time }) AutomationProperties.SetHelpText(field, $"Currently {When(existing)}");
        }
        var fields = Column(12, date, time);
        if (sending)
        {
            var choices = Line();
            foreach (var (label, at, seconds) in Timeline.SendChoices(now, scheduled, Now + lead, TimeZoneInfo.Local))
            {
                var choice = Action(label, () =>
                {
                    date.Date = new DateTimeOffset(at);
                    time.Time = at.TimeOfDay;
                    return Task.CompletedTask;
                }, quiet: true);
                ToolTipService.SetToolTip(choice, When(seconds));
                AutomationProperties.SetHelpText(choice, When(seconds));
                choices.Children.Add(choice);
            }
            fields.Children.Insert(0, choices);
            if (!canRemove && current is long due)
                fields.Children.Insert(0, Theme.Text($"Scheduled for {When(due)}", Theme.Secondary));
            var hint = Theme.Text("Spoke can send while minimized. Sending pauses if you quit Spoke or this PC sleeps or goes offline.", Theme.Secondary);
            hint.TextWrapping = TextWrapping.Wrap;
            fields.Children.Add(hint);
        }
        var problem = Theme.Text("", Theme.Secondary);
        problem.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(problem, AutomationLiveSetting.Polite);
        fields.Children.Add(problem);
        var picker = new ContentDialog
        {
            Title = title, Content = fields, PrimaryButtonText = scheduled != null ? "Save" : "Set", CloseButtonText = "Cancel",
            SecondaryButtonText = canRemove && current != null ? "Remove time" : "",
            DefaultButton = ContentDialogButton.Primary
        };
        void Changed()
        {
            SetNote(problem, "");
            // The picker hides seconds. Confirming the same minute must not replace a live ticket.
            picker.IsPrimaryButtonEnabled = date.Date is DateTimeOffset day &&
                (scheduled is not DateTime due || due.Date != day.Date || due.Hour != time.Time.Hours || due.Minute != time.Time.Minutes);
        }
        Changed();
        date.DateChanged += (_, _) => Changed();
        time.TimeChanged += (_, _) => Changed();
        long? selected = null;
        picker.PrimaryButtonClick += (_, e) =>
        {
            selected = date.Date is DateTimeOffset day ? Timeline.FutureTime(day.Date, time.Time, Now + lead, TimeZoneInfo.Local) : null;
            if (selected != null) return;
            e.Cancel = true;
            SetNote(problem, "Choose a future time. Times skipped or repeated by a clock change can’t be used.");
        };
        var answer = await Show(picker);
        if (answer == ContentDialogResult.Secondary && canRemove && current != null) return (true, null);
        return answer == ContentDialogResult.Primary && selected != null ? (true, selected) : default;
    }

    private Task ScheduleSending() =>
        Schedule("Send at", d => d.SendAt, (d, at) => d with { SendAt = at }, sending: true);

    private Task ScheduleReminder() =>
        Schedule("Remind me at", d => d.RemindAt, (d, at) => d with { RemindAt = at });

    private async Task Schedule(string title, Func<Draft, long?> get, Func<Draft, long?, Draft> set, bool sending = false)
    {
        if (composer is not Editing open || open.Submitting || dialog != null) return;
        var draft = open.Session.Current;
        var (accepted, time) = await PickTime(title, get(draft), 0, sending, canRemove: true);
        if (closing || finishing || composer != open || open.Submitting || open.Session.DiscardPending ||
            open.Session.Current.Id != draft.Id) return;
        if (accepted && get(open.Session.Current) == get(draft) && time != get(draft))
        {
            open.Session.Edit(d => set(d, time));
            open.ShowDetails();
        }
        open.Body.Focus(FocusState.Programmatic);
    }
}
