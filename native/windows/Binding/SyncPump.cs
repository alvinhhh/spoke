using System.Globalization;

namespace Spoke;

// Connected mailboxes send, apply changes and receive only while Sync runs. Tick covers local and sample work alone.
// The window calls Run from its timer, so progress never waits for a focus change or depends on the selected mailbox.
// Access from the window dispatcher only.
// The secret is an access token, or the app password of an IMAP or POP3 mailbox. Each goes only to the call made for it.
public sealed class SyncPump(Mail mail, Func<Account, CancellationToken, Task<string>> secret, TimeProvider? time = null)
{
    private sealed class Lane(Account account)
    {
        public DateTimeOffset Next, Retry, ReadAfter, Blocked, LastAttempt;
        public DateTimeOffset? RegularFrom, ProbeAt;
        public bool Pulling, Checked, Requested, Refreshing, InboxFirst, Incomplete, OfflineFailure, StatusKnown;
        public Account Mailbox { get; private set; } = account;
        private Account? statusOwner;
        public MailStatus? LastStatus;
        public long StatusRevision;
        public long Completed;
        public long HealthyRead;
        public int Failures;
        public string? Problem;

        public bool HasCurrentResult => statusOwner is { } owner && Matches(owner);
        public bool Matches(Account other) => Mailbox.Provider == other.Provider && Mailbox.Email == other.Email;
        public bool ProbeDue(DateTimeOffset now) => ProbeAt <= now && now < Next;
        // A clock correction can put the start of an ordinary wait in the future.
        // Only successful, unbudgeted pulls set RegularFrom.
        public bool ReadDue(DateTimeOffset now) => now >= Next || (now >= ReadAfter &&
            (ProbeDue(now) || (RegularFrom is { } start && start - now >= ClockRollback)));
        public bool CanDeliver(DateTimeOffset now) => now >= Retry || ProbeDue(now);

        public void ScheduleProbe(DateTimeOffset now)
        {
            ProbeAt ??= now + OfflineRetry;
            InboxFirst |= Mailbox.Kind == Provider.Graph;
        }

        public void Bind(Account value)
        {
            // A signature edit replaces every Account object but keeps its status.
            // A confirmed address needs a fresh sign-in check. Provider pauses still apply.
            if (!Matches(value))
            {
                statusOwner = null;
                InboxFirst = false;
                OfflineFailure = false;
                ProbeAt = null;
                ReadAfter = default;
                if (Mailbox.Provider == value.Provider && value.Kind is Provider.Gmail or Provider.Graph)
                    RequestPull(this);
            }
            Mailbox = value;
        }

        public void BeginAttempt(Account owner)
        {
            if (ReferenceEquals(statusOwner, owner)) return;
            statusOwner = owner;
            LastStatus = null;
            Problem = null;
            Completed = 0;
        }
    }

    private const int Pages = 3;
    // Let quick background imports finish in account order before starting a second mailbox.
    private static readonly TimeSpan HeadStart = TimeSpan.FromMilliseconds(250);
    private static readonly TimeSpan Soon = TimeSpan.FromSeconds(5), Longest = TimeSpan.FromMinutes(15);
    private static readonly TimeSpan SleepGap = TimeSpan.FromMinutes(1), OfflineRetry = TimeSpan.FromSeconds(10);
    private static readonly TimeSpan ClockRollback = TimeSpan.FromMinutes(1);
    // How old an attempt may be for a new alert, how near a sync makes a check pointless, and how long a check may take.
    private static readonly TimeSpan Recent = TimeSpan.FromMinutes(1), Near = TimeSpan.FromSeconds(30), CheckLimit = TimeSpan.FromMinutes(1);
    private readonly TimeProvider clock = time ?? TimeProvider.System;
    private readonly Dictionary<string, Lane> lanes = [];

    private long revision, readVersion;
    private DateTimeOffset? lastRunEnded;
    private bool windowTimer;
    private HashSet<string> awaited = [];
    private string? requestedFirst;
    private (Lane Lane, CancellationTokenSource Limit)? checking;
    private TaskCompletionSource<bool>? wake;

    public TimeSpan Interval { get; set; } = TimeSpan.FromMinutes(1);

    // A mailbox refreshed in the background may already be due when the window returns.
    // Only shorten ordinary waits. Activation is not a manual retry or a new sign-in.
    public void SetActive(bool active)
    {
        Interval = active ? TimeSpan.FromSeconds(15) : TimeSpan.FromMinutes(1);
        if (!active) return;
        foreach (var lane in lanes.Values)
            if (lane.RegularFrom is { } start && start + Interval < lane.Next)
                lane.Next = start + Interval;
    }

    public bool Running { get; private set; }
    // Run also looks for due mail without a sync. Only an exchange with a provider leaves the inbox in doubt.
    public bool Syncing => lanes.Values.Any(lane => lane.Pulling);
    public event Action<string>? Started;
    public event Action<string>? InboxCheckSaved;
    public event Action<string>? MailboxChecked;
    // Moves on after every attempt, whether or not it changed any mail.
    public long Revision => revision;
    // A pull can publish several per-mailbox statuses before the attempt ends.
    public long StatusRevision { get; private set; }
    public string? Problem(string accountId) =>
        lanes.GetValueOrDefault(accountId) is { HasCurrentResult: true } lane ? lane.Problem : null;

    private Lane? CurrentLane(Account account) =>
        lanes.TryGetValue(account.Id, out var lane) && ReferenceEquals(lane.Mailbox, account) && lane.HasCurrentResult ? lane : null;

    // A confirmation belongs to the last completed attempt in this view. While
    // a lane is active its old answer cannot establish an empty Inbox.
    public long InboxRevision(IEnumerable<Account> scope) =>
        scope.Select(account => CurrentLane(account)?.Completed ?? 0).DefaultIfEmpty().Max();

