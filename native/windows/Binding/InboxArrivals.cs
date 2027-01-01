namespace Spoke;

public sealed class InboxArrivals
{
    public readonly record struct Arrival(ThreadKey Key, long At, int Index);
    // The newest second in a mailbox and the highest arrival marker seen in that second.
    public readonly record struct HighPoint(long At, long Marker)
    {
        internal static HighPoint Of(Row row) => new(row.At, Math.Max(row.InboxArrival ?? 0, 0));
        // Several refreshes can deliver mail in one second. Only a later marker tells them apart.
        internal bool IsAfter(HighPoint seen) => At > seen.At || (At == seen.At && Marker > seen.Marker);
    }
    internal readonly record struct Candidate(ThreadKey Key, HighPoint Point, int Index);
    public sealed record Position(string? AccountId, IReadOnlyDictionary<string, HighPoint> Newest,
        long Oldest, IReadOnlyList<Arrival> Waiting)
    {
        internal IReadOnlyList<Candidate> Candidates { get; init; } = [];
    }

    private Position? position;
    public Position? Capture() => position;
    public bool Pending => position?.Waiting.Count > 0;
    public bool TrackingPosition => Pending || position?.Candidates.Count > 0;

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
        Dictionary<string, HighPoint> newest = previous == null ? [] : new(previous.Newest);
        var earlier = previous?.Waiting.Count > 0
            ? previous.Waiting.ToDictionary(item => item.Key, item => item.At) : null;
        var unvisited = previous?.Candidates.Count > 0
            ? previous.Candidates.ToDictionary(item => item.Key, item => item.Point) : null;
        var candidates = new List<Candidate>();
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
            var point = HighPoint.Of(row);
            // Several Gmail search hits can have the same timestamp and order.
            // Track each unseen row until we pass it or Gmail confirms delivery.
            long candidate = row.InboxCandidate ?? 0;
            long awaiting = 0;
            if (above && !anchor && previous != null)
            {
                if (unvisited != null && unvisited.TryGetValue(row.Key, out var hit) && hit.At == row.At)
                    awaiting = hit.Marker;
                if (candidate > 0 && (candidate == awaiting ||
                    (previous.Newest.TryGetValue(row.AccountId, out var prior) && prior.At == row.At && candidate > prior.Marker)))
                    candidates.Add(new(row.Key, new(row.At, candidate), current));
            }
            var marker = Math.Max(point.Marker, Math.Max(row.InboxThrough ?? 0, candidate));
            var through = new HighPoint(row.At, marker);
            if (!newest.TryGetValue(row.AccountId, out var latest) || through.IsAfter(latest))
                newest[row.AccountId] = through;
            if (!above || previous == null) continue;
            // A formerly absent mailbox can deliver above the old page end,
            // while history appended below it should never count as new.
            bool arrived = previous.Newest.TryGetValue(row.AccountId, out var since)
                ? point.IsAfter(since) : row.At > previous.Oldest;
            if (arrived || (awaiting > 0 && point.Marker == awaiting) ||
                (earlier != null && earlier.TryGetValue(row.Key, out var at) && row.At >= at))
                waiting.Add(new(row.Key, row.At, current));
            else if (anchor) above = false;
        }
        position = index == 0 ? null : new(accountId, newest, oldest, waiting) { Candidates = candidates };
    }

    public void Reached(int index)
    {
        if (position is not { } page) return;
        if (page.Candidates.Count > 0 && page.Candidates[^1].Index >= index)
            page = page with { Candidates = page.Candidates.TakeWhile(item => item.Index < index).ToArray() };
        if (page.Waiting.Count > 0 && page.Waiting[^1].Index >= index)
            page = page with { Waiting = page.Waiting.TakeWhile(item => item.Index < index).ToArray() };
        position = page;
    }

    public void Acknowledge() => Reached(0);

    public void Reset() => position = null;
}
