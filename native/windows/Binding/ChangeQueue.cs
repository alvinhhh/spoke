namespace Spoke;

// Something that Undo can take back.
public interface IUndoStep;

// What the list has to do once nothing waits any more. The restored conversations become the selection.
public sealed record ListRefresh(bool Reread, ThreadKey[]? Restore);

// Changes to conversations and their undos. Each takes its place at the key press, and they are stored one at a time in that order.
// Everything here belongs to the UI thread.
public sealed class ChangeQueue
{
    internal const int HistoryLimit = 20;
    private readonly List<QueuedWrite> line = [];
    private IUndoStep? head;
    private long revision;
    private bool reread;
    private TaskCompletionSource? drained;

    // A store switch or a normal shutdown must let accepted edits reach
    // the old store. Checking only the active engine call misses queued keys.
    public Task WhenIdle => Busy
        ? (drained ??= new(TaskCreationOptions.RunContinuationsAsynchronously)).Task
        : Task.CompletedTask;

    // What Undo takes back next. A change stands here from its key press on, before it is stored.
    // Keep a claimed change in the chain until its Undo finishes. It is not
    // offered again, but a change accepted meanwhile must keep its outcome.
    public IUndoStep? Last
    {
        get => UndoPending ? null : head;
        set { head = value; revision++; }
    }
    public bool UndoPending => head is ConversationChange change && (change.Taken || change.AwaitingList);
    public bool Busy => line.Count > 0;
    internal int Failures { get; private set; }
    internal long Revision => revision;
    internal bool IsCurrent(ConversationChange change) => head == change;

    // Null for the same change to the same conversations again while the first still waits, as in a list that has yet to show it.
    public ConversationChange? Add(Mail store, ThreadKey[] keys, string name, bool reread, bool archive = false, bool unified = false)
    {
        if (Last is ConversationChange waiting && waiting.Repeats(store, keys, name)) return null;
        var earlier = History(store, keys, unified);
        long number = ArchiveNumber(earlier, archive);
        var change = new ConversationChange(this, store, keys, name, reread, earlier, archiveNumber: number);
        head = change;
        revision++;
        Enter(change);
        return change;
    }

    // A change that was stored outside this queue.
    public ConversationChange Offer(Mail store, ThreadKey[] keys, string receipt, bool archive = false, bool unified = false)
    {
        var earlier = History(store, keys, unified) as ConversationChange;
        long number = ArchiveNumber(earlier, archive);
        var change = new ConversationChange(this, store, keys, "", false, earlier, receipt, number);
        change.KeepHistory();
        Last = change;
        return change;
    }

    private IUndoStep? History(Mail store, ThreadKey[] keys, bool unified)
    {
        if (head is not ConversationChange previous) return head;
        if (previous.Store != store) return null;
        return unified || previous.SameMailboxes(keys) ? previous : null;
    }

    private static long ArchiveNumber(IUndoStep? earlier, bool archive) =>
        !archive ? 0 : earlier is ConversationChange previous ? previous.ArchiveNumber + 1 : 1;

    // A mailbox switch also invalidates a claimed Undo's eventual history.
    public bool ForgetOtherMailbox(Mail store, string? account)
    {
        if (head is not ConversationChange change) return false;
        if (change.Matches(store, account))
        {
            if (account != null) change.RestrictHistory(store, account);
            return false;
        }
        Last = null;
        return true;
    }

    // Claims this change, stored or not. Earlier steps stay unavailable until
    // this Undo succeeds, so another early press cannot claim the wrong one.
    public ConversationUndo? TakeBack(ConversationChange change)
    {
        if (change.Taken || change.AwaitingList) return null;
        // The notice of an earlier change can still be open while a later one waits.
        if (head != change && (head is not ConversationChange later || !later.Follows(change))) return null;
        change.Taken = true;
        revision++;
        var undo = new ConversationUndo(this, change);
        Enter(undo);
        return undo;
    }

    // The write has finished, but the window still shows the action just
    // undone. Hold the previous receipt until its replacement notice can be
    // shown. A newer action or a mailbox switch always owns its own history.
    public async Task RefreshAfterUndo(ConversationUndo undo, Func<Task<bool>> reload)
    {
        var previous = undo.Current ? head as ConversationChange : null;
        if (previous == null)
        {
            await reload();
            return;
        }
        previous.AwaitingList = true;
        bool refreshed = false;
        try { refreshed = await reload(); }
        finally
        {
            previous.AwaitingList = false;
            if (head == previous && (!refreshed || !undo.Current)) Last = null;
        }
    }

    // Call this when a failure goes on screen. See QueuedWrite.Overshadowed.
    public void Failed() => Failures++;

    internal void Empty(ConversationChange change)
    {
        if (head == change && !change.Taken) head = change.Earlier;
    }

