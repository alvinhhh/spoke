using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly QuerySlot inboxReads = new();
    private (Mail Store, string? Account, CancellationToken Lifetime)? inboxScope;
    private long? inboxRevision;
    private bool inboxDirty;
    private InboxCounts? displayedCounts;
    private Button inboxFilter = null!;

    private static TextBlock UnreadBadge()
    {
        var badge = Theme.Text("", Theme.Secondary);
        badge.Visibility = Visibility.Collapsed;
        badge.HorizontalAlignment = HorizontalAlignment.Right;
        badge.TextWrapping = TextWrapping.NoWrap;
        AutomationProperties.SetAccessibilityView(badge, AccessibilityView.Raw);
        return badge;
    }

    private void ResetInboxCounts()
    {
        inboxReads.Cancel();
        inboxScope = null;
        inboxRevision = null;
        inboxDirty = true;
        ShowInboxCounts(null);
    }

    // Page loads and Poll can report the same change. Keep this cursor separate
    // from Poll's so a sidebar read never consumes a conversation update.
    private void RefreshInboxCounts(long? revision = null)
    {
        if (closing || mail == null || work.IsCancellationRequested || accounts.Length == 0) return;
        var scope = (mail, AccountId, work.Token);
        if (inboxScope != scope)
        {
            ResetInboxCounts();
            inboxScope = scope;
        }
        if (revision is long next && (inboxRevision == null || next > inboxRevision))
        {
            inboxRevision = next;
            inboxDirty = true;
        }
        if (!inboxDirty) return;
        if (!mailboxView.IsPaneOpen)
        {
            inboxReads.Cancel();
            ShowInboxCounts(null);
            return;
        }
        inboxDirty = false;
        _ = ReadInboxCounts(mail, AccountId, inboxReads.Start());
    }

    private async Task ReadInboxCounts(Mail store, string? account, CancellationTokenSource source)
    {
        using var read = CancellationTokenSource.CreateLinkedTokenSource(source.Token, work.Token);
        bool Current() => inboxReads.Active(source) && !read.IsCancellationRequested &&
            !closing && mail == store && AccountId == account;
        try
        {
            await Task.Delay(150, read.Token);
            if (!Current()) return;
            var counts = await store.InboxCounts(account, read.Token);
            if (Current()) ShowInboxCounts(counts);
        }
        catch (Exception) when (!Current()) { }
        catch (Exception)
        {
            // A failed count should never interrupt reading or leave stale numbers.
            ShowInboxCounts(null);
        }
        finally { inboxReads.Finish(source); }
    }

    private void ShowInboxCounts(InboxCounts? counts)
    {
        if (displayedCounts == counts) return;
        displayedCounts = counts;
        RefreshInboxFilter();
        foreach (var (location, link) in folderLinks)
        {
            if (link.Suffix is not { } badge || badge == outboxCount) continue;
            var (text, help) = counts?.Badge(location.View) ?? ("", "");
            badge.Text = text;
            badge.Visibility = Shown(text.Length > 0);
            AutomationProperties.SetHelpText(link.Button, help);
            ToolTipService.SetToolTip(link.Button, counts?.Incomplete == true ? help : null);
        }
    }

    private (InboxCounts? Counts, bool Filtered)? inboxFilterState;
    private void RefreshInboxFilter()
    {
        // Layout and selection updates also refresh the folder links.
        if (inboxFilterState == (displayedCounts, UnreadOnly)) return;
        inboxFilterState = (displayedCounts, UnreadOnly);
        var (text, help) = displayedCounts?.Badge(View.Inbox) ?? ("", "");
        var inbox = folderLinks[Inbox].Button;
        AutomationProperties.SetHelpText(inbox, help);
        // Clearing the filter must remain possible after the last unread thread leaves.
        string action = UnreadOnly ? "Show full inbox" : "Show unread mail in Inbox";
        inboxFilter.Content = UnreadOnly ? "×" : text;
        inboxFilter.Visibility = Shown(UnreadOnly || text.Length > 0);
        AutomationProperties.SetName(inboxFilter, action);
        AutomationProperties.SetHelpText(inboxFilter, help);
        ToolTipService.SetToolTip(inboxFilter, help.Length > 0 ? $"{action} · {help}" : action);
    }
}
