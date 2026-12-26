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
        foreach (var (location, link) in folderLinks)
        {
            if (link.Suffix is not { } badge || badge == outboxCount) continue;
            ulong unread = counts?.For(location.View) ?? 0;
            bool partial = counts?.Incomplete == true;
            string number = unread.ToString("N0");
            // Keep one coverage marker even if the local inbox has no unread mail yet.
            string marker = partial && (unread > 0 || location == Inbox) ? "*" : "";
            badge.Text = (unread == 0 ? "" : number) + marker;
            badge.Visibility = Shown(badge.Text.Length > 0);
            string help = counts == null ? "" : unread switch
            {
                0 => "No unread threads",
                1 => "1 unread thread",
                _ => $"{number} unread threads"
            };
            if (partial) help += " in cached mail. Count may be incomplete.";
            AutomationProperties.SetHelpText(link.Button, help);
            ToolTipService.SetToolTip(link.Button, partial ? help : null);
        }
    }
}
