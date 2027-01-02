using System.Text.Json;
using System.Threading.Channels;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SyncScheduleTests
{
    public static async Task Run()
    {
        Account outlook = new("work", "graph", "me@example.org", "", [], "", false);
        Account gmail = new("home", "gmail", "me@example.net", "", [], "", false);
        await SuspendedMailbox(outlook, gmail, duringSync: false);
        await SuspendedMailbox(outlook, gmail, duringSync: true);
        await SuspendedMailbox(outlook, gmail, duringSync: false, manual: true);
        await SelectedRefresh(gmail, outlook);
        await InboxPages(outlook);
        await ClockRollback(outlook);
        await OutlookRefreshAcrossEmptyPage(gmail, outlook);
        await InboxAfterReconnect(outlook);
        await OfflineAfterSleep(outlook);
        await WakeDuringBackoff(outlook);
        await DelayedProbe(outlook, gmail);
        await OfflineBackoff(gmail);
        await OfflineReadBudget(gmail);
        await RefreshOneMailbox(gmail, outlook);
        await InboxNotice(gmail, outlook);
        await FolderIssueRetries(gmail, outlook);
        HistoryResumeTime();
        await MailboxHistory(gmail, outlook);
        await GmailHistoryTotals(gmail, outlook);
        await HistoryProgress(gmail, outlook);
        await ReplacedLogin(outlook);
        await ConfirmedAddress(outlook, gmail);
        await RefreshDuringFollowUp(gmail, outlook, refresh: outlook);
        await RefreshDuringFollowUp(gmail, outlook, refresh: gmail);
        await RefreshDuringFollowUp(gmail, outlook, refresh: gmail with { Signature = "Regards" });
        await RefreshDuringFollowUp(gmail, outlook, refresh: gmail with { Email = "new@example.net" });
        await RefreshDuringFollowUp(gmail, outlook, refresh: null);
        await RefreshWhileBlocked(gmail, outlook);
        await PasswordQueue(outlook);
        await CancelBoth(outlook, gmail);

        var clock = new Clock(1_800_000_000);
        Func<SyncPage> reply = () => new(false, 0);
        long? retryAfter = null;
        var engine = new Recorder(new Script()
            .On("sync", _ => reply())
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, retryAfter)));
        await using var mail = new Mail(engine);
        var token = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        var pump = new SyncPump(mail, (_, _) => token.Task, clock);
        int changes = 0;
        Task Tick(int seconds)
        {
            clock.Now += seconds;
            return pump.Run([outlook], () => { changes++; return Task.CompletedTask; }, default);
        }

        pump.SetActive(true);
        pump.RequestRefresh([outlook]);
        var launch = Tick(0);
        That(!launch.IsCompleted && pump.Syncing, "Launch starts a pull without waiting for credentials");
        pump.SetActive(false);
        pump.SetActive(true);
        await Tick(20);
        token.SetResult("fictional");
        await launch;
        await Tick(14);
        That(engine.Count("sync") == 1 && pump.Revision == 1 && changes == 0,
            "Activation during a pull and early timer ticks leave the Inbox alone");
        await Tick(1);
        That(engine.Count("sync") == 2, "The next active refresh is due 15 seconds after completion");

        pump.SetActive(false);
        await Tick(15);
        await Tick(59);
        That(engine.Count("sync") == 3, "The background keeps the pending turn, then waits a minute");
        await Tick(1);
        await Tick(20);
        That(engine.Count("sync") == 4, "Background refresh continues without activation");
        pump.SetActive(true);
        reply = () => new(false, 1);
        await Tick(0);
        pump.SetActive(false);
        pump.SetActive(true);
        await Tick(5);
        That(engine.Count("sync") == 5 && changes == 1, "A stale mailbox refreshes on return, a recent one does not");
        CheckInboxFirst(engine, outlook, true, false, false, false, false);

        foreach (var hold in new[] { "offline", "rateLimited", "budget" })
        {
            pump.SetActive(false);
            retryAfter = hold == "rateLimited" ? clock.Now + 45 : null;
            reply = () => hold == "budget" ? new(false, 0, ResumeAt: clock.Now + 45) : throw new MailException(hold);
            pump.Request();
            await Tick(0);
            int attempts = engine.Count("sync");
            retryAfter = null;
            reply = () => new(false, 0);
            pump.SetActive(true);
            await Tick(hold == "offline" ? 29 : 44);
            That(engine.Count("sync") == attempts, $"Activation preserves the {hold} deadline");
            await Tick(1);
            That(engine.Count("sync") == attempts + 1, $"Refresh resumes at the {hold} deadline");
        }
        That(engine.Calls.Where(c => c.Op == "sync").Skip(1).All(c => !c.Request.TryGetProperty("inboxFirst", out _)),
            "Activation, retries and network recovery keep normal folder rotation");
    }

    private static async Task ClockRollback(Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        bool more = true;
        long? due = null, retryAfter = null;
        Func<SyncPage> reply = () => new(more, 1);
        var engine = new Recorder(new Script()
            .On("sync", _ => reply())
            .On("deliverySchedule", _ => due is long at ? new Dictionary<string, long> { [outlook.Id] = at }
                : new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, retryAfter)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
        Task Tick(int seconds)
        {
            clock.Now += seconds;
            return pump.Run([outlook], () => Task.CompletedTask, default);
        }

        pump.RequestRefresh([outlook]);
        await Tick(0);
        await Tick(-1);
        That(engine.Count("sync") == 3, "Small clock adjustments leave the next page scheduled");
        await Tick(-3600);
        CheckInboxFirst(engine, outlook, true, false, false, false, false, false);
        more = false;
        await Tick(4);
        That(pump.Revision == 2, "The resumed import keeps its five-second page interval");
        await Tick(1);
        That(pump.Revision == 3, "The last page runs on the corrected clock");

        await Tick(-3600);
        That(pump.Revision == 4, "An ordinary Inbox check also recovers on the first tick");
        due = clock.Now + 10;
        await Tick(5);
        That(pump.Revision == 4, "Queued mail still waits for its scheduled time");
        await Tick(5);
        That(pump.Revision == 5, "Queued mail wakes the Inbox at its original deadline");

        due = null;
        foreach (var hold in new[] { "budget", "rateLimited", "offline" })
        {
            const int sleep = 60;
            retryAfter = hold == "rateLimited" ? clock.Now + sleep + 45 : null;
            reply = () => hold == "budget" ? new(true, 0, ResumeAt: clock.Now + 45) : throw new MailException(hold);
            var before = pump.Revision;
            await Tick(sleep);
            await Tick(-3600);
            That(pump.Revision == before + 1, $"Clock rollback preserves the {hold} wait");
            await Tick(3600);
            if (hold != "offline") continue;
            await Tick(10);
            That(pump.Revision == before + 2, "The wake probe runs at its original deadline");
            await Tick(-3600);
            That(pump.Revision == before + 2, "Clock rollback cannot retry a failed probe");
        }
    }

    // The engine accepts true or an absent field. Even false or null would change the request.
    private static async Task InboxAfterReconnect(Account outlook)
    {
        foreach (Exception? credentialError in new Exception?[] { new MailException("offline"), new TimeoutException(),
            new MailException("unauthorized"), null })
        {
            var clock = new Clock(1_800_000_000);
            bool offline = true;
            var engine = new Recorder(new Script()
                .On("sync", _ => offline ? throw new MailException("offline") : new SyncPage(true, 0))
                .On("deliverySchedule", _ => new Dictionary<string, long>())
                .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
            await using var mail = new Mail(engine);
            var pump = new SyncPump(mail, (_, _) => offline && credentialError != null
                ? Task.FromException<string>(credentialError) : Task.FromResult("fictional"), clock);
            Task Run() => pump.Run([outlook], () => Task.CompletedTask, default);
            pump.RequestRefresh([outlook]);
            await Run();
            offline = credentialError is TimeoutException;
            clock.Now += 9;
            await Run();
            That(pump.Revision == 1, "An offline launch waits ten seconds before checking again");
            engine.Clear();
            clock.Now++;
            await Run();
            if (credentialError is MailException { Code: "unauthorized" })
            {
                That(pump.Revision == 1, "A revoked login gets no extra credential check");
                offline = true;
                foreach (int seconds in new[] { 20, 30, 30, 70, 10 })
                {
                    clock.Now += seconds;
                    await Run();
                }
                That(pump.Revision == 3, "Sleep during sign-in backoff cannot trigger a credential check");
                continue;
            }
            if (offline)
            {
                That(pump.Revision == 2, "Credential timeout gets one extra attempt");
                clock.Now += 10;
                offline = false; // Wi-Fi comes back silently at +20.
                await Run();
                clock.Now += 9;
                await Run();
                That(pump.Revision == 2, "Another timeout waits for the ordinary retry");
                clock.Now++;
                await Run();
            }
            CheckInboxFirst(engine, outlook, true, false, false);
            engine.Clear();
            clock.Now += 5;
            await Run();
            CheckInboxFirst(engine, outlook, false, false, false);
        }
    }

    private static async Task OfflineAfterSleep(Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        long due = clock.Now + 60;
        bool offline = false;
        var engine = new Recorder(new Script()
            .On("sync", _ => offline ? throw new MailException("offline") : new SyncPage(true, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long> { [outlook.Id] = due })
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
        Task Tick(int seconds)
        {
            clock.Now += seconds;
            return pump.Run([outlook], () => Task.CompletedTask, default);
        }

        pump.RequestRefresh([outlook]);
        await Tick(0); // History still has another page.
        offline = true;
        await Tick(5);
        await Tick(120); // The message came due during sleep. Wi-Fi is still down.
        That(pump.Revision == 3 && pump.Problem(outlook.Id) == "offline", "The wake pull also failed offline");
        offline = false;
        engine.Clear();
        await Tick(5);
        await Tick(4);
        That(pump.Revision == 3, "Due delivery cannot bypass the ten-second wait");
        await Tick(1);
        CheckInboxFirst(engine, outlook, true, false, false);
        That(pump.Problem(outlook.Id) == null, "A full sync can deliver and refresh Inbox without a network event");
        engine.Clear();
        await Tick(5);
        CheckInboxFirst(engine, outlook, false, false, false);
    }

    private static async Task WakeDuringBackoff(Account outlook)
    {
        foreach (string scenario in new[] { "inbox", "delivery", "earlier read", "replacement" })
        {
            const int start = 1_800_000_000;
            var clock = new Clock(start);
            bool offline = true;
            bool queued = scenario == "delivery";
            var engine = new Recorder(new Script()
                .On("sync", _ =>
                {
                    if (offline) throw new MailException("offline");
                    if (clock.Now >= start + 1065) queued = false;
                    return new SyncPage(false, 0);
                })
                .On("deliverySchedule", _ => queued
                    ? new Dictionary<string, long> { [outlook.Id] = start + 1065 } : new Dictionary<string, long>())
                .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
            await using var mail = new Mail(engine);
            var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
            List<long> attempts = [];
            pump.Started += _ => attempts.Add(clock.Now - start);
            Account current = outlook;
            Task At(int seconds)
            {
                clock.Now = start + seconds;
                return pump.Run([current], () => Task.CompletedTask, default);
            }

            pump.RequestRefresh([outlook]);
            for (int t = 0; t <= 940; t += 5) await At(t);
            That(attempts.SequenceEqual([0, 10, 30, 90, 210, 450, 930]), "Outlook reached its 15-minute backoff");
            attempts.Clear();
            engine.Clear();
            // Retry passed at 990, but the next ordinary read is at 1830.
            int wake = scenario == "earlier read" ? 1825 : 1060;
            await At(wake);
            offline = false;
            if (scenario == "replacement") current = outlook with { Provider = "gmail" };
            for (int elapsed = 5; elapsed <= 30; elapsed += 5) await At(wake + elapsed);
            if (scenario == "replacement")
                That(attempts.Count == 0, "An account reusing the ID cannot inherit a wake check");
            else
            {
                long expected = scenario switch { "delivery" => 1065, "earlier read" => 1830, _ => 1070 };
                That(attempts.SequenceEqual([expected]),
                    $"Expected one {scenario} turn at {expected} after wake, got [{string.Join(", ", attempts)}]");
                CheckInboxFirst(engine, outlook, true);
            }
        }
    }

    private static async Task DelayedProbe(Account outlook, Account gmail)
    {
        foreach (bool delivery in new[] { false, true })
        {
            var clock = new Clock(1_800_000_000);
            var engine = new Recorder(new Script()
                .On("sync", r => r.GetProperty("accountId").GetString() == outlook.Id
                    ? throw new MailException("offline") : new SyncPage(false, 0))
                .On("deliverySchedule", _ => delivery ? new Dictionary<string, long> { [outlook.Id] = clock.Now }
                    : new Dictionary<string, long>())
                .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
            await using var mail = new Mail(engine);
            var release = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
            var both = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            int waiting = 0, attempts = 0;
            var pump = new SyncPump(mail, (account, ct) =>
            {
                if (account.Id == outlook.Id)
                {
                    attempts++;
                    return Task.FromResult("fictional");
                }
                if (++waiting == 2) both.TrySetResult();
                return release.Task.WaitAsync(ct);
            }, clock);
            Task Tick(int seconds, params Account[] accounts)
            {
                clock.Now += seconds;
                return pump.Run(accounts, () => Task.CompletedTask, default);
            }

            pump.RequestRefresh([outlook]);
            foreach (int seconds in new[] { 0, 10, 20, 30, 30, 120 }) await Tick(seconds, outlook);
            That(attempts == 5, "The wake failure at 210 schedules a check at 220");
            engine.Clear();
            var run = Tick(5, gmail, gmail with { Id = "other" }, outlook);
            try
            {
                await both.Task.WaitAsync(TimeSpan.FromSeconds(5));
                clock.Now += 60; // Both workers were busy past Retry (270), before Next (450).
            }
            finally
            {
                release.TrySetResult("fictional");
                await run.WaitAsync(TimeSpan.FromSeconds(5));
            }
            That(attempts == 6, "The first free worker takes the delayed check or a due delivery");
            CheckInboxFirst(engine, outlook, true);
            for (int i = 0; i < 11; i++) await Tick(5, outlook);
            That(attempts == 6, "Neither a failed probe nor a due delivery spins on ordinary ticks");
            await Tick(5, outlook);
            That(attempts == (delivery ? 7 : 6), "A real send keeps its next retry, an Inbox check runs once");
        }
    }

    private static async Task OfflineBackoff(Account gmail)
    {
        var clock = new Clock(1_800_000_000);
        long? pause = null;
        bool due = true;
        var engine = new Recorder(new Script()
            .On("sync", _ => throw new MailException("offline"))
            .On("deliverySchedule", _ => due ? new Dictionary<string, long> { [gmail.Id] = clock.Now } : new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, pause)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
        Task Tick(int seconds)
        {
            clock.Now += seconds;
            return pump.Run([gmail], () => Task.CompletedTask, default);
        }

        pump.RequestRefresh([gmail]);
        pump.Started += _ =>
        {
            if (pump.Revision == 0) clock.Now += 120;
        };
        await Tick(0);
        await Tick(10);
        That(pump.Revision == 2, "One extra launch check also applies to Gmail");
        pump.SetActive(false);
        pump.SetActive(true);
        await Tick(10);
        await Tick(9);
        That(pump.Revision == 2, "A slow launch pull and focus changes cannot rearm the extra retry");
        await Tick(1);
        That(pump.Revision == 3, "A failed extra check preserves the original 30-second deadline");
        for (int i = 0; i < 11; i++) await Tick(5);
        That(pump.Revision == 3, "The next ordinary failure waits a minute");
        await Tick(5);
        await Tick(10);
        That(pump.Revision == 4, "A minute between attempts with regular ticks is not sleep");

        // The fourth ordinary failure waits four minutes for reads, one minute for a due send.
        await Tick(120);
        pause = clock.Now + 20;
        await Tick(10);
        pause = null;
        await Tick(49);
        That(pump.Revision == 6, "A short provider pause on the extra check keeps the longer delivery backoff");
        await Tick(1);
        That(pump.Revision == 7, "Due mail retries at the original minute");
        due = false;
        await Tick(480);
        await Tick(10);
        for (int i = 0; i < 17; i++) await Tick(50);
        await Tick(39);
        That(pump.Revision == 9, "The extra check cannot shorten the ordinary 15-minute read backoff");
        await Tick(1);
        That(pump.Revision == 10, "The extra check cannot extend the ordinary read backoff either");
        due = true;
        pause = clock.Now + 120 + 45;
        await Tick(120);
        pause = null;
        await Tick(10);
        await Tick(34);
        That(pump.Revision == 11, "The provider pause overrides wake recovery even with delivery due");
        await Tick(1);
        That(pump.Revision == 12, "The provider deadline still releases the mailbox");
        CheckInboxFirst(engine, gmail, new bool[12]);
    }

    private static async Task OfflineReadBudget(Account gmail)
    {
        foreach (bool stillDue in new[] { false, true })
        {
            var clock = new Clock(1_800_000_000);
            long resume = clock.Now + 180;
            bool due = false;
            var engine = new Recorder(new Script()
                .On("sync", _ => due ? throw new MailException("offline") : new SyncPage(false, 0, ResumeAt: resume))
                .On("deliverySchedule", _ => due ? new Dictionary<string, long> { [gmail.Id] = clock.Now } : new Dictionary<string, long>())
                .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
            await using var mail = new Mail(engine);
            var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
            Task Tick(int seconds)
            {
                clock.Now += seconds;
                return pump.Run([gmail], () => Task.CompletedTask, default);
            }

            pump.RequestRefresh([gmail]);
            await Tick(0);
            due = true;
            await Tick(90);
            due = stillDue;
            await Tick(10);
            long attempts = stillDue ? 3 : 2;
            That(pump.Revision == attempts, "Only a still-due send can use the extra check during a read pause");
            due = false;
            await Tick(20);
            await Tick(59);
            That(pump.Revision == attempts, "A failed send cannot advance a budgeted read");
            await Tick(1);
            That(pump.Revision == attempts + 1, "The original read budget releases the Inbox on time");
        }
    }

    private static void CheckInboxFirst(Recorder engine, Account account, params bool[] expected)
    {
        var flags = engine.Calls.Where(c => c.Op == "sync" && c.Request.GetProperty("accountId").GetString() == account.Id)
            .Select(c => c.Request.TryGetProperty("inboxFirst", out var flag) ? flag.ValueKind : JsonValueKind.Undefined);
        That(flags.SequenceEqual(expected.Select(first => first ? JsonValueKind.True : JsonValueKind.Undefined)),
            $"Unexpected Inbox priority on sync pages for {account.Id}");
    }

    private static async Task InboxPages(Account outlook)
    {
        var other = outlook with { Id = "other", Email = "other@example.net" };
        Account[] accounts = [outlook, other];
        var clock = new Clock(1_800_000_000);
        bool more = true;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(more, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fictional"), clock);
        Task Run() => pump.Run(accounts, () => Task.CompletedTask, default);

        pump.RequestRefresh(accounts);
        await Run();
        CheckInboxFirst(engine, outlook, true, false, false);
        CheckInboxFirst(engine, other, true, false, false);

        // Both imports resume five seconds later. Only one was refreshed by the user.
        engine.Clear();
        clock.Now += 5;
        That(pump.RequestMailbox(outlook) && pump.RequestMailbox(outlook), "Repeated requests coalesce before the pull");
        await Run();
        CheckInboxFirst(engine, outlook, true, false, false);
        CheckInboxFirst(engine, other, false, false, false);

        engine.Clear();
        more = false;
        pump.RequestRefresh(accounts, other.Id);
        pump.Request(outlook.Id);
        await Run();
        CheckInboxFirst(engine, outlook, true);
        CheckInboxFirst(engine, other, true);
        engine.Clear();
        pump.Request(outlook.Id);
        await Run();
        CheckInboxFirst(engine, outlook, false);
        CheckInboxFirst(engine, other, false);

        engine.Clear();
        That(pump.RequestMailbox(outlook), "The original mailbox has a pending refresh");
        accounts[0] = outlook with { Email = "replacement@example.org" };
        await Run();
        CheckInboxFirst(engine, accounts[0], false);

        // F5 during an automatic pull must survive its remaining pages.
        engine.Clear();
        accounts = [other];
        more = true;
        clock.Now += 60;
        void RefreshDuringPull(string _)
        {
            pump.Started -= RefreshDuringPull;
            pump.RequestRefresh(accounts);
        }
        pump.Started += RefreshDuringPull;
        await Run();
        await Run();
        CheckInboxFirst(engine, other, false, false, false, true, false, false);
    }

    private static async Task OutlookRefreshAcrossEmptyPage(Account gmail, Account outlook)
    {
        Account[] accounts = [gmail, outlook];
        var dispatcher = SynchronizationContext.Current;
        var clock = new Clock(1_800_000_000);
        Row cached = new(outlook.Id, "cached", "Lee", "Agenda", "", clock.Now - 3, false, false, 1, false, "", "", "inbox");
        var other = cached with { AccountId = gmail.Id, At = clock.Now - 2 };
        var first = cached with { ThreadId = "first", At = clock.Now - 1 };
        var last = cached with { ThreadId = "last", At = clock.Now };
        MailPage inbox = new([other, cached], false, false, false, 1);
        var checkedNow = new MailStatus(0, false, false, false, 0, null, InboxCheckedAt: clock.Now);
        int page = 0;
        var third = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        var engine = new Recorder(new Script()
            .On("list", _ => inbox)
            .On("sync", request =>
            {
                if (request.GetProperty("accountId").GetString() != outlook.Id) return new SyncPage(false, 0);
                if (++page == 2) return new SyncPage(true, 0);
                if (page == 3)
                {
                    third.TrySetResult();
                    if (!release.Wait(TimeSpan.FromSeconds(15))) throw new TimeoutException();
                }
                inbox = inbox with { Rows = [page == 1 ? first : last, .. inbox.Rows], Version = inbox.Version + 1 };
                return new SyncPage(page == 1, 1);
            })
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", request => request.GetProperty("accountId").GetString() == outlook.Id
                ? checkedNow : checkedNow with { InboxCheckedAt = clock.Now - 600 }));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (account, _) => Task.FromResult("token " + account.Id), clock);
        List<Row> shown = [.. (await mail.List()).Rows];
        List<string?> checks = [];
        pump.InboxCheckSaved += _ => checks.Add(pump.MailboxNote(outlook));
        That(shown.SequenceEqual([other, cached]), "The unified Inbox starts with both cached conversations");
        List<int> updates = [];
        bool onDispatcher = true;
        pump.RequestRefresh(accounts);
        var run = pump.Run(accounts, async () =>
        {
            var next = await mail.List();
            onDispatcher &= SynchronizationContext.Current == dispatcher;
            Listing.Update(shown, next.Rows, row => row.Key, (a, b) => a == b);
            updates.Add(page);
        }, default);
        try
        {
            await third.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(!run.IsCompleted && pump.CheckingMailbox(outlook) && updates.SequenceEqual([1]) &&
                shown.SequenceEqual([first, other, cached]),
                "Page one reaches the Inbox before page three returns and the empty second page adds no update");
            var note = checkedNow.LastSyncNote(outlook, clock.Now, System.Globalization.CultureInfo.CurrentCulture);
            That(note != null && pump.MailboxNote(outlook) == note && checks.SequenceEqual([note]),
                "The Outlook check is visible in the account picker while older pages are still loading");
        }
        finally
        {
            release.Set();
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(onDispatcher && updates.SequenceEqual([1, 3]) && shown.SequenceEqual([last, first, other, cached]),
            "One refresh displays both Outlook arrivals on the dispatcher and preserves both accounts' cached rows");
        CheckInboxFirst(engine, outlook, true, false, false);
        CheckInboxFirst(engine, gmail, false);
        That(engine.Calls.Where(c => c.Op == "sync").All(c =>
            c.Request.GetProperty("token").GetString() == "token " + c.Request.GetProperty("accountId").GetString()),
            "Each page uses the credentials of its own mailbox");
    }

    private static async Task SuspendedMailbox(Account slow, Account ready, bool duringSync, bool manual = false)
    {
        var dispatcher = SynchronizationContext.Current;
        var credential = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var shown = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var returned = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var finishUpdate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var engine = new Recorder(new Script()
            .On("sync", request =>
            {
                if (duringSync && request.GetProperty("accountId").GetString() == slow.Id)
                {
                    entered.TrySetResult();
                    release.Wait(TimeSpan.FromSeconds(15));
                    returned.TrySetResult();
                }
                return new SyncPage(false, 1);
            })
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (account, ct) =>
        {
            if (duringSync || account.Id != slow.Id) return Task.FromResult("token " + account.Id);
            entered.TrySetResult();
            return credential.Task.WaitAsync(ct);
        });
        int changes = 0;
        bool onDispatcher = true;
        Account[] all = [slow, ready];
        if (manual) pump.RequestRefresh(all);
        That(pump.RefreshCaption(all) == (manual ? "Updating 2 inboxes…" : null),
            "A requested refresh names both inboxes before either starts");
        var run = pump.Run(all, async () =>
        {
            onDispatcher &= SynchronizationContext.Current == dispatcher;
            changes++;
            shown.TrySetResult();
            if (duringSync) await finishUpdate.Task;
        }, default);
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            await shown.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(!run.IsCompleted && pump.Running && pump.Syncing && changes == 1 &&
                engine.Calls.Any(c => c.Op == "sync" && c.Request.GetProperty("accountId").GetString() == ready.Id),
                $"The other Inbox updates during a stalled {(duringSync ? "sync" : "sign-in")}");
            if (duringSync)
            {
                release.Set();
                await returned.Task.WaitAsync(TimeSpan.FromSeconds(5));
                await Dispatcher.Settle();
                That(changes == 1, "The second page waits for the current Inbox update to finish");
            }
            else
            {
                using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(5));
                while (pump.Revision == 0) await Task.Delay(10, limit.Token);
                var checkedForReplies = pump.ReplySnapshot();
                That(checkedForReplies(ready.Id) && !checkedForReplies(slow.Id),
                    "Only the completed mailbox is ready for reminders while sign-in waits");
                MailPage empty = new([], false, false, false, 1);
                var selected = pump.InboxActivity([ready], empty, 0);
                var unified = pump.InboxActivity(all, empty, 0);
                That(InboxEmptyState.NeedsConfirmation(selected.Page, selected.Unavailable, selected.Syncing) &&
                    unified.Syncing && !InboxEmptyState.NeedsConfirmation(unified.Page, unified.Unavailable, unified.Syncing),
                    "A settled mailbox can confirm while All accounts still waits for the other sign-in");
                string? pending = manual ? $"Updating {slow.Email}…" : null;
                That(pump.RefreshCaption(all) == pending && pump.RefreshCaption([slow]) == pending &&
                    pump.RefreshCaption([ready]) == null && pump.RefreshingMailbox(slow) == manual &&
                    !pump.RefreshingMailbox(ready) && pump.RefreshCaption([slow with { Email = "other@example.org" }]) == null,
                    "Reloading the list shows only the waiting mailbox and keeps automatic polls quiet");
            }
        }
        finally
        {
            release.Set();
            finishUpdate.TrySetResult();
            credential.TrySetResult("token " + slow.Id);
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        var calls = engine.Calls.Where(c => c.Op == "sync").Select(c => c.Request).ToArray();
        That(calls.Length == 2 && calls.All(r => r.GetProperty("token").GetString() == "token " + r.GetProperty("accountId").GetString())
            && changes == 2 && onDispatcher && pump.Revision == 2 && !pump.Running && !pump.Syncing,
            "Both mailboxes use their own credentials and publish their changes on the dispatcher");
        That(pump.RefreshCaption(all) == null, "The caption clears when the final mailbox finishes");
    }

    private static async Task SelectedRefresh(Account first, Account outlook)
    {
        var second = first with { Id = "other", Email = "other@example.net" };
        Account[] accounts = [first, second, outlook];
        var clock = new Clock(1_800_000_000);
        long? retryAfter = clock.Now + 45;
        var release = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        var both = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 1))
            .On("status", request => new MailStatus(0, false, false, false, 0,
                request.GetProperty("accountId").GetString() == outlook.Id ? retryAfter : null)));
        await using var mail = new Mail(engine);
        List<string> reads = [];
        var pump = new SyncPump(mail, (account, ct) =>
        {
            reads.Add(account.Id);
            if (account.Id == outlook.Id) return Task.FromResult("outlook token");
            if (reads.Contains(first.Id) && reads.Contains(second.Id)) both.TrySetResult();
            return release.Task.WaitAsync(ct);
        }, clock);
        Task Run() => pump.Run(accounts, () => Task.CompletedTask, default);

        pump.RequestRefresh(accounts, outlook.Id);
        var run = Run();
        try
        {
            // Once both workers are waiting for credentials, no other pull can finish.
            await both.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(reads.SequenceEqual([outlook.Id, first.Id, second.Id]) && pump.Revision == 1 &&
                engine.Count("sync") == 1 && !run.IsCompleted,
                "Manual refresh finishes the selected Inbox before two slow sign-ins can occupy both workers");
            That(pump.RefreshCaption(accounts) == "Updating 2 inboxes…" && pump.RefreshCaption([outlook]) == null,
                "A paused account is excluded while both other mailboxes are still refreshing");
        }
        finally
        {
            release.TrySetResult("fictional");
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(pump.Revision == 3 && engine.Count("sync") == 3, "Manual refresh also checks both other accounts");
        CheckInboxFirst(engine, outlook, true);
        CheckInboxFirst(engine, first, false);
        CheckInboxFirst(engine, second, false);

        reads.Clear();
        retryAfter = null;
        pump.RequestRefresh(accounts, outlook.Id);
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id]), "Selecting Outlook respects its provider pause");
        reads.Clear();
        clock.Now += 60;
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id, outlook.Id]), "The next interval uses ordinary account order");
        reads.Clear();
        pump.RequestRefresh(accounts);
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id, outlook.Id]), "Unified refresh checks all mailboxes in order");
    }

    private static async Task RefreshOneMailbox(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        var sample = gmail with { Id = "sample", Sample = true };
        long? retryAfter = null;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", request => new MailStatus(0, false, false, false, 0,
                request.GetProperty("accountId").GetString() == outlook.Id ? retryAfter : null)));
        await using var mail = new Mail(engine);
        List<string> reads = [], checks = [];
        var pump = new SyncPump(mail, (account, _) =>
        {
            reads.Add(account.Id);
            return Task.FromResult("fictional");
        }, clock);
        pump.MailboxChecked += checks.Add;
        Task Run() => pump.Run([gmail, sample, outlook], () => Task.CompletedTask, default);
        await Run();
        reads.Clear();
        checks.Clear();

        clock.Now += 10;
        retryAfter = clock.Now + 65;
        outlook = outlook with { Signature = "Regards" };
        That(pump.RequestMailbox(outlook) && pump.CheckingMailbox(outlook) && !pump.CheckingMailbox(gmail),
            "Refresh shows progress even after saving a signature");
        That(!pump.CheckingMailbox(outlook with { Email = "other@example.net" }) &&
            !pump.CheckingMailbox(outlook with { Provider = "gmail" }), "A replacement account does not inherit progress");
        await Run();
        That(!pump.CheckingMailbox(outlook), "Completing a refresh clears its progress");
        That(reads.SequenceEqual([outlook.Id]) && checks.SequenceEqual([outlook.Id]),
            "Refreshing Outlook checks only Outlook and reports completion even without new mail");
        reads.Clear();
        retryAfter = null;
        That(!pump.RequestMailbox(sample) && !pump.RequestMailbox(outlook) && !pump.CheckingMailbox(outlook),
            "Sample mail and provider pauses stay idle");
        await Run();
        That(reads.Count == 0, "A sample and a paused mailbox cannot trigger a credential read");
        clock.Now += 50;
        await Run();
        That(reads.SequenceEqual([gmail.Id]), "Gmail keeps its original refresh deadline");
        clock.Now += 15;
        await Run();
        That(reads.SequenceEqual([gmail.Id, outlook.Id]), "Outlook resumes at the provider deadline");
        CheckInboxFirst(engine, outlook, false, true, false);
        retryAfter = clock.Now + 70;
        pump.RequestMailbox(outlook);
        await Run();
        reads.Clear();
        pump.Request();
        await Run();
        That(!pump.CheckingMailbox(outlook) && pump.PausedUntil(outlook.Id) != null &&
            reads.SequenceEqual([gmail.Id]), "Refresh all leaves a paused mailbox idle, including in Settings");
        // Settings can open with a snapshot that has no retry time while the pump still has a hold.
        var cached = new MailStatus(0, true, false, false, 0, null, HistoryPending: true);
        var connection = new SyncPump.MailboxConnection(pump, outlook, cached, reviewingAddress: false);
        string? History() => connection.Read(pump, [outlook])?.State.HistoryNote(clock.Now,
            System.Globalization.CultureInfo.InvariantCulture, pump.PausedUntil(outlook.Id) != null);
        retryAfter = null;
        That(History() == "Older mail paused", "The provider hold applies to the open Settings row.");
        clock.Now += 70;
        That(History() == "Older mail pending", "Settings leaves the hold at the deadline before another check.");
        clock.Now--;
        That(History() == "Older mail paused", "Rolling the clock back restores the hold on the same snapshot.");
        clock.Now++;
        await Run();
        That(pump.PausedUntil(outlook.Id) == null && reads.Count(id => id == outlook.Id) == 1,
            "The queued refresh runs once when the pause ends");
    }

    private static void HistoryResumeTime()
    {
        const long now = 1_800_000_000;
        var culture = System.Globalization.CultureInfo.InvariantCulture;
        var status = Wire.Decode<MailStatus>("""
            {"ok":true,"data":{"historyPending":true,"historyMessages":1234,"historyResumeAt":1800000060}}
            """);
        var local = DateTimeOffset.FromUnixTimeSeconds(now + 60).LocalDateTime.ToString("T", culture);
        That(status.HistoryResumeAt == now + 60 && status.RetryAfter == null &&
            status.HistoryNote(now, culture) == $"Older mail resumes after {local} · 1,234 messages on device" &&
            (status with { HistoryChecked = 1 }).HistoryNote(now + 59, culture) ==
                $"Mail recheck resumes after {local} · 1 message checked",
            "Local waits show the device time with seconds and the appropriate count through the last second.");
        const string pending = "Older mail pending · 1,234 messages on device";
        That(status.HistoryNote(now - 1, culture) == pending && status.HistoryNote(now + 60, culture) == pending &&
            status.HistoryNote(now + 61, culture) == pending &&
            (status with { HistoryResumeAt = long.MaxValue }).HistoryNote(now, culture) == pending &&
            (status with { HistoryPending = false }).HistoryNote(now, culture) == null,
            "Only pending history with a future deadline at most a minute away shows the wait.");
        const string paused = "Older mail paused · 1,234 messages on device";
        That((status with { Offline = true }).HistoryNote(now, culture) == paused &&
            (status with { RetryAfter = now + 20 }).HistoryNote(now, culture) == paused &&
            status.HistoryNote(now, culture, providerPaused: true) == paused &&
            (status with { HistoryStalled = true }).HistoryNote(now, culture) == pending + " · Some folders couldn’t update" &&
            (status with { HistoryStalled = true, HistoryRetryAfter = now + 90 }).HistoryNote(now, culture)!
                .StartsWith(pending + " · Some folders paused until ", StringComparison.Ordinal),
            "Offline, provider and folder warnings take precedence over a local wait.");
    }

    private static async Task MailboxHistory(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        var gap = new MailStatus(0, true, false, false, 0, null);
        var checking = gap with { HistoryPending = true, HistoryChecked = 12, HistoryMessages = 90 };
        var stalled = gap with { HistoryStalled = true };
        var culture = System.Globalization.CultureInfo.InvariantCulture;
        That(gap.HistoryNote(clock.Now, culture) == null &&
            (checking with { HistoryChecked = null }).HistoryNote(clock.Now, culture) == "Older mail pending · 90 messages on device",
            "A single missing message never describes an active import.");
        var retrying = checking with { RetryAfter = clock.Now + 30 };
        That(retrying.HistoryNote(clock.Now + 29, culture) == "Mail recheck paused · 12 messages checked" &&
            retrying.HistoryNote(clock.Now + 30, culture) == "Mail recheck pending · 12 messages checked",
            "The same snapshot keeps the checked count when the retry deadline passes.");
        Account[] accounts = [gmail, outlook];
        checking = checking with { HistoryResumeAt = clock.Now + 17 };
        var resumes = DateTimeOffset.FromUnixTimeSeconds(clock.Now + 17).LocalDateTime;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 0, Incomplete: true))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", request => request.GetProperty("accountId").GetString() == gmail.Id ? checking : stalled));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        await pump.Run(accounts, () => Task.CompletedTask, default);
        var issue = pump.InboxNotice(accounts, _ => true);
        That(issue.Text.Contains(outlook.Email) && !issue.Text.Contains(gmail.Email) &&
            issue.Action?.Label == "Retry" && pump.InboxNotice([gmail], _ => true).Text == "",
            "Only the account with an interrupted folder gets a Retry action.");
        That(pump.HistoryNote(accounts) == $"{gmail.Email} · Mail recheck" && pump.HistoryNote([gmail]) == "Mail recheck" &&
            pump.HistoryNote([outlook]) == null && pump.PausedUntil(gmail.Id) == null &&
            pump.MailboxNote(gmail) == $"Mail recheck resumes after {resumes:T} · 12 messages checked",
            "A folder warning leaves the other mailbox’s local wait visible in detail without a provider hold.");
        MailPage disconnected = new([], false, true, false, 1, OfflineAccounts: [gmail.Id]);
        That(pump.MailboxNote(gmail, disconnected, pump.StatusRevision) == "Offline" &&
            pump.HistoryProgress(accounts, disconnected, pump.StatusRevision) == (null, null),
            "A newer offline page supersedes a wait in both the account menu and the list.");
        clock.Now += 17;
        That(pump.MailboxNote(gmail) == "Mail recheck pending · 12 messages checked",
            "The saved status loses its wait at the deadline without a new sync.");
        await issue.Action!.Run(pump, [gmail], () => throw new Exception("Switched scope"), _ => throw new Exception("Unexpected login"));
        async Task<(string? Caption, string? Detail)> Combined(MailStatus second)
        {
            stalled = second;
            clock.Now += 300;
            await pump.Run(accounts, () => Task.CompletedTask, default);
            return pump.HistoryProgress(accounts);
        }
        long until = clock.Now + 900;
        var local = DateTimeOffset.FromUnixTimeSeconds(until).LocalDateTime;
        var waiting = gap with { HistoryStalled = true, HistoryRetryAfter = until };
        That(waiting.HistoryNote(clock.Now, culture) == $"Older mail paused until {local.ToString("t", culture)}" &&
            waiting.HistoryNote(until, culture) == "Older mail pending" &&
            (waiting with { HistoryRetryAfter = long.MaxValue }).HistoryNote(clock.Now, culture) == "Some folders couldn’t update" &&
            (checking with { HistoryStalled = true }).HistoryNote(clock.Now, culture) ==
                "Mail recheck pending · 12 messages checked · Some folders couldn’t update",
            "A timed wait has its own end time, and an interrupted folder preserves the count in Settings.");
        var mixedNote = $"{outlook.Email} · Older mail paused until {local:t}.\n{gmail.Email} · Mail recheck";
        That(await Combined(waiting) == (mixedNote, "12 checked") && pump.HistoryNote([outlook, gmail]) == mixedNote &&
            pump.HistoryProgress([outlook]) == ($"Older mail paused until {local:t}", null) &&
            pump.HistoryNote([gmail]) == "Mail recheck" &&
            pump.InboxNotice(accounts, _ => true) == ("", null) && pump.PausedUntil(outlook.Id) == null,
            "A scheduled pause leaves the other mailbox visible and never blocks the next Inbox check.");
        That(await Combined(waiting with { HistoryPending = true, HistoryMessages = 70 }) ==
            ($"{outlook.Email} · Some folders paused until {local:t}.\nMail history in 2 accounts", "12 checked · 160 on device") &&
            pump.HistoryProgress([outlook]) == ($"Some folders paused until {local:t}.\nOlder mail", "70 on device") &&
            pump.MailboxNote(outlook) == $"Older mail pending · 70 messages on device · Some folders paused until {local:t}",
            "Remaining folders can progress while a listing waits.");
        const string history = "Mail history in 2 accounts", recheck = "Mail recheck in 2 accounts";
        That(await Combined(waiting) == (history, $"{gmail.Email} · 12 checked") && pump.InboxNotice(accounts, _ => true) == ("", null),
            "When the deadline passes the stale snapshot never turns into a folder failure.");
        That(await Combined(checking) == (recheck, "24 checked") &&
            await Combined(checking with { HistoryChecked = 0 }) == (recheck, "12 checked") &&
            pump.HistoryProgress([outlook]).Detail == "0 checked" &&
            await Combined(checking with { HistoryChecked = long.MaxValue }) == (recheck, null),
            "A recheck can start at zero. An overflowing sum drops the count, preserving the caption.");
        var downloading = checking with { HistoryChecked = null };
        That(await Combined(downloading) == (history, "12 checked · 180 on device") &&
            await Combined(downloading with { HistoryMessages = -1 }) == (history, $"{gmail.Email} · 12 checked") &&
            await Combined(downloading with { HistoryMessages = null }) == (history, $"{gmail.Email} · 12 checked"),
            "The count on device includes both caches. The verified count belongs only to the rechecking mailbox.");
        MailPage mixed = new([], false, true, false, 1, OfflineAccounts: [outlook.Id]);
        long read = pump.StatusRevision;
        That(pump.DisconnectedNote(accounts, mixed, read) == $"{outlook.Email} · Disconnected" &&
            pump.MailboxNote(outlook, mixed, read) == "Offline" &&
            pump.MailboxNote(gmail, mixed, read) == "Mail recheck pending · 12 messages checked" &&
            pump.HistoryProgress(accounts, mixed, read) == ($"{gmail.Email} · Mail recheck", "12 checked"),
            "A new list supersedes an earlier healthy status for only the mailbox that disconnected.");
        await Combined(checking);
        That(pump.DisconnectedNote(accounts, mixed, read) == null &&
            pump.MailboxNote(outlook, mixed, read) == "Mail recheck pending · 12 messages checked" &&
            pump.HistoryProgress(accounts, mixed, read) == (recheck, "24 checked"),
            "A later status clears an older list warning without waiting for changed rows.");
        var append = pump.AppendCoverage(new([], false, false, false, 2), mixed, read);
        That(append.Incomplete && !append.IsOffline(outlook.Id),
            "Appending after recovery keeps the search gap without reviving an old warning.");
        checking = checking with { HistoryChecked = 1240 };
        downloading = downloading with { HistoryMessages = 8790 };
        var totals = (history, $"{1240:N0} checked · {8880:N0} on device");
        That(await Combined(downloading) == totals && pump.HistoryProgress([outlook, gmail]) == totals,
            "Mixed progress uses local number formatting in a consistent order.");
        checking = downloading;
        const string older = "Older mail in 2 accounts";
        var single = $"{8790:N0} on device";
        That(await Combined(checking) == (older, $"{17580:N0} on device") &&
            await Combined(checking with { HistoryMessages = null }) == (older, null) &&
            await Combined(checking with { HistoryMessages = long.MaxValue }) == (older, null) &&
            await Combined(checking with { HistoryChecked = -1 }) == (older, $"{17580:N0} on device") &&
            await Combined(checking with { Offline = true }) == ($"{gmail.Email} · Older mail", single),
            "Unknown or overflowing totals disappear. An invalid recheck never replaces the device count.");
        That(await Combined(waiting) == (older, $"{gmail.Email} · {single}") &&
            await Combined(waiting with { HistoryMessages = 900 }) == (older, $"{gmail.Email} · {single}"),
            "An expired pause cannot hide another account's count or contribute an idle mailbox's cache.");
        var discovery = waiting with { FolderListPaused = true, HistoryRetryAfter = clock.Now + 600 };
        var resume = DateTimeOffset.FromUnixTimeSeconds(clock.Now + 600).LocalDateTime;
        That(await Combined(discovery) ==
                ($"{outlook.Email} · Folder list paused until {resume:t}.\n{gmail.Email} · Older mail", single) &&
            pump.InboxNotice(accounts, _ => true) == ("", null) && pump.PausedUntil(outlook.Id) == null,
            "An Outlook folder walk waits independently of Gmail and the Inbox");
        That(await Combined(discovery) == ($"{gmail.Email} · Older mail", single) &&
            pump.HistoryNote([outlook]) == null && discovery.HistoryNote(clock.Now, culture) == null &&
            (discovery with { HistoryPending = true }).HistoryNote(clock.Now, culture) == "Older mail pending" &&
            (discovery with { HistoryRetryAfter = null }).HistoryNote(clock.Now, culture) == "Some folders couldn’t update",
            "Expiry of a folder check cannot create a new import or hide a separate failure");
        checking = checking with { HistoryStalled = true };
        That(await Combined(checking) == (older, $"{17580:N0} on device") &&
            pump.InboxNotice(accounts, _ => true) == ("Folder sync issues in 2 accounts", null),
            "Folder warnings retain priority while pending folders continue to count.");
        until = clock.Now + 900;
        local = DateTimeOffset.FromUnixTimeSeconds(until).LocalDateTime;
        checking = gap;
        That(await Combined(downloading with { HistoryStalled = true, HistoryRetryAfter = until }) ==
            ($"{outlook.Email} · Some folders paused until {local:t}.\nOlder mail", single),
            "One mailbox with both waiting and active folders needs its address only once.");
    }

    private static async Task GmailHistoryTotals(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        var culture = (System.Globalization.CultureInfo)System.Globalization.CultureInfo.InvariantCulture.Clone();
        culture.NumberFormat.NumberGroupSeparator = ".";
        var download = Wire.Decode<MailStatus>("""
            {"ok":true,"data":{"historyPending":true,"historyMessages":1200,"historyTotal":9100}}
            """);
        var check = download with { HistoryChecked = 80 };
        string? Note(MailStatus status) => status.HistoryNote(clock.Now, culture, provider: Provider.Gmail);
        const string saved = "Older mail pending · 1.200 messages on device";
        That(download.HistoryTotal == 9100 && Note(download) == saved + " · 9.100 in Gmail" &&
            Note(check) == "Mail recheck pending · 80 messages checked · 9.100 in Gmail" &&
            Note(download with { HistoryChecked = -1 }) == saved &&
            Note(download with { HistoryPending = false }) == null &&
            Note(download with { HistoryPending = false, HistoryStalled = true }) == "Some folders couldn’t update",
            "Only an active Gmail listing with a valid count gets a localized mailbox total.");
        foreach (var raw in new[] { "null", "\"9100\"", "9100.5", "9223372036854775808", "{}" })
        {
            var status = Wire.Decode<MailStatus>($$$"""
                {"ok":true,"data":{"historyTotal":{{{raw}}},"historyPending":true,"historyMessages":1200}}
                """);
            That(status.HistoryTotal == null && Note(status) == saved,
                "A malformed optional total leaves the rest of the status readable.");
        }

        var second = gmail with { Id = "other", Email = "other@example.net" };
        Account[] accounts = [gmail, second, outlook];
        var first = download;
        var work = download with { HistoryMessages = 300, HistoryTotal = 1900 };
        var other = work;
        var script = new Script()
            .On("sync", _ => new SyncPage(false, 0, Incomplete: true))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", request => request.GetProperty("accountId").GetString() == gmail.Id ? first : other);
        await using var mail = new Mail(new Recorder(script));
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        async Task<(string? Caption, string? Detail)> Read(MailStatus next)
        {
            other = next;
            pump.Request();
            await pump.Run(accounts, () => Task.CompletedTask, default);
            return pump.HistoryProgress([gmail, second]);
        }
        const string older = "Older mail in 2 accounts", checking = "Mail recheck in 2 accounts";
        var onDevice = $"{1500:N0} on device";
        That(await Read(work) == (older, $"{onDevice} · {11000:N0} in Gmail") &&
            pump.HistoryProgress([gmail]) == ("Older mail", $"{1200:N0} on device · {9100:N0} in Gmail") &&
            pump.MailboxNote(gmail) == $"Older mail pending\n{1200:N0} messages on device · {9100:N0} in Gmail" &&
            pump.HistoryProgress([gmail, outlook]) == (older, onDevice) &&
            pump.MailboxNote(outlook) == $"Older mail pending · {300:N0} messages on device",
            "Gmail totals belong in the count detail only and cannot cover another provider.");
        That(await Read(work with { HistoryTotal = 300 }) == (older, $"{onDevice} · {9400:N0} in Gmail"),
            "A mailbox at its reported size still contributes to an unfinished combined listing.");
        foreach (long? total in new long?[] { null, -1, 0, 299, long.MaxValue })
            That(await Read(work with { HistoryTotal = total }) == (older, onDevice),
                "A missing, invalid or overflowing total keeps the combined count alone.");
        first = check;
        var recheck = work with { HistoryChecked = 0, HistoryTotal = 100 };
        That(await Read(recheck) == (checking, $"{80:N0} checked · {9200:N0} in Gmail") &&
            await Read(recheck with { HistoryChecked = 100 }) == (checking, $"{180:N0} checked · {9200:N0} in Gmail") &&
            await Read(recheck with { HistoryChecked = -1 }) == ("Mail history in 2 accounts", null) &&
            await Read(download) == ("Mail history in 2 accounts", $"{80:N0} checked · {2400:N0} on device"),
            "Rechecks compare each checked count with its own total. Mixed modes keep their separate counts.");
        script.On("status", _ => throw new MailException("unavailable"));
        That(await Read(work) == (null, null) && pump.MailboxNote(gmail) == null,
            "An unavailable status clears the previous Gmail counts and totals.");
    }

    private static async Task HistoryProgress(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        Account[] accounts = [gmail, outlook];
        var gap = new MailStatus(0, true, false, false, 0, null);
        var home = gap with { HistoryPending = true, HistoryChecked = 10 };
        var work = gap with { HistoryStalled = true };
        bool readable = true;
        int remaining = 0, reloads = 0;
        bool Home(JsonElement request) => request.GetProperty("accountId").GetString() == gmail.Id;
        var engine = new Recorder(new Script()
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("sync", request =>
            {
                if (!Home(request)) return new SyncPage(false, 0, Incomplete: work.Incomplete);
                if (remaining > 0)
                {
                    home = home with { HistoryChecked = home.HistoryChecked + 10 };
                    remaining--;
                }
                return new SyncPage(remaining > 0, 0, Incomplete: home.Incomplete);
            })
            .On("status", request => !readable ? throw new MailException("unavailable") : Home(request) ? home : work));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        Task Tick() => pump.Run(accounts, () => { reloads++; return Task.CompletedTask; }, default);
        await Tick();
        reloads = 0;
        List<(string? Caption, string? Detail)> progress = [];
        List<string?> detail = [];
        string? warning = null;
        void Show()
        {
            progress.Add(pump.HistoryProgress(accounts));
            detail.Add(pump.MailboxNote(gmail));
            warning = pump.InboxNotice(accounts, _ => true).Text;
        }
        pump.InboxCheckSaved += _ => Show();
        pump.MailboxChecked += _ => Show();
        remaining = 3;
        pump.RequestMailbox(gmail);
        await Tick();
        That(reloads == 0 && progress.All(note => note.Caption == $"{gmail.Email} · Mail recheck") &&
            progress.Select(note => note.Detail).SequenceEqual(["20 checked", "30 checked", "40 checked"]) &&
            detail.SequenceEqual(new[] { 20, 30, 40 }.Select(count => $"Mail recheck pending · {count} messages checked")) &&
            warning == $"{outlook.Email} · Some folders couldn’t update",
            "Each metadata-only page updates mailbox detail without changing the folder warning or reloading rows");

        progress.Clear();
        home = gap;
        pump.RequestMailbox(gmail);
        await Tick();
        That(reloads == 0 && progress.Count == 1 && progress[0] == (null, null) && warning!.Contains(outlook.Email),
            "An unrelated coverage gap cannot keep a completed recheck on screen");

        home = gap with { HistoryPending = true, RetryAfter = clock.Now + 90 };
        work = gap with { HistoryPending = true, HistoryMessages = 50 };
        pump.Request();
        await Tick();
        That(reloads == 0 && progress.Last() == ($"{outlook.Email} · Older mail", "50 on device") &&
            warning!.Contains(gmail.Email), "The paused mailbox does not mask a different mailbox's progress");
        work = gap with { Incomplete = false };
        pump.RequestMailbox(outlook);
        await Tick();
        That(reloads == 1 && progress.Last() == (null, null) && warning!.Contains(gmail.Email),
            "The final status clears progress after the coverage reload even while another mailbox remains paused");

        work = gap with { HistoryPending = true, HistoryMessages = 60, InboxCheckedAt = clock.Now };
        pump.RequestMailbox(outlook);
        await Tick();
        readable = false;
        pump.RequestMailbox(outlook);
        await Tick();
        That(progress[^2] == ($"{outlook.Email} · Older mail", "60 on device") && progress.Last() == (null, null) &&
            pump.MailboxNote(outlook) == work.LastSyncNote(outlook, clock.Now, System.Globalization.CultureInfo.CurrentCulture),
            "An unavailable status cannot keep an old progress count alive or erase the last Inbox check");

        readable = true;
        work = gap with { HistoryStalled = true, HistoryRetryAfter = clock.Now + 900, InboxCheckedAt = clock.Now };
        pump.RequestMailbox(outlook);
        await Tick();
        That(pump.HistoryNote([outlook])?.StartsWith("Older mail paused until ") == true,
            "The last good status identifies the wait as a listing delay");
        readable = false;
        clock.Now += 900;
        pump.RequestMailbox(outlook);
        await Tick();
        That(pump.HistoryNote(accounts) == null && pump.InboxNotice([outlook], _ => true) == ("", null) &&
            pump.MailboxNote(outlook) == work.LastSyncNote(outlook, clock.Now, System.Globalization.CultureInfo.CurrentCulture),
            "An expired listing pause cannot keep mail pending when the next status is unavailable");

        // Change the login after the pull starts but before its status returns.
        progress.Clear();
        var replacement = outlook with { Email = "new@example.org" };
        readable = true;
        pump.RequestMailbox(outlook);
        pump.Started += _ => pump.RequestRefresh([replacement]);
        await Tick();
        That(progress.Count == 0 && pump.HistoryNote([replacement]) == null && pump.HistoryNote([outlook]) == null,
            "A retired login cannot publish a completion or supply progress to a replacement with the same ID");
    }

    private static async Task InboxNotice(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        var status = new MailStatus(0, false, false, false, 0, null);
        Account[] accounts = [gmail, outlook];
        string? problem = "offline", other = null;
        var engine = new Recorder(new Script()
            .On("sync", r => (r.GetProperty("accountId").GetString() == outlook.Id ? problem : other) is string code
                ? throw new MailException(code) : new SyncPage(false, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", r => r.GetProperty("accountId").GetString() == gmail.Id
                ? status with { HistoryPending = true, HistoryChecked = 3 } : status));
        await using var mail = new Mail(engine);
        TaskCompletionSource<string>? slow = null;
        var pump = new SyncPump(mail, (account, ct) => account == gmail && slow != null
            ? slow.Task.WaitAsync(ct) : Task.FromResult("fixture"), clock);
        bool configured = true;
        var signIns = new List<Account>();
        Task Tick() => pump.Run(accounts, () => Task.CompletedTask, default);
        Task Reconnect(Account account) { signIns.Add(account); return Task.CompletedTask; }
        (string Text, SyncPump.InboxAction? Action) Notice() => pump.InboxNotice(accounts, _ => configured);
        Task Click(SyncPump.InboxAction action) => action.Run(pump, accounts, Tick, Reconnect);

        MailPage mixed = new([], false, true, false, 1, OfflineAccounts: [outlook.Id]);
        long read = pump.StatusRevision;
        That(pump.DisconnectedNote(accounts, mixed, read) == $"{outlook.Email} · Disconnected" &&
            pump.DisconnectedNote([gmail], mixed, read) == null, "Before the first check, only the disconnected mailbox is named");
        await Tick();
        engine.Clear();
        var retry = Notice().Action ?? throw new Exception("Missing Retry");
        That(retry.Label == "Retry" && retry.Name.Contains(outlook.Email) &&
            Notice().Text == $"{outlook.Email}: {new MailException("offline").Message}" &&
            pump.DisconnectedNote(accounts, mixed, read) == null && pump.HistoryNote(accounts) == $"{gmail.Email} · Mail recheck",
            "All accounts shows one warning for offline Outlook alongside healthy Gmail");
        await retry.Run(new SyncPump(mail, (_, _) => Task.FromResult("fixture")), accounts, Tick, Reconnect);
        await retry.Run(pump, [gmail], Tick, Reconnect);
        await retry.Run(pump, [gmail, outlook with { }], Tick, Reconnect);
        configured = false;
        await Click(retry);
        That(Notice().Action == null && engine.Calls.Length == 0 && !pump.CheckingMailbox(outlook),
            "An old store, removed or replaced mailbox and unavailable provider cannot request a retry");

        configured = true;
        problem = "unauthorized";
        status = status with { Offline = true };
        await Click(retry);
        await Click(retry);
        CheckInboxFirst(engine, outlook, true);
        That(engine.Count("sync") == 1 && signIns.Count == 0, "Retry targets only Outlook and cannot become a sign-in");
        var signIn = Notice().Action ?? throw new Exception("Missing sign-in");
        That(Notice().Text == $"{outlook.Email}: {new MailException("unauthorized").Message}" &&
            pump.DisconnectedNote(accounts, mixed, read) == null && pump.HistoryNote(accounts) == $"{gmail.Email} · Mail recheck",
            "A refused sign-in replaces the offline warning without suppressing the other mailbox");
        status = status with { Offline = false };
        await Click(signIn);
        That(signIn.Label == "Sign in" && signIn.Name.Contains(outlook.Email) &&
            signIns.Count == 1 && ReferenceEquals(signIns.Single(), outlook), "Sign in reconnects the original account");
        configured = false;
        await Click(signIn);
        That(Notice().Action == null && signIns.Count == 1, "Sign in needs a configured provider at click time");
        configured = true;
        pump.RequestMailbox(outlook);
        await Click(signIn);
        That(Notice().Action == null && signIns.Count == 1, "A pending check takes priority over the previous error");

        other = "offline";
        pump.Request();
        await Tick();
        await Click(signIn);
        That(Notice().Text.Split('\n').Length == 2 && Notice().Action == null && signIns.Count == 1,
            "A second warning leaves both messages without a shared action");
        other = null;
        status = status with { AddressChange = new(outlook.Id, outlook.Email, "new@example.org", "review", clock.Now + 60) };
        pump.Request();
        await Tick();
        await Click(signIn);
        That(Notice().Action == null && signIns.Count == 1, "A pending address review stays in Settings");
        status = status with { AddressChange = null, RetryAfter = clock.Now + 45 };
        pump.RequestMailbox(outlook);
        await Tick();
        await Click(signIn);
        That(Notice().Text.Contains("wait until") && Notice().Action == null && signIns.Count == 1,
            "The provider pause replaces the action");
        clock.Now += 45;
        problem = null;
        status = status with { RetryAfter = null };
        await Tick();
        await Click(signIn);
        That(Notice() == ("", null) && signIns.Count == 1 && pump.DisconnectedNote(accounts, mixed, read) == null,
            "A fresh check retires the warning and its action even before the old page is replaced");

        problem = "offline";
        pump.RequestMailbox(outlook);
        await Tick();
        var updated = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
        pump.MailboxChecked += id =>
        {
            if (id == outlook.Id) updated.TrySetResult(Notice().Action?.Label);
        };
        slow = new(TaskCreationOptions.RunContinuationsAsynchronously);
        problem = "unauthorized";
        pump.Request();
        var running = Tick();
        try
        {
            var label = await updated.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(!running.IsCompleted && label == "Sign in", "Show Sign in as soon as Outlook finishes, while Gmail is still pending");
        }
        finally
        {
            slow.TrySetResult("fixture");
            await running;
        }
    }

    private static async Task FolderIssueRetries(Account gmail, Account outlook)
    {
        var clock = new Clock(1_800_000_000);
        var review = gmail with { Id = "review", Email = "review@example.net" };
        var paused = gmail with { Id = "paused", Email = "paused@example.net" };
        Account[] accounts = [gmail, outlook, review, paused];
        long? hold = null;
        var stalled = new MailStatus(0, true, false, false, 0, null, HistoryStalled: true);
        var work = stalled;
        bool disconnected = false;
        var engine = new Recorder(new Script()
            .On("sync", r => disconnected && r.GetProperty("accountId").GetString() == outlook.Id
                ? throw new MailException("offline") : new SyncPage(false, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", r => r.GetProperty("accountId").GetString() switch
            {
                "review" => stalled with { AddressChange = new(review.Id, review.Email, "new@example.net", "review", clock.Now + 60) },
                "paused" => stalled with { HistoryRetryAfter = clock.Now + 90, RetryAfter = hold },
                var id when id == outlook.Id => work,
                _ => stalled
            }));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), clock);
        bool configured = true;
        bool Configured(Provider provider) => provider != Provider.Graph || configured;
        Task Tick() => pump.Run(accounts, () => Task.CompletedTask, default);
        Task Reconnect(Account _) => throw new Exception("Folder retry requested sign-in");
        await Tick();
        engine.Clear();
        var notice = pump.InboxNotice(accounts, Configured, out var folders);
        That(notice == ("Folder sync issues in 3 accounts", null) &&
            folders.Select(f => f.Email).SequenceEqual([gmail.Email, outlook.Email, review.Email]) &&
            folders[0].Retry?.Name == $"Retry sync for {gmail.Email}" && folders[0].Detail == null &&
            folders[2].Retry == null && folders[2].Detail == "Review address in Settings",
            "List stalled addresses in scope order, excluding paused history and keeping address review disabled");
        var retry = folders[1].Retry ?? throw new Exception("Missing Outlook folder retry");
        Task Click() => retry.Run(pump, accounts, Tick, Reconnect);
        await retry.Run(new SyncPump(mail, (_, _) => Task.FromResult("fixture")), accounts, Tick, Reconnect);
        await retry.Run(pump, [gmail, outlook], Tick, Reconnect);
        await retry.Run(pump, [gmail, outlook with { }, review, paused], Tick, Reconnect);
        configured = false;
        await Click();
        pump.InboxNotice(accounts, Configured, out var disabled);
        That(disabled[1].Retry == null && disabled[1].Detail == "Provider unavailable" &&
            disabled[0].Retry != null && engine.Calls.Length == 0,
            "A different store, changed scope, replacement account or missing provider invalidates a menu retry");

        configured = true;
        work = stalled with { HistoryStalled = false };
        await Click();
        await Click();
        CheckInboxFirst(engine, outlook, true);
        pump.InboxNotice(accounts, Configured, out var remaining);
        That(engine.Count("sync") == 1 && remaining.Select(f => f.Email).SequenceEqual([gmail.Email, review.Email]),
            "Retry only the chosen mailbox and ignore a late click after recovery while other folders still fail");
        work = stalled;
        pump.RequestMailbox(outlook);
        await Tick();
        engine.Clear();
        await Click();
        That(engine.Calls.Length == 0 && !pump.CheckingMailbox(outlook),
            "An old menu item cannot retry a later failure of the same address");
        pump.InboxNotice(accounts, Configured, out var current);
        pump.RequestMailbox(outlook);
        await current[1].Retry!.Run(pump, accounts, Tick, Reconnect);
        pump.InboxNotice(accounts, Configured, out var queued);
        That(engine.Calls.Length == 0 && queued[1].Retry == null && queued[1].Detail == "Checking…" &&
            queued[0].Retry != null && queued[0].Detail == null,
            "A pending check disables just its own folder retry");
        hold = clock.Now + 45;
        pump.RequestMailbox(paused);
        await Tick();
        var mixed = pump.InboxNotice(accounts, Configured, out var refreshed);
        That(mixed.Action == null && mixed.Text.Contains("Folder sync issues in 3 accounts") &&
            mixed.Text.Contains($"{paused.Email}: the provider asked Spoke to wait") &&
            refreshed.Select(f => f.Mailbox).SequenceEqual([gmail, outlook, review]) &&
            refreshed[1].Retry != null && refreshed[1].Detail == null &&
            !current[1].Retry!.Matches(refreshed[1].Retry),
            "A new attempt restores retry in place, separate from another mailbox’s provider hold");

        Account[] pair = [gmail, outlook];
        pump.InboxNotice(pair, Configured, out var both);
        That(both.Length == 2, "Both accounts have folder issues before the hold");
        work = stalled with { RetryAfter = hold };
        pump.RequestMailbox(outlook);
        await Tick();
        var duringHold = pump.InboxNotice(pair, Configured, out var available);
        That(duringHold.Action == null && duringHold.Text.Contains($"{gmail.Email} · Some folders couldn’t update") &&
            duringHold.Text.Contains($"{outlook.Email}: the provider asked Spoke to wait") &&
            available.Length == 1 && available[0].Retry?.Name == $"Retry sync for {gmail.Email}",
            "When one mailbox pauses the other keeps its own folder retry");
        work = stalled;
        disconnected = true;
        clock.Now = hold.Value + 1;
        pump.RequestMailbox(outlook);
        await Tick();
        var offline = pump.InboxNotice(pair, Configured, out var online);
        That(offline.Action == null && offline.Text.Contains($"{outlook.Email}: {new MailException("offline").Message}") &&
            online.Length == 1 && online[0].Mailbox == gmail && online[0].Retry != null,
            "A second account going offline leaves the folder action reachable");
        bool checking = false;
        await online[0].Retry!.Run(pump, pair, () =>
        {
            pump.InboxNotice(pair, Configured, out var updated);
            checking = updated.Length == 1 && updated[0].Detail == "Checking…" && updated[0].Retry == null;
            return Task.CompletedTask;
        }, Reconnect);
        That(checking, "The accepted request is visible before a worker can start it");
    }

    private static async Task ConfirmedAddress(Account work, Account home)
    {
        var clock = new Clock(1_800_000_000);
        var contacts = new List<Account>();
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 0))
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (account, _) =>
        {
            contacts.Add(account);
            return account.Id == work.Id ? throw new MailException("unauthorized") : Task.FromResult("fictional");
        }, clock);
        Task Run(Account account) => pump.Run([account, home], () => Task.CompletedTask, default);
        await Run(work);
        var previous = pump.ReplySnapshot();
        contacts.Clear();
        var updated = work with { Email = "confirmed@example.org" };
        await Run(updated);
        That(contacts.SequenceEqual([updated]) && pump.MailboxNote(work) == null &&
            pump.MailboxSignIn(updated, _ => Task.CompletedTask) != null &&
            !previous(updated.Id) && pump.ReplySnapshot()(updated.Id),
            "A confirmed address gets a new sign-in check without waiting for the old login or refreshing Gmail");
        contacts.Clear();
        await Run(updated);
        That(contacts.Count == 0, "The new login observes its own retry delay");
    }

    private static async Task ReplacedLogin(Account original)
    {
        var clock = new Clock(1_800_000_000);
        var saved = original with { Signature = "Regards" };
        var replacement = saved with { Email = "new@example.org" };
        var status = new MailStatus(0, false, false, false, 0, null, InboxCheckedAt: clock.Now);
        bool readable = true;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 0))
            .On("status", _ => readable ? status : throw new MailException("unavailable")));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (account, _) => ReferenceEquals(account, original)
            ? throw new MailException("unauthorized") : Task.FromResult("fictional"), clock);
        Task Run(Account account) => pump.Run([account], () => Task.CompletedTask, default);
        await Run(original);
        var before = pump.ReplySnapshot();
        That(pump.Problem(original.Id) == "unauthorized" && pump.MailboxNote(original) != null && before(original.Id),
            "The first login has a warning and a recent attempt");

        var originalAction = pump.MailboxSignIn(original, _ => throw new Exception("Stale sign-in action"));
        await Run(saved);
        That(pump.Problem(saved.Id) == "unauthorized" && before(saved.Id) && engine.Count("sync") == 0 &&
            pump.MailboxSignIn(saved, _ => Task.CompletedTask) != null && pump.MailboxNote(original) == null,
            "Saving a signature keeps the warning for this login without another sync");
        await originalAction!(pump, [saved]);
        That(pump.RequestMailbox(saved) && pump.CheckingMailbox(saved) && pump.MailboxNote(saved) != null &&
            pump.Problem(saved.Id) == "unauthorized" && !before(saved.Id),
            "The warning persists until an accepted refresh gets a new result");
        status = status with { RetryAfter = clock.Now + 60 };
        await Run(saved);
        That(!pump.CheckingMailbox(saved) && pump.MailboxNote(saved) != null && pump.ReplySnapshot()(saved.Id),
            "The reloaded account sees its own completed check");

        await Run(replacement);
        That(!pump.RequestMailbox(replacement) && pump.PausedUntil(replacement.Id) != null &&
            pump.MailboxNote(replacement) == null && !pump.ReplySnapshot()(replacement.Id) && engine.Count("sync") == 1,
            "A reused ID keeps the provider pause without inheriting a recent check");
        clock.Now += 60;
        var changedProvider = replacement with { Provider = "gmail" };
        That(pump.RequestMailbox(changedProvider) && pump.CheckingMailbox(changedProvider) &&
            !pump.CheckingMailbox(replacement) && pump.MailboxNote(changedProvider) == null,
            "An accepted request belongs to the new provider even before the next run");
        readable = false;
        await Run(changedProvider);
        That(!pump.CheckingMailbox(changedProvider) && pump.MailboxNote(changedProvider) == null &&
            pump.ReplySnapshot()(changedProvider.Id) && engine.Count("sync") == 2,
            "A new attempt counts for replies but a failed status read cannot restore an old success");
    }

    // Advance only when the idle worker has finished its previous turn and
    // armed its next timer. A real timeout bounds a missing wake-up.
    private sealed class PumpClock : TimeProvider
    {
        private DateTimeOffset now = DateTimeOffset.FromUnixTimeSeconds(1_800_000_000);
        // A manual refresh can wake and re-arm a worker before the test has
        // consumed its previous wake-up.
        private readonly Channel<Action> armed = Channel.CreateUnbounded<Action>();
        public override DateTimeOffset GetUtcNow() => now;
        public void Advance(int seconds) => now += TimeSpan.FromSeconds(seconds);
        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            armed.Writer.TryWrite(() =>
            {
                now += dueTime;
                callback(state);
            });
            return base.CreateTimer(callback, state, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        }

        public Task<Action> Idle() => armed.Reader.ReadAsync().AsTask().WaitAsync(TimeSpan.FromSeconds(5));
    }

    private static async Task RefreshDuringFollowUp(Account gmail, Account outlook, Account? refresh)
    {
        var clock = new PumpClock();
        Account[] accounts = [gmail, outlook];
        ReminderAlert[] mailboxes = [
            new(gmail.Id, true, new string('a', 32), new string('1', 32), true),
            new(outlook.Id, true, new string('b', 32), new string('2', 32), true)
        ];
        var engine = new Recorder(new Script()
            .On("accounts", _ => accounts)
            .On("reminderAlerts", _ => new { mailboxes })
            .On("sync", _ => new SyncPage(false, 0))
            .On("checkReplies", _ => new SyncPage(false, 0))
            .On("deliverySchedule", _ => new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null, InboxCheckedAt: clock.GetUtcNow().ToUnixTimeSeconds())));
        await using var mail = new Mail(engine);
        var release = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        bool checking = false;
        int blocked = 0;
        var pump = new SyncPump(mail, (account, ct) =>
        {
            if (!checking || account.Id != gmail.Id || blocked > 0) return Task.FromResult("fictional");
            blocked++;
            return release.Task.WaitAsync(ct);
        }, clock) { Interval = TimeSpan.FromMinutes(5) };
        Task Run() => pump.Run(accounts, () => Task.CompletedTask, default);
        await Run();
        checking = true;
        clock.Advance(100);
        pump.AwaitReplies([gmail.Id, outlook.Id]);
        var run = Run();
        try
        {
            await clock.Idle();
            That(blocked == 1, "The first follow-up is waiting for Gmail");
            That(!pump.CheckingMailbox(gmail), "A follow-up check must not disable a manual refresh");
            if (refresh != null && refresh.Id == gmail.Id)
            {
                That(pump.RequestMailbox(refresh) && pump.CheckingMailbox(refresh),
                    "A full refresh shows progress as soon as it interrupts a reply check");
                await run.WaitAsync(TimeSpan.FromSeconds(5));
                if (refresh.Email != gmail.Email)
                {
                    That(engine.Count("sync") == 2 && pump.CheckingMailbox(refresh) && !pump.CheckingMailbox(gmail) &&
                        !pump.ReplySnapshot()(gmail.Id), "The old run cannot consume the new login's request or report its check");
                    accounts[0] = refresh;
                    await Run().WaitAsync(TimeSpan.FromSeconds(5));
                }
                That(!pump.CheckingMailbox(refresh) && pump.ReplySnapshot()(refresh.Id) && pump.MailboxNote(refresh) != null,
                    "The full refresh completes for the requesting account");
            }
            else if (refresh == outlook)
            {
                That(pump.RequestMailbox(outlook), "Outlook can refresh during a Gmail follow-up");
                await clock.Idle();
                That(!run.IsCompleted && engine.Count("sync") == 3 && engine.Count("checkReplies") == 0 &&
                    !pump.CheckingMailbox(outlook), "An Outlook refresh stays independent of the Gmail sign-in");
            }
        }
        finally
        {
            release.TrySetResult("fictional");
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(engine.Count("checkReplies") == (refresh == null ? 2 : 1) && engine.Count("sync") == (refresh == null ? 2 : 3),
            "Each mailbox receives one reply check or one full refresh");
        That(engine.Calls.Where(c => c.Op == "checkReplies").All(c => !c.Request.TryGetProperty("inboxFirst", out _)),
            "Receive-only checks never request Inbox priority");
        if (refresh == outlook) CheckInboxFirst(engine, outlook, false, true);
        if (refresh != null)
            That(engine.Calls.Last(c => c.Op == "sync").Request.GetProperty("accountId").GetString() == refresh.Id,
                "Only the requested mailbox gets another pull");
    }

    private static async Task RefreshWhileBlocked(Account slow, Account outlook)
    {
        var clock = new PumpClock();
        var release = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        long? due = null;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 1))
            .On("deliverySchedule", _ => due is long at ? new Dictionary<string, long> { [outlook.Id] = at } : new Dictionary<string, long>())
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        int blocked = 0, changes = 0;
        var pump = new SyncPump(mail, (account, ct) =>
        {
            if (account.Id != slow.Id) return Task.FromResult("outlook token");
            blocked++;
            return release.Task.WaitAsync(ct);
        }, clock);
        pump.SetActive(true);
        var run = pump.Run([slow, outlook], () => { changes++; return Task.CompletedTask; }, default);
        try
        {
            var tick = await clock.Idle();
            for (int seconds = 5; seconds <= 15; seconds += 5)
            {
                tick();
                tick = await clock.Idle();
                That(changes == (seconds < 15 ? 1 : 2), $"Outlook keeps its active deadline at {seconds} seconds");
            }
            due = clock.GetUtcNow().ToUnixTimeSeconds() + 5;
            tick();
            await clock.Idle();
            That(changes == 3, "A newly due send wakes Outlook before the next ordinary refresh");
            due = null;
            pump.RequestMailbox(outlook);
            await clock.Idle();
            That(changes == 4 && blocked == 1 && !run.IsCompleted,
                "A single Outlook request wakes the idle worker while Gmail is still signing in");
            pump.RequestRefresh([slow, outlook]);
            await clock.Idle();
            CheckInboxFirst(engine, outlook, false, false, false, true, true);
            That(changes == 5 && pump.Revision == 5 && blocked == 1 && !run.IsCompleted &&
                engine.Calls.Where(c => c.Op == "sync").All(c => c.Request.GetProperty("accountId").GetString() == outlook.Id),
                "Manual refresh reaches Outlook immediately and never duplicates the blocked sign-in");
        }
        finally
        {
            release.TrySetResult("gmail token");
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(changes == 6 && blocked == 1 && !pump.Running && !pump.Syncing,
            "The last pull ends the run without waiting for another tick");
    }

    private static async Task PasswordQueue(Account outlook)
    {
        Account first = new("a", "imap", "a@example.org", "", [], "", false);
        Account second = new("b", "imap", "b@example.org", "", [], "", false);
        var release = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        var shown = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 1))
            .On("syncStandard", _ => new SyncPage(false, 1))
            .On("status", _ => new MailStatus(0, false, false, false, 0, null)));
        await using var mail = new Mail(engine);
        List<string> reads = [];
        var pump = new SyncPump(mail, (account, ct) =>
        {
            reads.Add(account.Id);
            return account == first ? release.Task.WaitAsync(ct) : Task.FromResult("secret " + account.Id);
        });
        pump.RequestRefresh([first, second, outlook]);
        var run = pump.Run([first, second, outlook], () => { shown.TrySetResult(); return Task.CompletedTask; }, default);
        try
        {
            await shown.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(reads.SequenceEqual([first.Id, outlook.Id]) && mail.accountChanges.CurrentCount == 0 &&
                engine.Count("sync") == 1 && engine.Count("syncStandard") == 0,
                "Outlook runs while the first password read holds the lock and the second waits its turn");
        }
        finally
        {
            release.TrySetResult("secret " + first.Id);
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(reads.SequenceEqual([first.Id, outlook.Id, second.Id]) && mail.accountChanges.CurrentCount == 1 &&
            engine.Calls.Where(c => c.Op == "syncStandard").All(c => !c.Request.TryGetProperty("inboxFirst", out _)) &&
            engine.Calls.Where(c => c.Op == "syncStandard").Select(c => c.Request.GetProperty("appPassword").GetString())
                .SequenceEqual(["secret a", "secret b"]) && pump.Revision == 3,
            "Both password accounts complete in order with their own passwords");
    }

    private static async Task CancelBoth(Account first, Account second)
    {
        var engine = new Recorder(new Script());
        await using var mail = new Mail(engine);
        using var stop = new CancellationTokenSource();
        var both = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        List<string> started = [];
        var pump = new SyncPump(mail, async (account, ct) =>
        {
            started.Add(account.Id);
            if (started.Count == 2) both.TrySetResult();
            await Task.Delay(Timeout.Infinite, ct);
            return "unreachable";
        });
        var run = pump.Run([first, first, second, first with { Id = "other" }], () => Task.CompletedTask, stop.Token);
        try
        {
            await both.Task.WaitAsync(TimeSpan.FromSeconds(5));
            await Dispatcher.Settle();
            That(started.SequenceEqual([first.Id, second.Id]), "At most two distinct mailboxes can be in flight");
        }
        finally
        {
            stop.Cancel();
            await Canceled(run.WaitAsync(TimeSpan.FromSeconds(5)));
        }
        That(!pump.Running && !pump.Syncing && pump.Revision == 0 && engine.Count("sync") == 0,
            "Cancellation drains both workers without publishing a stale attempt");
    }
}