    public (MailPage Page, bool Unavailable, bool Syncing, bool Reload) InboxActivity(
        Account[] scope, MailPage page, long pageRevision)
    {
        bool unavailable = scope.Length == 0, syncing = false, incomplete = false, newer = false;
        List<string>? disconnected = null;
        foreach (var account in scope)
        {
            if (account.Sample) continue;
            var lane = CurrentLane(account);
            unavailable |= PausedUntil(account.Id) != null || lane?.Problem != null;
            if (Disconnected(account.Id, lane, page, pageRevision)) (disconnected ??= []).Add(account.Id);
            if (lane == null)
            {
                syncing |= CheckingMailbox(account);
                incomplete = true;
                continue;
            }
            newer |= lane.StatusRevision > pageRevision;
            var status = lane.StatusKnown ? lane.LastStatus : null;
            // Only progress from this attempt can distinguish a history page
            // from the initial Inbox check. Neither proves complete coverage.
            syncing |= lane.Requested || lane.Pulling && lane.Completed == 0 && status?.HistoryPending != true;
            incomplete |= lane.Completed == 0 || lane.Incomplete ||
                status is not { Incomplete: false, HistoryPending: false, HistoryStalled: false };
        }
        bool offline = scope.All(a => a.Sample) ? page.Offline : disconnected?.Count == scope.Length;
        incomplete |= disconnected != null;
        // A stale partial page still needs a list read. A newer status alone
        // cannot establish that a conversation wasn't omitted from the page.
        bool reload = newer && page.Incomplete && !incomplete && !syncing && !unavailable;
        var effective = page with
        {
            Offline = offline, OfflineAccounts = offline ? null : disconnected?.ToArray(),
            Incomplete = page.Incomplete || incomplete
        };
        return (effective, unavailable, syncing, reload);
    }

    private static bool NeedsSignIn(Account account, string? problem) =>
        account.Kind != null && problem is "unauthorized" or "denied" or "smtpLogin" or "addressChanged";

    private static (string? Issue, bool SignIn) MailboxIssue(Account account, Lane lane, long now)
    {
        if (lane.LastStatus?.AddressChange?.Fits(account, now) == true) return ("Review address in Settings", false);
        if (NeedsSignIn(account, lane.Problem))
            return (lane.Problem == "smtpLogin" ? "Sign in again to send mail" : "Sign in again", true);
        return (lane.Problem == "offline" || lane.LastStatus?.Offline == true ? "Offline" : null, false);
    }

    // A failed attempt can change the warning but is never a new Inbox check.
    public string? MailboxNote(Account account, MailPage? page = null, long pageRevision = 0)
    {
        if (account.Sample || CurrentLane(account) is not { } lane) return null;
        long now = clock.GetUtcNow().ToUnixTimeSeconds();
        var synced = lane.LastStatus?.LastSyncNote(account, now, CultureInfo.CurrentCulture);
        var issue = MailboxIssue(account, lane, now).Issue;
        if (issue == null && Disconnected(account.Id, lane, page, pageRevision)) issue = "Offline";
        issue ??= lane.LastStatus?.HistoryNote(now, CultureInfo.CurrentCulture, PausedUntil(account.Id) != null, account.Kind, menu: true);
        return issue == null ? synced : synced == null ? issue : issue + "\n" + synced;
    }

    // An earlier successful check cannot clear a new page warning. A later
    // status can retire it even when no messages changed and the list stayed put.
    private static bool Disconnected(string accountId, Lane? lane, MailPage? page, long pageRevision) =>
        page != null && (lane?.LastStatus == null || lane.StatusRevision <= pageRevision)
            ? page.IsOffline(accountId) : lane?.LastStatus?.Offline == true;

    // Appending rows must not revive a warning cleared since the previous load.
    public MailPage AppendCoverage(MailPage next, MailPage previous, long previousRevision)
    {
        if (previous.OfflineAccounts is { Length: > 0 } ids && previousRevision < StatusRevision)
        {
            var remaining = ids.Where(id => !lanes.TryGetValue(id, out var lane) || !lane.HasCurrentResult ||
                Disconnected(id, lane, previous, previousRevision)).ToArray();
            previous = previous with { OfflineAccounts = remaining };
        }
        return next.WithEarlierCoverage(previous);
    }

    // More specific errors already have their own notice and action.
    public string? DisconnectedNote(IEnumerable<Account> scope, MailPage page, long pageRevision)
    {
        var visible = scope.Where(a => !a.Sample).ToArray();
        var disconnected = visible.Where(account =>
        {
            var lane = CurrentLane(account);
            return lane?.Problem == null && PausedUntil(account.Id) == null &&
                Disconnected(account.Id, lane, page, pageRevision);
        }).ToArray();
        return disconnected.Length switch
        {
            0 => null,
            1 when visible.Length > 1 => $"{disconnected[0].Email} · Disconnected",
            1 => "Disconnected",
            _ => $"{disconnected.Length} accounts disconnected"
        };
    }

    public string? HistoryNote(IEnumerable<Account> scope, MailPage? page = null, long pageRevision = 0) =>
        HistoryProgress(scope, page, pageRevision).Caption;

