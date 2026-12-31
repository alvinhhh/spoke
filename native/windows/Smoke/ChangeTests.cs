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
        ("undo with a sidebar conversation beyond the page", SidebarUndo),
        ("older mail follows the confirmed undo", OlderMail),
        ("changes stored in the order of the keys", Order), ("undo between two changes", Between),
        ("successive archives keep their undo history", SerialHistory), ("overlapping archives keep their undo history", OverlappingHistory),
        ("stored conversation receipts keep history", OfferedHistory),
        ("undo waits for its refreshed list", RefreshHistory),
        ("an interrupted refresh cannot redirect undo", InterruptedHistory),
        ("archive notices use only an ordinal", ArchiveNotices), ("conversation undo history is bounded", BoundedHistory),
        ("failed undo does not expose older history", FailedHistory), ("changes during undo keep its outcome", DuringUndo),
        ("stale undo buttons cannot claim a replacement", StaleHistory), ("conversation history stays in its mailbox", MailboxHistory),
        ("All accounts keeps both receipts until narrowing", UnifiedHistory),
        ("Undo a partial batch only where mail changed", PartialBatch),
        ("Undo reloads the entire Done selection", RestoreBatch),
        ("mailbox switch invalidates pending undo history", MailboxSwitch), ("conversation success retires other reversals", ReversalBoundary),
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
        public Func<Task<bool>>? Reload;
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
            if (Changes.Add(Mail, [Thread(id)], name, reread: false, archive: name == "archived") is not ConversationChange change) return;
            await InTurn(change, async () =>
            {
                int count = await change.Write((store, keys) => store.Mutate(keys, Mutation.Archive));
                if (!change.Overshadowed && (count == 0 ? change.Current : Changes.Last == change)) Notices.Add(count == 0 ? "nothing" : name + " " + id);
            });
        }

        public async Task Undo(IUndoStep? step)
        {
            if (step is not ConversationChange change || Changes.TakeBack(change) is not ConversationUndo undo) return;
            Claimed = undo;
            bool undone = false;
            await InTurn(undo, async () => undone = await undo.Write());
            if (undone && undo.Current && !Changes.Busy && !undo.Overshadowed) Notices.Add("undone");
        }
        public Task Undo() => Undo(Changes.Last);

        private async Task InTurn(QueuedWrite write, Func<Task> work)
        {
            try
            {
                try { await work(); }
                finally
                {
                    if (write.End() is ListRefresh next)
                    {
                        Refreshes.Add(next);
                        if (write is ConversationUndo undo && Reload != null)
                            await Changes.RefreshAfterUndo(undo, Reload);
                    }
                }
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

    private static async Task SidebarUndo()
    {
        await using var desk = new Desk();
        var a = Thread("a");
        var b = Thread("b");
        var c = Thread("c");
        await desk.Archive("a");
        ThreadKey[] selected = [b];
        await desk.Undo();
        var restore = desk.Refreshes.Last().Restore;
        That(restore is [var restored] && restored == a && SelectionWindow.WantsSidebarRow(b, selected, restore),
            "Undoing A still fetches selected B outside the first page");
        var loaded = Enumerable.Range(0, 49).Select(i => Thread(i.ToString())).Append(c).Append(b).ToArray();
        var wanted = SelectionWindow.VisibleRestore(restore, loaded) ?? selected;
        That(wanted.SequenceEqual([b]), "An off-page receipt keeps B selected instead of taking its neighbor C");
        That(SelectionWindow.VisibleRestore(restore, [.. loaded, new ThreadKey("h", "a")]) == null &&
            SelectionWindow.VisibleRestore(restore, [.. loaded, a]) == restore,
            "Only the restored row from the right mailbox takes selection");
        That(SelectionWindow.WantsSidebarRow(a, selected, restore), "Undo can also restore the sidebar conversation itself");
        var search = new SearchSession();
        long origin = search.SelectionVersion;
        search.SelectionChanged();
        That(!SelectionWindow.WantsSidebarRow(a, [c], search.RestoreSelection(origin, restore)) &&
            !SelectionWindow.WantsSidebarRow(b, [c], restore), "A later selection supersedes both pending targets");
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
        That(desk.Changes.Last is ConversationChange { Receipt: "r-old" }, "Only a confirmed early Undo offers its predecessor again");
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

    private static async Task SerialHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("a");
        var first = desk.Changes.Last;
        await desk.Archive("b");
        await desk.Undo();
        That(desk.Changes.Last == first, "A successful Undo offers the preceding stored change");
        await desk.Undo();
        await desk.Undo();
        That(desk.Stored.SequenceEqual(["a", "b", "undo r-b", "undo r-a"]) && desk.Changes.Last == null,
            "Two separate archives are taken back once each, latest first");
    }

    private static async Task RefreshHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("a");
        var previous = desk.Changes.Last;
        await desk.Archive("b");
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var ready = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        desk.Reload = () => { started.SetResult(); return ready.Task; };
        var restoring = desk.Undo();
        await started.Task;
        That(desk.Changes is { Last: null, UndoPending: true }, "The window still shows the second archive");
        await desk.Undo();
        await desk.Undo(previous);
        That(desk.Stored.SequenceEqual(["a", "b", "undo r-b"]), "Neither the key nor a stale button can take the hidden receipt");
        ready.SetResult(true);
        await restoring;
        That(!desk.Changes.UndoPending && desk.Changes.Last == previous, "The earlier receipt is offered once the window catches up");
        desk.Reload = null;
        await desk.Undo();
        That(desk.Stored.SequenceEqual(["a", "b", "undo r-b", "undo r-a"]), "A new key press restores the first archive");
    }

    private static async Task InterruptedHistory()
    {
        foreach (var newer in new[] { false, true })
        foreach (var failed in new[] { false, true })
        {
            await using var desk = new Desk();
            await desk.Archive("a");
            await desk.Archive("b");
            var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var ready = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            desk.Reload = () => { started.SetResult(); return ready.Task; };
            var restoring = desk.Undo();
            await started.Task;
            if (newer) await desk.Archive("c");
            if (failed) ready.SetException(new MailException("storage"));
            else ready.SetResult(false);
            try { await restoring; That(!failed, "A failed refresh reports the error"); }
            catch (MailException) when (failed) { }
            That(newer ? desk.Changes.Last is ConversationChange { Receipt: "r-c" } : desk.Changes.Last == null,
                "A failed or superseded load cannot silently offer the previous action or erase a newer one");
            desk.Reload = null;
            await desk.Undo();
            That(desk.Stored.Last() == (newer ? "undo r-c" : "undo r-b"), "The first receipt was not claimed by mistake");
        }
    }

    private static async Task OverlappingHistory()
    {
        await using var desk = new Desk();
        desk.Hold();
        Task[] writes = [desk.Archive("a"), desk.Archive("b"), desk.Archive("c")];
        desk.Release();
        await Task.WhenAll(writes);
        desk.Hold();
        var undo = desk.Undo();
        That(desk.Changes.Last == null && desk.Undo().IsCompleted, "An unresolved Undo cannot accidentally claim its predecessor");
        desk.Release();
        await undo;
        await desk.Undo();
        await desk.Undo();
        That(desk.Stored.SequenceEqual(["a", "b", "c", "undo r-c", "undo r-b", "undo r-a"]),
            "Every overlapping success retains its own receipt");
    }

    private static async Task OfferedHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("a");
        var first = desk.Changes.Last;
        var offered = desk.Changes.Offer(desk.Mail, [Thread("b")], "outside", archive: true);
        That(offered.ArchiveNumber == 2 && offered.Follows((ConversationChange)first!), "An already stored archive joins same-mailbox conversation history");
        await desk.Undo();
        That(desk.Changes.Last == first, "Undo of an offered receipt restores the earlier conversation action");
        await desk.Undo();
        That(desk.Stored.SequenceEqual(["a", "undo outside", "undo r-a"]), "Each receipt is reversed exactly once");
        desk.Changes.Last = new Other();
        desk.Changes.Offer(desk.Mail, [Thread("c")], "latest", archive: true);
        await desk.Undo();
        That(desk.Changes.Last == null, "An already successful receipt never retains a non-mail reversal");
    }

    private static async Task ArchiveNotices()
    {
        await using var desk = new Desk();
        await desk.Archive("synthetic-private-id");
        var first = (ConversationChange)desk.Changes.Last!;
        That(first.ArchiveNumber == 1 && first.Describe(1, "archived") == "Conversation marked done.", "A single archive is presented as Done");
        await desk.Archive("another-private-id");
        var second = (ConversationChange)desk.Changes.Last!;
        That(second.ArchiveNumber == 2 && second.Describe(1, "archived") == "Done 2: Conversation marked done.",
            "The latest archive is distinct without exposing keys or message data");
        That(second.Describe(3, "archived") == "Done 2: 3 conversations marked done.", "Batch size and action ordinal are separate");
        await desk.Undo();
        That(desk.Changes.Last == first && first.Notice == "Conversation marked done.", "Restoring history preserves the preceding notice");
        desk.Changes.Last = new Other();
        await desk.Archive("next-series");
        That(((ConversationChange)desk.Changes.Last!).ArchiveNumber == 1, "Another reversal starts a new archive series");
    }

    private static async Task BoundedHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("expired");
        var expired = desk.Changes.Last;
        int count = ChangeQueue.HistoryLimit + 5;
        for (int i = 0; i < count; i++) await desk.Archive("step-" + i);
        await desk.Undo(expired);
        That(desk.Stored.Count == count + 1, "A notice outside the history limit is no longer actionable");
        for (int i = 0; i < ChangeQueue.HistoryLimit + 2; i++) await desk.Undo();
        That(desk.Stored.Skip(count + 1).SequenceEqual(Enumerable.Range(count - ChangeQueue.HistoryLimit, ChangeQueue.HistoryLimit)
            .Reverse().Select(i => "undo r-step-" + i)) && desk.Changes.Last == null,
            "Only the bounded set of latest receipts can be taken back");
    }

    private static async Task FailedHistory()
    {
        foreach (bool empty in new[] { false, true })
        {
            await using var desk = new Desk { Fails = empty ? null : "b", Empty = empty ? "b" : null };
            await desk.Archive("a");
            var first = desk.Changes.Last;
            if (empty) await desk.Archive("b");
            else await Fails("storage", () => desk.Archive("b"));
            That(desk.Changes.Last == first, "An unclaimed empty or failed change keeps the preceding success");
            await desk.Archive("c");
            desk.FailUndo = true;
            await Fails("storage", () => desk.Undo());
            await desk.Undo(first);
            await desk.Undo();
            That(desk.Changes.Last == null && desk.Stored.Count(item => item.StartsWith("undo ")) == 1,
                "Failure does not let either a key or an old button claim earlier history");
        }
    }

    private static async Task DuringUndo()
    {
        foreach (bool fails in new[] { false, true })
        {
            await using var desk = new Desk();
            await desk.Archive("a");
            var first = desk.Changes.Last;
            await desk.Archive("b");
            desk.FailUndo = fails;
            desk.Hold();
            var undo = desk.Undo();
            var next = desk.Archive("c");
            desk.Release();
            if (fails) await Fails("storage", () => undo);
            else await undo;
            await next;
            desk.FailUndo = false;
            await desk.Undo();
            That(desk.Changes.Last == (fails ? null : first), "A new change keeps the preceding Undo's eventual success or failure");
        }
    }

    private static async Task StaleHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("a");
        var first = desk.Changes.Last;
        await desk.Archive("b");
        var second = desk.Changes.Last;
        await desk.Undo(first);
        That(desk.Changes.Last == second && desk.Claimed is { Current: false }, "An earlier notice never becomes the latest offer");
        await desk.Undo(first);
        await desk.Undo();
        That(desk.Changes.Last == null && desk.Stored.SequenceEqual(["a", "b", "undo r-a", "undo r-b"]),
            "An already claimed earlier notice is skipped rather than offered again");

        await desk.Archive("c");
        var old = (ConversationChange)desk.Changes.Last!;
        var undo = desk.Changes.TakeBack(old)!;
        That(await undo.Write(), "The Undo reaches the store");
        undo.End();
        That(undo.Current, "The completion still belongs to the current offer");
        desk.Changes.Last = null;
        That(!undo.Current, "Removal invalidates a completion even when both visible offers are null");
        await desk.Undo(old);
        That(desk.Stored.Last() == "undo r-c", "A stale callback cannot claim another receipt");
    }

    private static async Task MailboxHistory()
    {
        await using var desk = new Desk();
        await desk.Archive("a");
        var first = (ConversationChange)desk.Changes.Last!;
        That(first.Matches(desk.Mail, "w") && first.Matches(desk.Mail, null) && !first.Matches(desk.Mail, "h"),
            "All mailboxes can include a receipt, but another mailbox cannot");
        var other = desk.Changes.Add(desk.Mail, [new("h", "a")], "archived", reread: false, archive: true)!;
        await other.Write((store, keys) => store.Mutate(keys, Mutation.Archive));
        other.End();
        That(other.ArchiveNumber == 1 && !other.Follows(first), "Identical thread IDs in another account start separate history");
        await desk.Undo();
        That(desk.Changes.Last == null, "Undo never crosses from one account's history into another");
        await using var replacement = desk.Open();
        That(!first.Matches(replacement, "w"), "A replacement store cannot reuse an earlier receipt");

        var mixed = desk.Changes.Add(desk.Mail, [Thread("b"), new("h", "b")], "archived", reread: false, archive: true)!;
        await mixed.Write((store, keys) => store.Mutate(keys, Mutation.Archive));
        mixed.End();
        That(mixed.Matches(desk.Mail, null) && !mixed.Matches(desk.Mail, "w") && !mixed.Matches(desk.Mail, "h"),
            "A multi-account receipt cannot be partially undone from one mailbox");
        That(desk.Changes.ForgetOtherMailbox(desk.Mail, "w"), "Narrowing a multi-account history clears the entire receipt");
    }

    private static async Task PartialBatch()
    {
        await using var desk = new Desk();
        ThreadKey[] submitted = [Thread("a"), new("h", "a"), Thread("b")];
        ThreadKey[] moved = [submitted[0], submitted[2]];
        var change = desk.Changes.Add(desk.Mail, submitted, "archived", false, archive: true, unified: true)!;
        using var response = System.Text.Json.JsonDocument.Parse("""
            {"receipt":"r-two","changed":2,"changedKeys":[{"accountId":"w","threadId":"a"},{"accountId":"w","threadId":"b"}]}
            """);
        int changed = await change.Write((_, _) => Task.FromResult(Wire.Read<Receipt>(response.RootElement)));
        change.End();
        That(changed == 2 && change.Matches(desk.Mail, "w") && !change.Matches(desk.Mail, "h"),
            "The unchanged row in the other mailbox does not own this receipt");
        That(!desk.Changes.ForgetOtherMailbox(desk.Mail, "w"), "Narrowing to Work keeps the two Work rows");
        await desk.Undo();
        That(desk.Stored.SequenceEqual(["undo r-two"]) && desk.Refreshes.Last().Restore?.SequenceEqual(moved) == true,
            "Only the changed rows can be reselected after Undo");
    }

    private static async Task RestoreBatch()
    {
        foreach (bool early in new[] { false, true })
        foreach (int changed in new[] { 100, 76 })
        {
            await using var desk = new Desk();
            var rows = Enumerable.Range(0, 100).Select(i => new ThreadKey(i % 2 == 0 ? "w" : "h", (i / 2).ToString())).ToArray();
            var moved = rows.TakeLast(changed).ToArray();
            var change = desk.Changes.Add(desk.Mail, rows, "archived", false, archive: true, unified: true)!;
            var receipt = new TaskCompletionSource<Receipt>(TaskCreationOptions.RunContinuationsAsynchronously);
            var writing = change.Write((_, _) => receipt.Task);
            var undo = early ? desk.Undo() : null;
            if (undo != null) That(!undo.IsCompleted, "Undo waits for the exact batch receipt");
            receipt.SetResult(new Receipt("batch", changed) { ChangedKeys = changed == rows.Length ? null : moved });
            await writing;
            var refresh = change.End();
            That((refresh == null) == early, "A queued Undo defers the Done refresh");
            await (undo ?? desk.Undo());
            var restore = desk.Refreshes.Single().Restore!;
            That(desk.Stored.SequenceEqual(["undo batch"]) && restore.SequenceEqual(moved),
                "The receipt identifies the changed conversations across accounts");

            int remaining = early ? rows.Length : rows.Length - changed;
            int count = SelectionWindow.RefreshCount(remaining, 0, false, restore);
            That((early || count == rows.Length) && rows.Take(count).Where(key => restore.Contains(key)).SequenceEqual(moved),
                "A shrunken inbox reloads even the oldest restored conversation");
            That(SelectionWindow.RefreshCount(rows.Length, 0, true, restore) == rows.Length,
                "A page already filled with older mail does not grow on each Undo");
            That(SelectionWindow.RefreshCount(remaining, 0, false, null) == Math.Max(50, remaining),
                "A superseded selection does not expand a different list");
        }
    }

    private static async Task UnifiedHistory()
    {
        foreach (bool narrow in new[] { false, true })
        {
            await using var desk = new Desk();
            await desk.Archive("work");
            var first = (ConversationChange)desk.Changes.Last!;
            var second = desk.Changes.Add(desk.Mail, [new("h", "home")], "archived", reread: false, archive: true, unified: true)!;
            await second.Write((store, keys) => store.Mutate(keys, Mutation.Archive));
            second.End();
            That(second.ArchiveNumber == 2 && second.Follows(first), "Two mailboxes in All accounts share a visible history");
            desk.Hold();
            var restoring = desk.Undo();
            if (narrow)
            {
                That(!desk.Changes.ForgetOtherMailbox(desk.Mail, "h"), "Narrowing keeps the current account's queued undo");
                That(!second.Follows(first), "The earlier Work receipt cannot be claimed from Personal");
            }
            desk.Release();
            await restoring;
            That(desk.Changes.Last == (narrow ? null : first), "Expose the earlier Work receipt only in All accounts");
            await desk.Undo();
            string[] expected = narrow ? ["work", "home", "undo r-home"] : ["work", "home", "undo r-home", "undo r-work"];
            That(desk.Stored.SequenceEqual(expected), "Each undo took back the intended receipt");
        }

        await using var other = new Desk();
        await other.Archive("work");
        var before = (ConversationChange)other.Changes.Last!;
        var offered = other.Changes.Offer(other.Mail, [new("h", "home")], "cleanup", archive: true, unified: true);
        That(offered.Follows(before), "Sender cleanup in All accounts keeps the previous conversation");
        await using var replacement = other.Open();
        var separate = other.Changes.Offer(replacement, [new("h", "home")], "different", archive: true, unified: true);
        That(!separate.Follows(offered), "Changing stores always separates receipt histories");
    }

    private static async Task MailboxSwitch()
    {
        foreach (int mode in new[] { 0, 1, 2 })
        {
            await using var desk = new Desk();
            await desk.Archive("a");
            await desk.Archive("b");
            int notices = desk.Notices.Count;
            bool undoing = mode == 1;
            if (mode == 2) desk.Empty = "c";
            desk.Hold();
            var waiting = undoing ? desk.Undo() : desk.Archive("c");
            That(!desk.Changes.ForgetOtherMailbox(desk.Mail, "w"), "The existing mailbox keeps its accepted changes");
            That(desk.Changes.ForgetOtherMailbox(desk.Mail, "h") && desk.Changes.Last == null,
                "Switching mailbox clears even history hidden behind a pending Undo");
            desk.Release();
            await waiting;
            await desk.Undo();
            That(desk.Changes.Last == null && (!undoing || desk.Claimed is { Current: false }),
                "Accepted work completes without resurrecting its old mailbox history or notice");
            That(desk.Notices.Count == notices, "Neither a stale success, empty write nor Undo replaces the new mailbox's notice");
        }
    }

    private static async Task ReversalBoundary()
    {
        await using var desk = new Desk();
        var send = new Other();
        desk.Changes.Last = send;
        desk.Empty = "empty";
        await desk.Archive("empty");
        That(ReferenceEquals(desk.Changes.Last, send), "An empty change preserves the existing non-mail reversal");
        await desk.Archive("a");
        await desk.Archive("b");
        await desk.Undo();
        await desk.Undo();
        That(desk.Changes.Last == null, "Successful conversation history never revives a send or another reversal");
        await desk.Archive("c");
        var old = desk.Changes.Last;
        desk.Changes.Last = send;
        await desk.Undo(old);
        That(ReferenceEquals(desk.Changes.Last, send) && desk.Stored.Last() == "c", "A later non-mail reversal replaces all conversation history");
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
