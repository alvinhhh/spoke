using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class InboxEmptyStateTests
{
    private const string Cached = "No inbox conversations on this device.";
    private static readonly MailPage Empty = new([], false, false, false, 1);
    private static readonly Account Work = new("work", "graph", "me@example.org", "", [], "", false);
    private static readonly Account Home = Work with { Id = "home" };

    public static async Task Run()
    {
        Pages();
        await OpenSentFromOutbox();
        await Confirmation();
        await Leaving();
        await Syncing();
    }

    private static async Task OpenSentFromOutbox()
    {
        await using var mail = new Mail(new Script());
        Account[] accounts = [Work, Home];
        var results = new SearchSession();
        foreach (string? account in new string?[] { Work.Id, Home.Id, null })
        {
            results.Select(mail, accounts, account, "");
            EmptyOutbox? Offer(bool loaded = true, bool hasRows = false, string query = "") =>
                EmptyOutbox.Offer(loaded, hasRows, query, results, account);

            var link = Offer();
            That(link is { Destination: View.Sent } && link.AccountId == account,
                "Open Sent keeps the selected account or All accounts");
            That(Offer(loaded: false) == null && Offer(hasRows: true) == null && Offer(query: "is:unread") == null,
                "Loading, failed, populated and filtered lists cannot offer Open Sent");
            results.Select(mail, accounts, account, "", reset: true);
            That(Offer() != link, "Leaving and returning while saving a draft invalidates the original link");
        }
    }

    private static void Pages()
    {
        That(InboxEmptyState.Describe(Empty) == (Cached, null), "an empty page alone cannot declare the inbox clear");
        That(InboxEmptyState.NeedsConfirmation(Empty, false, false), "a complete empty page is worth confirming");
        foreach (var (page, unavailable, syncing, text, action) in new (MailPage?, bool, bool, string, InboxEmptyAction?)[]
        {
            (Empty with { Incomplete = true }, false, false, Cached + " Inbox sync is incomplete.", InboxEmptyAction.None),
            (Empty with { More = true }, false, false, Cached + " Inbox sync is incomplete.", InboxEmptyAction.None),
            (Empty with { Offline = true }, false, false, Cached + " Offline.", InboxEmptyAction.None),
            (Empty, false, true, Cached + " Inbox is syncing.", null),
            (Empty, true, false, "Inbox status unavailable.", InboxEmptyAction.None),
            (null, false, false, "Inbox status unavailable.", InboxEmptyAction.None),
            (Empty with { Offline = true, Incomplete = true }, true, true, "Inbox status unavailable.", InboxEmptyAction.None)
        })
        {
            That(InboxEmptyState.Describe(page, unavailable, syncing) == (text, action), "unconfirmed: " + text);
            That(!InboxEmptyState.NeedsConfirmation(page, unavailable, syncing), "no status request for: " + text);
        }
    }

    // Each account replies with its completeness and count, or fails.
    private static Recorder Engine(Dictionary<string, (bool Complete, ulong Count)> accounts) =>
        new(new Script().On("achievements", request => accounts.TryGetValue(request.GetProperty("accountId").GetString()!, out var state)
            ? new InboxAchievements(false, state.Complete, state.Count, 0, 0, 0, false, []) : throw new MailException("unavailable")));

    private static string[] Asked(Recorder engine) =>
        [.. engine.Calls.Select(c => c.Request.GetProperty("accountId").GetString() + " " + c.Request.GetProperty("action").GetString())];

    private static async Task Confirmation()
    {
        var clear = (true, 0UL);
        foreach (var (work, home, text, action) in new ((bool, ulong)?, (bool, ulong)?, string, InboxEmptyAction)[]
        {
            (clear, clear, "Inbox clear.", InboxEmptyAction.Done),
            (clear, (true, 2), "Only snoozed mail is left in Inbox.", InboxEmptyAction.Snoozed),
            (clear, (false, 0), Cached + " Inbox sync is incomplete.", InboxEmptyAction.None),
            ((false, 0), clear, Cached + " Inbox sync is incomplete.", InboxEmptyAction.None),
            ((true, 1), (false, 0), Cached + " Inbox sync is incomplete.", InboxEmptyAction.Snoozed),
            (clear, null, "Inbox status unavailable.", InboxEmptyAction.None),
            (null, (true, 1), "Inbox status unavailable.", InboxEmptyAction.Snoozed)
        })
        {
            var states = new Dictionary<string, (bool, ulong)>();
            if (work is { } first) states["work"] = first;
            if (home is { } second) states["home"] = second;
            var engine = Engine(states);
            await using var mail = new Mail(engine);
            var check = new InboxConfirmation(2);
            That(InboxEmptyState.Describe(Empty, check: check) == (Cached, null), "nothing is claimed before the accounts answer");
            await InboxConfirmation.Ask(mail, [Work, Home], check, () => true,
                _ => throw new InvalidOperationException("The check already covers tracked accounts"), _ => true);
            That(check is { Finished: true, Abandoned: false } && InboxEmptyState.Describe(Empty, check: check) == (text, action),
                $"{work} and {home}: {text}");
            That(Asked(engine).SequenceEqual(["work status", "home status"]), "one status request per account");
            That(InboxEmptyState.Describe(Empty, syncing: true, check: check) == (Cached + " Inbox is syncing.", null) &&
                InboxEmptyState.Describe(Empty, unavailable: true, check: check).Text == "Inbox status unavailable.",
                "a later sync or problem overrides the answer");
        }

        var idle = Engine([]);
        await using var none = new Mail(idle);
        var empty = new InboxConfirmation(0);
        await InboxConfirmation.Ask(none, [], empty, () => true, _ => Task.FromResult(true), _ => true);
        That(!empty.Finished && InboxEmptyState.Describe(Empty, check: empty) == (Cached, null) && idle.Calls.Length == 0,
            "no accounts confirm nothing");
    }

    private static async Task Leaving()
    {
        var engine = Engine(new() { ["work"] = (true, 0), ["home"] = (true, 0), ["other"] = (true, 0) });
        await using var mail = new Mail(engine);
        Account[] scope = [Work, Home, Work with { Id = "other" }];
        Task<bool> Tracks(Account account) => Task.FromResult(account.Id == "other");

        var check = new InboxConfirmation(3);
        await InboxConfirmation.Ask(mail, scope, check, () => engine.Calls.Length == 0, Tracks, _ => true);
        That(check is { Finished: false, Abandoned: true } && InboxEmptyState.Describe(Empty, check: check) == (Cached, null),
            "a check left halfway confirms nothing");
        That(Asked(engine).SequenceEqual(["work status", "other status"]), "leaving still records the accounts that track their inbox");

        engine.Clear();
        await InboxConfirmation.Ask(mail, scope, null, () => throw new InvalidOperationException("No check to keep"), Tracks, _ => true);
        That(Asked(engine).SequenceEqual(["other status"]), "without a check only opted-in accounts are asked");

        engine.Clear();
        check = new(3);
        await InboxConfirmation.Ask(mail, scope, check, () => true, Tracks, account => account.Id == "work");
        That(check.Abandoned && Asked(engine).SequenceEqual(["work status"]), "a closed store or removed account ends the check");
    }

    private static async Task Syncing()
    {
        var clock = new Clock(1_800_000_000);
        var engine = new Recorder(new Script().On("sync", _ => new SyncPage(false, 0)).On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("token"), clock);
        int started = 0;
        pump.Started += () =>
        {
            started++;
            That(pump.Syncing, "a sync is visible before it reaches the provider");
        };
        await pump.Run([Work], () => Task.CompletedTask, default);
        long revision = pump.Revision;
        That(started == 1 && !pump.Syncing && revision > 0 && engine.Count("sync") == 1, "a finished sync gives a new revision");

        clock.Now += 10;
        await pump.Run([Work], () => Task.CompletedTask, default);
        That(engine.Count("deliverySchedule") == 1 && engine.Count("outbox") == 0 && engine.Count("sync") == 1 && started == 1 && pump.Revision == revision,
            "looking for due mail is not a sync, so an answer stays valid");
    }
}
