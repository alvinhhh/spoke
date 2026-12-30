using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace Spoke.Desktop;

// The message a reply answers, above the draft and in full in a dialog with the conversation around it.
// File contents are fetched only on Save and stay out of the draft.
internal sealed partial class Workspace
{
    private readonly QuerySlot originals = new();
    // Below the original, also while its text is scrolled.
    private const double OriginalGap = 8;
    // How far the text fades out where the preview cuts it off.
    private const double OriginalFade = 24;

    // What stands above a draft. Without the message, the notice says why.
    private sealed record Answered(Message? Message, TextBlock Notice, StackPanel Content, int Earlier);

    // Brings back what was hidden above the draft. If it is there already, or has no room, it opens in full.
    private Task ShowOriginal()
    {
        if (composer is { HistoryRead: not null } reviewing)
        {
            StopHistory(reviewing);
            FitOriginal();
        }
        if (composer is not Editing { Hidden: true, Fits: true, Answered: not null } open) return ShowSources(false);
        open.Hidden = false;
        FitOriginal();
        return Task.CompletedTask;
    }

    // When there is room above the draft, compare messages there without
    // unmounting the text box or taking over the entire window.
    private Task ShowConversation()
    {
        if (dialog != null || composer is not Editing open || open.Session.Current is not { ThreadId: string thread } draft)
            return Task.CompletedTask;
        if (open.HistoryRead != null)
        {
            StopHistory(open);
            FitOriginal();
            Enter(open.EditingField);
            return Task.CompletedTask;
        }
        if (!open.Fits || open.Hidden || open.Answered is not Answered context)
            return ShowSources(true);

        var store = mail;
        var key = new ThreadKey(draft.AccountId, thread);
        var reads = open.HistoryRead = new CancellationTokenSource();
        var token = reads.Token;
        bool Current() => !token.IsCancellationRequested && !closing && store == mail && composer == open &&
            open.HistoryRead == reads && open.Session.Current is var now && now.Id == draft.Id &&
            now.AccountId == key.AccountId && now.ThreadId == key.ThreadId;

        var (content, note, load) = ConversationPages(store, key, draft.Id, context.Message, null, Current, token);
        var reload = Action("Reload conversation", () =>
        {
            if (!Current()) return Task.CompletedTask;
            StopHistory(open);
            return ShowConversation();
        }, quiet: true);
        reload.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(reload, AutomationLiveSetting.Polite);
        open.HistoryRefresh = reload;
        reader.Children.Clear();
        reader.Children.Add(Column(0, note, reload, content));
        // Opening history puts the focus on the page. A thin frame still shows that without outweighing the messages.
        if (!new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast)
            (reading.FocusVisualPrimaryThickness, reading.FocusVisualSecondaryThickness) = (new(1), new(0));
        AutomationProperties.SetName(reading, "Conversation, newest message first");
        // Start the read before focusing its loading indicator. The return
        // button stays available even if reading the first page takes a while.
        _ = Run(load);
        Enter(reading);
        // Move focus before hiding Close or Hide original. Otherwise WinUI
        // can focus a different editor field and change where Escape returns.
        open.ShowHistory(true);
        reading.ChangeView(null, 0, null, true);
        return Task.CompletedTask;
    }

    private void StopHistory(Editing open)
    {
        if (open.HistoryRead is not { } reads) return;
        open.HistoryRead = null;
        open.HistoryRefresh = null;
        reads.Cancel();
        reads.Dispose();
        open.ShowHistory(false);
        reading.ClearValue(FrameworkElement.FocusVisualPrimaryThicknessProperty);
        reading.ClearValue(FrameworkElement.FocusVisualSecondaryThicknessProperty);
        if (composer != open) return;
        reader.Children.Clear();
        if (open.Answered is Answered context) reader.Children.Add(context.Content);
        AutomationProperties.SetName(reading, "Message being answered");
        open.Placed = false;
    }

