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
            switch (await ReviewText(open, proposal, source.Token))
            {
                case Reviewed.Stale: Stale(); break;
                case Reviewed.Kept: await open.Session.Reject(proposal); break;
            }
        }
        catch (Exception) when (!suggestions.Active(source)) { notice.IsOpen = false; }
        finally { suggestions.Finish(source); }
    }

    // Undo swaps the two texts, so what was written after the replacement can be brought back the same way.
    private void OfferText(Editing open, string before) => Offer("Message replaced.", async () =>
    {
        var id = open.Session.Current.Id;
        if (composer?.Session.Current.Id != id)
            await Edit(await mail.OpenDraft(open.Account.Id, id, Seen(open.Account.Id, id, open.Session.Saved)), open.Origin);
        if (composer is not Editing now || now.Session.Current.Id != id) return;
        now.Session.Capture();
        var replaced = now.Session.Current.Body;
        now.Session.Edit(d => d with { Body = before });
        OfferText(now, replaced);
    });

    private void Stale() => Notify("The draft or conversation changed, so the suggestion was not used. Ask for a new one.", InfoBarSeverity.Warning);

    // Text set on a control settles on the next dispatcher turn.
    private Task Dispatched()
    {
        var done = new TaskCompletionSource();
        DispatcherQueue.TryEnqueue(() => done.SetResult());
        return done.Task;
    }
}
