using System.Collections.Concurrent;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Keys pressed faster than the store writes. The engine is scripted, so each write takes exactly as long as a test wants.
internal static class ChangeTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("undo before the change is stored", EarlyUndo), ("undo of a change that came to nothing", EmptyUndo),
        ("preview a stored archive", Preview), ("failed undo removes only its preview", Rollback),
        ("undo selection stays in the original list", UndoSelection),
        ("older mail follows the confirmed undo", OlderMail),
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
        public bool FailUndo;
        public ConversationUndo? Claimed;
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
                .On("undo", r => Write("undo " + r.GetProperty("receipt").GetString(), () => FailUndo ? throw new MailException("storage") : null)));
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
            Claimed = undo;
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

    private static async Task Preview()
    {
        await using var desk = new Desk();
        var a = Thread("a");
        var b = Thread("b");
        var c = Thread("c");
        var other = new ThreadKey("personal", "b");
        await desk.Archive("b");
        var change = (ConversationChange)desk.Changes.Last!;
        var cached = ArchivedRow<ThreadKey>.Capture(change, [a, b, other], r => r, more: true)!;
        var undo = desk.Changes.TakeBack(change)!;
        desk.Hold();
        var pending = undo.Write();
        var fresh = Thread("a");
        var rows = cached.Preview(undo, desk.Mail, [fresh, other, c]);
        That(rows != null && rows.SequenceEqual([a, b, other]) && ReferenceEquals(rows[0], fresh) &&
            !pending.IsCompleted && undo.Restore == null, "Use the current neighbours and defer confirmation until the receipt is undone");
        That(cached.Preview(undo, desk.Mail, [a, other])?.SequenceEqual([a, b, other]) == true, "Undo before the refreshed page arrives");
        That(cached.Preview(undo, desk.Mail, [other, a]) == null && cached.Preview(undo, desk.Mail, [a, other, b]) == null &&
            cached.Preview(undo, desk.Mail, [a, other, c, Thread("d")]) == null, "No preview over a reordered, restored or expanded page");
        await using var replacement = desk.Open();
        That(cached.Preview(undo, replacement, [a, other]) == null, "A replacement store may reuse every key");
        desk.Release();
        That(await pending && undo.End()?.Restore is [var back] && back == b, "Real undo still completes and refreshes");
        await desk.Archive("b");
        var later = desk.Changes.TakeBack((ConversationChange)desk.Changes.Last!)!;
        That(cached.Preview(later, desk.Mail, [a, other]) == null, "A later archive of the same row has a separate identity");
        await later.Write();
        later.End();
    }

    private static async Task UndoSelection()
    {
        await using var desk = new Desk();
        var search = new SearchSession();
        Account[] accounts = [new("w", "graph", "sam@work.example", "Sam", [], "", false),
            new("h", "gmail", "sam@home.example", "Sam", [], "", false)];
        search.Select(desk.Mail, accounts, "w", "");
        async Task<ThreadKey[]?> Pending(Action change)
        {
            await desk.Archive("a");
            desk.Hold();
            var origin = search.SelectionVersion;
            var pending = desk.Undo();
            That(!pending.IsCompleted, "The Undo is still being written");
            change();
            desk.Release();
            await pending;
            var keys = desk.Refreshes[^1].Restore;
            That(keys is [var key] && key == Thread("a"), "The store restored the original thread");
            return search.RestoreSelection(origin, keys);
        }
        That(await Pending(() => search.Select(desk.Mail, accounts, "w", "")) is [var same] && same == Thread("a"),
            "An ordinary refresh still selects the restored row");
        That(await Pending(search.SelectionChanged) == null, "Moving to another row while Undo is writing keeps the new selection");
        var beforeReload = search.SelectionVersion;
        var restore = search.RestoreSelection(beforeReload, [Thread("a")]);
        search.SelectionChanged();
        That(restore != null && search.RestoreSelection(beforeReload, restore) == null,
            "A choice made while fetching the refreshed page also wins");
        That(await Pending(() =>
        {
            search.Select(desk.Mail, accounts, "w", "update");
            search.Select(desk.Mail, accounts, "w", "");
        }) == null, "Editing and clearing the query invalidates the old selection");
        That(await Pending(() => search.Select(desk.Mail, accounts, "w", "", reset: true)) == null,
            "Switching folders cannot restore the old selection");
        That(await Pending(() => search.Select(desk.Mail, accounts, null, "")) == null,
            "All mailboxes can contain the same row without inheriting selection");
        That(await Pending(() => search.Select(desk.Mail, [accounts[0]], null, "")) == null,
            "A mailbox removal can change scope while the selected account ID stays null");
    }

    private static async Task Rollback()
    {
        await using var desk = new Desk { FailUndo = true };
        var a = Thread("a");
        var b = Thread("b");
        var c = Thread("c");
        await desk.Archive("a");
        var change = (ConversationChange)desk.Changes.Last!;
        var cached = ArchivedRow<ThreadKey>.Capture(change, [a, b], r => r, more: true)!;
        var undo = desk.Changes.TakeBack(change)!;
        ThreadKey[] before = [b, c];
        var preview = cached.Preview(undo, desk.Mail, before)!;
        await Fails("storage", async () => { await undo.Write(); });
        That(undo.End() is { Restore: null } && desk.Changes.Last == null, "No confirmation or second claim on failure");
        That(cached.OwnsSelection(a, 1) && !cached.OwnsSelection(a, 2) && !cached.OwnsSelection(b, 1) &&
            !cached.OwnsSelection(Thread("a"), 1) && !cached.OwnsSelection(null, 0),
            "Restore the prior selection only while the preview alone is selected");
        That(cached.Rollback(before, preview).SequenceEqual(before), "Return the displaced last row on failure");
        That(cached.Rollback(before, preview.Where(r => r != b)).SequenceEqual([c]), "Do not resurrect another pending archive");
        That(cached.Rollback([b], [Thread("a"), b]).SequenceEqual([a, b]), "A newer real row survives rollback");
    }

    private static async Task OlderMail()
    {
        await using var desk = new Desk();
        var search = new SearchSession();
        int count = 0;
        Task<bool> Append() { count++; return Task.FromResult(true); }
        await desk.Archive("a");
        var undo = desk.Changes.TakeBack((ConversationChange)desk.Changes.Last!)!;
        var hold = search.Pages.Start();
        var append = search.Older(desk.Changes, () => true, Append);
        That(count == 0 && !append.IsCompleted, "Older mail waits for the Undo write");
        await undo.Write();
        var reload = search.Pages.Start();
        search.Pages.Finish(hold);
        undo.End();
        That(count == 0 && !append.IsCompleted, "A confirmation page cannot be displaced");
        search.Pages.Finish(reload);
        That(await append.WaitAsync(TimeSpan.FromSeconds(3)) && count == 1, "The deferred click loads exactly one page");

        await desk.Archive("b");
        var next = desk.Changes.TakeBack((ConversationChange)desk.Changes.Last!)!;
        var waiting = search.Older(desk.Changes, () => true, Append);
        That(!waiting.IsCompleted && count == 1, "Pending changes wait even between pages");
        await next.Write();
        next.End();
        That(await waiting.WaitAsync(TimeSpan.FromSeconds(3)) && count == 2, "No page was needed after the queue drained");

        bool same = true;
        var preview = search.Pages.Start();
        var abandoned = search.Older(desk.Changes, () => same, Append);
        same = false;
        search.Pages.Cancel();
        search.Pages.Finish(preview);
        That(!await abandoned.WaitAsync(TimeSpan.FromSeconds(3)) && count == 2, "No append to the next mailbox");
    }

    private static async Task EarlyUndo()
    {
        await using var desk = new Desk();
        await desk.Archive("old");
        desk.Hold();
        var archive = desk.Archive("a");
        var change = (ConversationChange)desk.Changes.Last!;
        var cached = ArchivedRow<ThreadKey>.Capture(change, [Thread("a")], r => r, more: false)!;
        var undo = desk.Undo();
        That(cached.Preview(desk.Claimed!, desk.Mail, []) == null, "A pending write cannot be previewed");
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
        That(ArchivedRow<ThreadKey>.Capture((ConversationChange)desk.Changes.Last!, [Thread("c")], r => r, more: false) == null,
            "A list missing another pending archive cannot be cached");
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
