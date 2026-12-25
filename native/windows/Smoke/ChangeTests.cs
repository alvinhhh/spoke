using System.Collections.Concurrent;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Keys pressed faster than the store writes. The engine is scripted, so each write takes exactly as long as a test wants.
internal static class ChangeTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("undo before the change is stored", EarlyUndo), ("undo of a change that came to nothing", EmptyUndo),
        ("changes stored in the order of the keys", Order), ("undo between two changes", Between),
        ("the same change pressed twice", Twice), ("undo from the notice of an earlier change", EarlierNotice),
        ("failure stays on screen", Visible), ("undo offered while a change waits", OtherOffer),
        ("undo cleared while a change waits", Cleared), ("close waits for queued edits", Drain), ("store closed with changes waiting", Closed)
    ];

    private sealed record Other : IUndoStep;
    private static ThreadKey Thread(string id) => new("w", id);

    // The window's wiring in Actions.cs without its controls.
    private sealed class Desk : IAsyncDisposable
    {
        public readonly ChangeQueue Changes = new();
        public readonly ConcurrentQueue<string> Stored = [];
        public readonly List<string> Notices = [];
        public readonly List<ListRefresh> Refreshes = [];
        public readonly SemaphoreSlim Go = new(0);
        public string? Fails, Empty;
        public Mail Mail;
        private volatile bool held;
        private int writing;

        public Desk() => Mail = Open();

        public Mail Open()
        {
            object? Write(string text, Func<object?> result)
            {
                if (Interlocked.Increment(ref writing) != 1) Stored.Enqueue("overlap");
                if (held) Go.Wait();
                Interlocked.Decrement(ref writing);
                Stored.Enqueue(text);
                return result();
            }
            return new(new Script { Canceled = _ => Go.Release() }
                .On("mutate", r =>
                {
                    var id = Wire.Read<ThreadKey[]>(r.GetProperty("keys"))[0].ThreadId;
                    return Write(id, () => id == Fails ? throw new MailException("storage") : new { receipt = "r-" + id, changed = id == Empty ? 0 : 1 });
                })
                .On("undo", r => Write("undo " + r.GetProperty("receipt").GetString(), () => null)));
        }

        public void Hold()
        {
            while (Go.Wait(0)) { }
            held = true;
        }

        // From here on every write is as fast as it can be.
        public void Release()
        {
            held = false;
            Go.Release(100);
        }

        public async Task Archive(string id, string name = "archived")
        {
            if (Changes.Add(Mail, [Thread(id)], name, reread: false) is not ConversationChange change) return;
            await InTurn(change, async () =>
            {
                int count = await change.Write((store, keys) => store.Mutate(keys, Mutation.Archive));
                if (!change.Overshadowed && (count == 0 || Changes.Last == change)) Notices.Add(count == 0 ? "nothing" : name + " " + id);
            });
        }

        public async Task Undo(IUndoStep? step)
        {
            if (step is not ConversationChange change || Changes.TakeBack(change) is not ConversationUndo undo) return;
            bool undone = false;
            await InTurn(undo, async () => undone = await undo.Write());
            if (undone && !undo.Overshadowed) Notices.Add("undone");
        }
        public Task Undo() => Undo(Changes.Last);

        private async Task InTurn(QueuedWrite write, Func<Task> work)
        {
            try
            {
                try { await work(); }
                finally { if (write.End() is ListRefresh next) Refreshes.Add(next); }
            }
            catch (MailException)
            {
                Changes.Failed();
                Notices.Add("failed");
                throw;
            }
        }

        public async ValueTask DisposeAsync()
        {
            Release();
            await Mail.DisposeAsync();
        }
    }

    private static async Task EarlyUndo()
    {
        await using var desk = new Desk();
        await desk.Archive("old");
        desk.Hold();
        var archive = desk.Archive("a");
        var undo = desk.Undo();
        var second = desk.Undo();
        That(second.IsCompleted && desk.Changes is { Busy: true, Last: null }, "A second press has nothing left to claim");
        desk.Release();
        await Task.WhenAll(archive, undo);
        That(desk.Stored.SequenceEqual(["old", "a", "undo r-a"]), "Waits for the receipt and takes back that change only");
        That(desk.Notices.SequenceEqual(["archived old", "undone"]), "No notice offers what Undo already claimed");
        That(!desk.Changes.Busy && desk.Refreshes.Count == 2 && desk.Refreshes[1] is { Reread: true, Restore: [var back] } && back == Thread("a"),
            "One refresh selects the conversation that came back");
    }

    private static async Task EmptyUndo()
    {
        foreach (bool fails in new[] { true, false })
        {
            await using var desk = new Desk { Fails = fails ? "a" : null, Empty = fails ? null : "a" };
            await desk.Archive("old");
            var old = desk.Changes.Last;
            // Not claimed, so the earlier change can still be taken back afterwards.
            desk.Hold();
            var archive = desk.Archive("a");
            That(old != null && desk.Changes.Last != old, "The key press counts, not the receipt");
            desk.Release();
            if (fails) await Fails("storage", () => archive);
            else await archive;
            That(desk.Changes.Last == old, "Offered again");

            desk.Hold();
            archive = desk.Archive("a");
            var undo = desk.Undo();
            desk.Release();
            if (fails) await Fails("storage", () => archive);
            else await archive;
            await undo;
            That(desk.Stored.SequenceEqual(["old", "a", "a"]) && desk.Changes.Last == null, "Never an earlier change instead");
            That(desk.Notices[^1] == (fails ? "failed" : "nothing"), "The outcome stays visible");
            That(desk.Refreshes[^1] is { Reread: true, Restore: null }, "The list is refreshed all the same");
        }
    }

    private static async Task Order()
    {
        await using var desk = new Desk();
        desk.Hold();
        Task[] keys = [desk.Archive("a"), desk.Archive("b"), desk.Archive("c")];
        desk.Go.Release();
        await keys[0];
        That(desk.Refreshes.Count == 0 && desk.Changes.Busy && desk.Notices.Count == 0, "No refresh can bring back rows that still wait");
        var undo = desk.Undo();
        desk.Release();
        await Task.WhenAll(keys);
        await undo;
        That(desk.Stored.SequenceEqual(["a", "b", "c", "undo r-c"]), "One at a time and in order");
        That(desk.Refreshes.Count == 1 && desk.Notices.SequenceEqual(["undone"]), "One refresh at the end");
    }

    private static async Task Between()
    {
        await using var desk = new Desk();
        desk.Hold();
        Task[] keys = [desk.Archive("a"), desk.Undo(), desk.Archive("b")];
        desk.Release();
        await Task.WhenAll(keys);
        That(desk.Stored.SequenceEqual(["a", "undo r-a", "b"]), "In order");
        That(desk.Refreshes is [{ Reread: true, Restore: null }], "The later key keeps its selection");
        await desk.Undo();
        That(desk.Stored.Last() == "undo r-b" && desk.Changes.Last == null, "Undo offers the later change");
    }

    private static async Task Twice()
    {
        await using var desk = new Desk();
        desk.Hold();
        var first = desk.Archive("a");
        That(desk.Archive("a").IsCompleted, "Adds nothing");
        var other = desk.Archive("a", "moved to trash");
        var again = desk.Archive("a");
        desk.Release();
        await Task.WhenAll(first, other, again);
        That(desk.Stored.SequenceEqual(["a", "a", "a"]), "Only a direct repetition is dropped");
        await desk.Archive("a");
        That(desk.Stored.Count == 4, "A stored change no longer counts as waiting");
    }

    private static async Task EarlierNotice()
    {
        await using var desk = new Desk { Fails = "b" };
        await desk.Archive("a");
        var first = desk.Changes.Last;
        desk.Hold();
        var later = desk.Archive("b");
        var undo = desk.Undo(first);
        That(desk.Undo(first).IsCompleted, "Claimed once");
        desk.Release();
        await Fails("storage", () => later);
        await undo;
        That(desk.Stored.SequenceEqual(["a", "b", "undo r-a"]), "The button takes back what it names");
        That(desk.Changes.Last == null, "A change that was taken back is not offered again");
    }

    private static async Task Visible()
    {
        await using var desk = new Desk { Fails = "a" };
        desk.Hold();
        var first = desk.Archive("a");
        var second = desk.Archive("b");
        desk.Release();
        await Fails("storage", () => first);
        await second;
        That(desk.Notices.SequenceEqual(["failed"]), "A later success does not cover the failure");
        await desk.Undo();
        That(desk.Stored.Last() == "undo r-b" && desk.Notices[^1] == "undone", "Undo still works, and the next key replaces the notice");
    }

    private static async Task OtherOffer()
    {
        await using var desk = new Desk { Fails = "a" };
        var send = new Other();
        desk.Changes.Last = send;
        await Fails("storage", () => desk.Archive("a"));
        That(ReferenceEquals(desk.Changes.Last, send), "A message about to leave can be stopped again after a failure");
        desk.Hold();
        var archive = desk.Archive("b");
        var next = new Other();
        desk.Changes.Last = next;
        desk.Release();
        await archive;
        That(ReferenceEquals(desk.Changes.Last, next) && desk.Notices.SequenceEqual(["failed"]), "An older change does not replace a later offer");
    }

    private static async Task Cleared()
    {
        await using var desk = new Desk { Fails = "b" };
        await desk.Archive("old");
        desk.Hold();
        var first = desk.Archive("a");
        var second = desk.Archive("b");
        // What removing a mailbox does.
        desk.Changes.Last = null;
        desk.Release();
        await first;
        await Fails("storage", () => second);
        That(desk.Changes.Last == null, "Neither a receipt nor a failure brings Undo back");
    }

    private static async Task Drain()
    {
        await using var desk = new Desk();
        That(desk.Changes.WhenIdle.IsCompleted, "An empty queue does not hold up close");
        desk.Hold();
        var first = desk.Archive("a");
        var idle = desk.Changes.WhenIdle;
        var second = desk.Archive("b");
        var undo = desk.Undo();
        That(!idle.IsCompleted && desk.Changes.WhenIdle == idle, "The waiter covers the whole burst");
        desk.Release();
        await idle.WaitAsync(TimeSpan.FromSeconds(5));
        That(desk.Stored.SequenceEqual(["a", "b", "undo r-b"]), "Every accepted write finishes before the store closes");
        await Task.WhenAll(first, second, undo);
        That(!desk.Changes.Busy, "Drained queue");
        desk.Hold();
        var later = desk.Archive("c");
        That(!desk.Changes.WhenIdle.IsCompleted, "A later burst has its own waiter");
        desk.Release();
        await later;
    }

    private static async Task Closed()
    {
        await using var desk = new Desk();
        desk.Hold();
        var first = desk.Archive("a");
        var second = desk.Archive("b");
        var undo = desk.Undo();
        // Force disposal without the normal drain. Wait for cancellation
        // before unblocking writes to the replacement store.
        var closing = desk.Mail.DisposeAsync();
        await closing.AsTask().WaitAsync(TimeSpan.FromSeconds(5));
        desk.Changes.Last = null;
        desk.Mail = desk.Open();
        var next = desk.Archive("c");
        desk.Release();
        await Canceled(first);
        try
        {
            await second;
            throw new InvalidOperationException("A closed store took a change");
        }
        catch (ObjectDisposedException) { }
        await undo;
        await next;
        That(!desk.Stored.Contains("b") && !desk.Stored.Contains("undo r-b"), "Nothing more reaches the old store");
        That(desk.Stored.Last() == "c" && desk.Changes is { Busy: false, Last: ConversationChange }, "The next store is not held up");
    }
}
