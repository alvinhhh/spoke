using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Spoke.Desktop;

// The message a reply answers and the conversation around it, in one dialog. File contents are fetched only on Save and stay out of the draft.
internal sealed partial class Workspace
{
    private readonly QuerySlot originals = new();

    private Task ShowOriginal() => ShowSources(false);
    private Task ShowConversation() => ShowSources(true);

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
            ReplySource? original = null;
            var missing = "";
            try { original = await store.ReplySource(key, draft.Id, source.Token); }
            // An older version may not have stored which message was answered. No other message may stand in for it.
            catch (MailException e) when (e.Code is "originalGone" or "originalChanged") { missing = e.Message; }
            if (!Current() || dialog != null) return;

            using var reads = CancellationTokenSource.CreateLinkedTokenSource(source.Token);
            var viewer = new ContentDialog { CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close };
            var answered = original != null ? OriginalPage(original, Current) : SourcePage(Column(4, Theme.Text(missing)), "Original message unavailable");
            var (messages, note, load) = ConversationPages(store, key, draft.Id, original == null, viewer, Current, reads.Token);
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
            // The menu that opened this is gone, so the focus would have nowhere to return to.
            if (!closing && composer == open && dialog == null) open.Body.Focus(FocusState.Programmatic);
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

    private ScrollViewer OriginalPage(ReplySource original, Func<bool> current)
    {
        var message = original.Message;
        var content = Column(4, Theme.Text(Named(message.Subject), Theme.Strong), ModelText("From " + Sender(message)),
            Theme.Text(When(message.At), Theme.Secondary));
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

    // What is stored of the conversation, newest first. It only reads, and never points out a message as the original.
    // Nothing is read before the first Load. The dialog cancels the token when it closes.
    private (ScrollViewer Page, InfoBar Note, Func<Task> Load) ConversationPages(Mail store, ThreadKey key, string draftId, bool unknown,
        ContentDialog viewer, Func<bool> current, CancellationToken ct)
    {
        bool Live() => !ct.IsCancellationRequested && current();

        var rows = Column(8);
        var note = DialogNote();
        var count = Theme.Text("", Theme.Secondary);
        AutomationProperties.SetLiveSetting(count, AutomationLiveSetting.Polite);
        var content = Column(12);
        if (unknown) content.Children.Add(Theme.Text("The original message couldn’t be identified."));
        var page = SourcePage(content, "Conversation, newest message first");

        Button next = null!;
        Message? last = null;
        async Task Load()
        {
            if (ct.IsCancellationRequested) return;
            if (!current()) { viewer.Hide(); return; }
            var before = count.Text;
            Say(note, "");
            count.Text = "Loading messages…";
            ConversationPage result;
            try { result = await store.ReplyConversation(key, draftId, last, ct); }
            catch (Exception e)
            {
                if (ct.IsCancellationRequested) return;
                if (!current()) { viewer.Hide(); return; }
                // The place to go on is no longer valid, so the next attempt begins at the newest message.
                if (e is MailException { Code: "conversationChanged" or "wrongAccount" }) last = null;
                count.Text = before;
                next.Content = "Try again";
                next.Visibility = Visibility.Visible;
                Say(note, Explain(e), InfoBarSeverity.Error);
                return;
            }
            if (ct.IsCancellationRequested) return;
            if (!current()) { viewer.Hide(); return; }

            // Starting over takes out the rows, and the focus with them.
            bool focused = next.FocusState != FocusState.Unfocused || last == null && rows.Children.Count > 0;
            if (last == null) rows.Children.Clear();
            var added = result.Messages.Select((m, i) => ConversationRow(m, last == null && i == 0, Live)).ToArray();
            foreach (var row in added) rows.Children.Add(row);
            last = result.Messages[^1];
            int total = rows.Children.Count;
            count.Text = (total == 1 ? "1 message" : $"{total} messages") + (result.More ? " shown, newest first" : " on this device, newest first");
            next.Content = "Show older messages";
            // The first of the new messages is the place to read on. The button can disappear, so the focus moves before that.
            if (focused)
            {
                page.UpdateLayout();
                if (FocusManager.FindFirstFocusableElement(added[0]) is Control first) first.Focus(FocusState.Programmatic);
                else page.Focus(FocusState.Programmatic);
            }
            next.Visibility = result.More ? Visibility.Visible : Visibility.Collapsed;
        }

        // Also retries. It stays through a failure, and with it the keyboard focus.
        next = Action("", Load);
        next.Visibility = Visibility.Collapsed;
        foreach (var item in new UIElement[] { count, rows, next }) content.Children.Add(item);
        return (page, note, Load);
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