    internal bool Undone(ConversationChange change, bool restored)
    {
        change.FinishUndo(restored);
        if (head != change) return false;
        head = restored ? change.Earlier : null;
        return true;
    }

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
    private ThreadKey[] keys;
    private readonly string name;
    private IUndoStep? earlier;
    private bool pending;
    private bool undoFinished;

    internal ConversationChange(ChangeQueue queue, Mail store, ThreadKey[] keys, string name, bool reread, IUndoStep? earlier,
        string? receipt = null, long archiveNumber = 0) : base(queue, store, reread) =>
        (this.keys, this.name, this.earlier, Receipt, pending, ArchiveNumber) = (keys, name, earlier, receipt, receipt == null, archiveNumber);

    internal ThreadKey[] Keys => keys;
    // Null until the change is stored, and for good if it failed or changed nothing.
    internal string? Receipt { get; private set; }
    internal bool Taken { get; set; }
    internal bool AwaitingList { get; set; }
    public long ArchiveNumber { get; }
    public bool Current => Queue.IsCurrent(this);
    public string? Notice { get; private set; }

    public string Describe(int count, string done)
    {
        if (done == "archived") done = "marked done";
        var message = count == 1 ? $"Conversation {done}." : $"{count} conversations {done}.";
        return Notice = ArchiveNumber > 1 ? $"Done {ArchiveNumber}: {message}" : message;
    }

    public bool Matches(Mail store, string? account) =>
        Store == store && (account == null || keys.All(key => key.AccountId == account));

    internal bool SameMailboxes(ThreadKey[] others) =>
        keys is [var own] && others is [var other] ? own.AccountId == other.AccountId
            : keys.Select(key => key.AccountId).ToHashSet().SetEquals(others.Select(key => key.AccountId));

    // All accounts can span multiple senders. After narrowing the list, even
    // an in-flight undo must stop before the first receipt outside that scope.
    internal void RestrictHistory(Mail store, string account)
    {
        var step = this;
        while (step.earlier is ConversationChange previous)
        {
            if (!previous.Matches(store, account))
            {
                step.earlier = null;
                return;
            }
            step = previous;
        }
    }

    internal bool Repeats(Mail store, ThreadKey[] others, string other) =>
        pending && store == Store && name == other && keys.ToHashSet().SetEquals(others);

    // What Undo offers again if this change comes to nothing.
    internal IUndoStep? Earlier
    {
        get
        {
            var step = earlier;
            while (step is ConversationChange change &&
                (change.Taken ? change.undoFinished : !change.pending && change.Receipt == null)) step = change.earlier;
            return step;
        }
    }

    internal bool Follows(ConversationChange change)
    {
        for (var step = Earlier; step != null; step = (step as ConversationChange)?.Earlier)
            if (step == change) return !change.Taken;
        return false;
    }

    internal void FinishUndo(bool restored)
    {
        undoFinished = true;
        // A failed or empty Undo must not turn the next press into an older action.
        if (!restored) earlier = null;
    }

    internal void KeepHistory()
    {
        var current = this;
        for (int count = 1; ; count++)
        {
            var previous = current.Earlier;
            // Non-mail reversals remain a fallback only while the new change
            // is pending. A successful archive must never revive a send.
            if (count == ChangeQueue.HistoryLimit || previous is not ConversationChange change)
            {
                current.earlier = null;
                return;
            }
            current.earlier = change;
            current = change;
        }
    }

    // How many conversations changed.
    public async Task<int> Write(Func<Mail, ThreadKey[], Task<Receipt>> write)
    {
        await Turn;
        var result = await write(Store, keys);
        if (result.Changed == 0) return 0;
        Receipt = result.ReceiptId;
        keys = result.ChangedKeys ?? keys;
        KeepHistory();
        return result.Changed;
    }

    public override ListRefresh? End()
    {
        pending = false;
        // A claim holds its place until Undo ends. An unclaimed empty change
        // yields to its predecessor only while it is still current.
        if (Receipt == null) Queue.Empty(this);
        return base.End();
    }
}

public sealed class ConversationUndo : QueuedWrite
{
    private readonly long revision;
    private bool restored, latest;
    internal ConversationChange Change { get; }
    public bool Current => latest && Queue.Revision == revision;
    internal ConversationUndo(ChangeQueue queue, ConversationChange change) : base(queue, change.Store, reread: true) =>
        (Change, revision) = (change, queue.Revision);

    // False if the change came to nothing. Its own notice has said so.
    public async Task<bool> Write()
    {
        await Turn;
        if (Change.Receipt is not string receipt) return false;
        await Store.Undo(receipt);
        Restore = Change.Keys;
        restored = true;
        return true;
    }

    public override ListRefresh? End()
    {
        latest = Queue.Undone(Change, restored);
        return base.End();
    }
}
