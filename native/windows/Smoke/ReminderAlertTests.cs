using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ReminderAlertTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("alert requests and opt-in", Requests), ("alert answers are checked as a whole", Validation),
        ("one alert, acknowledged once", Posting), ("interrupted alert is not posted again", Interrupted),
        ("stale alert acknowledgment", Conflicts), ("obsolete alerts leave the open store only", Withdrawal),
        ("no registration without need", Registration), ("alerts refused by Windows", Denied),
        ("replaced reminder notice", Replaced), ("alert after refresh", Freshness), ("refresh during alert registration", MidCheck),
        ("withdrawal during an unanswered post", WhilePosting),
        ("late alert after dismissal", Late), ("an unanswered alert stays single", Slow),
        ("alert retries", Retries), ("alert checks coalesce", Coalescing), ("alerts while the store closes", Closing)
    ];
    public static readonly (string Name, string Op, Func<Task> Run) Newer = ("alert opt-in in sample mail", "reminderAlerts", Native);

    private static readonly string A = new('a', 32), B = new('b', 32), C = new('c', 32), R1 = new('1', 32), R2 = new('2', 32);

    private static object Mailbox(string accountId, bool enabled = true, string? id = null, string? revision = null, bool notify = false) =>
        new { accountId, enabled, id, revision, notify };
    private static Account Account(string id) => new(id, "gmail", id + "@example.org", "", [], "", false);

    // Windows, as far as alerts need it. Shown holds what is in the notification center.
    private sealed class Port : IAlertPort
    {
        public event Action? Clicked { add { } remove { } }
        public readonly HashSet<(string Store, string Id)> Shown = [];
        public readonly HashSet<string> Marked = [];
        public readonly List<string> Posts = [];
        public AlertAccess Access = AlertAccess.Ready;
        public bool Broken, Refuses, PostingPreviously;
        public int Opened, Reads, Attempts;
        public Task? Hold;
        public Action? Opening;

        public void Put(string store, string id) { Shown.Add((store, id)); Marked.Add(store); }
        public bool Posting(string store) => PostingPreviously || Hold is { IsCompleted: false } && Attempts > 0;
        public Task<bool> MayHold(string store) => Task.FromResult(Marked.Contains(store));
        public Task Forget(string store) { Marked.Remove(store); return Task.CompletedTask; }
        public Task<AlertAccess> Open() { Opened++; Opening?.Invoke(); return Task.FromResult(Access); }
        public Task<string[]> Current(string store)
        {
            Reads++;
            return Broken ? throw new InvalidOperationException() : Task.FromResult(Shown.Where(s => s.Store == store).Select(s => s.Id).ToArray());
        }
        public async Task<bool> Show(string store, string id)
        {
            Attempts++;
            if (Hold != null) await Hold;
            if (Broken) throw new InvalidOperationException();
            if (Refuses) return false;
            Posts.Add(id);
            Put(store, id);
            return true;
        }
        public Task Withdraw(string store, string id)
        {
            if (Broken) throw new InvalidOperationException();
            Shown.Remove((store, id));
            return Task.CompletedTask;
        }
        public Task Close() => Task.CompletedTask;
    }

    // An engine with scripted answers, and the window's part.
    private sealed class Desk : IAsyncDisposable
    {
        public object[] Mailboxes = [Mailbox("work")];
        public string[] Accounts = ["work"];
        public string? AcknowledgeError;
        public Action<JsonElement>? Acknowledging;
        public bool Busy;
        public int Told, Untold;
        public readonly Port Port = new();
        public readonly Recorder Engine;
        public readonly Mail Mail;
        public readonly ReminderAlerts Alerts;

        public Desk(bool sample = false, int delayMs = 5000, Func<Func<string, bool>>? recent = null)
        {
            Engine = new(new Script().On("accounts", _ => Accounts.Select(Account).ToArray()).On("reminderAlerts", request =>
            {
                switch (request.GetProperty("action").GetString())
                {
                    case "list": return new { mailboxes = Mailboxes };
                    case "set": return null;
                    default:
                        Acknowledging?.Invoke(request);
                        if (AcknowledgeError is string code) throw new MailException(code);
                        return null;
                }
            }));
            Mail = new(Engine);
            Alerts = new(Mail, sample, Port, () => { if (Busy) return false; Told++; return true; }, () => Untold++, TimeSpan.FromMilliseconds(delayMs), recent);
        }

        public JsonElement[] Requests(string action) => Engine.Calls.Where(c => c.Op == "reminderAlerts")
            .Select(c => c.Request).Where(r => r.GetProperty("action").GetString() == action).ToArray();
        public ValueTask DisposeAsync() => Mail.DisposeAsync();
    }

    private static async Task Requests()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true), Mailbox("home", false)], Accounts = ["work", "home"] };
        var all = await desk.Mail.ReminderAlerts();
        That(all is [{ Enabled: true, Notify: true }, { Enabled: false, Id: null, Revision: null }], "Answer");
        That(await desk.Alerts.Enabled("work") && !await desk.Alerts.Enabled("home"), "Switches");
        await Fails("wrongAccount", () => desk.Alerts.Enabled("other"));
        await desk.Mail.AcknowledgeReminderAlert(all[0]);
        That(desk.Requests("acknowledge").Single().GetRawText() ==
            $$"""{"op":"reminderAlerts","action":"acknowledge","accountId":"work","id":"{{A}}","revision":"{{R1}}"}""", "Acknowledgment");
        await desk.Mail.SetReminderAlerts("home", false);
        That(desk.Requests("set").Single().GetRawText() ==
            """{"op":"reminderAlerts","action":"set","accountId":"home","enabled":false}""", "Off is said explicitly");
        That(desk.Requests("list").All(r => r.EnumerateObject().Count() == 2), "The list names no mailbox");
    }

    private static async Task Validation()
    {
        await using var desk = new Desk { Accounts = ["work", "home"] };
        desk.Port.Put("live", C);
        var home = Mailbox("home");
        object[][] bad =
        [
            [Mailbox("work")], [Mailbox("work"), Mailbox("work")], [Mailbox("work"), Mailbox("other")], [Mailbox("work"), Mailbox("")],
            [Mailbox("work", id: A), home], [Mailbox("work", revision: R1), home], [Mailbox("work", notify: true), home],
            [Mailbox("work", false, A, R1), home], [Mailbox("work", id: "A" + A[1..], revision: R1), home],
            [Mailbox("work", id: A[1..], revision: R1), home], [Mailbox("work", id: A, revision: "x"), home],
            [Mailbox("work", id: A, revision: R1), Mailbox("home", id: A, revision: R2)],
            [new { accountId = "work", enabled = true, id = A, revision = R1 }, home], [new { accountId = "work", notify = false }, home],
            [new { accountId = "work", enabled = "yes", notify = false }, home]
        ];
        for (int i = 0; i < bad.Length; i++)
        {
            desk.Mailboxes = bad[i];
            try { await desk.Mail.ReminderAlerts(); }
            catch (MailException e) when (e.Code is "internal" or "wrongAccount")
            {
                await desk.Alerts.Reconcile();
                That(desk.Port.Opened == 0 && desk.Port.Shown.Count == 1 && desk.Told == 0, $"Answer {i} changes nothing");
                continue;
            }
            That(false, $"Answer {i} is refused");
        }
        desk.Mailboxes = [Mailbox("work"), home];
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 0, "The next good answer counts");
    }

    private static async Task Posting()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([A]) && desk.Port.Shown.Contains(("live", A)) && desk.Requests("acknowledge").Length == 1 && desk.Told == 0,
            "Posted and acknowledged");
        desk.Mailboxes = [Mailbox("work", id: A, revision: R1)];
        await desk.Alerts.Reconcile();
        int opened = desk.Port.Opened, reads = desk.Port.Reads;
        // The user swept it away.
        desk.Port.Shown.Clear();
        for (int i = 0; i < 3; i++) await desk.Alerts.Reconcile();
        That(desk.Port.Posts.Count == 1 && desk.Port.Opened == opened && desk.Port.Reads == reads, "Quiet ticks leave Windows alone");
        // One of two follow-ups was dismissed. The rest keeps its alert.
        desk.Port.Put("live", A);
        desk.Mailboxes = [Mailbox("work", id: A, revision: R2)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 1 && desk.Port.Posts.Count == 1, "The current alert stays");
        desk.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([A, B]) && desk.Port.Shown.SetEquals([("live", B)]), "A new follow-up replaces it");
    }

    private static async Task Interrupted()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        desk.Port.Put("live", A);
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.Count == 0 && desk.Requests("acknowledge").Length == 1, "One from an earlier run is only acknowledged");

        await using var other = new Desk { Mailboxes = [Mailbox("work", id: B, revision: R1, notify: true)], AcknowledgeError = "storage" };
        await other.Alerts.Reconcile();
        other.Port.Shown.Clear();
        other.AcknowledgeError = null;
        await other.Alerts.Reconcile();
        That(other.Port.Posts.Count == 1 && other.Requests("acknowledge").Length == 2 && other.Told == 0, "A failed acknowledgment is repeated without another alert");
    }

    private static async Task Conflicts()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        desk.Acknowledging = request =>
        {
            if (request.GetProperty("id").GetString() != A) return;
            desk.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
            throw new MailException("conflict");
        };
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([A, B]) && desk.Port.Shown.SetEquals([("live", B)]), "Read again, and the stale one is gone");

        await using var off = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        off.Acknowledging = _ => { off.Mailboxes = [Mailbox("work", false)]; throw new MailException("conflict"); };
        await off.Alerts.Reconcile();
        That(off.Port.Shown.Count == 0 && off.Port.Marked.Count == 0, "Turned off while it was posted");

        await using var stuck = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)], AcknowledgeError = "conflict" };
        await stuck.Alerts.Reconcile();
        That(stuck.Port.Posts.Count == 1 && stuck.Requests("list").Length == 3, "Conflicts end, and the next tick goes on");
    }

    private static async Task Withdrawal()
    {
        await using var desk = new Desk { Accounts = ["work", "home"], Mailboxes = [Mailbox("work", id: A, revision: R1), Mailbox("home", id: B, revision: R1)] };
        foreach (var id in new[] { A, B, C }) desk.Port.Put("live", id);
        desk.Port.Put("sample", C);
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.SetEquals([("live", A), ("live", B), ("sample", C)]), "Left by an earlier run");
        desk.Accounts = ["work"];
        desk.Mailboxes = [Mailbox("work", id: A, revision: R1)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.SetEquals([("live", A), ("sample", C)]), "Removed mailbox");
        desk.Mailboxes = [Mailbox("work", false)];
        await desk.Alerts.Set("work", false);
        await desk.Alerts.Done;
        That(desk.Port.Shown.SetEquals([("sample", C)]) && desk.Port.Marked.SetEquals(["sample"]), "Turned off");
        await using var last = new Desk { Accounts = [], Mailboxes = [] };
        last.Port.Put("live", B);
        await last.Alerts.Reconcile();
        That(last.Port.Shown.Count == 0, "No mailbox is left");
        await using var sample = new Desk(sample: true);
        sample.Port.Put("live", A);
        sample.Port.Put("sample", B);
        await sample.Alerts.Reconcile();
        That(sample.Port.Shown.SetEquals([("live", A)]), "Sample mail touches only its own");
    }

    private static async Task Registration()
    {
        await using var desk = new Desk { Accounts = ["work", "home"], Mailboxes = [Mailbox("work", false), Mailbox("home")] };
        for (int i = 0; i < 3; i++) await desk.Alerts.Reconcile();
        That(!await desk.Alerts.Enabled("work"), "Reading the switch");
        That(desk.Port.Opened == 0 && desk.Port.Reads == 0, "Nothing is due and nothing was posted");
        await using var later = new Desk { Mailboxes = [Mailbox("work", false)] };
        later.Port.Put("live", A);
        await later.Alerts.Reconcile();
        That(later.Port.Opened == 1 && later.Port.Shown.Count == 0 && later.Port.Marked.Count == 0, "Cleanup needs it once");
        await later.Alerts.Reconcile();
        That(later.Port.Opened == 1, "And then no more");
    }

    private static async Task Denied()
    {
        foreach (var access in new[] { AlertAccess.Blocked, AlertAccess.Elevated, AlertAccess.Unsupported })
        {
            await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)], Busy = true };
            desk.Port.Access = access;
            await desk.Alerts.Reconcile();
            That(desk.Told == 0, "Another notice is open");
            desk.Busy = false;
            for (int i = 0; i < 3; i++) await desk.Alerts.Reconcile();
            That(desk.Told == 1 && desk.Port.Posts.Count == 0 && desk.Requests("acknowledge").Length == 0, $"{access}: told once in the window, not acknowledged");
            desk.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
            await desk.Alerts.Reconcile();
            That(desk.Told == 2, "A new follow-up is told again");
            desk.Mailboxes = [Mailbox("work")];
            int before = desk.Untold;
            await desk.Alerts.Reconcile();
            That(desk.Untold == before + 1, "The notice goes with the follow-up");
            desk.Mailboxes = [Mailbox("work", id: C, revision: R1, notify: true)];
            await desk.Alerts.Reconcile();
            desk.Port.Access = AlertAccess.Ready;
            await desk.Alerts.Reconcile();
            That(desk.Port.Posts.SequenceEqual([C]) && desk.Untold == before + 2 && desk.Requests("acknowledge").Length == 1, "Windows takes over once it is allowed");
        }
        await using var blocked = new Desk { Mailboxes = [Mailbox("work", false)] };
        blocked.Port.Put("live", A);
        blocked.Port.Access = AlertAccess.Blocked;
        await blocked.Alerts.Reconcile();
        That(blocked.Port.Shown.Count == 0, "Old alerts can go while new ones are blocked");
    }

    private static async Task Retries()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        desk.Port.Put("live", C);
        desk.Port.Broken = true;
        await desk.Alerts.Reconcile();
        That(desk.Told == 1 && desk.Requests("acknowledge").Length == 0 && desk.Port.Marked.Count == 1, "A failure in Windows is not a delivery");
        desk.Port.Broken = false;
        desk.Port.Refuses = true;
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 0 && desk.Requests("acknowledge").Length == 0, "Nor is a refusal");
        desk.Port.Refuses = false;
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([A]) && desk.Requests("acknowledge").Length == 1 && desk.Told == 1 && desk.Untold == 1, "Later it arrives");
        desk.Mailboxes = [Mailbox("work", false)];
        desk.Port.Broken = true;
        await desk.Alerts.Reconcile();
        That(desk.Port.Marked.Count == 1, "Not withdrawn yet");
        desk.Port.Broken = false;
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 0 && desk.Port.Marked.Count == 0, "Withdrawn at the next tick");
    }

    private static async Task Replaced()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        desk.Port.Access = AlertAccess.Blocked;
        await desk.Alerts.Reconcile();
        desk.Alerts.NoticeReplaced();
        desk.Busy = true;
        await desk.Alerts.Reconcile();
        That(desk.Told == 1, "The other notice stays in front");
        desk.Busy = false;
        await desk.Alerts.Reconcile();
        await desk.Alerts.Reconcile();
        That(desk.Told == 2, "The interrupted fallback comes back once");
    }

    private static async Task Freshness()
    {
        bool fresh = false;
        await using var desk = new Desk(recent: () => id => fresh || id == "home") { Accounts = ["work", "home"] };
        desk.Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true), Mailbox("home", id: B, revision: R2, notify: true)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([B]), "One pending sync does not affect a different mailbox");
        desk.Mailboxes = [Mailbox("work"), Mailbox("home", id: B, revision: R2)];
        fresh = true;
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([B]), "A reply synced before the reminder appeared");
        desk.Mailboxes = [Mailbox("work", id: C, revision: R2, notify: true), Mailbox("home", id: B, revision: R2)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([B, C]), "A due reminder after sync is shown");
    }

    private static async Task MidCheck()
    {
        var revision = 0;
        Func<string, bool> Snapshot()
        {
            var prior = revision;
            return id => id == "home" || prior == revision;
        }
        await using var desk = new Desk(recent: Snapshot) { Accounts = ["work", "home"] };
        desk.Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true), Mailbox("home", id: B, revision: R2, notify: true)];
        desk.Port.Opening = () => revision++;
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([B]) && desk.Told == 0, "Do not announce old data after a mailbox refresh");
        desk.Mailboxes = [Mailbox("work"), Mailbox("home", id: B, revision: R2)];
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.SequenceEqual([B]), "No later alert for a thread that got a reply");
    }

    private static async Task WhilePosting()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", false)] };
        desk.Port.Put("live", B);
        desk.Port.PostingPreviously = true;
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 0 && desk.Port.Marked.Contains("live"), "Withdraw even while another post is stuck");
        desk.Port.Put("live", A);
        desk.Port.PostingPreviously = false;
        await desk.Alerts.Reconcile();
        That(desk.Port.Shown.Count == 0 && desk.Port.Marked.Count == 0, "Inspect again after that post ends");
    }

    private static async Task Late()
    {
        await using var desk = new Desk(delayMs: 30) { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        var response = new TaskCompletionSource();
        desk.Port.Hold = response.Task;
        await desk.Alerts.Reconcile();
        That(desk.Told == 1 && desk.Requests("acknowledge").Length == 0, "In-window notice only");
        desk.Mailboxes = [Mailbox("work", false)];
        await desk.Alerts.Reconcile();
        response.SetResult();
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.Count == 1 && desk.Port.Shown.Count == 0 && desk.Port.Marked.Count == 0, "A late post leaves with the reminder");
        That(desk.Requests("acknowledge").Length == 0 && desk.Untold == 1, "The obsolete ID was never acknowledged");
    }

    private static async Task Slow()
    {
        await using var desk = new Desk(delayMs: 30) { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        var response = new TaskCompletionSource();
        desk.Port.Hold = response.Task;
        await desk.Alerts.Reconcile();
        await desk.Alerts.Reconcile();
        That(desk.Port.Attempts == 1 && desk.Told == 1, "One post and one fallback while Windows is busy");
        response.SetResult();
        await desk.Alerts.Reconcile();
        That(desk.Port.Posts.Count == 1 && desk.Requests("acknowledge").Length == 1 && desk.Untold == 1, "A late success counts");
    }

    private static async Task Coalescing()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        var hold = new TaskCompletionSource();
        desk.Port.Hold = hold.Task;
        desk.Acknowledging = _ => desk.Mailboxes = [Mailbox("work", id: A, revision: R1)];
        var first = desk.Alerts.Reconcile();
        while (desk.Port.Opened == 0) await Task.Delay(5);
        for (int i = 0; i < 5; i++) That(desk.Alerts.Reconcile() == first, "The check that runs takes the call");
        hold.SetResult();
        await first;
        That(desk.Requests("list").Length == 2 && desk.Port.Posts.Count == 1, "Five calls make one further check");
    }

    private static async Task Closing()
    {
        var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        var hold = new TaskCompletionSource();
        desk.Port.Hold = hold.Task;
        var check = desk.Alerts.Reconcile();
        while (desk.Port.Opened == 0) await Task.Delay(5);
        desk.Alerts.Stop();
        await desk.Mail.DisposeAsync();
        That(desk.Engine.Closed, "Closing the store does not wait for Windows");
        hold.SetResult();
        await check;
        That(desk.Requests("acknowledge").Length == 0 && desk.Told == 0, "Nothing follows on a closed store");
        await desk.Alerts.Reconcile();
        That(desk.Requests("list").Length == 1 && desk.Alerts.Done.IsCompletedSuccessfully, "And nothing starts");

        // Closed without stopping first, as when the engine fails.
        var gone = new Desk();
        gone.Port.Put("live", A);
        await gone.Mail.DisposeAsync();
        await gone.Alerts.Reconcile();
        That(gone.Port.Opened == 0 && gone.Port.Shown.Count == 1, "A closed store proves nothing about its alerts");
    }

    private static async Task Native()
    {
        await using var store = await Store.Sample();
        var port = new Port();
        That((await store.Mail.ReminderAlerts()).All(a => a is { Enabled: false, Id: null, Notify: false }), "Off at first");
        var alerts = new ReminderAlerts(store.Mail, true, port, () => true, () => { });
        await alerts.Set("work", true);
        await alerts.Done;
        That(await alerts.Enabled("work") && !await alerts.Enabled("personal") && port.Opened == 0, "On for one mailbox");
        await Fails("conflict", () => store.Mail.AcknowledgeReminderAlert(new("work", true, A, R1, true)));
        alerts.Stop();
        await store.Restart();
        That((await store.Mail.ReminderAlerts()).Single(a => a.AccountId == "work").Enabled, "Kept across a restart");
        await store.Mail.SetReminderAlerts("work", false);
        That((await store.Mail.ReminderAlerts()).All(a => !a.Enabled), "Off again");
    }
}
