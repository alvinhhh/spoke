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
        await ScopedHistory();
        await PageWarnings();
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

    private static async Task ScopedHistory()
    {
        var clock = new Clock(1_800_000_000);
        Account[] both = [Home, Work];
        var ready = new MailStatus(0, false, false, false, 0, null, InboxCheckedAt: clock.Now);
        var work = ready with { Offline = true };
        int pages = 0, changes = 0;
        var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        var engine = new Recorder(new Script()
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("sync", request =>
            {
                if (request.GetProperty("accountId").GetString() == Home.Id) return new SyncPage(false, 0);
                if (work.Offline) throw new MailException("offline");
                if (++pages == 2)
                {
                    second.TrySetResult();
                    if (!release.Wait(TimeSpan.FromSeconds(15))) throw new TimeoutException();
                }
                return new SyncPage(pages == 1, 0, Incomplete: work.Incomplete);
            })
            .On("status", request => request.GetProperty("accountId").GetString() == Home.Id ? ready : work)
            .On("achievements", _ => new InboxAchievements(false, true, 0, 0, 0, 0, false, [])));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        Task Tick() => pump.Run(both, () => { changes++; return Task.CompletedTask; }, default);
        That(pump.InboxActivity(both, Empty, 0).Page.Incomplete, "Unknown accounts cannot confirm a clear Inbox");
        await Tick();
        var check = new InboxConfirmation(1);
        await InboxConfirmation.Ask(mail, [Home], check, () => true, _ => Task.FromResult(false), _ => true);
        long before = pump.InboxRevision([Home]), read = pump.StatusRevision;
        That(before > 0 && pump.Problem(Work.Id) == "offline", "Only Work needs recovery");
        work = ready with { HistoryPending = true, Incomplete = true };
        List<string> started = [], saved = [];
        pump.Started += started.Add;
        pump.InboxCheckSaved += saved.Add;
        pump.RequestMailbox(Work);
        That(pump.InboxActivity(both, Empty, read).Syncing && !pump.InboxActivity([Home], Empty, read).Syncing,
            "A queued refresh belongs to the visible account");
        var run = Tick();
        try
        {
            await second.Task.WaitAsync(TimeSpan.FromSeconds(5));
            var home = pump.InboxActivity([Home], Empty, read);
            var all = pump.InboxActivity(both, Empty with { OfflineAccounts = [Work.Id] }, read);
            That(!run.IsCompleted && pump.Syncing && started.SequenceEqual([Work.Id]) && saved.SequenceEqual([Work.Id]) &&
                pump.InboxRevision([Home]) == before &&
                InboxEmptyState.Describe(home.Page, home.Unavailable, home.Syncing, check).Action == InboxEmptyAction.Done,
                "A slow history page does not invalidate another account's completed confirmation");
            That(!all.Syncing && !all.Unavailable && !all.Page.Offline && all.Page.Incomplete &&
                !InboxEmptyState.NeedsConfirmation(all.Page, all.Unavailable, all.Syncing) &&
                pump.Problem(Work.Id) == null && pump.InboxNotice(both, _ => true).Text == "" &&
                !pump.InboxActivity([Work], Empty with { Offline = true }, read).Page.Offline,
                "New history progress clears the old offline warning without declaring All accounts clear");
        }
        finally
        {
            release.Set();
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(changes == 1 && pump.InboxActivity(both, Empty, read).Page.Incomplete &&
            pump.InboxRevision([Home]) == before, "Settled partial history still cannot confirm a clear Inbox");
        work = ready;
        pump.RequestMailbox(Work);
        await Tick();
        var settled = pump.InboxActivity(both, Empty, read);
        That(InboxEmptyState.NeedsConfirmation(settled.Page, settled.Unavailable, settled.Syncing) &&
            pump.InboxActivity(both, Empty with { Incomplete = true }, read).Reload &&
            pump.InboxActivity([Work with { Email = "other@example.org" }], Empty, read).Page.Incomplete,
            "Only settled, current mailboxes can confirm a complete page. An earlier partial page needs a fresh read");

        var results = new SearchSession();
        results.Select(mail, both, null, "");
        foreach (bool incomplete in new[] { true, false })
        {
            var visible = Empty with { Incomplete = true };
            var pending = results.Pages.Start();
            int reloads = 0;
            var recovery = results.Pages.RefreshWhenIdle(() => pump.InboxActivity(both, visible, read).Reload,
                () => { reloads++; return Task.FromResult(true); });
            visible = Empty with { Incomplete = incomplete };
            results.Pages.Finish(pending);
            await recovery.WaitAsync(TimeSpan.FromSeconds(5));
            That(reloads == (incomplete ? 1 : 0), "Only a replacement page that is still incomplete needs another read");
        }

        int pulls = engine.Count("sync");
        both = [Home, new("work", "graph", "me@example.org", "", [], "Regards", false)];
        That(pump.InboxActivity(both, Empty, read).Page.Incomplete, "A new account reference waits for its lane");
        await Tick();
        var rebound = pump.InboxActivity(both, Empty, read);
        That(engine.Count("sync") == pulls && InboxEmptyState.NeedsConfirmation(rebound.Page, rebound.Unavailable, rebound.Syncing) &&
            pump.InboxActivity([Work with { Email = "other@example.org" }], Empty, read).Page.Incomplete,
            "An idle tick restores confirmation eligibility only for the rebound account");
    }

    private static async Task PageWarnings()
    {
        var clock = new Clock(1_800_000_000);
        int page = 0;
        long? pause = null;
        bool readable = true;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(++page % 2 == 1, 0, OutgoingError: page == 1 ? "smtpLogin" : null))
            .On("status", _ => readable ? new MailStatus(0, false, false, false, 0, pause) : throw new MailException("unavailable")));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        Task Tick() => pump.Run([Work], () => Task.CompletedTask, default);
        List<string?> warnings = [];
        pump.InboxCheckSaved += id => warnings.Add(pump.Problem(id));
        await Tick();
        That(warnings.SequenceEqual(["smtpLogin"]) && pump.Problem(Work.Id) == "smtpLogin",
            "A later history page cannot erase a send failure");
        readable = false;
        pump.RequestMailbox(Work);
        await Tick();
        That(pump.InboxActivity([Work], Empty, 0).Page.Incomplete,
            "A failed status read cannot reuse an earlier complete result");
        readable = true;
        pause = clock.Now + 60;
        pump.RequestMailbox(Work);
        await Tick();
        That(page == 5 && pump.PausedUntil(Work.Id)?.ToUnixTimeSeconds() == pause &&
            pump.InboxActivity([Work], Empty, 0).Unavailable && !pump.RequestMailbox(Work),
            "A provider hold published on the first page stops further pages and blocks confirmation");
    }

    private static async Task Syncing()
    {
        var clock = new Clock(1_800_000_000);
        var engine = new Recorder(new Script().On("sync", _ => new SyncPage(false, 0)).On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("token"), clock);
        int started = 0;
        pump.Started += _ =>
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