    // Only the caption belongs in the live region. Counts can change on every page.
    public (string? Caption, string? Detail) HistoryProgress(
        IEnumerable<Account> scope, MailPage? page = null, long pageRevision = 0)
    {
        static string? Total(IEnumerable<long?> counts, string unit)
        {
            long sum = 0;
            foreach (var count in counts)
            {
                if (count is not long n || n < 0 || n > long.MaxValue - sum) return null;
                sum += n;
            }
            return $"{sum:N0} {unit}";
        }

        long now = clock.GetUtcNow().ToUnixTimeSeconds();
        var visible = scope.Where(a => !a.Sample).ToArray();
        Account? pending = null, paused = null;
        string? pause = null;
        int count = 0, pauses = 0;
        var active = new List<(Account Account, MailStatus Status)>();
        foreach (var account in visible)
        {
            if (CurrentLane(account) is not { Problem: null, LastStatus: { Offline: false } status } lane
                || status.RetryAfter > now || PausedUntil(account.Id) != null ||
                Disconnected(account.Id, lane, page, pageRevision)) continue;
            // InboxNotice owns Retry. Other folders in the same account can still progress.
            if (!status.HistoryPending && status.HistoryFailure(now)) continue;
            if (status.HistoryPause(now, CultureInfo.CurrentCulture) is string until)
            {
                paused = account;
                pause = visible.Length > 1 ? $"{account.Email} · {until}" : until;
                pauses++;
                if (!status.HistoryPending) continue;
            }
            // An expired folder walk says nothing about a message import.
            if (!status.HistoryPending && (!status.HistoryStalled || status.FolderListPaused)) continue;
            pending = account;
            count++;
            // A pause expiring changes the caption immediately. Counts have
            // to wait for a status that actually reports an active listing.
            if (status.HistoryPending) active.Add((account, status));
        }
        if (pauses > 1) pause = $"Folders paused in {pauses} accounts";
        if (pending == null) return (pause, null);
        var verifying = active.Where(x => x.Status.HistoryChecked != null).ToList();
        int rechecks = verifying.Count(x => x.Status.HistoryChecked >= 0);
        var title = rechecks == count ? "Mail recheck" : rechecks == 0 ? "Older mail" : "Mail history";
        bool alreadyNamed = pauses == 1 && paused == pending;
        var progress = count > 1 ? $"{title} in {count} accounts" :
            visible.Length > 1 && !alreadyNamed ? $"{pending.Email} · {title}" : title;
        var caption = pause == null ? progress : $"{pause}.\n{progress}";
        var checks = verifying.Count == 0 ? null : Total(verifying.Select(x => x.Status.HistoryChecked), "checked");
        // A mailbox still contributes its cached messages while it rechecks
        // them. Switching modes shouldn't make the combined device count fall.
        var saved = active.Count == verifying.Count ? null : Total(active.Select(x => x.Status.HistoryMessages), "on device");
        var detail = checks == null || saved == null ? checks ?? saved : $"{checks} · {saved}";
        // A combined total must describe the same work in every contributing mailbox.
        if (detail != null && (verifying.Count == 0 || verifying.Count == active.Count) &&
            active.Any(x => x.Status.HistoryTotal != (x.Status.HistoryChecked ?? x.Status.HistoryMessages)) &&
            Total(active.Select(x => x.Status.GmailTotal(x.Account.Kind)), "in Gmail") is string total)
            detail += $" · {total}";
        var covered = saved == null ? verifying : active;
        if (detail != null && covered.Count < count)
        {
            var name = covered.Count == 1 ? covered[0].Account.Email : $"{covered.Count:N0} accounts";
            detail = $"{name} · {detail}";
        }
        return (caption, detail);
    }

    // An open menu can outlive a sync, the account or the store that supplied it.
    public Func<SyncPump, Account[], Task>? MailboxSignIn(Account account, Func<Account, Task> signIn)
    {
        bool Needed() => !account.Sample && CurrentLane(account) is { } lane &&
            MailboxIssue(account, lane, clock.GetUtcNow().ToUnixTimeSeconds()).SignIn;
        if (!Needed()) return null;
        return (current, accounts) => current == this && accounts.Any(a => ReferenceEquals(a, account)) && Needed()
            ? signIn(account) : Task.CompletedTask;
    }

    public sealed record FolderIssue(Account Mailbox, InboxAction? Retry, string? Detail)
    {
        public string Email => Mailbox.Email;
    }

    public (string Text, InboxAction? Action) InboxNotice(Account[] accounts, Func<Provider, bool> configured) =>
        InboxNotice(accounts, configured, out _);

    // A single button belongs to the whole notice. Keep folder retries scoped
    // to their own menu when another warning is also visible.
    public (string Text, InboxAction? Action) InboxNotice(Account[] accounts, Func<Provider, bool> configured,
        out FolderIssue[] folders)
    {
        var lines = new List<string>();
        var failures = new List<(Account Account, string? Detail)>();
        int stalledIndex = -1;
        InboxAction? action = null;
        foreach (var account in accounts.Where(a => !a.Sample))
        {
            if (PausedUntil(account.Id) is DateTimeOffset until)
            {
                lines.Add($"{account.Email}: the provider asked Spoke to wait until {until.ToLocalTime():t}.");
                continue;
            }
            if (CurrentLane(account) is not { } lane) continue;
            if (lane.Problem is not string code)
            {
                if (lane.LastStatus is not { Offline: false } stalled ||
                    !stalled.HistoryFailure(clock.GetUtcNow().ToUnixTimeSeconds())) continue;
                string? detail = stalled.AddressChange?.Fits(account, clock.GetUtcNow().ToUnixTimeSeconds()) == true
                    ? "Review address in Settings"
                    : account.Kind is not Provider kind || !account.Standard && !configured(kind)
                        ? "Provider unavailable" : CheckingMailbox(account) ? "Checking…" : null;
                failures.Add((account, detail));
                if (failures.Count > 1) continue;
                stalledIndex = lines.Count;
                lines.Add($"{account.Email} · Some folders couldn’t update");
                if (lines.Count == 1 && detail == null)
                    action = new(this, account, false, configured);
                continue;
            }
            lines.Add($"{account.Email}: {new MailException(code).Message}");
            if (lines.Count != 1 || CheckingMailbox(account) || code == "addressChanged" ||
                account.Kind is not Provider provider || (!account.Standard && !configured(provider)) ||
                lane.LastStatus?.AddressChange?.Fits(account, clock.GetUtcNow().ToUnixTimeSeconds()) == true) continue;
            bool signIn = NeedsSignIn(account, code);
            if (code == "offline" || signIn) action = new(this, account, signIn, configured);
        }
        folders = [];
        if (failures.Count > 1 || failures.Count == 1 && lines.Count > 1)
        {
            if (failures.Count > 1) lines[stalledIndex] = $"Folder sync issues in {failures.Count} accounts";
            var scope = accounts.ToArray();
            folders = failures.Select(f => new FolderIssue(f.Account,
                f.Detail == null ? new InboxAction(this, f.Account, false, configured, scope) : null, f.Detail)).ToArray();
            action = null;
        }
        return (string.Join("\n", lines), lines.Count == 1 ? action : null);
    }

