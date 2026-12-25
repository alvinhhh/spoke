using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    // Only the engine counts the mailbox. A filter, partial page or unified inbox cannot earn a day.
    private int trackingRevision;

    private async Task RecordInbox(Mail store, Account[] scope)
    {
        int revision = trackingRevision;
        foreach (var account in scope)
        {
            try
            {
                if (!await Task.Run(() => vault.TracksInbox(account))) continue;
                if (closing || store != mail || revision != trackingRevision || !accounts.Contains(account)) return;
                await store.Achievements(account.Id, AchievementAction.Status, DateTimeOffset.Now);
            }
            // This optional check must not interrupt reading mail or replace an Undo notice.
            catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
        }
    }

    private async Task ShowAchievements(MailboxTool tool)
    {
        var action = AchievementAction.Status;
        while (tool.Current())
        {
            trackingRevision++;
            var state = await tool.Store.Achievements(tool.Id, action, DateTimeOffset.Now);
            if (!tool.Current()) return;
            await Task.Run(() => vault.RememberTracking(tool.Account, state.Enabled));
            if (!tool.Current()) return;
            var body = Column(10, Theme.Text(tool.Email, Theme.Strong));
            if (!state.Enabled)
                body.Children.Add(Theme.Text("Off. Turn on to count days when this mailbox’s full inbox reaches zero on this device."));
            else if (!state.Complete)
                body.Children.Add(Theme.Text("Inbox still syncing. Today’s empty inbox can only be counted after sync completes."));
            else
                body.Children.Add(Theme.Text(state.InboxCount == 0 ? "Inbox empty" :
                    state.InboxCount == 1 ? "1 in inbox" : $"{state.InboxCount:N0} in inbox", "InkTextStyle"));
            if (state.Enabled || state.Days > 0)
            {
                if (state.Today) body.Children.Add(Theme.Text("Today counted", Theme.Secondary));
                body.Children.Add(Theme.Text($"Days at zero   {state.Days:N0}\nCurrent streak   {state.Streak:N0}\nBest streak   {state.Best:N0}"));
                if (state.Milestones.Length > 0)
                {
                    body.Children.Add(Theme.Text("Milestones", Theme.Strong));
                    foreach (var m in state.Milestones)
                        body.Children.Add(Theme.Text((m.Days == 1 ? "1 day" : $"{m.Days:N0} days") + (m.Earned ? " · Earned" : " · Not earned"),
                            m.Earned ? "InkTextStyle" : Theme.Secondary));
                }
            }
            var result = await Show(new()
            {
                Title = "Inbox achievements", Content = new ScrollViewer { Content = body, MaxHeight = 420, MinWidth = DialogWidth },
                PrimaryButtonText = state.Enabled ? "Turn off" : "Turn on",
                SecondaryButtonText = state.Enabled || state.Days > 0 ? "Reset…" : "", CloseButtonText = "Done"
            });
            if (result == ContentDialogResult.None || !tool.Current()) return;
            if (result == ContentDialogResult.Secondary)
            {
                action = await Ask("Reset inbox achievements?", $"Erase progress for {tool.Email} and turn off tracking? This can’t be undone.",
                    "Reset", safe: false) ? AchievementAction.Reset : AchievementAction.Status;
            }
            else action = state.Enabled ? AchievementAction.Disable : AchievementAction.Enable;
        }
    }
}
