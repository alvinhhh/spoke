namespace Spoke;

// Keep just the missing row and the order of its neighbours. A refresh may have
// updated their contents or filled the vacancy with one more row at the end.
public sealed class ArchivedRow<T> where T : class
{
    private readonly ConversationChange archive;
    private readonly Func<T, ThreadKey?> key;
    private readonly ThreadKey?[] order;
    private readonly bool more;
    public T Row { get; }
    private readonly int index;

    private ArchivedRow(ConversationChange archive, Func<T, ThreadKey?> key, ThreadKey?[] order, T row, int index, bool more) =>
        (this.archive, this.key, this.order, Row, this.index, this.more) = (archive, key, order, row, index, more);

    public static ArchivedRow<T>? Capture(ConversationChange change, T[] rows, Func<T, ThreadKey?> key, bool more)
    {
        if (change.Joined || change.Keys is not [var target]) return null;
        var order = rows.Select(key).ToArray();
        int index = Array.IndexOf(order, target);
        if (index < 0 || order.Contains(null)) return null;
        return new(change, key, order, rows[index], index, more);
    }

    public T[]? Preview(ConversationUndo undo, Mail store, T[] current)
    {
        if (undo.Joined || undo.Change != archive || store != archive.Store || archive.Receipt == null ||
            current.Length != order.Length - 1 && !(more && current.Length == order.Length)) return null;
        var result = new T[order.Length];
        for (int i = 0; i < current.Length; i++)
        {
            var id = key(current[i]);
            if (id == null || id == order[index]) return null;
            int at = i < index ? i : i + 1;
            if (at == order.Length) break;
            if (id != order[at]) return null;
            result[at] = current[i];
        }
        result[index] = Row;
        return result;
    }

    // Ctrl+click can leave the preview selected alongside a newer choice.
    public bool OwnsSelection(T? selected, int count) => count == 1 && ReferenceEquals(selected, Row);

    // A later key can remove a different row in the meantime. Reverse just this
    // insertion and return the displaced tail, preserving all other edits.
    public IEnumerable<T> Rollback(T[] before, IEnumerable<T> current)
    {
        var remaining = current.Where(row => !ReferenceEquals(row, Row));
        return before.Length == order.Length ? remaining.Append(before[^1]) : remaining;
    }
}
