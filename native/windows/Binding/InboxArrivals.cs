namespace Spoke;

public sealed class InboxArrivals
{
    public readonly record struct Arrival(ThreadKey Key, long At, int Index);
    public sealed record Position(string? AccountId, IReadOnlyDictionary<string, long> Newest,
        long Oldest, IReadOnlyList<Arrival> Waiting);

    private Position? position;
    public Position? Capture() => position;
    public bool Pending => position?.Waiting.Count > 0;

    // Jump to the newest arrival that fits on the same screen as the
    // closest one. A second press can then reach mail farther up.
    public Arrival? Target(int visibleRows)
    {
        if (position?.Waiting is not { Count: > 0 } waiting) return null;
        int nearest = waiting[^1].Index;
        if (nearest - waiting[0].Index < visibleRows) return waiting[0];
        // Until the last jump, the button still covers part of the bottom row.
        int first = waiting.Count - 1;
        while (first > 1 && nearest - waiting[first - 1].Index < visibleRows - 1) first--;
        return waiting[first];
    }

    public void Update(string? accountId, IEnumerable<Row> rows, bool atTop,
        Position? returning = null, ThreadKey? firstVisible = null)
    {
        var previous = returning != null && returning.AccountId == accountId ? returning : position;
        if (previous?.AccountId != accountId) previous = null;
        // Each captured position owns its collections, including while Search is open.
        Dictionary<string, long> newest = previous == null ? [] : new(previous.Newest);
        var earlier = previous?.Waiting.Count > 0
            ? previous.Waiting.ToDictionary(item => item.Key, item => item.At) : null;
        var waiting = new List<Arrival>();
        int index = 0;
        long oldest = 0;
        bool above = !atTop;
        foreach (var row in rows)
        {
            oldest = row.At;
            int current = index++;
            bool anchor = firstVisible != null && firstVisible.AccountId == row.AccountId &&
                firstVisible.ThreadId == row.ThreadId;
            if (row.Folder != "inbox")
            {
                if (anchor) above = false;
                continue;
            }
            // Never lower the high point on removal. Undo must stay quiet.
            if (!newest.TryGetValue(row.AccountId, out var latest) || row.At > latest)
                newest[row.AccountId] = row.At;
            if (!above || previous == null) continue;
            // A formerly absent mailbox can deliver above the old page end,
            // while history appended below it should never count as new.
            long since = previous.Newest.GetValueOrDefault(row.AccountId, previous.Oldest);
            bool arrived = row.At > since;
            if (arrived || (earlier != null && earlier.TryGetValue(row.Key, out var at) && row.At >= at))
                waiting.Add(new(row.Key, row.At, current));
            else if (anchor) above = false;
        }
        position = index == 0 ? null : new(accountId, newest, oldest, waiting);
    }

    public void Reached(int index)
    {
        if (position is not { Waiting.Count: > 0 } page || page.Waiting[^1].Index < index) return;
        position = page with { Waiting = page.Waiting.TakeWhile(item => item.Index < index).ToArray() };
    }

    public void Acknowledge()
    {
        if (Pending) position = position! with { Waiting = [] };
    }

    public void Reset() => position = null;
}
