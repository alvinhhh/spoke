namespace Spoke;

public sealed class InboxArrivals
{
    private string? accountId;
    private long? newest;
    private long? pendingAfter;

    public bool Pending => pendingAfter != null;

    public void Update(string? accountId, long? newestAt, bool atTop)
    {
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
