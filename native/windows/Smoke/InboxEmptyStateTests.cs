using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class InboxEmptyStateTests
{
    public static Task Run()
    {
        var complete = new MailPage([], false, false, false, 1);
        That(InboxEmptyState.Describe(complete) == "Inbox clear.", "a complete empty Inbox is clear");
        That(InboxEmptyState.Describe(complete with { Incomplete = true }) ==
            "No inbox conversations on this device. Inbox sync is incomplete.", "an incomplete mailbox cannot be declared clear");
        That(InboxEmptyState.Describe(complete with { More = true }) ==
            "No inbox conversations on this device. Inbox sync is incomplete.", "another page prevents a completion claim");
        That(InboxEmptyState.Describe(complete with { Offline = true }) ==
            "No inbox conversations on this device. Offline.", "offline mail is explicitly limited to this device");
        That(InboxEmptyState.Describe(complete, syncing: true) ==
            "No inbox conversations on this device. Inbox is syncing.", "a running sync prevents a completion claim");
        That(InboxEmptyState.Describe(complete, unavailable: true) == "Inbox status unavailable." &&
            InboxEmptyState.Describe(null) == "Inbox status unavailable.", "inaccessible or missing pages do not imply an empty mailbox");
        That(InboxEmptyState.Describe(complete with { Offline = true, Incomplete = true }, unavailable: true, syncing: true) ==
            "Inbox status unavailable.", "inaccessible state takes precedence");
        return Task.CompletedTask;
    }
}
