using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    // Only the engine counts the mailbox. A filter, partial page or unified inbox cannot earn a day.
    private int trackingRevision;
    private ((Mail, Account[], string?, long, long) Key, long Started, InboxConfirmation Answers)? inboxCheck;

    // An answer holds for this mailbox view, page and sync only. A later one never uses it.
    private (Mail, Account[], string?, long, long) InboxKey(MailPage page) => (mail, accounts, AccountId, page.Version, pump.Revision);

    private bool InboxUnavailable()
    {
        var scope = Scope.ToArray();
        return scope.Length == 0 || scope.Any(account => pump.Problem(account.Id) != null || pump.PausedUntil(account.Id) != null);
    }

    // The timer reloads an empty Inbox every few seconds. Ask again only after a change or a sync,
    // or after a minute because the engine's answer also depends on how recent the last full refresh is.
    private void CheckInbox(MailPage page)
    {
        InboxConfirmation? check = null;
        var scope = Scope.ToArray();
        if (!Rows.Any() && InboxEmptyState.NeedsConfirmation(page, InboxUnavailable(), pump.Syncing))
        {
            var key = InboxKey(page);
            if (inboxCheck is { } known && known.Key == key && !known.Answers.Abandoned &&
                (!known.Answers.Finished || Environment.TickCount64 - known.Started < 60_000)) return;
            check = new(scope.Length);
            inboxCheck = (key, Environment.TickCount64, check);
        }
        _ = RecordInbox(mail, scope, check);
    }

    private InboxConfirmation? ConfirmedInbox(MailPage? page) =>
        page != null && !changes.Busy && inboxCheck is { } check && check.Key == InboxKey(page) ? check.Answers : null;

    private async Task RecordInbox(Mail store, Account[] scope, InboxConfirmation? check)
    {
        int revision = trackingRevision;
        await InboxConfirmation.Ask(store, scope, check,
            () => ShowingInboxCoverage && inboxCheck is { } active && active.Answers == check && active.Key == InboxKey(coverageResult!.Value.Page!),
            async account => await Task.Run(() => vault.TracksInbox(account)) && revision == trackingRevision,
            account => !closing && store == mail && accounts.Contains(account));
        if (check?.Finished == true) RefreshInboxCoverage();
    }

    private async Task ShowAchievements(MailboxTool tool)
    {
        static TextBlock Text(string text, string style = Theme.Body)
        {
            var block = Theme.Text(text, style);
            block.TextWrapping = TextWrapping.Wrap;
            return block;
        }

        static string Days(uint days) => days == 1 ? "1 day" : $"{days:N0} days";

        static Grid Row(string label, string value)
        {
            var row = new Grid { ColumnSpacing = 12, ColumnDefinitions = { new(), new() } };
            var detail = Text(value, "InkTextStyle");
            detail.TextAlignment = TextAlignment.Right;
            Grid.SetColumn(detail, 1);
            row.Children.Add(Text(label));
            row.Children.Add(detail);
            return row;
        }

        var action = AchievementAction.Status;
        while (tool.Current())
        {
            trackingRevision++;
            var state = await tool.Store.Achievements(tool.Id, action, DateTimeOffset.Now);
            if (!tool.Current()) return;
            await Task.Run(() => vault.RememberTracking(tool.Account, state.Enabled));
            if (!tool.Current()) return;
            var account = Text(tool.Email, Theme.Strong);
            var status = !state.Enabled && state.Days > 0 ? "Tracking is off."
                : !state.Enabled ? "Count days when this account’s full inbox reaches zero on this device."
                : !state.Complete ? "Waiting for a full inbox sync."
                : state.InboxCount == 0 ? "Inbox empty" : $"{state.InboxCount:N0} in inbox";
            var summary = Column(4, account, Text(status));
            var body = Column(14, summary);
            var showProgress = state.Enabled || state.Days > 0;
            if (showProgress)
            {
                if (state.Today) summary.Children.Add(Text("Today counted", Theme.Secondary));
                body.Children.Add(Column(4,
                    Row("Days at zero", $"{state.Days:N0}"),
                    Row("Current streak", Days(state.Streak)),
                    Row("Best streak", Days(state.Best))));
                if (state.Milestones.Length > 0)
                {
                    var milestones = Column(6, Text("Milestones", Theme.Strong));
                    foreach (var group in state.Milestones.GroupBy(m => m.Earned).OrderByDescending(g => g.Key))
                        milestones.Children.Add(Column(2, Text(group.Key ? "Earned" : "Not earned", Theme.Secondary),
                            Text(string.Join(", ", group.Select(m => Days(m.Days))))));
                    body.Children.Add(milestones);
                }
            }
            var scroll = new ScrollViewer
            {
                Content = body, MaxHeight = 420, MaxWidth = DialogWidth, IsTabStop = false,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new Thickness(0, 0, 12, 0)
            };
            AutomationProperties.SetLabeledBy(scroll, account);
            scroll.RegisterPropertyChangedCallback(ScrollViewer.ScrollableHeightProperty, static (sender, _) =>
            {
                var viewer = (ScrollViewer)sender;
                viewer.IsTabStop = viewer.ScrollableHeight > 0;
            });
            var result = await Show(new()
            {
                Title = "Inbox achievements", Content = scroll,
                PrimaryButtonText = state.Enabled ? "Turn off" : "Turn on",
                SecondaryButtonText = showProgress ? "Reset…" : "", CloseButtonText = "Done",
                DefaultButton = ContentDialogButton.Close
            });
            if (result == ContentDialogResult.None || !tool.Current()) return;
            if (result == ContentDialogResult.Secondary)
            {
                action = await Ask("Reset inbox achievements?", Text($"Erase progress for {tool.Email} and turn off tracking? This can’t be undone."),
                    "Reset", safe: false) ? AchievementAction.Reset : AchievementAction.Status;
            }
            else action = state.Enabled ? AchievementAction.Disable : AchievementAction.Enable;
        }
    }
}