    private Task ToggleOriginal()
    {
        if (composer is not Editing open || reading.Visibility != Visibility.Visible) return ShowOriginal();
        open.Hidden = true;
        FitOriginal();
        return Task.CompletedTask;
    }

    private void ClearSourceCounts(Editing open)
    {
        if (open.HistoryRead != null)
        {
            bool inside = HasFocus(reading);
            StopHistory(open);
            FitOriginal();
            if (inside && dialog == null && !closing && reading.Visibility == Visibility.Visible) Enter(reading);
        }
        open.SourceLookup++;
        open.NameConversation(null);
        if (open.Answered is { Message: not null, Notice: var note } && note.Text.Length > 0) SetNote(note, "");
    }

    private async Task ShowAnswered(Editing open)
    {
        if (composer != open || open.Session.Current is not { ThreadId: string thread } draft) return;
        try { await ReadOriginal(open, mail, new(draft.AccountId, thread), draft.Id, default); }
        // Keep the existing message. The dialog reports the problem to whoever asks for more.
        catch (MailException) { }
    }

    // The dialog and the inline preview can look up the same draft concurrently.
    // Only the latest lookup may change the counts or the message above the draft.
    private async Task<(ReplySource? Original, string Missing)> ReadOriginal(Editing open, Mail store, ThreadKey key,
        string draftId, CancellationToken ct)
    {
        long lookup = ++open.SourceLookup;
        bool Current() => !closing && store == mail && composer == open && lookup == open.SourceLookup &&
            open.Session.Current is var now && now.Id == draftId && now.AccountId == key.AccountId && now.ThreadId == key.ThreadId;
        ReplySource? original = null;
        var missing = "";
        try { original = await store.ReplySource(key, draftId, ct); }
        // No other message may stand in for it.
        catch (MailException e) when (e.Code is "originalGone" or "originalChanged") { missing = e.Message; }
        catch
        {
            if (Current()) ClearSourceCounts(open);
            throw;
        }
        if (Current())
        {
            open.NameConversation(original);
            DisplayAnswered(open, original, missing);
        }
        return (original, missing);
    }

    // Change only what differs, so a selection and the scroll position stay.
    private void DisplayAnswered(Editing open, ReplySource? original, string missing)
    {
        var message = original?.Message;
        var notice = original?.NewerNotice ?? missing;
        if (open.Answered is Answered before && (before.Message is Message old && message != null ? Same(old, message) : before.Message == message))
        {
            // Rewriting the same words would make a screen reader repeat them.
            if (before.Notice.Text != notice || before.Earlier != (original?.Earlier ?? 0))
            {
                if (before.Notice.Text != notice) SetNote(before.Notice, notice);
                open.Answered = before with { Earlier = original?.Earlier ?? 0 };
                // Preserve expanded messages, scroll and keyboard focus. A
                // background sync must never redirect a keystroke into the draft.
                if (open.HistoryRefresh is Button refresh)
                {
                    refresh.Content = "Conversation changed. Reload";
                    refresh.Visibility = Visibility.Visible;
                }
                else FitOriginal();
            }
            return;
        }
        bool inside = HasFocus(reading);
        StopHistory(open);
        var note = Theme.Text("");
        AutomationProperties.SetLiveSetting(note, AutomationLiveSetting.Polite);
        SetNote(note, notice);
        var content = Column(4);
        content.Margin = new(0, 8, 0, 12 - OriginalGap);
        bool Current() => composer == open && open.Answered?.Message == message && open.HistoryRead == null;
        var file = message == null ? null : SourceAttachment(message, Current);
        open.SourceFile.Child = file;
        if (message != null)
        {
            content.Children.Add(Head(message, When(message.At)));
            content.Children.Add(OriginalDetails(message));
        }
        content.Children.Add(note);
        if (message != null)
        {
            if (message.Labels.Contains("spoke:body-unavailable")) content.Children.Add(Theme.Text("Part of this message is unavailable."));
            var body = message.Body.Length == 0 ? Theme.Text("(Empty)") : BodyText(message);
            body.Margin = new(0, 2, 0, 0);
            content.Children.Add(body);
            if (file == null)
                foreach (var row in AttachmentRows(message, Current)) content.Children.Add(row);
        }
        // A button reached with Tab scrolls clear of the faded edges.
        content.BringIntoViewRequested += (_, e) =>
        {
            if (e.TargetElement is not Button) return;
            var area = e.TargetRect;
            e.TargetRect = new(area.X, area.Y - OriginalFade, area.Width, area.Height + 2 * OriginalFade);
        };
        reader.Children.Clear();
        reader.Children.Add(content);
        AutomationProperties.SetName(reading, "Message being answered");
        (open.Answered, open.Placed) = (new(message, note, content, original?.Earlier ?? 0), false);
        FitOriginal();
        if (inside && reading.Visibility == Visibility.Visible) Enter(reading);
    }

