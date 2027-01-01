using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Rectangle = Microsoft.UI.Xaml.Shapes.Rectangle;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly OpenActivitySession recentOpens = new();
    private readonly QuerySlot sidebarJumps = new();
    private readonly ScrollViewer opensScroll = new()
    {
        HorizontalScrollMode = ScrollMode.Disabled, HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Top, Visibility = Visibility.Collapsed
    };
    private readonly StackPanel activityRows = new() { Spacing = 2 };
    private OpenActivityRow[]? displayedActivity;
    private Button activityRefresh = null!;
    private ProgressBar activityProgress = null!;
    private TextBlock activityNote = null!, activityEmpty = null!;
    private Flyout? openActivityDetails;
    private bool OpensSelected => contextTabs.SelectedItem == opensTab;

    private void ResetOpenActivity()
    {
        sidebarJumps.Cancel();
        openActivityDetails?.Hide();
        openActivityDetails = null;
        recentOpens.Reset();
    }

    // Called on navigation and layout, but only a changed scope reads status.
    // Neither the timer nor mail sync refreshes activity at a service.
    private void RefreshOpenActivityScope()
    {
        if (mail == null || closing || work.IsCancellationRequested || accounts.Length == 0) return;
        if (!recentOpens.Select(mail, accounts, AccountId, work.Token)) return;
        _ = Run(recentOpens.Status);
    }

    private void SelectContextTab()
    {
        openActivityDetails?.Hide();
        openActivityDetails = null;
        bool opens = OpensSelected && recentOpens.Enabled;
        contactScroll.Visibility = Shown(!opens);
        opensScroll.Visibility = Shown(opens);
        if (opens)
        {
            contactReads.Cancel();
            CloseContactPreview();
            contactVisit = null;
            contactScroll.Content = null;
            DrawOpenActivity();
            if (contactVisible) _ = Run(recentOpens.Enter);
        }
        else
        {
            recentOpens.Leave();
            RefreshContextSidebar(contactVisible);
        }
    }

    private void DrawOpenActivity()
    {
        if (!recentOpens.Enabled)
        {
            openActivityDetails?.Hide();
            openActivityDetails = null;
            activityRows.Children.Clear();
            displayedActivity = null;
            if (OpensSelected) contextTabs.SelectedItem = contactTab;
            opensTab.Visibility = Visibility.Collapsed;
            return;
        }
        opensTab.Visibility = Visibility.Visible;
        if (!OpensSelected) return;
        if (opensScroll.Content == null) BuildOpenActivity();
        activityProgress.Visibility = Shown(recentOpens.Busy);
        activityNote.Text = recentOpens.Failed ? recentOpens.Rows.Length > 0
            ? "Couldn’t refresh. Showing cached activity." : "Couldn’t load activity. Try Refresh."
            : recentOpens.Partial ? "Some activity is unavailable." : "";
        activityNote.Visibility = Shown(activityNote.Text.Length > 0);
        activityEmpty.Visibility = Shown(recentOpens.Rows.Length == 0 && !recentOpens.Busy && !recentOpens.Failed);
        if (ReferenceEquals(displayedActivity, recentOpens.Rows)) return;
        var focused = activityRows.Children.OfType<FrameworkElement>().FirstOrDefault(row => HasFocus(row))?.Tag;
        openActivityDetails?.Hide();
        openActivityDetails = null;
        activityRows.Children.Clear();
        foreach (var row in recentOpens.Rows) activityRows.Children.Add(OpenActivityItem(row));
        displayedActivity = recentOpens.Rows;
        if (focused != null)
        {
            var replacement = activityRows.Children.OfType<FrameworkElement>().FirstOrDefault(row => Equals(row.Tag, focused)) as Control;
            if (replacement == null)
                replacement = activityRows.Children.OfType<Grid>().FirstOrDefault(row => Equals(row.Tag, focused))?.Children.OfType<Button>().FirstOrDefault();
            (replacement ?? activityRefresh).Focus(FocusState.Programmatic);
        }
    }

    private void BuildOpenActivity()
    {
        var title = Theme.Text("Recent opens", Theme.Strong);
        title.VerticalAlignment = VerticalAlignment.Center;
        activityRefresh = IconButton("\uE72C", "Refresh recent opens");
        activityRefresh.Width = activityRefresh.Height = 32;
        AutomationProperties.SetHelpText(activityRefresh, "Check image loads once");
        activityRefresh.Click += (_, _) => { if (!recentOpens.Busy) _ = Run(recentOpens.Refresh); };
        var header = new Grid { ColumnSpacing = 4, Margin = new(8, 0, 0, 0) };
        header.ColumnDefinitions.Add(new());
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(header, title, 0);
        Place(header, activityRefresh, 0, 1);
        var content = Column(12, header);
        content.Margin = new(10, 12, 10, 24);
        var limits = ActivityText("Image loads can come from proxies or scanners and don’t prove a message was read.");
        limits.Margin = new(8, 0, 8, 0);
        content.Children.Add(limits);

        activityProgress = new ProgressBar { IsIndeterminate = true, Height = 2, Margin = new(8, 0, 8, 0) };
        AutomationProperties.SetName(activityProgress, "Updating recent opens");
        content.Children.Add(activityProgress);
        activityNote = ActivityText("");
        activityNote.Margin = new(8, 0, 8, 0);
        content.Children.Add(activityNote);
        activityEmpty = ActivityText("No image loads recorded.");
        activityEmpty.Margin = new(8, 4, 8, 0);
        content.Children.Add(activityEmpty);
        content.Children.Add(activityRows);
        opensScroll.Content = content;
    }

    private static TextBlock ActivityText(string text, bool strong = false)
    {
        var label = Theme.Text(text, strong ? Theme.Strong : Theme.Secondary);
        label.TextWrapping = TextWrapping.Wrap;
        label.TextTrimming = TextTrimming.CharacterEllipsis;
        label.MaxLines = strong ? 2 : 3;
        return label;
    }

    private FrameworkElement OpenActivityItem(OpenActivityRow row)
    {
        var content = Column(4);
        if (row.Sample) content.Children.Add(ActivityText("Sample activity", strong: true));
        content.Children.Add(ActivityText(Named(row.Subject), strong: true));
        content.Children.Add(ActivityText(row.To));
        if (AccountId == null)
            content.Children.Add(ActivityText(accounts.First(a => a.Id == row.AccountId).Email));
        content.Children.Add(ActivityText("First image load " + When(row.FirstLoadAt)));
        content.Children.Add(ActivityText(row.LatestLoad(When)));
        var details = Column(8, ActivityText(Named(row.Subject), strong: true), ActivityText(row.To));
        if (row.Sample) details.Children.Add(ActivityText("Sample activity"));
        if (AccountId == null) details.Children.Add(ActivityText(accounts.First(a => a.Id == row.AccountId).Email));
        details.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle") });
        details.Children.Add(ActivityText("First image load " + When(row.FirstLoadAt)));
        details.Children.Add(ActivityText(row.LatestLoad(When)));
        details.MaxWidth = 280;
        var flyout = new Flyout { Content = details };
        flyout.Opening += (_, _) => openActivityDetails = flyout;
        var button = row.Conversation == null ? new Button { Flyout = flyout, Style = Theme.Get<Style>(Theme.Subtle) }
            : Action(Named(row.Subject), () => OpenActivityConversation(row), quiet: true);
        button.Content = content;
        button.Tag = (row.AccountId, row.EventId);
        button.Padding = new(8);
        button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        StyleContactButton(button);
        Name(button, (row.Sample ? "Sample activity · " : "") + Named(row.Subject) + " · " + row.To +
            " · First image load " + When(row.FirstLoadAt) + " · " + row.LatestLoad(When), "");
        ToolTipService.SetToolTip(button, row.Conversation == null ? "Image load details" : "Open conversation");
        if (row.Conversation == null) return button;
        var more = IconButton("\uE946", "Image load details");
        AutomationProperties.SetName(more, "Image load details for " + Named(row.Subject));
        more.Flyout = flyout;
        more.Width = more.Height = 28;
        more.VerticalAlignment = VerticalAlignment.Top;
        more.Margin = new(0, 7, 0, 0);
        var line = new Grid { Tag = (row.AccountId, row.EventId) };
        line.ColumnDefinitions.Add(new());
        line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(line, button, 0);
        Place(line, more, 0, 1);
        return line;
    }

    private Task OpenActivityConversation(OpenActivityRow row)
    {
        if (row.Conversation is not { } key) return Task.CompletedTask;
        mailKeys.ClaimActivation(ConsoleKey.Enter);
        var generation = recentOpens.Generation;
        return OpenSidebarConversation(key, () => OpensSelected && recentOpens.Generation == generation && recentOpens.Owns(row),
            ct => mail.OpenActivityConversation(row, ct));
    }

    private async Task OpenSidebarConversation(ThreadKey key, Func<bool> owns, Func<CancellationToken, Task<Row?>> lookup,
        bool fromPreview = false)
    {
        if (dialog != null || closing || !owns()) return;
        var store = mail;
        var owner = accounts.FirstOrDefault(account => account.Id == key.AccountId);
        if (owner == null) return;
        var editor = composer;
        var origin = (results.Generation, results.SelectionVersion, AccountId, place, Query);
        var input = navigationInput;
        var source = sidebarJumps.Start();
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(source.Token, work.Token);
        bool Active() => sidebarJumps.Active(source) && !linked.IsCancellationRequested && !closing && store == mail &&
            accounts.Contains(owner) && dialog == null && input == navigationInput;
        bool Before() => Active() && (composer == null || composer == editor) && contactVisible && owns() &&
            origin == (results.Generation, results.SelectionVersion, AccountId, place, Query);
        Func<bool> current = Before;
        try
        {
            if (!Before() || !await Leave(Before) || !Before() || composer != null) return;
            var cached = await lookup(linked.Token);
            if (!Before() || composer != null) return;
            if (cached == null)
            {
                Notify(fromPreview ? "This conversation changed or is no longer available." : "This conversation is no longer cached.");
                return;
            }
            if (cached.Key != key) throw new MailException("wrongAccount");

            // Keep Back in the same list or search if it already contains this conversation.
            var target = fromPreview ? Rows.FirstOrDefault(entry => entry.Thread == key && entry.Source is Row) : null;
            if (target == null)
            {
                chosen = key.AccountId;
                ForgetOtherAccountUndo(chosen);
                var destination = Places.First(item => item.Kind == Kind.Mail && item.View == (cached.Folder == "trash" ? View.Trash : View.All));
                Select(destination);
                var loading = Load(reset: true, jump: key);
                var position = (results.Generation, results.SelectionVersion);
                current = () => Active() && (AccountId == key.AccountId || accounts.Length == 1 && AccountId == null) &&
                    place == destination && Query == "" && composer == null &&
                    position == (results.Generation, results.SelectionVersion);
                if (!await loading || !current()) return;
                target = Rows.FirstOrDefault(entry => entry.Thread == key);
                if (target == null) { Notify("This conversation is no longer available."); return; }
            }
            if (Query == "" && place.Kind == Kind.Mail && place.View is View.All or View.Trash) sidebarThread = key;
            contactFocus = null;
            CloseSidebarOverlays();
            var navigation = results.Generation;
            current = () => Active() && composer == null && results.Generation == navigation &&
                list.SelectedItems.Count == 1 && Selected?.Thread == key;
            await OpenEntry(target, current);
        }
        catch (Exception) when (!current()) { }
        catch (MailException e) when (e.Code == "unavailable") { Notify("This conversation is no longer cached."); }
        finally { sidebarJumps.Finish(source); }
    }

    // Settings closes before opening the same sidebar used by the inbox.
    private async Task ShowRecentOpens(Account account)
    {
        if (!accounts.Contains(account) || closing) return;
        var store = mail;
        if (!MailShown) await CloseSettings();
        if (store != mail || closing || !accounts.Contains(account)) return;
        if (AccountId != account.Id && accounts.Length > 1) await ShowMailbox(account.Id);
        if (store != mail || closing || !accounts.Contains(account)) return;
        var wanted = (AccountId, accounts, work.Token);
        RefreshOpenActivityScope();
        await recentOpens.Status();
        if (store != mail || closing || wanted != (AccountId, accounts, work.Token) || !accounts.Contains(account) || !recentOpens.Enabled) return;
        bool openedSidebar = !contextView.IsPaneOpen;
        if (openedSidebar) ToggleContextSidebar();
        if (!OpensSelected) contextTabs.SelectedItem = opensTab;
        else if (!openedSidebar && contactVisible) await recentOpens.Enter();
        Enter(contextTabs);
    }
}
