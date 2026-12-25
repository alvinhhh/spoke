namespace Spoke;

// Connected mailboxes send, apply changes and receive only while Sync runs. Tick covers local and sample work alone.
// The window calls Run from its timer, so progress never waits for a focus change or depends on the selected mailbox.
// Access from the window dispatcher only.
// The secret is an access token, or the app password of an IMAP or POP3 mailbox. Each goes only to the call made for it.
public sealed class SyncPump(Mail mail, Func<Account, CancellationToken, Task<string>> secret, TimeProvider? time = null)
{
    private sealed class Lane
    {
        public DateTimeOffset Next, Retry, Blocked, LastAttempt;
        public bool Pulling;
        public long Completed;
        public int Failures;
        public string? Problem;
    }

    private const int Pages = 3;
    private static readonly TimeSpan Soon = TimeSpan.FromSeconds(5), Longest = TimeSpan.FromMinutes(15);
    private readonly TimeProvider clock = time ?? TimeProvider.System;
    private readonly Dictionary<string, Lane> lanes = [];

    private long revision;

    public TimeSpan Interval { get; set; } = TimeSpan.FromMinutes(1);
    public bool Running { get; private set; }
    public string? Problem(string accountId) => lanes.GetValueOrDefault(accountId)?.Problem;
    public DateTimeOffset? PausedUntil(string accountId) =>
        lanes.TryGetValue(accountId, out var lane) && lane.Blocked > clock.GetUtcNow() ? lane.Blocked : null;

    // Avoid posting a new follow-up while the mailbox is due to refresh. This never
    // starts a sync or changes the provider's backoff. A failed attempt still counts
    // so offline reminders work when a provider cannot be reached.
    public Func<string, bool> ReplySnapshot()
    {
        // A refresh that completes during the database read or OS permission check
        // can invalidate a due reminder, even if the clock never advanced.
        var before = revision;
        return accountId => CheckedForReplies(accountId, before);
    }

    private bool CheckedForReplies(string accountId, long before)
    {
        if (!lanes.TryGetValue(accountId, out var lane) || lane.Pulling ||
            lane.Completed == 0 || lane.Completed > before) return false;
        var now = clock.GetUtcNow();
        return now < lane.Blocked || (now < lane.Next &&
            (lane.Failures > 0 || now - lane.LastAttempt < TimeSpan.FromMinutes(1)));
    }

    // Refresh, a returning network or a reconnect. A pause the provider asked for still holds.
    public void Request()
    {
        foreach (var lane in lanes.Values) (lane.Next, lane.Retry, lane.Failures) = (default, default, 0);
    }

    public async Task Run(Account[] accounts, Func<Task> changed, CancellationToken ct)
    {
        if (Running) return;
        Running = true;
        try
        {
            foreach (var id in lanes.Keys.Except(accounts.Select(a => a.Id)).ToArray()) lanes.Remove(id);
            foreach (var account in accounts.Where(a => !a.Sample))
            {
                if (!lanes.TryGetValue(account.Id, out var lane)) lanes[account.Id] = lane = new();
                var now = clock.GetUtcNow();
                if (now < lane.Blocked) continue;
                if (now < lane.Next && (now < lane.Retry || !await MailDue(account.Id, now))) continue;
                lane.Pulling = true;
                lane.Completed = 0;
                try
                {
                    await Pull(account, lane, changed, ct);
                    lane.LastAttempt = clock.GetUtcNow();
                    lane.Completed = ++revision;
                }
                finally { lane.Pulling = false; }
            }
        }
        finally { Running = false; }
    }

    private async Task<bool> MailDue(string accountId, DateTimeOffset now) =>
        (await mail.Outbox(accountId)).Any(o => o.State == "queued" && o.Due <= now.ToUnixTimeSeconds());

    private async Task Pull(Account account, Lane lane, Func<Task> changed, CancellationToken ct)
    {
        string? problem = null;
        string? outgoing = null;
        bool more = true;
        try
        {
            var access = await secret(account, ct);
            for (int page = 0; more && page < Pages; page++)
            {
                var result = await (account.Standard ? mail.SyncStandard(account.Id, access, ct: ct) : mail.Sync(account.Id, access, ct));
                more = result.More;
                outgoing = result.OutgoingError;
                if (result.Changed > 0) await changed();
            }
        }
        catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
        {
            problem = (e as MailException)?.Code ?? "unavailable";
        }
        var now = clock.GetUtcNow();
        lane.Problem = problem ?? outgoing;
        lane.Failures = problem == null ? 0 : Math.Min(lane.Failures + 1, 6);
        // Due mail is worth another attempt every minute. Everything else backs off to a quarter of an hour.
        var wait = TimeSpan.FromSeconds(15 << lane.Failures);
        lane.Next = now + (problem != null ? Shorter(wait, Longest) : more ? Soon : Interval);
        lane.Retry = now + (problem != null ? Shorter(wait, TimeSpan.FromMinutes(1)) : Soon);
        var after = await RetryAfter(account.Id);
        if (after != null || problem == "rateLimited") lane.Blocked = Resume(after, now);
    }

    private async Task<long?> RetryAfter(string accountId)
    {
        try { return (await mail.Status(accountId)).RetryAfter; }
        catch (MailException) { return null; }
    }

    private static TimeSpan Shorter(TimeSpan a, TimeSpan b) => a < b ? a : b;

    // Times are Unix seconds. A value too small to be a date is a delay. Never wait more than a day on a bad header.
    private static DateTimeOffset Resume(long? after, DateTimeOffset now)
    {
        long start = now.ToUnixTimeSeconds();
        long at = after is null ? start + 300 : after < 1_000_000_000 ? start + after.Value : after.Value;
        return DateTimeOffset.FromUnixTimeSeconds(Math.Clamp(at, start, start + 86_400));
    }
}