    // The fields and toolbar keep their measured height. Reserve at least four lines plus padding
    // for typing. A long signature scrolls inside the box instead of pushing the controls out of view.
    private void FitOriginal()
    {
        if (composer is not Editing open) return;
        double scale = display.TextScaleFactor;
        double least = Math.Max(120 * scale, Math.Ceiling(3 * open.Subject.ActualHeight));
        double fields = open.Layout.ActualHeight - open.Space.ActualHeight;
        double room = readerPane.ActualHeight - open.Sources.ActualHeight - fields;
        // On a compact window allow the header and about eight lines before splitting the space
        // evenly. The Auto row gives any unused height straight back to the draft.
        double height = Math.Floor(Math.Min(room - least, Math.Max(224 * scale, room * 0.52)));
        open.Fits = open.Layout.ActualHeight > 0 && height >= 96 * scale;
        // A message that is only about two lines too long is shown to its end, while the draft keeps a comfortable
        // height. A longer one stays at the share above, since it has to scroll either way.
        double whole = Math.Floor(Math.Min(room - Math.Max(least, 160 * scale), height + 56 * scale));
        if (open.HistoryRead == null && whole > height && reading.ExtentHeight > 0 && reading.ExtentHeight + OriginalGap <= whole)
            height = whole;
        bool show = open.Fits && !open.Hidden && open.Answered != null && open.Session.Current.ThreadId != null;

        // The focus must not go with it.
        if (!show && HasFocus(reading)) open.EditingField.Focus(FocusState.Programmatic);
        if (!show) StopHistory(open);
        (reading.Visibility, edge.Visibility) = (Shown(show), Shown(show));
        double tallest = height - OriginalGap;
        if (show && Math.Abs(reading.MaxHeight - tallest) >= 1) reading.MaxHeight = tallest;
        open.NameOriginal(show);
        if (show && !open.Placed)
        {
            open.Placed = true;
            // The page that was here before can have been scrolled. This has to wait until the new text has its size.
            DispatcherQueue.TryEnqueue(() => { if (composer == open) reading.ChangeView(null, 0, null, true); });
        }

        // The text scrolls by itself while the fields leave it enough room. In a smaller window the whole form scrolls.
        double free = Math.Floor(open.Pane.ActualHeight - fields);
        double most = free >= (show ? least : 144 * scale) - 1 ? free : Math.Max(160, open.Pane.ActualHeight);
        if (Math.Abs(open.Body.MaxHeight - most) >= 1) open.Body.MaxHeight = most;
        // Larger text needs a taller box, but never one taller than the pane that scrolls it.
        double min = Math.Min(show ? least : 160 * scale, most);
        if (Math.Abs(open.Body.MinHeight - min) >= 1) open.Body.MinHeight = min;
    }

