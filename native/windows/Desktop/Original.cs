using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// The message a reply answers. File contents are fetched only on Save and stay out of the draft.
internal sealed partial class Workspace
{
    private readonly QuerySlot originals = new();

    private async Task ShowOriginal()
    {
        if (dialog != null || composer is not Editing open || open.Session.Current is not { ThreadId: string thread } draft) return;
        var source = originals.Start();
        // Typing goes on meanwhile. A save can move the text to a copy, and that is another draft.
        bool Current() => !closing && composer == open && originals.Active(source) && open.Session.Current.Id == draft.Id;
        try
        {
            var original = await mail.ReplySource(new(draft.AccountId, thread), draft.Id, source.Token);
            if (!Current() || dialog != null) return;
            var message = original.Message;
            var content = Column(4, Theme.Text(Named(message.Subject), Theme.Strong),
                ModelText("From " + (message.SenderName.Length > 0 && message.SenderName != message.From
                    ? $"{message.SenderName} <{message.From}>" : message.From)),
                Theme.Text(When(message.At), Theme.Secondary));
            if (original.NewerNotice.Length > 0) content.Children.Add(Theme.Text(original.NewerNotice));
            if (message.Labels.Contains("spoke:body-unavailable")) content.Children.Add(Theme.Text("Part of this message is unavailable."));
            var body = ModelText(message.Body.Length == 0 ? "(Empty)" : message.Body);
            body.Margin = new(0, 8, 0, 0);
            content.Children.Add(body);
            foreach (var row in AttachmentRows(message, Current)) content.Children.Add(row);
            // With the focus here, the arrow and page keys scroll. Esc closes only the dialog.
            var page = ModelPage(content);
            page.IsTabStop = true;
            AutomationProperties.SetName(page, "Original message");
            var viewer = new ContentDialog
            {
                Title = "Original message", Content = page, CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close
            };
            viewer.Opened += (_, _) => page.Focus(FocusState.Programmatic);
            // The editor can close below the dialog, such as when its mailbox is removed.
            using var ended = source.Token.Register(viewer.Hide);
            await Show(viewer);
            // The menu that opened this is gone, so the focus would have nowhere to return to.
            if (Current()) open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!Current()) { }
        finally { originals.Finish(source); }
    }
}
