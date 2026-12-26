using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ContactTests
{
    public static async Task Run()
    {
        var key = new ThreadKey("work", "current");
        var other = new ContactThread("previous", "Plans", 4_000_000_000, true);
        var reminder = new FollowUp("draft", "revision", 1234, 1, "Sam");
        var profile = new ContactProfile("Sam", "sam@example.org", [other], [reminder]);
        var script = new Script().On("contactContext", request =>
            request.GetProperty("accountId").GetString() == "work" ? profile : null);
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        var result = await mail.ContactContext(key);
        That(result is { Name: "Sam", Email: "sam@example.org", Recent: [var row], FollowUps: [var item] } &&
            row == other && item == reminder, "Contact history keeps unread state, 64-bit Unix time and the exact reminder revision");
        That(await mail.ContactContext(new("home", key.ThreadId)) == null, "A thread can have no contact");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"contactContext","accountId":"work","threadId":"current"}""",
            """{"op":"contactContext","accountId":"home","threadId":"current"}"""
        ]), "Contact lookup is mailbox scoped and never fetches or changes a message");

        script.On("contactContext", _ => profile with { FollowUps = null });
        That(await mail.ContactContext(key) is { FollowUps: null }, "Older responses omit reminders");
        script.On("contactContext", _ => profile with { FollowUps = [] });
        That(await mail.ContactContext(key) is { FollowUps.Length: 0 }, "No active reminders is distinct from an omitted list");

        foreach (var invalid in new[]
        {
            profile with { Email = "sam@example.org,other@example.org" },
            profile with { Recent = [other with { ThreadId = key.ThreadId }] },
            profile with { Recent = [other, other] }
        })
        {
            script.On("contactContext", _ => invalid);
            await Fails("internal", () => mail.ContactContext(key));
        }

        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        script.On("contactContext", _ => { entered.SetResult(); release.Wait(); return profile; });
        using var selection = new CancellationTokenSource();
        var stale = mail.ContactContext(key, selection.Token);
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            selection.Cancel();
        }
        finally { release.Set(); }
        await Canceled(stale);
    }
}