    // Opens at either of the two. The other one takes its place in the same dialog, so one Esc always returns to the reply.
    private async Task ShowSources(bool conversation)
    {
        if (dialog != null || composer is not Editing open || open.Session.Current is not { ThreadId: string thread } draft) return;
        var store = mail;
        var key = new ThreadKey(draft.AccountId, thread);
        var source = originals.Start();
        // Typing goes on meanwhile. A save can move the text to a copy, and that is another draft.
        bool Current() => !closing && store == mail && composer == open && originals.Active(source) &&
            open.Session.Current is var now && now.Id == draft.Id && now.AccountId == key.AccountId && now.ThreadId == key.ThreadId;
        try
        {
            var (original, missing) = await ReadOriginal(open, store, key, draft.Id, source.Token);
            if (!Current() || dialog != null) return;

            using var reads = CancellationTokenSource.CreateLinkedTokenSource(source.Token);
            var viewer = new ContentDialog { CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close };
            var answered = original != null ? OriginalPage(original, Current) : SourcePage(Column(4, Theme.Text(missing)), "Original message unavailable");
            var (content, note, load) = ConversationPages(store, key, draft.Id, original?.Message, viewer, Current, reads.Token);
            var messages = SourcePage(content, "Conversation, newest message first");
            var threadView = Column(8, note, messages);
            // Both stay in the dialog, which keeps what was unfolded and how far each was scrolled.
            var views = new Grid();
            views.Children.Add(answered);
            views.Children.Add(threadView);
            viewer.Content = views;
            bool direct = conversation, loaded = false;

            void Turn()
            {
                (answered.Visibility, threadView.Visibility) = (Shown(!conversation), Shown(conversation));
                viewer.Title = conversation ? "Conversation" : original != null ? "Original message" : "Original message unavailable";
                // Without the original, the only thing to go back to is the reason, and only for someone who came from it.
                viewer.PrimaryButtonText = !conversation ? "Review conversation" : original != null ? "View original" : direct ? "" : "Back";
            }
            // With the focus on the page, the arrow and page keys scroll. Esc closes only the dialog.
            void Arrive()
            {
                var page = conversation ? messages : answered;
                page.UpdateLayout();
                page.Focus(FocusState.Programmatic);
                if (!conversation || loaded) return;
                loaded = true;
                _ = Run(load);
            }
            Turn();
            viewer.Opened += (_, _) => Arrive();
            viewer.PrimaryButtonClick += (_, e) =>
            {
                e.Cancel = true;
                if (!Current()) { viewer.Hide(); return; }
                conversation = !conversation;
                Turn();
                Arrive();
            };
            try
            {
                // The editor can close below the dialog, such as when its mailbox is removed.
                using (source.Token.Register(viewer.Hide)) await Show(viewer);
            }
            finally { reads.Cancel(); }
            // Leave the text box and its selection intact, including in the address fields.
            if (!closing && composer == open && dialog == null) open.EditingField.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!Current()) { }
        finally { originals.Finish(source); }
    }

    private ScrollViewer SourcePage(StackPanel content, string name)
    {
        var page = ModelPage(content);
        page.IsTabStop = true;
        AutomationProperties.SetName(page, name);
        return page;
    }

