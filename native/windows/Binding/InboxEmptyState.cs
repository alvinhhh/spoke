namespace Spoke;

public static class InboxEmptyState
{
    // Call only for an unfiltered, empty Inbox. A cached empty page cannot prove the mailbox is clear.
    public static string Describe(MailPage? page, bool unavailable = false, bool syncing = false)
    {
        if (unavailable || page == null) return "Inbox status unavailable.";
        if (page.Offline) return "No inbox conversations on this device. Offline.";
        if (syncing) return "No inbox conversations on this device. Inbox is syncing.";
        if (page.Incomplete || page.More) return "No inbox conversations on this device. Inbox sync is incomplete.";
        return "Inbox clear.";
    }
}
