using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MessageLoadTests
{
    private static readonly Account Owner = new("work", "gmail", "kim@work.example", "Kim", [], "", false);
    private static readonly ThreadKey Key = new("work", "conversation");
    private static readonly Message Partial = new("work", "earlier", "conversation", "", "", [], "sam@example.org", "Sam",
        ["kim@work.example"], [], "", "Meeting", "Retained text", 123, true, false, "inbox",
        ["UNREAD", "spoke:body-unavailable"], [], "000123");

    internal static async Task Requests()
    {
        foreach (var (provider, revision, field, changed) in new[]
        {
            ("gmail", "000123", "token", 1), ("graph", "opaque/+=", "token", 0),
            ("imap", "", "appPassword", 1), ("pop3", "", "appPassword", 0), ("imap", "r2", "appPassword", 0)
        })
        {
            int calls = 0;
            await using var mail = new Mail(new Script().On("loadMessage", request =>
            {
                calls++;
                That(request.EnumerateObject().Count() == 6 && request.GetProperty(field).GetString() == "synthetic" &&
                    request.GetProperty("accountId").GetString() == "work" && request.GetProperty("threadId").GetString() == "conversation" &&
                    request.GetProperty("messageId").GetString() == "earlier" && request.GetProperty("messageRevision").GetString() == revision,
                    "Send one credential and the exact message revision for " + provider);
                return new { more = false, changed };
            }));
            var result = await mail.LoadMessage(Owner with { Provider = provider }, Key, Partial with { Revision = revision }, "synthetic");
            That(calls == 1 && !result.More && result.Changed == changed, "Cached and newly downloaded messages both succeed");
        }
    }

    internal static async Task Refused()
    {
        int calls = 0;
        string code = "syncBusy";
        await using var mail = new Mail(new Script().On("loadMessage", _ =>
        {
            calls++;
            throw new MailException(code);
        }));
        foreach (var account in new[] { Owner with { Sample = true }, Owner with { Provider = "other" }, Owner with { Id = "home" } })
            await Fails("conflict", () => mail.LoadMessage(account, Key, Partial, "synthetic"));
        foreach (var message in new[]
        {
            Partial with { Labels = [] }, Partial with { Folder = "drafts" }, Partial with { Id = " " },
            Partial with { AccountId = "home" }, Partial with { ThreadId = "other" }, Partial with { Revision = "" }
        })
        {
            That(!Mail.CanLoadMessage(Owner, Key, message), "Do not offer to load an invalid or complete message");
            await Fails("conflict", () => mail.LoadMessage(Owner, Key, message, "synthetic"));
        }
        await Fails("unauthorized", () => mail.LoadMessage(Owner, Key, Partial, ""));
        That(calls == 0, "Rejected sources and missing credentials never reach the engine");
        foreach (string failure in new[] { "syncBusy", "conflict", "unavailable", "unauthorized", "rateLimited" })
        {
            code = failure;
            int before = calls;
            await Fails(code, () => mail.LoadMessage(Owner, Key, Partial, "synthetic"));
            That(calls == before + 1, "A failed download does not retry");
        }
    }

    internal static async Task CanceledWhileWaiting()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        int loads = 0;
        await using var mail = new Mail(new Script().On("checkReplies", _ =>
        {
            started.SetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "The reader left while a refresh held the lane");
            return new SyncPage(false, 0);
        }).On("loadMessage", _ => new SyncPage(false, ++loads)));
        var refresh = mail.CheckReplies(Owner, "synthetic");
        try
        {
            await started.Task;
            using var visit = new CancellationTokenSource();
            var loading = mail.LoadMessage(Owner, Key, Partial, "synthetic", visit.Token);
            visit.Cancel();
            await Canceled(loading);
        }
        finally { release.Set(); }
        await refresh;
        That(loads == 0, "A canceled read never starts after the refresh finishes");
    }
}
