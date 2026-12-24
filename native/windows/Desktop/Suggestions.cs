using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly QuerySlot suggestions = new();

    private async Task<bool> AllowLocal(string accountId)
    {
        if ((await mail.Status(accountId)).LocalAI) return true;
        if (!await Ask("Turn on local suggestions?", $"For {Owner(accountId).Email}, Spoke reads the open conversation and your draft text on this device. " +
            "It uses no attachments, no cloud model and costs nothing. You can turn this off in Settings.", "Turn on")) return false;
        await mail.SetLocalAI(accountId, true);
        return true;
    }

    // Every source opens in place, so a suggestion can be checked against the messages it came from.
    private static ScrollViewer ReviewContent(Message[] sources, params UIElement[] items)
    {
        var content = Column(12, items);
        content.Children.Add(Theme.Text(sources.Length == 0 ? "Based on your draft only" : "Based on", Theme.Strong));
        foreach (var message in sources)
            content.Children.Add(new Expander
            {
                Header = Theme.Text($"{message.From}, {When(message.At)}"), Content = Theme.Text(message.Body),
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
            });
        return new() { Content = content, Padding = new(0, 0, 16, 0) };
    }

    private async Task Suggest()
    {
        if (composer is not Editing open || !await AllowLocal(open.Account.Id) || composer != open) return;
        var wish = Input("What should the message say?");
        if (!await Ask("Suggest text", wish, "Suggest") || composer != open) return;
        var source = suggestions.Start();
        try
        {
            Notify("Writing a suggestion on this device…", action: "Cancel", run: () => { suggestions.Cancel(); notice.IsOpen = false; return Task.CompletedTask; });
            var proposal = await open.Session.Suggest(wish.Text.Trim(), source.Token);
            notice.IsOpen = false;
            if (composer != open || !await open.Session.IsCurrent(proposal, source.Token)) { Stale(); return; }

            var text = new TextBox { AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, Text = proposal.Result.Text, MinHeight = 120 };
            AutomationProperties.SetName(text, "Suggested message");
            await Dispatched();
            var offered = text.Text;
            var before = Theme.Text(proposal.Original.Body.Length > 0 ? proposal.Original.Body : "(Empty)");
            bool replace = await Ask("Review the suggestion", ReviewContent(Review.Sources(proposal.Result, proposal.Thread),
                Theme.Text("Suggested message", Theme.Strong), text, Theme.Text("Your current message", Theme.Strong), before),
                "Replace my message", "Keep my message", safe: false);
            if (!replace || composer != open) { await open.Session.Reject(proposal); return; }
            var edited = text.Text == offered ? null : text.Text.ReplaceLineEndings("\n");
            if (!await open.Session.Apply(proposal, edited, source.Token)) { Stale(); return; }
            Offer("Message replaced.", async () =>
            {
                if (composer != open) await Edit(await DraftSession.Recreate(mail, proposal.Original, open.Session.Sender));
                else open.Session.Edit(d => d with { Body = proposal.Original.Body });
            });
            open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!suggestions.Active(source)) { notice.IsOpen = false; }
        finally { suggestions.Finish(source); }
    }

    private void Stale() => Notify("The draft or conversation changed, so the suggestion was not used. Ask for a new one.", InfoBarSeverity.Warning);

    // Text set on a control settles on the next dispatcher turn.
    private Task Dispatched()
    {
        var done = new TaskCompletionSource();
        DispatcherQueue.TryEnqueue(() => done.SetResult());
        return done.Task;
    }
}
