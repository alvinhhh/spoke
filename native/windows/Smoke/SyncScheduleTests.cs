using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SyncScheduleTests
{
    public static async Task Run()
    {
        Account outlook = new("work", "graph", "me@example.org", "", [], "", false);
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
}