    public sealed class InboxAction(SyncPump owner, Account target, bool signIn, Func<Provider, bool> configured,
        Account[]? folderScope = null)
    {
        // A menu can stay open through recovery and a second failure of the same mailbox.
        private readonly long? attempt = folderScope == null ? null : owner.lanes[target.Id].Completed;
        private SyncPump Owner => owner;
        private Account Target => target;
        private bool SignIn => signIn;
        private readonly Account[]? scope = folderScope;
        public string Label => signIn ? "Sign in" : "Retry";
        public string Name => signIn ? $"Sign in to {target.Email}" : $"Retry sync for {target.Email}";

        public bool Matches(InboxAction? other) => other != null && other.Owner == owner &&
            ReferenceEquals(other.Target, target) && other.SignIn == signIn && other.attempt == attempt &&
            (scope == null || (other.scope != null && scope.SequenceEqual(other.scope, ReferenceEqualityComparer.Instance)));

        public Task Run(SyncPump current, Account[] accounts, Func<Task> sync, Func<Account, Task> reconnect)
        {
            if (current != owner) return Task.CompletedTask;
            var notice = current.InboxNotice(accounts, configured, out var folders);
            if (scope == null ? !Matches(notice.Action) : !folders.Any(f => Matches(f.Retry)))
                return Task.CompletedTask;
            if (signIn) return reconnect(target);
            return owner.RequestMailbox(target) ? sync() : Task.CompletedTask;
        }
    }

    // Keep the original mailbox and pump with an open Settings row. A different
    // store or a replacement account can reuse the same ID.
    public sealed class MailboxConnection(SyncPump owner, Account account, MailStatus initial, bool reviewingAddress)
    {
        private readonly long opened = owner.Revision;

        public bool IsCurrent(SyncPump current, Account[] accounts) =>
            current == owner && accounts.Any(a => ReferenceEquals(a, account));

        public (string Note, bool NeedsSignIn, MailStatus State)? Read(SyncPump current, Account[] accounts)
        {
            if (!IsCurrent(current, accounts)) return null;
            var lane = owner.CurrentLane(account);
            // Ignore a sync that predates the status read when this row opened.
            var state = lane != null && lane.Completed > opened ? lane.LastStatus ?? initial : initial;
            if (reviewingAddress) return ("New address to review", false, state);
            if (lane?.Problem is string problem)
                return (new MailException(problem).Message, NeedsSignIn(account, problem), state);
            return (state.Offline ? "Offline" : "Connected", false, state);
        }
    }

    public DateTimeOffset? PausedUntil(string accountId) =>
        lanes.TryGetValue(accountId, out var lane) && lane.Blocked > clock.GetUtcNow() ? lane.Blocked : null;

    // MailboxChecked also fires for failures and reply checks. Only a later
    // folder read can release an automatic download, even if it changed no rows.
    internal Func<Account, bool> AfterHealthyRead(Account owner)
    {
        long before = readVersion;
        return account => ReferenceEquals(account, owner) && CurrentLane(account) is { } lane &&
            lane.HealthyRead > before && PausedUntil(account.Id) == null;
    }

