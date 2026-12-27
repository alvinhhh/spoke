using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// What the engine decided for one mailbox. The ID stands for all follow-ups that are due in it and changes when another one comes due.
public sealed record ReminderAlert(string AccountId, [property: JsonRequired] bool Enabled, string? Id, string? Revision,
    [property: JsonRequired] bool Notify);
internal sealed record ReminderAlertList(ReminderAlert[] Mailboxes);

public sealed partial class Mail
{
    // The whole answer is checked before any of it counts, because a missing mailbox would withdraw its alert.
    // Reading also stores new IDs, so it takes its turn with the edits.
    public async Task<ReminderAlert[]> ReminderAlerts()
    {
        ReminderAlert[] all;
        try { all = (await Call<ReminderAlertList>(new { op = "reminderAlerts", action = "list" }, lane: edits).ConfigureAwait(false)).Mailboxes; }
        catch (JsonException) { throw new MailException("internal"); }
        if (all == null || !all.All(Valid)) throw new MailException("internal");
        var ids = all.Select(a => a.Id).OfType<string>().ToArray();
        if (ids.Distinct().Count() != ids.Length) throw new MailException("internal");
        var accounts = await Accounts().ConfigureAwait(false);
        return all.Length == accounts.Length && all.Select(a => a.AccountId).ToHashSet().SetEquals(accounts.Select(a => a.Id))
            ? all : throw new MailException("wrongAccount");

        static bool Valid(ReminderAlert a) => a != null && !string.IsNullOrWhiteSpace(a.AccountId) &&
            (a.Id == null ? a.Revision == null && !a.Notify : a.Enabled && ReminderClick.Opaque(a.Id) && ReminderClick.Opaque(a.Revision));
    }

    public Task SetReminderAlerts(string accountId, bool enabled) =>
        Call<Unit>(new { op = "reminderAlerts", action = "set", accountId, enabled }, lane: edits);
    // Only after Windows took the notification. A conflict means the follow-ups changed meanwhile.
    public Task AcknowledgeReminderAlert(ReminderAlert alert) =>
        Call<Unit>(new { op = "reminderAlerts", action = "acknowledge", alert.AccountId, alert.Id, alert.Revision }, lane: edits);
    // Reads incoming mail and nothing else. It shares the lane of sync. A failure must never lead to a sync instead.
    public Task<SyncPage> CheckReplies(Account account, string secret, CancellationToken ct = default) => account.Standard
        ? Call<SyncPage>(new { op = "checkReplies", accountId = account.Id, appPassword = ServerPassword.Stored(secret, incomingOnly: true) },
            ct, refresh, sensitive: true)
        : Call<SyncPage>(new { op = "checkReplies", accountId = account.Id, token = secret }, ct, refresh);
}

public enum AlertAccess { Ready, Blocked, Elevated, Unsupported }

// A switch may change again while its previous write is in flight. Commit in input
// order and restore only the last successful value once all writes have finished.
public sealed class ToggleSetting(bool initial, Func<bool, Task> save)
{
    private Task pending = Task.CompletedTask;
    public bool Saved { get; private set; } = initial;
    public bool Saving => !pending.IsCompleted;

    // A store can own the queue so it survives rebuilding the settings page.
    internal Func<Func<Task>, Task>? Enqueue { get; init; }

    public Task Set(bool value)
    {
        async Task Save()
        {
            await save(value);
            Saved = value;
        }
        return pending = Enqueue != null ? Enqueue(Save) : Write(pending, Save);
    }

    internal static async Task Write(Task previous, Func<Task> save)
    {
        try { await previous; }
        catch (Exception) { } // The previous caller reports its own error.
        await save();
    }
}

// One launch argument with no mailbox, address or message details. Match the entire
// string, since a parsed dictionary can hide duplicate keys.
public sealed class ReminderClick
{
    public const string Key = "reminder";
    public static string Value(string store, string id) => store + "-" + id;
    internal static bool Opaque(string? value) => value is { Length: 32 } && value.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');

    internal string Store { get; }
    internal string Id { get; }
    internal long Expires { get; } = Environment.TickCount64 + 120_000;
    private ReminderClick(string store, string id) => (Store, Id) = (store, id);

