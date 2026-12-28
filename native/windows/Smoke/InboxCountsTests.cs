using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class InboxCountsTests
{
    public static async Task Run()
    {
        var script = new Script().On("inboxCounts", request => request.TryGetProperty("accountId", out _)
            ? new { inbox = 0, important = 0, needsReply = 0, waiting = 0, newsletters = 0, incomplete = false }
            : new { inbox = 15, important = 2, needsReply = 3, waiting = 4, newsletters = 6, incomplete = true });
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        var all = await mail.InboxCounts();
        That(all.Incomplete && all.For(View.Inbox) == 15 && all.For(View.Important) == 2 &&
            all.For(View.NeedsReply) == 3 && all.For(View.Waiting) == 4 && all.For(View.Newsletters) == 6,
            "Each mailbox uses its own unread thread count even when coverage is partial");
        var empty = await mail.InboxCounts("work");
        That(empty == new InboxCounts(0, 0, 0, 0, 0, false),
            "An empty mailbox has complete zero counts");
        That(empty.Badge(View.Inbox) == ("", "No unread threads"), "A complete zero needs no badge");
        var partial = empty with { Incomplete = true };
        That(partial.Badge(View.Inbox) == ("*", "No unread threads in cached mail. Count may be incomplete.") &&
            partial.Badge(View.Important).Text == "", "An incomplete zero keeps just the Inbox coverage marker");
        That((partial with { Inbox = 1 }).Badge(View.Inbox) == ("1*", "1 unread thread in cached mail. Count may be incomplete."),
            "A positive partial count keeps its qualification");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"inboxCounts"}""",
            """{"op":"inboxCounts","accountId":"work"}"""
        ]), "Unified counts omit the account and one request covers all five views");

        script.On("list", _ => new MailPage([], false, false, false, 1));
        await mail.List("work", View.UnreadInbox, "", offset: 50);
        await mail.List("work", View.Inbox, "");
        await mail.List(null, View.UnreadInbox, "");
        That(engine.Calls.Skip(2).Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"list","accountId":"work","view":"unreadInbox","query":"","limit":50,"offset":50}""",
            """{"op":"list","accountId":"work","view":"inbox","query":"","limit":50,"offset":0}""",
            """{"op":"list","view":"unreadInbox","query":"","limit":50,"offset":0}"""
        ]), "Unread inbox pages and the full inbox keep their account scope without a global query");

        using var cancel = new CancellationTokenSource();
        using var released = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        script.Canceled = _ => released.Set();
        script.On("inboxCounts", _ =>
        {
            entered.SetResult();
            That(released.Wait(TimeSpan.FromSeconds(10)), "Cancellation reaches the old mailbox read");
            return all;
        });
        var pending = mail.InboxCounts("work", cancel.Token);
        await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
        cancel.Cancel();
        await Canceled(pending);
    }
}
