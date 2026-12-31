using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class FollowUpTests
{
    private static readonly Row Earliest = new("work", "topic", "Sender", "Subject", "Preview", 12, false, true, 7,
        false, "", "", "sent", FollowUp: new("draft", "rev-1", 1000, 3, "Alex"));

    public static async Task Page()
    {
        var engine = new Recorder(new Script().On("list", _ => new
        {
            rows = new object[]
            {
                new { accountId = "work", threadId = "topic", at = 12, count = 7, followUp = new
                    { draftId = "draft", revision = "rev-1", due = 1000, count = 3, recipient = "Alex" } },
                new { accountId = "home", threadId = "topic", at = 11, followUp = new
                    { draftId = "second", revision = "rev-2", due = 2000, count = 1 } }
            },
            more = true, incomplete = false, offline = false, version = 1
        }));
        await using var mail = new Mail(engine);
        var page = await mail.List(view: View.FollowUps, limit: 2, offset: 4);
        That(engine.Calls.Single().Request.GetRawText() == """{"op":"list","view":"followUps","limit":2,"offset":4}""",
            "One paged request across accounts");
        That(page.More && page.Rows.Length == 2 && page.Rows[0].Key != page.Rows[1].Key, "Thread keys include the account");
        var first = page.Rows[0].FollowUp!;
        var second = page.Rows[1].FollowUp!;
        That(first == Earliest.FollowUp && first.Heading(1000) == "Due" && first.Extra == " +2 more" && first.To == "Alex",
            "Deadline is inclusive and the extra count excludes the first follow-up");
        That(second.Heading(1000) == "Upcoming" && second.To == "Recipient unknown" && second.Extra == "",
            "An old sent date does not make a future follow-up due");
        That(first.Timing(999, "9 AM") == "9 AM if no reply" && first.Timing(1000, "9 AM") == "9 AM" &&
            first.Timing(1001, "9 AM") == "9 AM", "Only upcoming reminders describe the reply condition");
    }

    public static async Task Edits()
    {
        var engine = new Recorder(new Script().On("followUp", r => r.GetProperty("action").GetString() switch
        {
            "dismiss" => new { threadId = "topic", state = "dismissed", receipt = "first" },
            "reschedule" => new { threadId = "topic", state = "active", receipt = "second" },
            "undo" => new { threadId = "topic", state = "answered" },
            _ => throw new MailException("invalid")
        }));
        await using var mail = new Mail(engine);
        var done = await mail.EditFollowUp(Earliest);
        var later = await mail.EditFollowUp(Earliest, 4_000_000_000);
        var undo = await mail.UndoFollowUp(Earliest.Key, later.Receipt!);
        That(done is { State: "dismissed", Receipt: "first" } && later.State == "active" &&
            undo is { State: "answered", Receipt: null }, "Undo can encounter a reply");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"followUp","action":"dismiss","accountId":"work","threadId":"topic","draftId":"draft","revision":"rev-1"}""",
            """{"op":"followUp","action":"reschedule","accountId":"work","threadId":"topic","draftId":"draft","revision":"rev-1","due":4000000000}""",
            """{"op":"followUp","action":"undo","accountId":"work","receipt":"second"}"""
        ]), "Only reschedule sends a deadline and only Undo sends a receipt");
        await Reader();
    }

    private static async Task Reader()
    {
        var engine = new Recorder(new Script().On("followUp", r => r.GetProperty("action").GetString() switch
        {
            "list" when r.GetProperty("accountId").GetString() == "home" => Array.Empty<FollowUp>(),
            "list" => new[]
            {
                new { draftId = "first", revision = "v1", due = 1000, count = 2, recipient = "Alex" },
                new { draftId = "other", revision = "v7", due = 2000, count = 2, recipient = "Sam" }
            },
            "dismiss" => new { threadId = "topic", state = "dismissed", receipt = "done" },
            "undo" => new { threadId = "topic", state = "active" },
            _ => throw new MailException("invalid")
        }));
        await using var mail = new Mail(engine);
        var row = Earliest with { Folder = "inbox", FollowUp = null };
        var items = await mail.FollowUps(row.Key);
        That(items is [{ Due: 1000 }, { Due: 2000, To: "Sam" }], "Reader receives all reminders by deadline");
        var done = await mail.EditFollowUp(row with { FollowUp = items[1] });
        await mail.UndoFollowUp(row.Key, done.Receipt!);
        That((await mail.FollowUps(new("home", row.ThreadId))).Length == 0, "The same thread ID in another mailbox has no reminders");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"followUp","action":"list","accountId":"work","threadId":"topic"}""",
            """{"op":"followUp","action":"dismiss","accountId":"work","threadId":"topic","draftId":"other","revision":"v7"}""",
            """{"op":"followUp","action":"undo","accountId":"work","receipt":"done"}""",
            """{"op":"followUp","action":"list","accountId":"home","threadId":"topic"}"""
        ]), "Reader actions use the chosen reminder revision and mailbox");
    }

    public static async Task Stale()
    {
        var script = new Script().On("followUp", _ => throw new MailException("conflict"));
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        await Fails("conflict", () => mail.EditFollowUp(Earliest with { FollowUp = null }));
        await Fails("conflict", () => mail.EditFollowUp(Earliest with { FollowUp = new("draft", "", 1234, 1) }));
        That(engine.Calls.Length == 0, "No unversioned edit");
        await Fails("conflict", () => mail.EditFollowUp(Earliest));
        That(engine.Calls.Length == 1, "A changed reminder is never retried against the next one");
        script.On("followUp", _ => new { threadId = "other", state = "active" });
        await Fails("conflict", () => mail.UndoFollowUp(Earliest.Key, "receipt"));
        script.On("followUp", _ => new { threadId = "topic", state = "dismissed", receipt = "fresh" });
        var fresh = Earliest with { FollowUp = new("another", "rev-2", 2345, 1) };
        That((await mail.EditFollowUp(fresh)).Receipt == "fresh", "A fresh selection can be edited after failure");
    }
}