    public static ReminderClick? Parse(string? argument)
    {
        string store;
        if (argument is null) return null;
        if (argument.StartsWith(Key + "=live-", StringComparison.Ordinal)) store = "live";
        else if (argument.StartsWith(Key + "=sample-", StringComparison.Ordinal)) store = "sample";
        else return null;
        if (argument.Length != Key.Length + store.Length + 2 + 32) return null;
        var id = argument[^32..];
        return Opaque(id) ? new(store, id) : null;
    }
}

// The notifications of Windows. The tests substitute it. Only an opaque ID and the name of the store pass through here.
public interface IAlertPort
{
    // Comes on any thread. The open store still has to validate the ID.
    event Action<ReminderClick>? Clicked;
    // False if this store has certainly left nothing in Windows. Neither this nor Forget registers the app.
    Task<bool> MayHold(string store);
    bool Posting(string store);
    Task Forget(string store);
    // Registers the app if that has not happened yet.
    Task<AlertAccess> Open();
    Task<string[]> Current(string store);
    // Check validity again at the handoff to Windows, even after a timeout.
    Task<bool> Show(string store, string id, CancellationToken validity);
    Task Withdraw(string store, string id);
    Task Close();
}

// Brings the notifications of the open store in line with its due follow-ups. The engine decides what is due and what was announced.
// Where Windows shows nothing, the window tells it once instead. That is not acknowledged, so Windows can still take over later.
// Access from the window dispatcher only. Nothing here throws, because an alert must not disturb mail.
public sealed class ReminderAlerts(Mail mail, bool sample, IAlertPort port, Func<bool> tell, Action untell, TimeSpan? patience = null,
    Func<Func<string, bool>>? replySnapshot = null, Action<IEnumerable<string>>? awaitReplies = null)
{
    private const int Attempts = 3;
    private readonly string store = sample ? "sample" : "live";
    private readonly TimeSpan limit = patience ?? TimeSpan.FromSeconds(10);
    // Accepted by Windows but perhaps not acknowledged yet, and told in the window.
    private readonly HashSet<string> accepted = [], told = [];
    // The IDs for which nothing is left to do. Null until Windows has been brought in line once, and after any problem.
    private HashSet<string>? settled;
    // WaitAsync can time out without stopping a post. Keep that request across checks,
    // even across a dismissal, until Windows has finished adding it to the notification center.
    private readonly Dictionary<string, Task<bool>> posting = [];
    private Action? recheckPosts;
    private bool again, stopped;
    private CancellationTokenSource validity = new();
    private Task writes = Task.CompletedTask;
    private int changing;

    private readonly Queue<ReminderClick> clicks = new();
    private readonly HashSet<string> opened = [];
    private bool visiting;

    // Keep only the opaque request while a draft or dialog is open. Never carry
    // an account decision across a wait, or a request across a store switch.
    public bool QueueClick(ReminderClick click)
    {
        if (stopped || click.Store != store || opened.Contains(click.Id) || Environment.TickCount64 >= click.Expires) return false;
        if (!visiting) while (clicks.TryPeek(out var old) && Environment.TickCount64 >= old.Expires) clicks.Dequeue();
        if (clicks.Any(pending => pending.Id == click.Id) || clicks.Count >= 16) return false;
        clicks.Enqueue(click);
        return true;
    }

    public async Task VisitClicks(Func<bool> ready, Func<string, Task> visit)
    {
        if (visiting || stopped || clicks.Count == 0) return;
        visiting = true;
        try
        {
            while (!stopped && clicks.TryPeek(out var click) && ready())
            {
                if (Environment.TickCount64 >= click.Expires) { clicks.Dequeue(); continue; }
                var id = click.Id;
                var snapshot = validity.Token;
                await DrainWrites();
                if (snapshot.IsCancellationRequested || !ready()) return;
                ReminderAlert[] all;
                try { all = await mail.ReminderAlerts(); }
                catch (Exception) { clicks.Dequeue(); continue; }
                if (snapshot.IsCancellationRequested || !ready()) return;
                clicks.Dequeue();
                if (Environment.TickCount64 >= click.Expires) continue;
                // Notify becomes false on acknowledgment. The ID remains valid until
                // the due group changes or the mailbox opts out.
                var match = all.SingleOrDefault(a => a.Enabled && a.Id == id);
                if (match == null) continue;
                opened.IntersectWith(all.Select(a => a.Id).OfType<string>());
                if (!opened.Add(id)) continue;
                await visit(match.AccountId);
            }
        }
        finally { visiting = false; }
    }

    public Task Done { get; private set; } = Task.CompletedTask;
    // On the welcome screen only cleanup needs a timer. A post can outlive its mailbox.
    public bool NeedsCleanup => !stopped && (!Done.IsCompleted || settled is not { Count: 0 });

    // Any number of calls during one check lead to a single further check.
    public Task Reconcile()
    {
        if (stopped) return Task.CompletedTask;
        // A sync can finish while Windows is waiting for marker cleanup. Check the
        // mailbox on the dispatcher now, before the queued pass can run.
        recheckPosts?.Invoke();
        again = true;
        return Done.IsCompleted ? Done = Run() : Done;
    }

    // A different notice took the bar. A manual dismissal deliberately does not call this.
    public void NoticeReplaced() => told.Clear();

    // The store is closing. What Windows shows stays until it opens again.
    public void Stop()
    {
        if (stopped) return;
        stopped = true;
        validity.Cancel();
        validity.Dispose();
    }

    // Only local preference writes need the store. A Windows request may never finish.
    public async Task DrainWrites()
    {
        try { await writes; }
        catch (Exception) { } // The switch reports its own error.
    }

    private void Invalidate()
    {
        if (stopped) return;
        validity.Cancel();
        validity.Dispose();
        validity = new();
    }

    // A settings page can still be loading other controls after Enabled returns.
    public CancellationToken PreferencesChanged => validity.Token;

    public async Task<bool> Enabled(string accountId)
    {
        // A switch on the old page can still change while its replacement loads.
        while (!stopped)
        {
            var before = validity;
            await DrainWrites();
            if (stopped) break;
            var all = await mail.ReminderAlerts();
            if (before == validity && !stopped)
                return all.SingleOrDefault(a => a.AccountId == accountId)?.Enabled ?? throw new MailException("wrongAccount");
        }
        throw new ObjectDisposedException(nameof(ReminderAlerts));
    }

    public Task Set(string accountId, bool enabled) => Enqueue(() => mail.SetReminderAlerts(accountId, enabled));

    public ToggleSetting Preference(string accountId, bool initial) =>
        new(initial, enabled => mail.SetReminderAlerts(accountId, enabled)) { Enqueue = this.Enqueue };

    // Accept every input immediately, including changes from a rebuilt settings page.
    // Stop closes admission but leaves the whole accepted queue free to finish.
    private Task Enqueue(Func<Task> save)
    {
        if (stopped) throw new ObjectDisposedException(nameof(ReminderAlerts));
        Invalidate();
        changing++;
        return writes = Write(writes, save);
    }

    private async Task Write(Task previous, Func<Task> save)
    {
        try { await ToggleSetting.Write(previous, save); }
        finally { if (--changing == 0) _ = Reconcile(); }
    }

    public Task AccountsChanged()
    {
        Invalidate();
        return Reconcile();
    }

    // For a mailbox with alerts turned on, because asking Windows registers the app.
    public Task<AlertAccess> Access() => Try(port.Open, AlertAccess.Unsupported);

    private async Task Run()
    {
        while (again && !stopped)
        {
            again = false;
            try
            {
                for (int i = 0; i < Attempts && !stopped; i++)
                    if (await Check()) break;
            }
            // The next tick tries again.
            catch (Exception) { settled = null; }
        }
    }

    // False if the follow-ups changed on the way and have to be read again.
    private async Task<bool> Check()
    {
        if (changing != 0) return true;
        var snapshot = validity.Token;
        bool Obsolete() => snapshot.IsCancellationRequested;
        var current = replySnapshot?.Invoke();
        bool Eligible(string account) => sample || current?.Invoke(account) != false;
        var due = (await mail.ReminderAlerts()).Where(a => a.Id != null).ToArray();
        if (Obsolete()) return true;
        var ids = due.Select(a => a.Id!).ToHashSet();
        foreach (var (id, result) in posting.Where(pair => pair.Value.IsCompleted).ToArray())
        {
            posting.Remove(id);
            if (await result) accepted.Add(id);
        }
        accepted.IntersectWith(ids);
        Untell(id => !ids.Contains(id));
        var news = due.Where(a => a.Notify && Eligible(a.AccountId)).ToArray();
        // What the window already told needs no further look. The next sync is enough for it.
        awaitReplies?.Invoke(due.Where(a => a.Notify && !told.Contains(a.Id!)).Except(news).Select(a => a.AccountId).ToArray());
        bool writing = port.Posting(store);
        if (!writing && news.Length == 0 && settled?.SetEquals(ids) == true) return true;
        settled = null;
        bool holds = await Try(() => port.MayHold(store), true);
        if (Obsolete()) return true;
        if (news.Length == 0 && !holds) { if (posting.Count == 0 && !writing) settled = ids; return true; }

        var access = await Access();
        if (Obsolete()) return true;
        string[]? shown = access is AlertAccess.Elevated or AlertAccess.Unsupported ? null
            : holds ? await Try<string[]?>(async () => await port.Current(store), null) : [];
        // Read even during a slow post so answered follow-ups in other mailboxes
        // can leave immediately. Check again after the late post finishes.
        bool clean = shown != null && !writing;
        foreach (var id in (shown ?? []).Where(id => !ids.Contains(id)).Distinct())
        {
            if (Obsolete()) return true;
            clean &= await Try(async () => { await port.Withdraw(store, id); return true; }, false);
        }

        var missed = new List<string>();
        bool conflict = false;
        foreach (var alert in news)
        {
            if (Obsolete()) return true;
            if (!Eligible(alert.AccountId)) continue;
            var id = alert.Id!;
            if (!accepted.Contains(id) && shown?.Contains(id) != true)
            {
                if (access != AlertAccess.Ready || shown == null || !await Post(id, snapshot, () => Eligible(alert.AccountId)))
                {
                    missed.Add(id);
                    continue;
                }
            }
            accepted.Add(id);
            if (Obsolete()) return true;
            Untell(other => other == id);
            if (!Eligible(alert.AccountId)) continue;
            try { await mail.AcknowledgeReminderAlert(alert); }
            // Keep the accepted ID for the retry and let the other mailboxes finish.
            catch (MailException e) when (e.Code == "conflict") { conflict = true; }
            catch (Exception) { clean = false; }
        }
        if (Obsolete()) return true;
        if (missed.Count > 0)
            foreach (var alert in news)
                if (!Eligible(alert.AccountId)) missed.Remove(alert.Id!);
        if (missed.Any(id => !told.Contains(id)) && tell()) told.UnionWith(missed);
        if (conflict) return false;
        if (!clean || missed.Count > 0 || posting.Count > 0) return true;
        if (ids.Count == 0) await port.Forget(store).WaitAsync(limit);
        settled = ids;
        return true;
    }

    private async Task<bool> Post(string id, CancellationToken snapshot, Func<bool> eligible)
    {
        if (posting.ContainsKey(id)) return false;
        var response = Submit();
        posting[id] = response;
        try
        {
            var accepted = await response.WaitAsync(limit);
            posting.Remove(id);
            return accepted;
        }
        catch (TimeoutException) { return false; }

        async Task<bool> Submit()
        {
            // Keep validating even if WaitAsync times out before the handoff.
            using var delivery = CancellationTokenSource.CreateLinkedTokenSource(snapshot);
            void Recheck()
            {
                if (delivery.IsCancellationRequested) return;
                try { if (eligible()) return; }
                catch (Exception) { } // A failed freshness check cannot authorize delivery.
                delivery.Cancel();
            }
            recheckPosts += Recheck;
            try { return await port.Show(store, id, delivery.Token); }
            catch (Exception) { return false; }
            finally { recheckPosts -= Recheck; }
        }
    }

    private void Untell(Predicate<string> obsolete)
    {
        if (told.RemoveWhere(obsolete) > 0 && told.Count == 0) untell();
    }

    // Windows can refuse, fail or not answer at all.
    private async Task<T> Try<T>(Func<Task<T>> ask, T otherwise)
    {
        try { return await ask().WaitAsync(limit); }
        catch (Exception) { return otherwise; }
    }
}
