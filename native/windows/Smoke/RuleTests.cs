using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class RuleTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("rule requests and selected messages", Rules),
        ("label exceptions and undo", Exceptions),
        ("sender review and archive receipt", Cleanup),
        ("stale rule preview", Stale),
        ("inbox achievement actions and opt-in", Achievements)
    ];

    private static readonly RuleMatch[] Matches =
    [
        new("m1", "t1", "a@example.org", "Quote", 123),
        new("m2", "t2", "a@example.org", "Quote 2", 122)
    ];

    private static string Text(JsonElement request, string key) => request.GetProperty(key).GetString()!;

    private static async Task Rules()
    {
        int worker = Environment.CurrentManagedThreadId;
        var engine = new Recorder(new Script().On("rules", request =>
        {
            That(worker != Environment.CurrentManagedThreadId, "Engine called on worker");
            That(Text(request, "accountId") == "work", "Mailbox on every command");
            return Text(request, "action") switch
            {
                "list" => new { rules = Array.Empty<object>(), suggestions = new[] { new { label = "Quote", subject = "quote" } },
                    undo = new[] { new { receipt = "r1", label = "Quote", count = 1, at = 123 } } },
                "save" => new { rule = Wire.Read<LabelRule>(request.GetProperty("rule")) with { Id = "id" } },
                "preview" => new { matches = Matches, hasMore = true },
                "apply" => new { count = 1, receipt = "r2" },
                "delete" => new { deleted = true },
                _ => throw new MailException("invalid")
            };
        }));
        await using var mail = new Mail(engine);
        var list = await mail.Rules("work");
        That(list.Suggestions is [{ Id: null, Enabled: false, Subject: "quote" }] && list.Undo[0].Receipt == "r1", "Editable suggestion and history");
        var draft = list.Suggestions[0] with { Domain = "example.org", Recipient = "to@example.org", HasAttachment = false };
        var preview = await mail.PreviewRule("work", draft);
        var wire = engine.Calls[^1].Request.GetProperty("rule");
        That(!wire.TryGetProperty("id", out _) && !wire.TryGetProperty("sender", out _) &&
            !wire.GetProperty("hasAttachment").GetBoolean() && !wire.GetProperty("enabled").GetBoolean(), "Missing and false conditions differ");
        That(preview.HasMore && preview.Matches.SequenceEqual(Matches), "Preview page");
        await using var other = new Mail(new Script());
        await Fails("wrongAccount", () => other.ApplyRule(preview, [1]));
        await Fails("invalid", () => mail.ApplyRule(preview, []));
        await Fails("invalid", () => mail.ApplyRule(preview, [1, 1]));
        await Fails("invalid", () => mail.ApplyRule(preview, [2]));
        await Fails("invalid", () => mail.ArchiveCleanup(preview, [1]));
        That(engine.Calls.Length == 2, "No edits while reviewing");
        var result = await mail.ApplyRule(preview, [1]);
        var apply = engine.Calls[^1].Request;
        That(result == new AppliedLabels(1, "r2") && Wire.Read<string[]>(apply.GetProperty("messageIds")) is ["m2"] &&
            apply.GetProperty("rule").GetRawText() == wire.GetRawText(), "Apply only reviewed IDs with original unsaved rule");
        var saved = await mail.SaveRule("work", draft);
        var edited = await mail.SaveRule("work", saved with { Enabled = true });
        That(edited.Enabled && Text(engine.Calls[^1].Request.GetProperty("rule"), "id") == "id", "Retain saved rule ID");
        await mail.DeleteRule("work", edited.Id!);
        That(Text(engine.Calls[^1].Request, "id") == "id", "Delete by ID");
    }

    private static async Task Exceptions()
    {
        var engine = new Recorder(new Script().On("rules", r => Text(r, "action") switch
        {
            "labels" => new { messages = new[] { new { messageId = "m", labels = new[] { "A" }, exceptions = new[] { "B" } } } },
            "remove" or "restore" => new { changed = true },
            "undo" => new { count = 0 },
            _ => throw new MailException("invalid")
        }));
        await using var mail = new Mail(engine);
        var labels = (await mail.Labels(new("w", "t"))).Single();
        That(Text(engine.Calls[0].Request, "threadId") == "t" && labels.Exceptions is ["B"], "Labels and exceptions by conversation");
        foreach (bool restore in new[] { false, true })
        {
            That(await mail.CorrectLabel("w", labels.MessageId, labels.Labels[0], restore), "Correct one label");
            var request = engine.Calls[^1].Request;
            That(Text(request, "action") == (restore ? "restore" : "remove") && Text(request, "messageId") == "m" &&
                Text(request, "label") == "A" && Text(request, "accountId") == "w", "Correct only this message");
        }
        That(await mail.UndoLabels("w", "r") == 0 && Text(engine.Calls[^1].Request, "receipt") == "r", "Undo respects manual decisions");
    }

    private static async Task Cleanup()
    {
        var engine = new Recorder(new Script().On("rules", _ => new { matches = Matches, hasMore = false })
            .On("cleanupArchive", _ => new { receipt = "archive", changed = 1 }).On("undo", _ => null));
        await using var mail = new Mail(engine);
        var page = await mail.PreviewCleanup("work", "a@example.org");
        await Fails("invalid", () => mail.ApplyRule(page, [1]));
        await Fails("invalid", () => mail.ArchiveCleanup(page, [0, 0]));
        That(engine.Calls.Length == 1 && Text(engine.Calls[0].Request, "action") == "cleanup", "Preview is read-only");
        var receipt = await mail.ArchiveCleanup(page, [1]);
        That(engine.Calls[^1].Request.GetRawText() ==
            """{"op":"cleanupArchive","accountId":"work","sender":"a@example.org","threadIds":["t2"]}""", "Separate rechecked archive command");
        await mail.Undo(receipt.ReceiptId);
        That(engine.Calls[^1].Op == "undo" && Text(engine.Calls[^1].Request, "receipt") == "archive", "Same undo as normal archive");
    }

    private static async Task Stale()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        await using var mail = new Mail(new Script().On("rules", _ =>
        {
            started.SetResult();
            release.Wait(TimeSpan.FromSeconds(5));
            return new { matches = Matches, hasMore = false };
        }));
        using var ct = new CancellationTokenSource();
        var preview = mail.PreviewRule("w", new("A", Subject: "quote"), ct.Token);
        await started.Task;
        ct.Cancel();
        release.Set();
        await Canceled(preview);
    }

    private static Task Achievements() => StandIn.WithVault(async (_, vault) =>
    {
        var account = new Account("work", "graph", "me@example.org", "", [], "", false);
        var other = account with { Id = "other" };
        That(!vault.TracksInbox(account) && vault.TracksInbox(account with { Sample = true }), "Real mail needs opt-in, sample defaults on");
        vault.RememberTracking(account, true);
        That(vault.TracksInbox(account) && !vault.TracksInbox(other), "Only opted-in mailbox");
        vault.RememberTracking(account, false);
        That(!vault.TracksInbox(account), "Disabling removes opt-in");
        vault.RememberTracking(account, true);
        vault.Forget(account.Id);
        That(!vault.TracksInbox(account), "Removal clears opt-in");

        var engine = new Recorder(new Script().On("achievements", r => new
        {
            enabled = Text(r, "action") is "status" or "enable", complete = false, inboxCount = 4_294_967_296UL,
            days = 2, streak = 1, best = 2, today = false, milestones = new[] { new { days = 1, earned = true } }
        }));
        await using var mail = new Mail(engine);
        foreach (var (action, offset) in new[] { (AchievementAction.Status, -480), (AchievementAction.Enable, 345),
            (AchievementAction.Disable, 60), (AchievementAction.Reset, 0) })
        {
            var state = await mail.Achievements(account.Id, action, DateTimeOffset.UtcNow.ToOffset(TimeSpan.FromMinutes(offset)));
            var request = engine.Calls[^1].Request;
            That(Text(request, "accountId") == "work" && Text(request, "action") == action.ToString().ToLowerInvariant() &&
                request.GetProperty("offsetMinutes").GetInt32() == offset, "Account, action and signed local offset");
            That(state is { Complete: false, InboxCount: 4_294_967_296UL, Today: false, Milestones: [{ Earned: true }] }, "Engine state, including incomplete mailbox");
        }
    });
}
