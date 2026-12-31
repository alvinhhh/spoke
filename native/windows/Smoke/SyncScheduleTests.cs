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
        await SelectedRefresh(gmail, outlook);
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
    }

    private static async Task SuspendedMailbox(Account slow, Account ready, bool duringSync)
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
        var run = pump.Run([slow, ready], async () =>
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

        pump.Request(outlook.Id);
        var run = Run();
        try
        {
            // Once both workers are waiting for credentials, no other pull can finish.
            await both.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(reads.SequenceEqual([outlook.Id, first.Id, second.Id]) && pump.Revision == 1 &&
                engine.Count("sync") == 1 && !run.IsCompleted,
                "Manual refresh finishes the selected Inbox before two slow sign-ins can occupy both workers");
        }
        finally
        {
            release.TrySetResult("fictional");
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(pump.Revision == 3 && engine.Count("sync") == 3, "Manual refresh also checks both other accounts");

        reads.Clear();
        retryAfter = null;
        pump.Request(outlook.Id);
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id]), "Selecting Outlook respects its provider pause");
        reads.Clear();
        clock.Now += 60;
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id, outlook.Id]), "The next interval uses ordinary account order");
        reads.Clear();
        pump.Request(null);
        await Run();
        That(reads.SequenceEqual([first.Id, second.Id, outlook.Id]), "Unified refresh checks all mailboxes in order");
    }

    // Advance only when the idle worker has finished its previous turn and
    // armed its next timer. A real timeout bounds a missing wake-up.
    private sealed class PumpClock : TimeProvider
    {
        private DateTimeOffset now = DateTimeOffset.FromUnixTimeSeconds(1_800_000_000);
        private TaskCompletionSource<Action> armed = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public override DateTimeOffset GetUtcNow() => now;
        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            armed.SetResult(() =>
            {
                now += dueTime;
                callback(state);
            });
            return base.CreateTimer(callback, state, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        }

        public async Task<Action> Idle()
        {
            var tick = await armed.Task.WaitAsync(TimeSpan.FromSeconds(5));
            armed = new(TaskCreationOptions.RunContinuationsAsynchronously);
            return tick;
        }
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
            pump.Request();
            await clock.Idle();
            That(changes == 4 && pump.Revision == 4 && blocked == 1 && !run.IsCompleted &&
                engine.Calls.Where(c => c.Op == "sync").All(c => c.Request.GetProperty("accountId").GetString() == outlook.Id),
                "Manual refresh reaches Outlook immediately and never duplicates the blocked sign-in");
        }
        finally
        {
            release.TrySetResult("gmail token");
            await run.WaitAsync(TimeSpan.FromSeconds(5));
        }
        That(changes == 5 && blocked == 1 && !pump.Running && !pump.Syncing,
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
