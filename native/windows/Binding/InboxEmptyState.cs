namespace Spoke;

public enum InboxEmptyAction { None, Done, Snoozed, ShowInbox, ClearFilters, TryRelated, TryShorter, OpenSent }

// A draft may still be saving when the user changes folders or accounts.
public sealed record EmptyOutbox(long Generation, string? AccountId)
{
    public View Destination => View.Sent;

    public static EmptyOutbox? Offer(bool loaded, bool hasRows, string query, SearchSession results, string? accountId) =>
        loaded && !hasRows && query == "" ? new(results.Generation, accountId) : null;
}

// The store chooses the phrase. Keep it tied to the empty search that offered it.
public sealed record ShorterSearch(string Source, string Query, long Generation, long Selection)
{
    public string Label => $"Try “{Query}”";

    public static ShorterSearch? Offer(MailPage? page, string source, SearchSession results, bool local)
    {
        if (!local || page is not { Rows.Length: 0, More: false, ShorterQuery: { Length: > 0 and <= 48 } query })
            return null;
        var terms = source.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
        if (terms.Length is < 4 or > 6) return null;
        var words = terms.Where(t => !t.Equals("is:related", StringComparison.OrdinalIgnoreCase)).ToArray();
        if (words.Length != terms.Length - 1 || words.Any(w => w.Length < 3 || !w.All(char.IsAsciiLetter)))
            return null;
        if (!Enumerable.Range(0, words.Length).Any(drop => string.Join(" ", words.Where((_, i) => i != drop)) == query))
            return null;
        return new(source, query, results.Generation, results.SelectionVersion);
    }

    public bool Current(string source, SearchSession results, bool composing) =>
        !composing && Source == source && Generation == results.Generation && Selection == results.SelectionVersion;
}

// One full-inbox status from every account in view. Inbox pages leave out snoozed mail, so an empty page
// can't stand in for these counts. Access from the window dispatcher only.
public sealed class InboxConfirmation(int accounts)
{
    private int answers;
    private bool failed, partial;

    // Without an account there is nothing to confirm.
    public bool Finished => accounts > 0 && answers == accounts;
    // The person left before every account answered. Another visit has to ask again.
    public bool Abandoned { get; private set; }
    public bool Failed => failed;
    public bool Partial => partial;
    public bool Snoozed { get; private set; }

    private void Add(InboxAchievements state)
    {
        answers++;
        partial |= !state.Complete;
        Snoozed |= state.InboxCount > 0;
    }

    private void Fail()
    {
        answers++;
        failed = true;
    }

    // Status also records an earned day, so an empty Inbox needs just one request per account for both.
    // Without a check, or once it no longer applies, only accounts that track their inbox are asked.
    public static async Task Ask(Mail store, Account[] scope, InboxConfirmation? check, Func<bool> confirming,
        Func<Account, Task<bool>> tracks, Func<Account, bool> open)
    {
        var answers = check;
        try
        {
            foreach (var account in scope)
            {
                if (answers != null && !confirming())
                {
                    answers.Abandoned = true;
                    answers = null;
                }
                try
                {
                    if (answers == null && !await tracks(account)) continue;
                    if (!open(account)) return;
                    var state = await store.Achievements(account.Id, AchievementAction.Status, DateTimeOffset.Now);
                    answers?.Add(state);
                }
                // This optional check must not interrupt reading mail or replace an Undo notice.
                catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { answers?.Fail(); }
            }
        }
        finally { if (check is { Finished: false }) check.Abandoned = true; }
    }
}

// Call only for an unfiltered, empty Inbox.
public static class InboxEmptyState
{
    private const string Cached = "No inbox conversations on this device.";

    // The page already rules out a clear inbox in every other case, so nothing more is asked.
    public static bool NeedsConfirmation(MailPage? page, bool unavailable, bool syncing) =>
        !unavailable && !syncing && page is { Rows.Length: 0, Offline: false, Incomplete: false, More: false };

    // No action means that the answer is still on its way. One already on screen can stay.
    public static (string Text, InboxEmptyAction? Action) Describe(MailPage? page, bool unavailable = false, bool syncing = false,
        InboxConfirmation? check = null)
    {
        if (unavailable || page == null) return ("Inbox status unavailable.", InboxEmptyAction.None);
        if (page.Offline) return (Cached + " Offline.", InboxEmptyAction.None);
        if (syncing) return (Cached + " Inbox is syncing.", null);
        if (!NeedsConfirmation(page, unavailable, syncing)) return (Cached + " Inbox sync is incomplete.", InboxEmptyAction.None);
        if (check is not { Finished: true }) return (Cached, null);
        // Local mail that an empty Inbox leaves out is snoozed, even if another account can't be confirmed.
        var hidden = check.Snoozed ? InboxEmptyAction.Snoozed : InboxEmptyAction.None;
        if (check.Failed) return ("Inbox status unavailable.", hidden);
        if (check.Partial) return (Cached + " Inbox sync is incomplete.", hidden);
        return check.Snoozed ? ("Only snoozed mail is left in Inbox.", hidden) : ("Inbox clear.", InboxEmptyAction.Done);
    }
}
