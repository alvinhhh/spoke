using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ReminderAlertTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("alert requests and opt-in", Requests), ("alert answers are checked as a whole", Validation),
        ("alert click arguments and mailbox", Clicks), ("deferred and obsolete alert clicks", DeferredClicks),
        ("one alert, acknowledged once", Posting), ("interrupted alert is not posted again", Interrupted),
        ("alert acknowledgment failures stay local", IndependentAcknowledgments),
        ("alert switch writes in order", SwitchWrites), ("alert disabled during a Windows request", DisableDuringCheck),
        ("queued opt-out at store close", DrainPreferences), ("alert invalidated before delivery", BeforeDelivery),
        ("alert switch during settings rebuild", RebuildPreferences), ("refresh during alert delivery", ReplyBeforeDelivery),
        ("last mailbox cleanup retries", LastMailbox),
        ("stale alert acknowledgment", Conflicts), ("obsolete alerts leave the open store only", Withdrawal),
        ("no registration without need", Registration), ("alerts refused by Windows", Denied),
        ("replaced reminder notice", Replaced), ("alert after refresh", Freshness), ("refresh during alert registration", MidCheck),
        ("withdrawal during an unanswered post", WhilePosting),
        ("late alert after dismissal", Late), ("an unanswered alert stays single", Slow),
        ("alert retries", Retries), ("alert checks coalesce", Coalescing), ("alerts while the store closes", Closing),
        ("reply check for a stale mailbox", ReplyCheck), ("reply check requests", ReplyRequests), ("reply checks stay rare", ReplyBounds),
        ("reply check keeps the sync schedule", ReplySchedule), ("reply check failures", ReplyFailures), ("reply check honors a pause", ReplyPause),
        ("withdrawn follow-up is not checked", ReplyWithdrawn), ("refresh interrupts a reply check", ReplyInterrupted),
        ("reply check while the store closes", ReplyClosing)
    ];

    private static readonly string A = new('a', 32), B = new('b', 32), C = new('c', 32), R1 = new('1', 32), R2 = new('2', 32);

    private static object Mailbox(string accountId, bool enabled = true, string? id = null, string? revision = null, bool notify = false) =>
        new { accountId, enabled, id, revision, notify };
    private static Account Account(string id) => new(id, "gmail", id + "@example.org", "", [], "", false);

    // Windows, as far as alerts need it. Shown holds what is in the notification center.
    private sealed class Port : IAlertPort
    {
        public event Action<ReminderClick>? Clicked { add { } remove { } }
        public readonly HashSet<(string Store, string Id)> Shown = [];
        public readonly HashSet<string> Marked = [];
        public readonly List<string> Posts = [];
        public AlertAccess Access = AlertAccess.Ready;
        public bool Broken, Refuses, PostingPreviously, CannotForget;
        public int Opened, Reads, Attempts;
        public Task? Hold;
        public Action? Opening;
        public Func<Task>? BeforeOpen, BeforeRead, BeforeShow;

        public void Put(string store, string id) { Shown.Add((store, id)); Marked.Add(store); }
        public bool Posting(string store) => PostingPreviously || Hold is { IsCompleted: false } && Attempts > 0;
        public Task<bool> MayHold(string store) => Task.FromResult(Marked.Contains(store));
        public Task Forget(string store)
        {
            if (CannotForget) throw new IOException();
            Marked.Remove(store);
            return Task.CompletedTask;
        }
        public async Task<AlertAccess> Open()
        {
            Opened++;
            Opening?.Invoke();
            if (BeforeOpen != null) await BeforeOpen();
            return Access;
        }
        public async Task<string[]> Current(string store)
        {
            Reads++;
            if (BeforeRead != null) await BeforeRead();
            if (Broken) throw new InvalidOperationException();
            return Shown.Where(s => s.Store == store).Select(s => s.Id).ToArray();
        }
        public async Task<bool> Show(string store, string id, CancellationToken validity)
        {
            Attempts++;
            if (BeforeShow != null) await BeforeShow();
            if (validity.IsCancellationRequested) return false;
            // Hold models a request already handed to Windows.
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
        public Action<JsonElement>? Acknowledging, Setting;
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
                    case "set": Setting?.Invoke(request); return null;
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

    private static async Task Clicks()
    {
        string raw = ReminderClick.Key + "=" + ReminderClick.Value("live", A);
        That(raw == "reminder=live-" + A, "Only a store and opaque ID");
        foreach (var bad in new string?[] { null, "", A, raw[..^1], raw + "0", " " + raw, raw + "\n", raw + "&" + raw,
            raw + "&account=home", "reminder=other-" + A, "reminder=live-" + A.ToUpperInvariant(), "reminder=live-z" + A[1..] })
            That(ReminderClick.Parse(bad) == null, "Refuse malformed or ambiguous arguments");

        await using var desk = new Desk { Accounts = ["work", "home"], Mailboxes =
            [Mailbox("work", id: B, revision: R1), Mailbox("home", id: A, revision: R2)] };
        var click = ReminderClick.Parse(raw)!;
        var sample = ReminderClick.Parse("reminder=sample-" + A)!;
        That(!desk.Alerts.QueueClick(sample) && desk.Engine.Calls.Length == 0, "No lookup in a different store");
        That(desk.Alerts.QueueClick(click) && !desk.Alerts.QueueClick(click), "One click through two activation routes");
        var visits = new List<string>();
        Task Visit(string account) { visits.Add(account); return Task.CompletedTask; }
        await desk.Alerts.VisitClicks(() => true, Visit);
        That(!desk.Alerts.QueueClick(click) && visits.SequenceEqual(["home"]), "Open the acknowledged alert once for its mailbox");
        That(desk.Engine.Calls.Select(c => c.Op).SequenceEqual(["reminderAlerts", "accounts"]) &&
            desk.Requests("list").Length == 1 && desk.Port.Opened == 0, "Only read local state");
        await using var demo = new Desk(sample: true) { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        That(!demo.Alerts.QueueClick(click) && demo.Alerts.QueueClick(sample), "Sample and connected IDs cannot cross");
        await demo.Alerts.VisitClicks(() => true, Visit);
        That(visits.SequenceEqual(["home", "work"]), "A click can arrive before acknowledgment");
    }

    private static async Task DeferredClicks()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1)] };
        var click = ReminderClick.Parse("reminder=live-" + A)!;
        int visits = 0;
        Task Visit(string account) { visits++; return Task.CompletedTask; }
        desk.Alerts.QueueClick(click);
        await desk.Alerts.VisitClicks(() => false, Visit);
        That(desk.Engine.Calls.Length == 0, "Wait for the editor to close");
        await desk.Alerts.VisitClicks(() => desk.Requests("list").Length == 0, Visit);
        That(visits == 0 && desk.Requests("list").Length == 1, "A dialog opened during the read");
        desk.Mailboxes = [Mailbox("work", id: B, revision: R2)];
        await desk.Alerts.VisitClicks(() => true, Visit);
        That(visits == 0 && desk.Requests("list").Length == 2, "Read again after deferral and reject a replaced group");
        foreach (var gone in new[] { Mailbox("work", false), Mailbox("work"), Mailbox("work", false, A, R1) })
        {
            desk.Mailboxes = [gone];
            desk.Alerts.QueueClick(click);
            await desk.Alerts.VisitClicks(() => true, Visit);
        }
        That(visits == 0, "Disabled, answered and invalid alerts cannot navigate");
        desk.Mailboxes = [Mailbox("work", id: B, revision: R2)];
        desk.Alerts.QueueClick(ReminderClick.Parse("reminder=live-" + B)!);
        await desk.Alerts.VisitClicks(() => false, Visit);
        await desk.Alerts.VisitClicks(() => true, Visit);
        That(visits == 1, "A still valid deferred click opens");
        desk.Alerts.QueueClick(click);
        desk.Alerts.Stop();
        desk.Mailboxes = [Mailbox("work", id: A, revision: R1)];
        await desk.Alerts.VisitClicks(() => true, Visit);
        That(visits == 1 && !desk.Alerts.QueueClick(click), "A closed store drops outstanding clicks");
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

    private static async Task IndependentAcknowledgments()
    {
        foreach (var error in new[] { "storage", "conflict" })
        {
            var work = Mailbox("work", id: A, revision: R1, notify: true);
            await using var desk = new Desk { Accounts = ["work", "home"],
                Mailboxes = [work, Mailbox("home", id: B, revision: R2, notify: true)] };
            desk.Acknowledging = request =>
            {
                if (request.GetProperty("id").GetString() == A) throw new MailException(error);
                desk.Mailboxes = [work, Mailbox("home", id: B, revision: R2)];
            };
            await desk.Alerts.Reconcile();
            var calls = desk.Requests("acknowledge");
            That(desk.Port.Posts.SequenceEqual([A, B]) && calls.Count(r => r.GetProperty("id").GetString() == B) == 1,
                "One failed acknowledgment does not block the other mailbox");
            That(calls.Length == (error == "conflict" ? 4 : 2), "Only conflicts retry immediately, with a bound");
            desk.Port.Shown.Clear();
            desk.Acknowledging = null;
            await desk.Alerts.Reconcile();
            That(desk.Requests("acknowledge").Length == calls.Length + 1 && desk.Port.Posts.Count == 2 && desk.Told == 0,
                "Retry only the missing acknowledgment after dismissal");
        }
    }

    private static async Task SwitchWrites()
    {
        foreach (bool firstFails in new[] { false, true })
        foreach (bool secondFails in new[] { false, true })
        {
            var first = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var writes = new List<bool>();
            var setting = new ToggleSetting(false, on =>
            {
                writes.Add(on);
                return on ? first.Task : second.Task;
            });
            var enable = setting.Set(true);
            var disable = setting.Set(false);
            That(setting.Saving && writes.SequenceEqual([true]), "The second change waits for the first write");
            if (firstFails) first.SetException(new MailException("storage")); else first.SetResult();
            if (firstFails) await Fails("storage", () => enable); else await enable;
            That(setting.Saving && setting.Saved == !firstFails, "Do not reset a switch while the next write is pending");
            if (secondFails) second.SetException(new MailException("storage")); else second.SetResult();
            if (secondFails) await Fails("storage", () => disable); else await disable;
            That(!setting.Saving && setting.Saved == (!firstFails && secondFails) && writes.SequenceEqual([true, false]),
                "The last successful write determines the switch");
        }
    }

    private static async Task DrainPreferences()
    {
        foreach (bool rebuild in new[] { false, true })
        {
            await using var desk = new Desk();
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            using var resume = new ManualResetEventSlim();
            desk.Setting = request =>
            {
                if (!request.GetProperty("enabled").GetBoolean()) return;
                entered.TrySetResult();
                if (!resume.Wait(TimeSpan.FromSeconds(5))) throw new TimeoutException();
            };
            var setting = desk.Alerts.Preference("work", false);
            var enable = setting.Set(true);
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            var latest = rebuild ? desk.Alerts.Preference("work", true) : setting;
            var disable = latest.Set(false);
            desk.Alerts.Stop();
            var drain = desk.Alerts.DrainWrites();
            try
            {
                That(!drain.IsCompleted && latest.Saving, "Closing waits for the queued opt-out");
                try { await setting.Set(true); That(false, "An old switch cannot write after stop"); }
                catch (ObjectDisposedException) { }
            }
            finally { resume.Set(); }
            await drain.WaitAsync(TimeSpan.FromSeconds(5));
            That(disable.IsCompletedSuccessfully && !latest.Saving && !latest.Saved, "Drained before disposal");
            await Task.WhenAll(enable, disable);
            That(desk.Requests("set").Select(r => r.GetProperty("enabled").GetBoolean()).SequenceEqual([true, false])
                && desk.Requests("list").Length == 0, "Both changes commit in order without starting another check");
        }
    }

    private static async Task RebuildPreferences()
    {
        await using var desk = new Desk();
        var visible = desk.Alerts.Preference("work", true);
        desk.Setting = request => desk.Mailboxes = [Mailbox("work", request.GetProperty("enabled").GetBoolean())];
        var page = desk.Alerts.PreferencesChanged;
        That(await desk.Alerts.Enabled("work"), "The replacement page initially reads on");
        // The old page is still visible while the remaining controls load.
        await visible.Set(false);
        That(page.IsCancellationRequested, "The replacement cannot install its stale switch");
        var retry = desk.Alerts.PreferencesChanged;
        That(!await desk.Alerts.Enabled("work") && !retry.IsCancellationRequested, "The rebuilt switch shows the saved opt-out");
        await desk.Alerts.Done;
    }

    private static async Task BeforeDelivery()
    {
        foreach (var change in new[] { "disable", "remove", "close" })
        {
            await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            desk.Port.BeforeShow = () => { entered.TrySetResult(); return resume.Task; };
            var check = desk.Alerts.Reconcile();
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            if (change == "disable")
            {
                desk.Setting = _ => desk.Mailboxes = [Mailbox("work", false)];
                await desk.Alerts.Set("work", false);
            }
            else if (change == "remove")
            {
                (desk.Accounts, desk.Mailboxes) = ([], []);
                _ = desk.Alerts.AccountsChanged();
            }
            else desk.Alerts.Stop();
            resume.SetResult();
            await check;
            That(desk.Port.Attempts == 1 && desk.Port.Posts.Count == 0 && desk.Requests("acknowledge").Length == 0
                && desk.Told == 0, $"No handoff or fallback after {change} during marker cleanup");
        }
    }

    private static async Task DisableDuringCheck()
    {
        foreach (bool reading in new[] { false, true })
        foreach (var access in new[] { AlertAccess.Ready, AlertAccess.Blocked })
        foreach (bool failed in new[] { false, true })
        {
            await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
            desk.Port.Access = access;
            // A marker without a visible notification forces Current without an intervening withdrawal.
            if (reading) desk.Port.Marked.Add("live");
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            Task Pause() { entered.TrySetResult(); return resume.Task; }
            if (reading) desk.Port.BeforeRead = Pause; else desk.Port.BeforeOpen = Pause;
            desk.Setting = request =>
            {
                if (failed) throw new MailException("storage");
                desk.Mailboxes = [Mailbox("work", request.GetProperty("enabled").GetBoolean())];
            };
            var check = desk.Alerts.Reconcile();
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            if (failed) await Fails("storage", () => desk.Alerts.Set("work", false));
            else await desk.Alerts.Set("work", false);
            resume.SetResult();
            await check;
            That(desk.Requests("list").Length == 2, "Always reread after the write");
            if (failed)
            {
                var delivered = access == AlertAccess.Ready;
                That(desk.Port.Attempts == (delivered ? 1 : 0) && desk.Requests("acknowledge").Length == desk.Port.Attempts &&
                    desk.Told == (delivered ? 0 : 1), "A failed disable leaves delivery enabled");
                continue;
            }
            That(desk.Port.Attempts == 0 && desk.Requests("acknowledge").Length == 0 && desk.Told == 0,
                "A disabled mailbox never posts, acknowledges or falls back from the old snapshot");
            That(desk.Port.Shown.Count == 0 && desk.Port.Marked.Count == 0, "The new snapshot still clears the marker");
        }
    }

    private static async Task LastMailbox()
    {
        await using var desk = new Desk { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        desk.Port.BeforeOpen = () => { entered.TrySetResult(); return resume.Task; };
        desk.Port.Put("live", C);
        var check = desk.Alerts.Reconcile();
        await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
        desk.Accounts = [];
        desk.Mailboxes = [];
        desk.Port.Broken = true;
        _ = desk.Alerts.AccountsChanged();
        resume.SetResult();
        await check;
        That(desk.Alerts.NeedsCleanup && desk.Told == 0 && desk.Port.Attempts == 0, "Removal cancels delivery and a failed read needs another tick");
        desk.Port.Broken = false;
        desk.Port.PostingPreviously = true;
        await desk.Alerts.Reconcile();
        That(desk.Alerts.NeedsCleanup && desk.Port.Shown.Count == 0, "A pending post keeps cleanup running");
        desk.Port.Put("live", B);
        desk.Port.PostingPreviously = false;
        desk.Port.CannotForget = true;
        await desk.Alerts.Reconcile();
        That(desk.Alerts.NeedsCleanup && desk.Port.Shown.Count == 0 && desk.Port.Marked.Contains("live"), "A late post is withdrawn and its marker retried");
        desk.Port.CannotForget = false;
        await desk.Alerts.Reconcile();
        That(!desk.Alerts.NeedsCleanup && desk.Port.Marked.Count == 0, "The welcome screen can stop the timer");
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

    private static async Task ReplyBeforeDelivery()
    {
        foreach (bool answered in new[] { true, false })
        {
            int revision = 0;
            Func<string, bool> Snapshot()
            {
                int prior = revision;
                return _ => prior == revision;
            }
            await using var desk = new Desk(recent: Snapshot) { Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            desk.Port.BeforeShow = () => { entered.TrySetResult(); return resume.Task; };
            var check = desk.Alerts.Reconcile();
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            revision++;
            desk.Mailboxes = [answered ? Mailbox("work") : Mailbox("work", id: A, revision: R2, notify: true)];
            _ = desk.Alerts.Reconcile();
            resume.SetResult();
            await check;
            var acknowledgments = desk.Requests("acknowledge");
            That(desk.Told == 0 && desk.Requests("list").Length == 2, "Recheck without a stale in-window notice");
            if (answered)
                That(desk.Port.Attempts == 1 && desk.Port.Posts.Count == 0 && acknowledgments.Length == 0,
                    "A reply during marker cleanup prevents delivery, even briefly");
            else
                That(desk.Port.Attempts == 2 && desk.Port.Posts.SequenceEqual([A]) && acknowledgments.Length == 1
                    && acknowledgments[0].GetProperty("revision").GetString() == R2, "Only the refreshed reminder is delivered and acknowledged");
        }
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

    // The pump and the alerts together, as in the window. An inactive one, so an ordinary sync comes every five minutes.
    // The secrets are made up, and the script stands in for every provider.
    private sealed class Background : IAsyncDisposable
    {
        private const long Start = 1_800_000_000;
        public readonly Clock Clock = new(Start);
        public Account[] Accounts = [Account("work")];
        public object[] Mailboxes = [Mailbox("work")];
        public Outgoing[] Outbox = [];
        public Func<string, SyncPage> Check = _ => new(false, 0);
        public Func<SyncPage> Sync = () => new(false, 0);
        public Func<Account, CancellationToken, Task<string>> Secret = (account, _) => Task.FromResult("made up for " + account.Id);
        public long? RetryAfter;
        public int Told, Secrets;
        public readonly Port Port = new();
        public readonly Recorder Engine;
        public readonly Mail Mail;
        public readonly SyncPump Pump;
        public readonly ReminderAlerts Alerts;

        public Background()
        {
            Engine = new(new Script().On("accounts", _ => Accounts)
                .On("reminderAlerts", r => r.GetProperty("action").GetString() == "list" ? new { mailboxes = Mailboxes } : null)
                .On("deliverySchedule", _ => Outbox.Where(o => o.State == "queued").GroupBy(o => o.AccountId)
                    .ToDictionary(g => g.Key, g => g.Min(o => o.Due)))
                .On("status", _ => new { failed = 0, incomplete = false, localAI = false, offline = false, pending = 0, retryAfter = RetryAfter })
                .On("sync", _ => Sync()).On("syncStandard", _ => Sync())
                .On("checkReplies", r => Check(r.GetProperty("accountId").GetString()!)));
            Mail = new(Engine);
            Pump = new(Mail, (account, ct) => { Secrets++; return Secret(account, ct); }, Clock) { Interval = TimeSpan.FromMinutes(5) };
            Alerts = new(Mail, false, Port, () => { Told++; return true; }, () => { }, TimeSpan.FromSeconds(5), Pump.ReplySnapshot, Pump.AwaitReplies);
        }

        // One mailbox synced a while ago and has a new follow-up since.
        public static async Task<Background> Stale()
        {
            var window = new Background();
            await window.Tick(0);
            window.Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)];
            await window.Tick(100);
            That(window.Port.Posts.Count == 0 && window.Checks == 0 && window.Syncs == 1, "The alert waits");
            return window;
        }

        public int Checks => Engine.Count("checkReplies");
        public int Syncs => Engine.Count("sync") + Engine.Count("syncStandard");
        public Task Run(CancellationToken ct = default) => Pump.Run(Accounts, () => { _ = Alerts.Reconcile(); return Task.CompletedTask; }, ct);
        public async Task Tick(long seconds)
        {
            Clock.Now += seconds;
            await Run();
            await Alerts.Reconcile();
        }
        public ValueTask DisposeAsync() => Mail.DisposeAsync();
    }

    private static async Task ReplyCheck()
    {
        await using var quiet = await Background.Stale();
        await quiet.Tick(5);
        That(quiet.Checks == 1 && quiet.Syncs == 1 && quiet.Port.Posts.SequenceEqual([A]), "Without a reply the alert follows the check");

        await using var answered = await Background.Stale();
        answered.Check = _ => { answered.Mailboxes = [Mailbox("work")]; return new(false, 1); };
        await answered.Tick(5);
        await answered.Tick(5);
        That(answered.Checks == 1 && answered.Port.Posts.Count == 0 && answered.Port.Opened == 0 && answered.Told == 0, "A reply came before the alert");

        await using var other = new Background { Accounts = [Account("work"), Account("home"), Account("demo") with { Sample = true }] };
        other.Mailboxes = [Mailbox("work"), Mailbox("home"), Mailbox("demo")];
        await other.Tick(0);
        other.Mailboxes = [Mailbox("work"), Mailbox("home", id: A, revision: R1, notify: true), Mailbox("demo", id: B, revision: R1, notify: true)];
        for (int i = 0; i < 5; i++) await other.Tick(20);
        That(other.Engine.Calls.Where(c => c.Op == "checkReplies").Select(c => c.Request.GetProperty("accountId").GetString()).SequenceEqual(["home"]),
            "Only the connected mailbox with the follow-up is checked");
    }

    private static async Task ReplyRequests()
    {
        await using var window = new Background
        {
            Accounts = [.. new[] { "gmail", "graph", "imap", "pop3" }.Select(p => new Account(p + "-1", p, p + "@example.org", "", [], "", false))]
        };
        window.Mailboxes = [.. window.Accounts.Select(a => Mailbox(a.Id))];
        await window.Tick(0);
        window.Mailboxes = [.. window.Accounts.Select((a, i) => Mailbox(a.Id, id: new((char)('a' + i), 32), revision: R1, notify: true))];
        await window.Tick(100);
        window.Engine.Clear();
        await window.Tick(5);
        That(window.Engine.Calls.Where(c => c.Op == "checkReplies").Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"checkReplies","accountId":"gmail-1","token":"made up for gmail-1"}""",
            """{"op":"checkReplies","accountId":"graph-1","token":"made up for graph-1"}""",
            """{"op":"checkReplies","accountId":"imap-1","appPassword":"made up for imap-1"}""",
            """{"op":"checkReplies","accountId":"pop3-1","appPassword":"made up for pop3-1"}"""]), "Each mailbox with its own secret and nothing else");
        That(window.Engine.Calls.All(c => c.Op is "accounts" or "reminderAlerts" or "deliverySchedule" or "status" or "checkReplies"), "Nothing sends, uploads or syncs");
    }

    private static async Task ReplyBounds()
    {
        await using var idle = new Background { Mailboxes = [Mailbox("work", id: A, revision: R1)] };
        for (int i = 0; i < 59; i++) await idle.Tick(5);
        That(idle.Checks == 0 && idle.Syncs == 1 && idle.Secrets == 1, "No extra work without a new alert");

        // The provider always has more, and the follow-ups keep changing.
        await using var busy = await Background.Stale();
        busy.Check = _ => new(true, 1);
        await busy.Tick(5);
        That(busy.Checks == 1, "One request, however much is left");
        busy.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
        await busy.Tick(70);
        for (int i = 0; i < 24; i++) await busy.Tick(5);
        That(busy.Checks == 1 && busy.Syncs == 1 && busy.Port.Posts.SequenceEqual([A]), "One check between two syncs");
        await busy.Tick(5);
        That(busy.Syncs == 2 && busy.Port.Posts.SequenceEqual([A, B]), "The sync on schedule brings the other alert");
        busy.Mailboxes = [Mailbox("work", id: C, revision: R1, notify: true)];
        await busy.Tick(70);
        await busy.Tick(5);
        That(busy.Checks == 2 && busy.Port.Posts.SequenceEqual([A, B, C]), "And allows another check");

        // Windows shows nothing, so the alert stays new for as long as it is due.
        await using var told = await Background.Stale();
        told.Port.Access = AlertAccess.Blocked;
        for (int i = 0; i < 150; i++) await told.Tick(5);
        That(told.Told == 1 && told.Checks == 1 && told.Port.Posts.Count == 0, "Told once in the window, then no more checks");

        await using var near = new Background();
        await near.Tick(0);
        await near.Tick(270);
        near.Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)];
        await near.Tick(5);
        for (int i = 0; i < 5; i++) await near.Tick(5);
        That(near.Checks == 0 && near.Syncs == 2 && near.Port.Posts.SequenceEqual([A]), "A sync that is almost due is enough");
    }

    private static async Task ReplySchedule()
    {
        await using var window = await Background.Stale();
        await window.Tick(5);
        That(window.Checks == 1 && window.Syncs == 1, "Checked after 105 seconds");
        window.Outbox = [new("work", "d1", "Quote", window.Clock.Now + 5, "queued")];
        await window.Tick(5);
        That(window.Syncs == 2 && window.Checks == 1, "Mail that is due to leave still goes on time, by the usual sync");
        await using var later = await Background.Stale();
        await later.Tick(5);
        await later.Tick(194);
        That(later.Syncs == 1, "The next sync is not brought forward");
        await later.Tick(1);
        That(later.Syncs == 2, "Nor put off");

        await using var due = await Background.Stale();
        due.Outbox = [new("work", "d1", "Quote", due.Clock.Now, "queued")];
        await due.Tick(5);
        That(due.Syncs == 2 && due.Checks == 0 && due.Port.Posts.SequenceEqual([A]), "Due mail syncs anyway, so nothing is checked");
    }

    private static async Task ReplyFailures()
    {
        foreach (var code in new[] { "offline", "unauthorized", "unavailable", "wrongAccount" })
        {
            await using var window = await Background.Stale();
            window.Check = _ => throw new MailException(code);
            for (int i = 0; i < 10; i++) await window.Tick(5);
            That(window.Checks == 1 && window.Syncs == 1 && window.Port.Posts.SequenceEqual([A]), $"{code}: cached mail decides, without a retry or a sync");
            That(window.Pump.Problem("work") == null && window.Pump.PausedUntil("work") == null, $"{code}: the next sync reports for itself");
        }
        foreach (var provider in new[] { "imap", "pop3" })
        {
            Account[] standard = [Account("work") with { Provider = provider }];
            foreach (var code in new[] { "unauthorized", "offline", "unavailable", "wrongAccount" })
            {
                await using var window = await Background.Stale();
                window.Accounts = standard;
                window.Check = _ => throw new MailException(code);
                for (int i = 0; i < 10; i++) await window.Tick(5);
                That(window.Checks == 1 && window.Syncs == 1 && window.Port.Posts.SequenceEqual([A]) && window.Pump.PausedUntil("work") == null,
                    $"{provider} {code}: a check keeps its cadence and the alert");
                That(window.Pump.Problem("work") == (code == "unauthorized" ? code : null), $"{provider} {code}: only a refused password is reported");
                await window.Tick(149);
                That(window.Syncs == 1, $"{provider} {code}: the next sync is not brought forward");
                await window.Tick(1);
                That(window.Syncs == 2 && window.Pump.Problem("work") == null, $"{provider} {code}: it comes on time and reports for itself");
            }

            await using var unread = await Background.Stale();
            unread.Accounts = standard;
            unread.Secret = (_, _) => throw new MailException("unauthorized");
            for (int i = 0; i < 10; i++) await unread.Tick(5);
            That(unread.Checks == 0 && unread.Secrets == 2 && unread.Pump.Problem("work") == null, $"{provider}: a password that can’t be read is no refusal");

            await using var renewed = await Background.Stale();
            renewed.Accounts = standard;
            string? before = "not synced";
            renewed.Check = _ => { renewed.Pump.Request(); throw new MailException("unauthorized"); };
            renewed.Sync = () => { before = renewed.Pump.Problem("work"); return new(false, 0); };
            await renewed.Tick(5);
            That(renewed.Checks == 1 && renewed.Syncs == 2 && before == null, $"{provider}: a reconnect during the check outlives the old refusal");
        }
        await using var late = await Background.Stale();
        late.Check = _ =>
        {
            late.Clock.Now += 45;
            throw new MailException("offline");
        };
        await late.Tick(165);
        That(late.Checks == 1 && late.Syncs == 1, "A slow failure cannot fall through into ordinary sync");
        await late.Tick(5);
        That(late.Syncs == 2, "The next timer tick still sees the due sync");

        await using var locked = await Background.Stale();
        locked.Secret = (_, _) => throw new MailException("unauthorized");
        for (int i = 0; i < 10; i++) await locked.Tick(5);
        That(locked.Secrets == 2 && locked.Checks == 0 && locked.Port.Posts.SequenceEqual([A]), "A missing sign-in is asked for once");

        await using var offline = new Background { Sync = () => throw new MailException("offline"), Mailboxes = [Mailbox("work", id: A, revision: R1, notify: true)] };
        await offline.Tick(0);
        for (int i = 0; i < 5; i++) await offline.Tick(5);
        That(offline.Checks == 0 && offline.Port.Posts.SequenceEqual([A]), "After a failed sync nothing is checked");
    }

    private static async Task ReplyPause()
    {
        await using var window = await Background.Stale();
        long until = window.Clock.Now + 600;
        window.Check = _ => { window.RetryAfter = until; throw new MailException("rateLimited"); };
        await window.Tick(5);
        That(window.Pump.PausedUntil("work")?.ToUnixTimeSeconds() == until && window.Port.Posts.SequenceEqual([A]), "The provider asked to wait");
        window.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
        window.Outbox = [new("work", "d1", "Quote", window.Clock.Now, "queued")];
        window.Pump.Request();
        await window.Tick(590);
        That(window.Checks == 1 && window.Syncs == 1, "Neither a check nor a sync breaks the pause");
        window.RetryAfter = null;
        await window.Tick(5);
        That(window.Checks == 1 && window.Syncs == 2, "The sync resumes on time");

        await using var known = await Background.Stale();
        known.RetryAfter = known.Clock.Now + 400;
        for (int i = 0; i < 5; i++) await known.Tick(5);
        That(known.Checks == 0 && known.Secrets == 1 && known.Port.Posts.SequenceEqual([A]), "A pause from another request holds before any token is needed");
    }

    private static async Task ReplyWithdrawn()
    {
        foreach (var gone in new[] { Mailbox("work"), Mailbox("work", false), Mailbox("work", id: A, revision: R1) })
        {
            await using var window = await Background.Stale();
            // Changed after the last look at the alerts, so the pump still expects one.
            window.Mailboxes = [gone];
            await window.Tick(5);
            await window.Tick(5);
            That(window.Checks == 0 && window.Secrets == 1 && window.Port.Posts.Count == 0, "Answered, turned off or announced meanwhile");
        }
        await using var swapped = await Background.Stale();
        swapped.Secret = (_, _) =>
        {
            swapped.Mailboxes = [Mailbox("work", id: B, revision: R2, notify: true)];
            return Task.FromResult("made up");
        };
        await swapped.Tick(5);
        That(swapped.Checks == 0 && swapped.Port.Posts.Count == 0, "A different alert arrived while waiting for credentials");
        await swapped.Tick(5);
        That(swapped.Checks == 1 && swapped.Port.Posts.SequenceEqual([B]), "Only the new group got checked and posted");

        await using var removed = await Background.Stale();
        (removed.Accounts, removed.Mailboxes) = ([], []);
        await removed.Tick(5);
        That(removed.Checks == 0 && removed.Secrets == 1, "Removed mailbox");
    }

    private static async Task ReplyInterrupted()
    {
        await using var window = await Background.Stale();
        var asked = new TaskCompletionSource();
        window.Secret = async (_, ct) =>
        {
            if (window.Secrets > 2) return "made up";
            asked.SetResult();
            await Task.Delay(Timeout.Infinite, ct);
            return "";
        };
        window.Clock.Now += 5;
        var run = window.Run();
        await asked.Task;
        await window.Alerts.Reconcile();
        That(window.Pump.Running && window.Port.Posts.Count == 0, "No alert during the check");
        await window.Run();
        That(window.Secrets == 2, "A second run does not start beside it");
        window.Pump.Request();
        // Well before the check's own time limit.
        await run.WaitAsync(TimeSpan.FromSeconds(10));
        await window.Alerts.Reconcile();
        That(window.Checks == 0 && window.Syncs == 2 && window.Port.Posts.SequenceEqual([A]), "Refresh gets its sync at once");
    }

    private static async Task ReplyClosing()
    {
        await using var window = await Background.Stale();
        using var stop = new CancellationTokenSource();
        var asked = new TaskCompletionSource();
        window.Secret = async (_, ct) => { asked.SetResult(); await Task.Delay(Timeout.Infinite, ct); return ""; };
        window.Clock.Now += 5;
        var run = window.Run(stop.Token);
        await asked.Task;
        stop.Cancel();
        await Canceled(run);
        await window.Alerts.Reconcile();
        That(!window.Pump.Running && window.Checks == 0 && window.Syncs == 1 && window.Port.Posts.Count == 0, "An ended pump asks nothing and announces nothing");
        for (int i = 0; i < 10; i++) await window.Tick(5);
        That(window.Secrets == 2, "And does not try again before the next sync");

        var gone = await Background.Stale();
        await gone.Mail.DisposeAsync();
        try { await gone.Run(); That(false, "A closed store has to end the run"); }
        catch (ObjectDisposedException) { }
        That(gone.Checks == 0 && gone.Secrets == 1 && !gone.Pump.Running, "A closed store is not checked");
    }

    internal static async Task Native()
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
