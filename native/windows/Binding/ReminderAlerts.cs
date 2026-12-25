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
            (a.Id == null ? a.Revision == null && !a.Notify : a.Enabled && Opaque(a.Id) && Opaque(a.Revision));
        static bool Opaque(string? value) => value is { Length: 32 } && value.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');
    }

    public Task SetReminderAlerts(string accountId, bool enabled) =>
        Call<Unit>(new { op = "reminderAlerts", action = "set", accountId, enabled }, lane: edits);
    // Only after Windows took the notification. A conflict means the follow-ups changed meanwhile.
    public Task AcknowledgeReminderAlert(ReminderAlert alert) =>
        Call<Unit>(new { op = "reminderAlerts", action = "acknowledge", alert.AccountId, alert.Id, alert.Revision }, lane: edits);
    // Reads incoming mail and nothing else. It shares the lane of sync. A failure must never lead to a sync instead.
    public Task<SyncPage> CheckReplies(Account account, string secret, CancellationToken ct = default) => account.Standard
        ? Call<SyncPage>(new { op = "checkReplies", accountId = account.Id, appPassword = secret }, ct, refresh)
        : Call<SyncPage>(new { op = "checkReplies", accountId = account.Id, token = secret }, ct, refresh);
}

public enum AlertAccess { Ready, Blocked, Elevated, Unsupported }

// The notifications of Windows. The tests substitute it. Only an opaque ID and the name of the store pass through here.
public interface IAlertPort
{
    // A notification was clicked. Comes on any thread and says nothing about which one it was.
    event Action? Clicked;
    // False if this store has certainly left nothing in Windows. Neither this nor Forget registers the app.
    Task<bool> MayHold(string store);
    bool Posting(string store);
    Task Forget(string store);
    // Registers the app if that has not happened yet.
    Task<AlertAccess> Open();
    Task<string[]> Current(string store);
    // Whether Windows accepted it.
    Task<bool> Show(string store, string id);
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
    private bool again, stopped;

    public Task Done { get; private set; } = Task.CompletedTask;

    // Any number of calls during one check lead to a single further check.
    public Task Reconcile()
    {
        if (stopped) return Task.CompletedTask;
        again = true;
        return Done.IsCompleted ? Done = Run() : Done;
    }

    // A different notice took the bar. A manual dismissal deliberately does not call this.
    public void NoticeReplaced() => told.Clear();

    // The store is closing. What Windows shows stays until it opens again.
    public void Stop() => stopped = true;

    public async Task<bool> Enabled(string accountId) =>
        (await mail.ReminderAlerts()).SingleOrDefault(a => a.AccountId == accountId)?.Enabled ?? throw new MailException("wrongAccount");

    public async Task Set(string accountId, bool enabled)
    {
        await mail.SetReminderAlerts(accountId, enabled);
        _ = Reconcile();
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
        var current = replySnapshot?.Invoke();
        bool Eligible(string account) => sample || current?.Invoke(account) != false;
        var due = (await mail.ReminderAlerts()).Where(a => a.Id != null).ToArray();
        if (stopped) return true;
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
        if (stopped) return true;
        if (news.Length == 0 && !holds) { if (posting.Count == 0 && !writing) settled = ids; return true; }

        var access = await Access();
        if (stopped) return true;
        string[]? shown = access is AlertAccess.Elevated or AlertAccess.Unsupported ? null
            : holds ? await Try<string[]?>(async () => await port.Current(store), null) : [];
        // Read even during a slow post so answered follow-ups in other mailboxes
        // can leave immediately. Check again after the late post finishes.
        bool clean = shown != null && !writing;
        foreach (var id in (shown ?? []).Where(id => !ids.Contains(id)).Distinct())
        {
            if (stopped) return true;
            clean &= await Try(async () => { await port.Withdraw(store, id); return true; }, false);
        }

        var missed = new List<string>();
        foreach (var alert in news)
        {
            if (stopped) return true;
            if (!Eligible(alert.AccountId)) continue;
            var id = alert.Id!;
            if (!accepted.Contains(id) && shown?.Contains(id) != true)
            {
                if (access != AlertAccess.Ready || shown == null || !await Post(id))
                {
                    missed.Add(id);
                    continue;
                }
            }
            accepted.Add(id);
            if (stopped) return true;
            try { await mail.AcknowledgeReminderAlert(alert); }
            catch (MailException e) when (e.Code == "conflict") { return false; }
            Untell(other => other == id);
        }
        if (stopped) return true;
        if (missed.Count > 0)
            foreach (var alert in news)
                if (!Eligible(alert.AccountId)) missed.Remove(alert.Id!);
        if (missed.Any(id => !told.Contains(id)) && tell()) told.UnionWith(missed);
        if (!clean || missed.Count > 0 || posting.Count > 0) return true;
        if (ids.Count == 0) await port.Forget(store).WaitAsync(limit);
        settled = ids;
        return true;
    }

    private async Task<bool> Post(string id)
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
            try { return await port.Show(store, id); }
            catch (Exception) { return false; }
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
