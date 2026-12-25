using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Spoke.Desktop;

// The message a reply answers, and separately the conversation around it. File contents are fetched only on Save and stay out of the draft.
internal sealed partial class Workspace
{
    private readonly QuerySlot originals = new();

    private async Task ShowOriginal()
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
            ContentDialog viewer;
            var unknown = "";
            try { viewer = OriginalViewer(await store.ReplySource(key, draft.Id, source.Token), Current); }
            // An older version may not have stored which message was answered. No other message may stand in for it.
            catch (MailException e) when (e.Code is "originalGone" or "originalChanged")
            {
                unknown = "The original message couldn’t be identified.";
                viewer = new()
                {
                    Title = "Original message unavailable", PrimaryButtonText = ReviewLabel, CloseButtonText = "Close",
                    DefaultButton = ContentDialogButton.Close,
                    Content = Theme.Text(e.Message)
                };
            }
            if (!Current() || dialog != null) return;
            // The editor can close below the dialog, such as when its mailbox is removed.
            ContentDialogResult choice;
            using (source.Token.Register(viewer.Hide)) choice = await Show(viewer);
            if (choice == ContentDialogResult.Primary && Current() && dialog == null)
                await ReviewConversation(store, key, draft.Id, unknown, Current, source.Token);
            // The menu that opened this is gone, so the focus would have nowhere to return to.
            if (!closing && composer == open && dialog == null) open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!Current()) { }
        finally { originals.Finish(source); }
    }

    private const string ReviewLabel = "Review conversation";

    private ContentDialog OriginalViewer(ReplySource original, Func<bool> current)
    {
        var message = original.Message;
        var content = Column(4, Theme.Text(Named(message.Subject), Theme.Strong), ModelText("From " + Sender(message)),
            Theme.Text(When(message.At), Theme.Secondary));
        if (original.NewerNotice.Length > 0) content.Children.Add(Theme.Text(original.NewerNotice));
        AddText(content, message, current);
        // With the focus here, the arrow and page keys scroll. Esc closes only the dialog.
        var page = ModelPage(content);
        page.IsTabStop = true;
        AutomationProperties.SetName(page, "Original message");
        var viewer = new ContentDialog
        {
            Title = "Original message", Content = page, PrimaryButtonText = ReviewLabel,
            CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close
        };
        viewer.Opened += (_, _) => page.Focus(FocusState.Programmatic);
        return viewer;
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
    private async Task ReviewConversation(Mail store, ThreadKey key, string draftId, string unknown, Func<bool> current, CancellationToken ended)
    {
        using var reads = CancellationTokenSource.CreateLinkedTokenSource(ended);
        var ct = reads.Token;
        bool visible = true;
        bool Live() => visible && current();

        var rows = Column(8);
        var note = DialogNote();
        var count = Theme.Text("", Theme.Secondary);
        AutomationProperties.SetLiveSetting(count, AutomationLiveSetting.Polite);
        var content = Column(12);
        if (unknown.Length > 0) content.Children.Add(Theme.Text(unknown));
        var page = ModelPage(content);
        page.IsTabStop = true;
        AutomationProperties.SetName(page, "Conversation, newest message first");
        var viewer = new ContentDialog
        {
            Title = "Cached conversation", Content = Column(8, note, page), CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close
        };

        Button next = null!;
        Message? last = null;
        async Task Load()
        {
            if (!visible) return;
            if (!current()) { viewer.Hide(); return; }
            var before = count.Text;
            Say(note, "");
            count.Text = "Loading messages…";
            ConversationPage result;
            try { result = await store.ReplyConversation(key, draftId, last, ct); }
            catch (Exception e)
            {
                if (!visible) return;
                if (!current()) { viewer.Hide(); return; }
                // The place to go on is no longer valid, so the next attempt begins at the newest message.
                if (e is MailException { Code: "conversationChanged" or "wrongAccount" }) last = null;
                count.Text = before;
                next.Content = "Try again";
                next.Visibility = Visibility.Visible;
                Say(note, Explain(e), InfoBarSeverity.Error);
                return;
            }
            if (!visible) return;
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
        viewer.Opened += (_, _) =>
        {
            page.Focus(FocusState.Programmatic);
            _ = Run(Load);
        };
        try
        {
            using (ct.Register(viewer.Hide)) await Show(viewer);
        }
        finally
        {
            visible = false;
            reads.Cancel();
        }
    }

    private Expander ConversationRow(Message message, bool expanded, Func<bool> current)
    {
        var from = Theme.Text(Sender(message), Theme.Strong);
        // The whole row is the heading.
        AutomationProperties.SetHeadingLevel(from, AutomationHeadingLevel.None);
        var content = Column(4, ModelText(Named(message.Subject)),
            Theme.Text("To " + string.Join(", ", message.To), Theme.Secondary));
        if (message.Cc.Length > 0) content.Children.Add(Theme.Text("Cc " + string.Join(", ", message.Cc), Theme.Secondary));
        AddText(content, message, current);
        var row = new Expander
        {
            Header = Column(0, from, Theme.Text(When(message.At), Theme.Secondary)), Content = content, IsExpanded = expanded,
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
        };
        AutomationProperties.SetName(row, $"{Sender(message)}, {When(message.At)}");
        AutomationProperties.SetHeadingLevel(row, AutomationHeadingLevel.Level2);
        return row;
    }
}