    // The mailboxes whose new follow-up alert waits for a recent attempt. Each call replaces the one before.
    // The next Run may look for replies there, at most once between two syncs.
    public void AwaitReplies(IEnumerable<string> accountIds) => awaited = [.. accountIds];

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
        if (!lanes.TryGetValue(accountId, out var lane) || !lane.HasCurrentResult || lane.Pulling ||
            lane.Completed == 0 || lane.Completed > before) return false;
        var now = clock.GetUtcNow();
        return now < lane.Blocked || (!lane.ReadDue(now) &&
            (lane.Failures > 0 || now - lane.LastAttempt < Recent));
    }

    // A returning network or a reconnect keeps the ordinary folder rotation.
    public void Request() => Request(null);

    public void Request(string? firstAccountId)
    {
        foreach (var lane in lanes.Values) RequestPull(lane);
        Wake(firstAccountId);
    }

    // Launch and F5 can precede the first turn of any mailbox.
    public void RequestRefresh(Account[] accounts, string? firstAccountId = null)
    {
        // The desktop requests a launch refresh before starting its timer.
        // Standalone callers may run only when a mailbox is due.
        if (!Running && lastRunEnded == null) windowTimer = true;
        foreach (var account in accounts.Where(a => !a.Sample).DistinctBy(a => a.Id))
        {
            if (!lanes.TryGetValue(account.Id, out var lane)) lanes[account.Id] = lane = new(account);
            lane.Bind(account);
            RequestPull(lane, inboxFirst: true);
        }
        Wake(firstAccountId);
    }

    private void Wake(string? firstAccountId)
    {
        requestedFirst = firstAccountId;
        // Whoever asked for mail does not wait for an alert.
        checking?.Limit.Cancel();
        wake?.TrySetResult(false);
    }

    // F5 requests all mailboxes. An account action leaves other deadlines and reply checks alone.
    public bool CheckingMailbox(Account account)
    {
        // Saving a signature reloads the account objects. Progress still belongs to
        // the same address, but never to a different mailbox that reused this ID.
        if (account.Sample || PausedUntil(account.Id) != null ||
            !lanes.TryGetValue(account.Id, out var lane) || !lane.Matches(account)) return false;
        // A receive-only follow-up can be interrupted by a full refresh.
        return lane.Requested || (lane.Pulling && lane.Completed == 0 && checking?.Lane != lane);
    }

    // Keep the caption through list reloads and account switches. Routine polls stay quiet.
    public bool RefreshingMailbox(Account account) => CheckingMailbox(account) &&
        (lanes[account.Id].Requested || lanes[account.Id].Refreshing);

    public string? RefreshCaption(IEnumerable<Account> scope)
    {
        Account? waiting = null;
        int count = 0;
        foreach (var account in scope)
        {
            if (!RefreshingMailbox(account)) continue;
            waiting = account;
            count++;
        }
        return count switch
        {
            0 => null,
            1 => $"Updating {waiting!.Email}…",
            _ => $"Updating {count} inboxes…"
        };
    }

    public bool RequestMailbox(Account account)
    {
        if (account.Sample || PausedUntil(account.Id) != null) return false;
        if (!lanes.TryGetValue(account.Id, out var lane)) lanes[account.Id] = lane = new(account);
        if (lane.Pulling && checking?.Lane != lane) return false;
        lane.Bind(account);
        requestedFirst = account.Id;
        RequestPull(lane, inboxFirst: true);
        if (checking is { } check && check.Lane == lane) check.Limit.Cancel();
        wake?.TrySetResult(false);
        return true;
    }

    private static void RequestPull(Lane lane, bool inboxFirst = false)
    {
        lane.Requested = true;
        lane.InboxFirst |= inboxFirst && lane.Mailbox.Kind == Provider.Graph;
        lane.ProbeAt = null;
        lane.RegularFrom = null;
        (lane.Next, lane.Retry, lane.Failures) = (default, default, 0);
    }

    public async Task Run(Account[] accounts, Func<Task> changed, CancellationToken ct)
    {
        if (Running) return;
        Running = true;
        try
        {
            var connected = accounts.Where(a => !a.Sample).DistinctBy(a => a.Id).ToArray();
            // The window ticks every five seconds even during backoff. Count only
            // idle time between runs, never time spent waiting for a slow pull.
            var started = clock.GetUtcNow();
            var afterWake = windowTimer && (lastRunEnded == null || started - lastRunEnded.Value >= SleepGap)
                ? connected.Where(a => lastRunEnded != null || (lanes.TryGetValue(a.Id, out var lane) && lane.Matches(a)))
                    .ToDictionary(a => a.Id) : null;
            // A login can change while the provider is paused. Keep its deadline,
            // but stop displaying the old result before considering any work.
            foreach (var account in connected)
            {
                if (!lanes.TryGetValue(account.Id, out var existing)) continue;
                existing.Bind(account);
                // A mailbox in a long offline backoff may have no work on the
                // wake tick. Leave one opportunity for Wi-Fi to come back.
                if (afterWake != null && existing.HasCurrentResult && existing.OfflineFailure &&
                    started >= existing.Blocked && started < existing.Next)
                    existing.ScheduleProbe(started);
            }
            using var run = CancellationTokenSource.CreateLinkedTokenSource(ct);
            ct = run.Token;
            using var updates = new SemaphoreSlim(1, 1);
            async Task Changed()
            {
                await updates.WaitAsync(ct);
                try { await changed(); }
                finally { updates.Release(); }
            }

            // Both workers stay on the dispatcher. Keep the schedule and priority
            // queue together across awaits, but never lock them during a pull.
            using var selection = new SemaphoreSlim(1, 1);
            HashSet<string> assigned = [];
            // One worker checks follow-ups. Keep the other free for new mail or a due send
            // even when several alerts are waiting for replies.
            bool checkingReplies = false;
            HashSet<string> deferredChecks = [];
            // StandardPage holds accountChanges from password lookup through the
            // native call. Leave the second slot free for an independent mailbox.
            bool standardBusy = false;
            bool Unassigned(Account account) => !assigned.Contains(account.Id) &&
                (!lanes.TryGetValue(account.Id, out var lane) || lane.Matches(account));
            bool Available(Account account) => Unassigned(account) && !(standardBusy && account.Standard);
            // Share the schedule across mailboxes. Refresh it after a slow page
            // in case someone queued a message while the request was in flight.
            Dictionary<string, long>? schedule = null;
            var read = clock.GetUtcNow();
            async Task<bool> MailDue(string id, DateTimeOffset at)
            {
                if (schedule == null || at - read >= Soon)
                {
                    read = at;
                    try { schedule = await mail.DeliverySchedule(); }
                    // A failed early wake must not skip another mailbox's regular sync.
                    catch (MailException) { schedule = []; }
                    ct.ThrowIfCancellationRequested();
                }
                return schedule.TryGetValue(id, out var due) && due <= at.ToUnixTimeSeconds();
            }

            // Give each mailbox one priority turn so simultaneous imports can't
            // keep interrupting one another.
            HashSet<string> advanced = [];
            List<Account> priority = [];
            async Task<bool> Waiting(Account current)
            {
                // A standard pull can hand its slot to another password account.
                // An unrelated pull cannot free that slot by ending early.
                bool CanTakeTurn(Account other) => Unassigned(other) &&
                    (current.Standard || !standardBusy || !other.Standard);
                await selection.WaitAsync(ct);
                try
                {
                    if (priority.Any(CanTakeTurn)) return true;
                    var now = clock.GetUtcNow();
                    foreach (var other in connected)
                    {
                        if (!CanTakeTurn(other) || advanced.Contains(other.Id)) continue;
                        // A provider pause and the wait after a failure hold here as on the mailbox's own turn.
                        if (lanes.TryGetValue(other.Id, out var theirs) &&
                            (now < theirs.Blocked || (!theirs.ReadDue(now) && !theirs.CanDeliver(now)))) continue;
                        if (await MailDue(other.Id, now) && advanced.Add(other.Id)) priority.Add(other);
                    }
                    return priority.Any(CanTakeTurn);
                }
                finally { selection.Release(); }
            }

            foreach (var id in lanes.Keys.Except(accounts.Select(a => a.Id)).ToArray()) lanes.Remove(id);
            HashSet<string> pending = [.. connected.Select(a => a.Id)];
            bool Ready(Account account) => Available(account) &&
                (pending.Contains(account.Id) || (assigned.Count > 0 &&
                    lanes.TryGetValue(account.Id, out var lane) && lane.Requested && lane.Blocked <= clock.GetUtcNow()));

            // F5 can arrive during a run. Give the selected mailbox one turn
            // at the next free slot without changing the order on later ticks.
            Account? Selected() => requestedFirst is { } id
                ? connected.FirstOrDefault(account => account.Id == id && Ready(account)) : null;

            async Task<(Account, Lane, bool CheckOnly)?> Next()
            {
                bool tick = false;
                while (true)
                {
                    await selection.WaitAsync(ct);
                    try
                    {
                        // The window skips timer ticks during Run. Revisit idle
                        // mailboxes only while a different turn is still in flight.
                        if (tick && assigned.Count > 0)
                        {
                            foreach (var other in connected.Where(Available))
                            {
                                advanced.Remove(other.Id);
                                pending.Add(other.Id);
                            }
                        }
                        while ((priority.FirstOrDefault(Available) ?? Selected() ?? connected.FirstOrDefault(Ready)) is { } account)
                        {
                            ct.ThrowIfCancellationRequested();
                            if (account.Id == requestedFirst) requestedFirst = null;
                            priority.Remove(account);
                            pending.Remove(account.Id);
                            if (!lanes.TryGetValue(account.Id, out var lane)) lanes[account.Id] = lane = new(account);
                            var now = clock.GetUtcNow();
                            if (now < lane.Blocked) continue;
                            // A worker can reach a probe after the delivery wait expires.
                            // Charge a genuinely due send its normal backoff if it fails.
                            bool readDue = lane.ReadDue(now);
                            bool delivery = now < lane.Next && (now >= lane.Retry || (!readDue && lane.ProbeDue(now))) &&
                                await MailDue(account.Id, now);
                            var checkOnly = !readDue && !delivery && !lane.Requested;
                            if (!lane.Matches(account) || (checkOnly && !awaited.Contains(account.Id))) continue;
                            if (delivery && now >= lane.Retry) lane.ProbeAt = null;
                            if (checkOnly && checkingReplies)
                            {
                                deferredChecks.Add(account.Id);
                                continue;
                            }
                            deferredChecks.Remove(account.Id);
                            if (checkOnly) checkingReplies = true;
                            assigned.Add(account.Id);
                            if (account.Standard) standardBusy = true;
                            return (lane.Mailbox, lane, checkOnly);
                        }
                        if (assigned.Count == 0) return null;
                    }
                    finally { selection.Release(); }

                    // Only the idle worker waits. Completion or Request wakes it
                    // immediately without extending the run to the next tick.
                    var signal = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
                    wake = signal;
                    try
                    {
                        using var timer = clock.CreateTimer(_ => signal.TrySetResult(true), null, Soon, Timeout.InfiniteTimeSpan);
                        tick = await signal.Task.WaitAsync(ct);
                    }
                    finally { wake = null; }
                }
            }

            async Task Drain()
            {
                try
                {
                    while (await Next() is { } turn)
                    {
                        var (account, lane, checkOnly) = turn;
                        try
                        {
                            ct.ThrowIfCancellationRequested();
                            if (checkOnly)
                            {
                                try
                                {
                                    if (!lane.Requested && !await CheckReplies(account, lane, Changed, ct)) continue;
                                }
                                finally
                                {
                                    checkingReplies = false;
                                    pending.UnionWith(deferredChecks);
                                    deferredChecks.Clear();
                                    wake?.TrySetResult(false);
                                }
                            }
                            // A request may have interrupted a reply check from an older snapshot.
                            if (!lane.Matches(account)) continue;
                            account = lane.Mailbox;
                            lane.BeginAttempt(account);
                            lane.Checked = false;
                            // A refresh during this pull belongs to the next turn.
                            bool inboxFirst = lane.InboxFirst;
                            lane.InboxFirst = false;
                            lane.Refreshing = lane.Requested;
                            lane.Requested = false;
                            lane.Pulling = true;
                            lane.Completed = 0;
                            lane.HealthyRead = 0;
                            lane.StatusKnown = false;
                            Started?.Invoke(account.Id);
                            bool firstPull = afterWake != null && afterWake.Remove(account.Id, out var original) && lane.Matches(original);
                            await Pull(account, lane, Changed, () => Waiting(account), inboxFirst, firstPull, ct);
                            lane.LastAttempt = clock.GetUtcNow();
                            lane.Completed = ++revision;
                            if (lane.HasCurrentResult && !ct.IsCancellationRequested) MailboxChecked?.Invoke(account.Id);
                        }
                        finally
                        {
                            lane.Pulling = lane.Refreshing = false;
                            assigned.Remove(account.Id);
                            if (account.Standard) standardBusy = false;
                            wake?.TrySetResult(false);
                        }
                    }
                }
                catch
                {
                    run.Cancel();
                    throw;
                }
            }

            // A selected refresh should not make the other accounts wait for its sign-in.
            bool startBoth = requestedFirst != null;
            var first = Drain();
            if (connected.Length > 1 && !first.IsCompleted &&
                (startBoth || await Task.WhenAny(first, Task.Delay(HeadStart, ct)) != first) && !ct.IsCancellationRequested)
                await Task.WhenAll(first, Drain());
            else await first;
        }
        finally
        {
            lastRunEnded = clock.GetUtcNow();
            requestedFirst = null;
            Running = false;
        }
    }

    // Receives only, on account of a waiting alert. The next sync keeps its time and its backoff, because this neither
    // sends nor applies anything. It also keeps its reported problem, unless the engine recorded a refused app password.
    // Returns whether Request interrupted it, so that a sync follows at once.
    private async Task<bool> CheckReplies(Account account, Lane lane, Func<Task> changed, CancellationToken ct)
    {
        var now = clock.GetUtcNow();
        // After a failed sync the alert relies on cached mail already.
        if (!awaited.Contains(account.Id) || lane.Checked || lane.Completed == 0 || lane.Failures > 0 ||
            now - lane.LastAttempt < Recent || lane.Next - now < Near) return false;
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(ct);
        bool started = false;
        checking = (lane, limit);
        try
        {
            // The follow-up may have been answered, dismissed or turned off since.
            var pending = await AlertDue(account.Id);
            if (pending == null) return false;
            lane.BeginAttempt(account);
            // Another request may have been told to wait. Nothing asks for a token until then.
            await Pause(account.Id, lane, false, now);
            if (lane.Blocked > now) return false;
            ct.ThrowIfCancellationRequested();
            int arrived = 0;
            bool limited = false, asked = false;
            if (!limit.IsCancellationRequested)
            {
                bool known = lane.StatusKnown;
                (lane.Checked, lane.Pulling, lane.Completed) = (true, true, 0);
                limit.CancelAfter(CheckLimit);
                try
                {
                    started = true;
                    lane.StatusKnown = false;
                    Started?.Invoke(account.Id);
                    var access = await secret(account, limit.Token);
                    limit.Token.ThrowIfCancellationRequested();
                    // Token refresh can outlive the reminder or the mailbox it belongs to.
                    // A different group must wait for a check of its own.
                    if (await AlertDue(account.Id) != pending)
                    {
                        lane.Checked = false;
                        lane.StatusKnown = known;
                        lane.Completed = ++revision;
                        return lane.Next == default && lane.Blocked <= clock.GetUtcNow();
                    }
                    asked = true;
                    arrived = (await mail.CheckReplies(account, access, limit.Token)).Changed;
                }
                // A failure or the time limit counts as an attempt. An ended pump does not.
                catch (Exception e) when (e is not ObjectDisposedException && !(e is OperationCanceledException && ct.IsCancellationRequested))
                {
                    // The reader may still be waiting for the window to become visible.
                    lane.HealthyRead = 0;
                    limited = e is MailException { Code: "rateLimited" };
                    // The engine holds an IMAP or POP3 mailbox after one refused app password, so this lasts until a new sign-in.
                    // Failing to read the password proves nothing, and a reconnect meanwhile has the next sync report for itself.
                    if (asked && account.Standard && !lane.Requested && e is MailException { Code: "unauthorized" })
                        lane.Problem = "unauthorized";
                }
                finally { lane.Pulling = false; }
                now = clock.GetUtcNow();
                lane.LastAttempt = now;
                lane.Completed = ++revision;
                await Pause(account.Id, lane, limited, now);
            }
            if (arrived > 0) await changed();
            // Only an explicit Request clears Next. Crossing an ordinary refresh boundary
            // during an unsuccessful check never turns that check into a send.
            return lane.Next == default && lane.Blocked <= clock.GetUtcNow();
        }
        finally
        {
            checking = null;
            if (started && lane.HasCurrentResult && !ct.IsCancellationRequested) MailboxChecked?.Invoke(account.Id);
        }
    }

    private async Task<ReminderAlert?> AlertDue(string accountId)
    {
        try { return (await mail.ReminderAlerts()).SingleOrDefault(a => a.AccountId == accountId && a.Notify); }
        catch (MailException) { return null; }
    }

    private async Task<SyncPage> StandardPage(Account account, Func<Task<string>> readPassword, CancellationToken ct)
    {
        // Take the locks in sign-in order: account changes, then the refresh lane.
        // A reconnect can replace the password between pages, but not between reading and using it.
        await mail.accountChanges.WaitAsync(ct);
        try
        {
            var password = await readPassword();
            ct.ThrowIfCancellationRequested();
            return await mail.SyncStandard(account.Id, password, ct: ct);
        }
        finally { mail.accountChanges.Release(); }
    }

    // A pull that yields to another delivery resumes on the next tick.
    private async Task Pull(Account account, Lane lane, Func<Task> changed, Func<Task<bool>> waiting,
        bool inboxFirst, bool afterWake, CancellationToken ct)
    {
        string? problem = null;
        string? outgoing = null;
        long? resumeAt = null;
        bool more = true, partial = false;
        long read = 0;
        bool probe = lane.ProbeDue(clock.GetUtcNow());
        lane.ProbeAt = null;
        bool readingCredential = false, offline = false;
        async Task<string> Credential()
        {
            readingCredential = true;
            var value = await secret(account, ct);
            readingCredential = false;
            return value;
        }
        string? token = null;
        for (int page = 0; more && problem == null && page < Pages; page++)
        {
            // A schedule lookup failure must not count as a failure of this mailbox.
            if (page > 0 && await waiting()) break;
            // Publish the first Inbox check and any further history progress
            // before waiting for another page. A recheck need not change rows.
            if (page > 0 && (page == 1 || lane.Incomplete || lane.LastStatus?.HistoryPending == true))
            {
                var status = await ReadStatus(account.Id, lane);
                outgoing ??= status?.OutgoingError;
                lane.Problem = outgoing;
                if (status?.RetryAfter is long after) lane.Blocked = Resume(after, clock.GetUtcNow());
                if (status != null && lane.HasCurrentResult && !ct.IsCancellationRequested)
                    InboxCheckSaved?.Invoke(account.Id);
                if (lane.Blocked > clock.GetUtcNow()) break;
            }
            try
            {
                // A receipt can fail while this check is awaiting its credential.
                read = ++readVersion;
                var result = account.Standard
                    ? await StandardPage(account, Credential, ct)
                    : await mail.Sync(account.Id, token ??= await Credential(), ct, inboxFirst: inboxFirst);
                inboxFirst = false;
                more = result.More;
                partial |= result.Partial;
                // A successful page supersedes an earlier offline attempt now,
                // even if the next history page takes minutes to arrive.
                outgoing = result.OutgoingError ?? outgoing;
                lane.Problem = outgoing;
                resumeAt = result.ResumeAt;
                // The list also shows coverage, which can change without new rows.
                bool coverageChanged = lane.Incomplete != result.Incomplete;
                lane.Incomplete = result.Incomplete;
                if (result.Changed > 0 || coverageChanged) await changed();
            }
            // An individual token or engine operation can be canceled independently of the window.
            catch (Exception e) when (e is not ObjectDisposedException && !(e is OperationCanceledException && ct.IsCancellationRequested))
            {
                problem = (e as MailException)?.Code ?? "unavailable";
                // The first pull can lose the network before the token or Inbox arrives.
                // Preserve the requested page for the existing retry, without waking it early.
                offline = problem == "offline" || (readingCredential && problem == "unavailable");
                if (inboxFirst && lane.Matches(account) && offline) lane.InboxFirst = true;
            }
        }
        var now = clock.GetUtcNow();
        lane.Problem = problem ?? outgoing;
        lane.OfflineFailure = offline;
        // A reconnect during this pull already requested the next tick. Don't replace
        // it with the old connection's backoff. Provider pauses apply in either case.
        // A failed probe spends only the extra opportunity. The original read
        // and delivery deadlines and the failure count stay in effect.
        bool failedProbe = probe && offline;
        if (!lane.Requested && !failedProbe)
        {
            lane.Failures = problem == null ? 0 : Math.Min(lane.Failures + 1, 6);
            var wait = TimeSpan.FromSeconds(15 << lane.Failures);
            // A local read budget only schedules the next pull. Requests and due mail can still run.
            lane.RegularFrom = problem == null && resumeAt == null ? now : null;
            if (resumeAt is long at) lane.ReadAfter = Deadline(at, now.ToUnixTimeSeconds());
            else if (problem == null) lane.ReadAfter = default;
            lane.Next = problem != null ? now + Shorter(wait, Longest)
                : resumeAt != null ? lane.ReadAfter
                : now + (more ? Soon : Interval);
            lane.Retry = now + (problem != null ? Shorter(wait, TimeSpan.FromMinutes(1)) : Soon);
            if (lane.Next < lane.ReadAfter) lane.Next = lane.ReadAfter;
        }
        await Pause(account.Id, lane, problem == "rateLimited", now);
        if (lane.StatusKnown) lane.Problem ??= lane.LastStatus?.OutgoingError;
        // The current page can succeed while the rest of the import is incomplete.
        // A budget delay returns a deadline without reading any messages.
        if (ReferenceEquals(account, lane.Mailbox))
            lane.HealthyRead = problem == null && !partial && resumeAt == null && lane.StatusKnown &&
                lane.LastStatus is { Offline: false } && lane.Blocked <= now && !ct.IsCancellationRequested ? read : 0;
        // Selection checks Blocked separately, even if the probe's provider
        // pause ends before the original retry.
        if (failedProbe) return;
        // A short provider pause can end before the ordinary failure backoff.
        if (lane.Blocked > now)
        {
            lane.RegularFrom = null;
            lane.Next = lane.ReadAfter > lane.Blocked ? lane.ReadAfter : lane.Blocked;
            lane.Retry = lane.Blocked;
        }
        else if (afterWake && offline && !lane.Requested && lane.Matches(account))
        {
            // Wi-Fi can return without a notification.
            lane.ScheduleProbe(now);
        }
    }

    private async Task<MailStatus?> ReadStatus(string accountId, Lane lane)
    {
        try
        {
            var status = await mail.Status(accountId);
            lane.StatusKnown = true;
            lane.LastStatus = status;
            lane.StatusRevision = ++StatusRevision;
            return status;
        }
        catch (MailException)
        {
            lane.StatusKnown = false;
            // Keep the last Inbox check and genuine warnings. Neither a stale
            // count nor a past listing deadline proves work is still pending.
            if (lane.LastStatus is { } previous && (previous.HistoryPending || previous.HistoryRetryAfter != null))
                lane.LastStatus = previous with
                {
                    HistoryPending = false, HistoryChecked = null, HistoryMessages = null, HistoryTotal = null, HistoryResumeAt = null,
                    HistoryStalled = previous.HistoryFailure(clock.GetUtcNow().ToUnixTimeSeconds()), HistoryRetryAfter = null
                };
            return null;
        }
    }

    private async Task Pause(string accountId, Lane lane, bool limited, DateTimeOffset now)
    {
        long? after = (await ReadStatus(accountId, lane))?.RetryAfter;
        if (after != null || limited) lane.Blocked = Resume(after, now);
    }

    private static TimeSpan Shorter(TimeSpan a, TimeSpan b) => a < b ? a : b;

    // Times are Unix seconds. A value too small to be a date is a delay. Never wait more than a day on a bad header.
    private static DateTimeOffset Resume(long? after, DateTimeOffset now)
    {
        long start = now.ToUnixTimeSeconds();
        long at = after is null ? start + 300 : after < 1_000_000_000 ? start + after.Value : after.Value;
        return Deadline(at, start);
    }

    private static DateTimeOffset Deadline(long at, long start) =>
        DateTimeOffset.FromUnixTimeSeconds(Math.Clamp(at, start, start + 86_400));
}
