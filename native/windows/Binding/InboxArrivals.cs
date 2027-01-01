namespace Spoke;

public sealed class InboxArrivals
{
    private string? accountId;
    private long? newest;
    private long? pendingAfter;

    public bool Pending => pendingAfter != null;

    public readonly record struct Position(string? AccountId, long Newest, long? PendingAfter);
    public Position? Capture() => newest is long at ? new(accountId, at, pendingAfter) : null;

    public void Update(string? accountId, long? newestAt, bool atTop, Position? returning = null)
    {
        if (returning is Position saved && saved.AccountId == accountId)
        {
            this.accountId = accountId;
            newest = saved.Newest;
            pendingAfter = saved.PendingAfter;
        }
        if (this.accountId != accountId || newest is not long previous || newestAt is not long current)
        {
            this.accountId = accountId;
            newest = newestAt;
            Acknowledge();
            return;
        }

        // Keep the highest timestamp across removals so Undo isn't an arrival.
        newest = Math.Max(previous, current);
        if (atTop) Acknowledge();
        else if (current > previous) pendingAfter ??= previous;
        else if (current <= pendingAfter) Acknowledge();
    }

    public void Acknowledge() => pendingAfter = null;

    public void Reset()
    {
        accountId = null;
        newest = null;
        Acknowledge();
    }
}