    // Windows can hide the scrollbar even when the next paragraph or an attachment is below
    // the fold. Put the full view beside the recipients, clear of the subject and editor.
    private Grid OriginalDetails(Message message)
    {
        var row = new Grid { ColumnSpacing = 8 };
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var recipients = OriginalRecipients(message, compact: true);
        if (recipients != null)
        {
            recipients.VerticalAlignment = VerticalAlignment.Center;
            Place(row, recipients, 0);
        }
        var full = Action("View full message", ShowOriginal, quiet: true);
        Name(full, "View full message", "Ctrl+Shift+O");
        full.Content = Theme.Text("Full message", Theme.Secondary);
        (full.Padding, full.MinHeight, full.Visibility) = (new(6, 0, 6, 0), 20, Visibility.Collapsed);
        Place(row, full, 0, 1);

        // Leave both edges transparent to the pointer. The full view above
        // remains the single action for reading past the preview.
        var top = FadedEdge(bottom: false);
        var bottom = FadedEdge(bottom: true);
        long scrollable = 0, extent = 0, visible = 0;
        void Update()
        {
            bool here = composer is { HistoryRead: null } && reading.Visibility == Visibility.Visible;
            Edge(top, here ? reading.VerticalOffset : 0);
            Edge(bottom, here ? reading.ScrollableHeight - reading.VerticalOffset : 0);
            bool more = reading.ScrollableHeight > 0 || recipients?.IsTextTrimmed == true;
            if (!more && full.FocusState != FocusState.Unfocused) Enter(reading);
            full.Visibility = Shown(more);
        }
        static void Edge(Border shade, double hidden)
        {
            shade.Visibility = Shown(hidden > 0);
            shade.Opacity = Math.Clamp(hidden / OriginalFade, 0, 1);
        }
        void Scrolled(object? sender, ScrollViewerViewChangedEventArgs e) => Update();
        if (recipients != null) recipients.IsTextTrimmedChanged += (_, _) => Update();

        // The reader is shared with the inbox and conversation. Observe it
        // only while this original is on screen.
        row.Loaded += (_, _) =>
        {
            if (readerPane.Children.Contains(top)) return;
            Place(readerPane, top, Grid.GetRow(reading));
            Place(readerPane, bottom, Grid.GetRow(reading));
            scrollable = reading.RegisterPropertyChangedCallback(ScrollViewer.ScrollableHeightProperty, (_, _) => Update());
            extent = reading.RegisterPropertyChangedCallback(ScrollViewer.ExtentHeightProperty, (_, _) => FitOriginal());
            visible = reading.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) => Update());
            reading.ViewChanged += Scrolled;
            FitOriginal();
            Update();
        };
        row.Unloaded += (_, _) =>
        {
            reading.UnregisterPropertyChangedCallback(ScrollViewer.ScrollableHeightProperty, scrollable);
            reading.UnregisterPropertyChangedCallback(ScrollViewer.ExtentHeightProperty, extent);
            reading.UnregisterPropertyChangedCallback(UIElement.VisibilityProperty, visible);
            reading.ViewChanged -= Scrolled;
            readerPane.Children.Remove(top);
            readerPane.Children.Remove(bottom);
        };
        return row;
    }

    private static Border FadedEdge(bool bottom) => new()
    {
        Style = Theme.Get<Style>("OriginalFadeStyle"),
        VerticalAlignment = bottom ? VerticalAlignment.Bottom : VerticalAlignment.Top,
        Height = OriginalFade, Margin = new(16, 0, 16, bottom ? OriginalGap : 0),
        RenderTransformOrigin = new(0.5, 0.5),
        RenderTransform = new ScaleTransform { ScaleY = bottom ? 1 : -1 },
        IsHitTestVisible = false, Visibility = Visibility.Collapsed
    };

    // Show the addressing of the original email separately from the new
    // envelope. Never infer recipients from the draft's From address.
    private static TextBlock? OriginalRecipients(Message message, bool compact)
    {
        var lines = new List<string>();
        if (message.To.Length > 0) lines.Add("To " + string.Join(", ", message.To));
        if (message.Cc.Length > 0) lines.Add("Cc " + string.Join(", ", message.Cc));
        if (lines.Count == 0) return null;
        var text = string.Join(compact ? "  ·  " : Environment.NewLine, lines);
        var addresses = Theme.Text(text, Theme.Secondary);
        if (compact)
        {
            addresses.TextWrapping = TextWrapping.NoWrap;
            addresses.TextTrimming = TextTrimming.CharacterEllipsis;
            ToolTipService.SetToolTip(addresses, text);
        }
        else addresses.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetAutomationId(addresses, "OriginalRecipients");
        return addresses;
    }

    private ScrollViewer OriginalPage(ReplySource original, Func<bool> current)
    {
        var message = original.Message;
        var content = Column(4, Theme.Text(Named(message.Subject), Theme.Strong), ModelText("From " + Sender(message)),
            Theme.Text(When(message.At), Theme.Secondary));
        if (OriginalRecipients(message, compact: false) is TextBlock recipients) content.Children.Add(recipients);
        if (original.NewerNotice.Length > 0) content.Children.Add(Theme.Text(original.NewerNotice));
        AddText(content, message, current);
        return SourcePage(content, "Original message");
    }

    private void AddText(StackPanel content, Message message, Func<bool> current)
    {
        if (message.Labels.Contains("spoke:body-unavailable")) content.Children.Add(Theme.Text("Part of this message is unavailable."));
        var body = ModelText(message.Body.Length == 0 ? "(Empty)" : message.Body);
        body.Margin = new(0, 8, 0, 0);
        content.Children.Add(body);
        foreach (var row in AttachmentRows(message, current)) content.Children.Add(row);
    }

    // Messages on this device, newest first. Identify the reply target only
    // when its identity and revision agree with the confirmed original.
    // Nothing is read before the first Load. Leaving either presentation cancels its reads.
    private (StackPanel Content, InfoBar Note, Func<Task> Load) ConversationPages(Mail store, ThreadKey key, string draftId, Message? original,
        ContentDialog? viewer, Func<bool> current, CancellationToken ct)
    {
        bool Live() => !ct.IsCancellationRequested && current();

        var rows = Column(8);
        var note = DialogNote();
        var count = Theme.Text("", Theme.Secondary);
        AutomationProperties.SetLiveSetting(count, AutomationLiveSetting.Polite);
        var content = Column(12);
        if (original == null) content.Children.Add(Theme.Text("The original message couldn’t be identified."));
        bool inline = viewer == null;
        if (inline)
        {
            content.Spacing = 4;
            rows.Spacing = 4;
            content.Margin = new(0, 4, 0, 0);
        }

        Button next = null!;
        Message? last = null;
        async Task Load()
        {
            if (ct.IsCancellationRequested) return;
            if (!current()) { viewer?.Hide(); return; }
            var before = count.Text;
            Say(note, "");
            count.Visibility = Visibility.Visible;
            count.Text = "Loading messages…";
            ConversationPage result;
            try { result = await store.ReplyConversation(key, draftId, last, ct); }
            catch (Exception e)
            {
                if (ct.IsCancellationRequested) return;
                if (!current()) { viewer?.Hide(); return; }
                // The place to go on is no longer valid, so the next attempt begins at the newest message.
                if (e is MailException { Code: "conversationChanged" or "wrongAccount" }) last = null;
                count.Text = before;
                next.Content = "Try again";
                next.Visibility = Visibility.Visible;
                Say(note, Explain(e), InfoBarSeverity.Error);
                return;
            }
            if (ct.IsCancellationRequested) return;
            if (!current()) { viewer?.Hide(); return; }

            // Starting over takes out the rows, and the focus with them.
            bool focused = next.FocusState != FocusState.Unfocused;
            if (last == null) rows.Children.Clear();
            var added = result.Messages.Select((m, i) =>
            {
                bool newest = last == null && i == 0;
                if (!inline) return (FrameworkElement)ConversationRow(m, newest, Live);
                bool parent = original != null && m.Id == original.Id && m.Revision == original.Revision;
                // Without a known original, the newest message is the one to read first.
                return InlineSource(m, newest, parent, parent || original == null && newest, Live);
            }).ToArray();
            foreach (var row in added) rows.Children.Add(row);
            last = result.Messages[^1];
            int total = rows.Children.Count;
            count.Text = (total == 1 ? "1 message" : $"{total} messages") + (result.More ? " shown, newest first" : " on this device, newest first");
            count.Visibility = Shown(!inline || result.More);
            next.Content = "Show older messages";
            // The first of the new messages is the place to read on. The button can disappear, so the focus moves before that.
            if (focused)
            {
                rows.UpdateLayout();
                if (added[0] is Control row) row.Focus(FocusState.Programmatic);
                else if (FocusManager.FindFirstFocusableElement(added[0]) is Control first) first.Focus(FocusState.Programmatic);
            }
            next.Visibility = result.More ? Visibility.Visible : Visibility.Collapsed;
        }

        // Also retries. It stays through a failure, and with it the keyboard focus.
        next = Action("", Load);
        next.Visibility = Visibility.Collapsed;
        // Above a draft every line counts, so the messages come before their number.
        foreach (var item in inline ? new UIElement[] { rows, count, next } : [count, rows, next]) content.Children.Add(item);
        return (content, note, Load);
    }

    // The message being answered keeps enough of its text to answer from. The others stay to two small lines,
    // so an amount or a date that was corrected can be compared. The full text opens on demand.
    private StackPanel InlineSource(Message message, bool newest, bool parent, bool lead, Func<bool> current)
    {
        var fold = new Disclosure { Padding = new(11, 3, 11, 3) };
        AutomationProperties.SetHeadingLevel(fold, AutomationHeadingLevel.Level2);
        var panel = Column(0);
        if (!newest) panel.Children.Add(new Microsoft.UI.Xaml.Shapes.Rectangle { Style = Theme.Get<Style>("LineStyle"), Margin = new(0, 0, 0, 3) });
        panel.Children.Add(fold);
        int keep = panel.Children.Count;

        var file = lead ? OnlyFile(message, current) : null;
        string position = newest ? "Newest" : "Earlier", files = Files(message.Attachments.Length);
        var details = new List<string> { position };
        if (files.Length > 0) details.Add(files);
        // A file with its own button is not counted beside the time as well.
        var heading = Head(message, string.Join(" · ", (file == null ? details : [position]).Append(Soon(message.At))), parent);
        if (parent) details.Add("Replying to");
        var from = (TextBlock)heading.Children[0];
        if (!lead)
        {
            from.Style = Theme.Get<Style>(Theme.Secondary);
            from.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        }
        AutomationProperties.SetHeadingLevel(from, AutomationHeadingLevel.None);
        var excerpt = lead ? Opening(message.Body) : Excerpt(message.Body);
        var preview = Theme.Text(excerpt, lead ? Theme.Body : Theme.Secondary);
        preview.MaxLines = lead ? 4 : 1;
        preview.TextWrapping = TextWrapping.Wrap;
        preview.TextTrimming = TextTrimming.CharacterEllipsis;
        var label = Column(2, heading, preview);
        if (message.Labels.Contains("spoke:body-unavailable"))
        {
            const string warning = "Part of this message is unavailable.";
            label.Children.Insert(1, Theme.Text(warning));
            details.Add(warning);
        }
        var summary = string.Join(", ", details) + ", " + Sender(message) + ", " + When(message.At);
        fold.Show(label, summary + ", " + excerpt);
        if (file != null) panel.Children.Add(file);
        fold.Click += (_, _) =>
        {
            if (!current()) return;
            // What is below goes away, and the focus must not go with it.
            if (HasFocus(panel) && !HasFocus(fold)) fold.Focus(FocusState.Programmatic);
            fold.Expanded = !fold.Expanded;
            preview.Visibility = Shown(!fold.Expanded);
            AutomationProperties.SetName(fold, fold.Expanded ? summary : summary + ", " + excerpt);
            while (panel.Children.Count > keep) panel.Children.RemoveAt(keep);
            if (!fold.Expanded)
            {
                if (file != null) panel.Children.Add(file);
                return;
            }
            var full = Column(4, ModelText(Named(message.Subject)), Theme.Text("To " + string.Join(", ", message.To), Theme.Secondary));
            if (message.Cc.Length > 0) full.Children.Add(Theme.Text("Cc " + string.Join(", ", message.Cc), Theme.Secondary));
            AddText(full, message, () => current() && fold.Expanded);
            full.Margin = new(24, 4, 0, 12);
            panel.Children.Add(full);
        };
        return panel;
    }

    private UIElement? SourceAttachment(Message message, Func<bool> current)
    {
        if (OnlyFile(message, current) is not Button file) return null;
        file.Margin = new(0);
        if (message.FileAt(0) is not { CanPreviewText: true }) return file;

        // Keep Save available alongside a text preview, as in the full reader.
        var row = new Grid();
        row.ColumnDefinitions.Add(new());
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(row, file, 0);
        var save = SaveAttachment(message, 0, current);
        save.Content = Theme.Icon("\uE896");
        save.Padding = new(6, 0, 6, 0);
        save.MinWidth = 30;
        Place(row, save, 0, 1);
        return row;
    }

    // One line for a single file. Several, or one that can't be read, are listed in the full message.
    private Button? OnlyFile(Message message, Func<bool> current)
    {
        if (message.Attachments is not [var file] || message.FileAt(0) is not { } part) return null;
        var clip = Theme.Icon("\uE723");
        clip.FontSize = 12;
        clip.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetAccessibilityView(clip, AccessibilityView.Raw);
        string label = (part.CanPreviewText ? "Preview " : "Save ") + file.Name;
        var name = Theme.Text(part.CanPreviewText ? file.Name : label, Theme.Secondary);
        name.TextWrapping = TextWrapping.NoWrap;
        name.TextTrimming = TextTrimming.CharacterEllipsis;
        if (part.CanPreviewText) name.TextDecorations = Windows.UI.Text.TextDecorations.Underline;
        var face = new Grid { ColumnSpacing = 6 };
        face.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        face.ColumnDefinitions.Add(new());
        Place(face, clip, 0);
        Place(face, name, 0, 1);

        Button open = null!;
        open = Action(label, () => part.CanPreviewText ? PreviewText(open, message, 0, current) : Download(message, 0, current), quiet: true);
        open.Content = face;
        // The icon lines up with the text above it.
        (open.Padding, open.Margin, open.MinHeight) = (new(4, 2, 4, 2), new(19, 0, 0, 0), 24);
        open.HorizontalAlignment = HorizontalAlignment.Left;
        AutomationProperties.SetName(open, label);
        AutomationProperties.SetHelpText(open, Size(part.Bytes));
        ToolTipService.SetToolTip(open, label);
        return open;
    }

    // More than an excerpt for one line, and it shows where a long text was cut.
    private static string Opening(string body)
    {
        const int most = 600;
        int end = Math.Min(body.Length, most);
        if (end < body.Length && char.IsHighSurrogate(body[end - 1])) end--;
        var text = string.Join(' ', body[..end].Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        return end < body.Length ? text + "…" : text;
    }

    private Expander ConversationRow(Message message, bool expanded, Func<bool> current)
    {
        var from = Theme.Text(Sender(message), Theme.Strong);
        // The whole row is the heading.
        AutomationProperties.SetHeadingLevel(from, AutomationHeadingLevel.None);
        // How a folded message begins, so it can be told from the others without opening it.
        var preview = Theme.Text(Excerpt(message.Body), Theme.Secondary);
        preview.TextWrapping = TextWrapping.NoWrap;
        var content = Column(4, ModelText(Named(message.Subject)),
            Theme.Text("To " + string.Join(", ", message.To), Theme.Secondary));
        if (message.Cc.Length > 0) content.Children.Add(Theme.Text("Cc " + string.Join(", ", message.Cc), Theme.Secondary));
        AddText(content, message, current);
        var header = Column(0, from, Theme.Text(When(message.At), Theme.Secondary), preview);
        header.Margin = new(0, 8, 0, 8);
        var row = new Expander
        {
            Header = header, Content = content, IsExpanded = expanded,
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
        };
        void SetPreview(bool show)
        {
            bool showText = show && preview.Text.Length > 0;
            preview.Visibility = Shown(showText);
            var heading = $"{Sender(message)}, {When(message.At)}";
            AutomationProperties.SetName(row, showText ? $"{heading}, {preview.Text}" : heading);
        }
        SetPreview(!expanded);
        row.Expanding += (_, _) => SetPreview(false);
        row.Collapsed += (_, _) => SetPreview(true);
        AutomationProperties.SetHeadingLevel(row, AutomationHeadingLevel.Level2);
        return row;
    }
}
