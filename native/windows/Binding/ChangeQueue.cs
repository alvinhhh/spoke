namespace Spoke;

// Something that Undo can take back.
public interface IUndoStep;

// What the list has to do once nothing waits any more. The restored conversations become the selection.
public sealed record ListRefresh(bool Reread, ThreadKey[]? Restore);

// Changes to conversations and their undos. Each takes its place at the key press, and they are stored one at a time in that order.
// Everything here belongs to the UI thread.
public sealed class ChangeQueue
{
    private readonly List<QueuedWrite> line = [];
    private bool reread;
    private TaskCompletionSource? drained;

    // A store switch or a normal shutdown must let accepted edits reach
    // the old store. Checking only the active engine call misses queued keys.
    public Task WhenIdle => Busy
        ? (drained ??= new(TaskCreationOptions.RunContinuationsAsynchronously)).Task
        : Task.CompletedTask;

    // What Undo takes back next. A change stands here from its key press on, before it is stored.
    public IUndoStep? Last { get; set; }
    public bool Busy => line.Count > 0;
    internal int Failures { get; private set; }

    // Null for the same change to the same conversations again while the first still waits, as in a list that has yet to show it.
    public ConversationChange? Add(Mail store, ThreadKey[] keys, string name, bool reread)
    {
        if (Last is ConversationChange waiting && waiting.Repeats(store, keys, name)) return null;
        var change = new ConversationChange(this, store, keys, name, reread, Last);
        Last = change;
        Enter(change);
        return change;
    }

    // A change that was stored outside this queue.
    public ConversationChange Offer(Mail store, ThreadKey[] keys, string receipt)
    {
        var change = new ConversationChange(this, store, keys, "", false, null, receipt);
        Last = change;
        return change;
    }

    // Claims this change, stored or not. Null if Undo no longer offers it. What came before it is out of reach from here on, so
    // a second press can't take back something else when this change fails.
    public ConversationUndo? TakeBack(ConversationChange change)
    {
        if (Last == change) Last = null;
        // The notice of an earlier change can still be open while a later one waits.
        else if (Last is not ConversationChange later || !later.Follows(change)) return null;
        change.Taken = true;
        var undo = new ConversationUndo(this, change);
        Enter(undo);
        return undo;
    }

    // Call this when a failure goes on screen. See QueuedWrite.Overshadowed.
    public void Failed() => Failures++;

    private void Enter(QueuedWrite write)
    {
        line.Add(write);
        if (line.Count == 1) write.Begin();
    }

    internal ListRefresh? End(QueuedWrite write)
    {
        line.Remove(write);
        reread |= write.Reread;
        if (line.Count > 0)
        {
            // A refresh now would bring back rows whose change still waits. The last one in line does it for all.
            line[0].Begin();
            return null;
        }
        var next = new ListRefresh(reread, write.Restore);
        reread = false;
        drained?.TrySetResult();
        drained = null;
        return next;
    }
}

public abstract class QueuedWrite
{
    private readonly ChangeQueue queue;
    private readonly TaskCompletionSource turn = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly int failures;

    private protected QueuedWrite(ChangeQueue queue, Mail store, bool reread) =>
        (this.queue, Store, Reread, failures, Joined) = (queue, store, reread, queue.Failures, queue.Busy);

    // The store that was open at the key press. Another one can be open when the turn comes.
    public Mail Store { get; }
    internal bool Joined { get; }
    internal bool Reread { get; }
    internal ThreadKey[]? Restore { get; private protected set; }
    private protected Task Turn => turn.Task;
    private protected ChangeQueue Queue => queue;

    // Another change failed after this one was asked for. Good news about this one must not replace that.
    public bool Overshadowed => queue.Failures != failures;

    internal void Begin() => turn.TrySetResult();

    // Call this exactly once, whatever happened. Null while others wait.
    public virtual ListRefresh? End() => queue.End(this);
}

public sealed class ConversationChange : QueuedWrite, IUndoStep
{
    private readonly ThreadKey[] keys;
    private readonly string name;
    private IUndoStep? earlier;
    private bool pending;

    internal ConversationChange(ChangeQueue queue, Mail store, ThreadKey[] keys, string name, bool reread, IUndoStep? earlier,
        string? receipt = null) : base(queue, store, reread) =>
        (this.keys, this.name, this.earlier, Receipt, pending) = (keys, name, earlier, receipt, receipt == null);

    internal ThreadKey[] Keys => keys;
    // Null until the change is stored, and for good if it failed or changed nothing.
    internal string? Receipt { get; private set; }
    internal bool Taken { get; set; }

    internal bool Repeats(Mail store, ThreadKey[] others, string other) =>
        pending && store == Store && name == other && keys.ToHashSet().SetEquals(others);

    // What Undo offers again if this change comes to nothing.
    private IUndoStep? Earlier
    {
        get
        {
            var step = earlier;
            while (step is ConversationChange { pending: false } change && (change.Taken || change.Receipt == null)) step = change.earlier;
            return step;
        }
    }

    internal bool Follows(ConversationChange change)
    {
        for (var step = Earlier; step != null; step = (step as ConversationChange)?.Earlier)
            if (step == change) return !change.Taken;
        return false;
    }

    // How many conversations changed.
    public async Task<int> Write(Func<Mail, ThreadKey[], Task<Receipt>> write)
    {
        await Turn;
        var result = await write(Store, keys);
        if (result.Changed == 0) return 0;
        // From here on this is the one step that Undo offers.
        (Receipt, earlier) = (result.ReceiptId, null);
        return result.Changed;
    }

    public override ListRefresh? End()
    {
        pending = false;
        // Anything else here is a later step, or null once the store or a mailbox went away or Undo claimed this change.
        if (Receipt == null && Queue.Last == this) Queue.Last = Earlier;
        return base.End();
    }
}

public sealed class ConversationUndo : QueuedWrite
{
    internal ConversationChange Change { get; }
    internal ConversationUndo(ChangeQueue queue, ConversationChange change) : base(queue, change.Store, reread: true) => Change = change;

    // False if the change came to nothing. Its own notice has said so.
    public async Task<bool> Write()
    {
        await Turn;
        if (Change.Receipt is not string receipt) return false;
        await Store.Undo(receipt);
        Restore = Change.Keys;
        return true;
    }
}
