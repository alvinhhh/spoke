using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// What commands do to conversations, and how to take it back.
internal sealed partial class Workspace
{
    // Anything but a change to conversations, such as a message that is about to leave.
    private sealed record Reversal(Func<Task> Run, long? Until, Func<string>? Completion, Func<string?>? RetryMessage) : IUndoStep
    {
        public string? Account { get; init; }
        public SendUndo? Send { get; init; }
        public string? RefreshIssue { get; set; }
    }

    private void ForgetOtherAccountUndo(string? account)
    {
        bool conversations = changes.ForgetOtherMailbox(mail, account);
        if (conversations || !MatchesMailbox(last))
        {
            last = null;
            if (notice.ActionButton is Button { Tag: IUndoStep }) notice.IsOpen = false;
        }
        else if (notice.ActionButton is Button { Tag: IUndoStep shown } && !MatchesMailbox(shown))
            notice.IsOpen = false;
    }

    private bool MatchesMailbox(IUndoStep? step) => step switch
    {
        ConversationChange change => change.Matches(mail, chosen),
        Reversal { Account: string account } => chosen == null || chosen == account,
        _ => true
    };

    private readonly ChangeQueue changes = new();
    private ArchivedRow<Entry>? archived;
    private ConversationUndo? restoring;
    // Work that nothing may join, such as sender cleanup or a reversal. Changes to conversations line up behind each other instead.
    private bool alone;
    private IUndoStep? last { get => changes.Last; set { archived = null; changes.Last = value; } }
    private bool acting { get => alone || changes.Busy; set => alone = value; }

    private Task Archive() => Archive(Targets);
    private bool CanFinish(Entry[] rows, bool checkReader = true) => rows.Length > 0 && rows.All(entry =>
    {
        if (entry is not { Source: Row expected, Thread: not null } || !expected.InInbox) return false;
        var current = (Rows.FirstOrDefault(row => row.Key == entry.Key)?.Source as Row) ?? expected;
        if (!current.InInbox || current.HasNewMessagesSince(expected)) return false;
        return !checkReader || !(panes || detail) || shown?.Thread != entry.Thread ||
            !readerHasNewMessage && readerRow != null && !current.HasNewMessagesSince(readerRow);
    });
    private Task Archive(Entry[] rows) => CanFinish(rows)
        ? Change(rows, "archived", (store, keys) => CanFinish(rows, checkReader: false) ? store.Mutate(keys, Mutation.Archive)
            : Task.FromResult(new Receipt("", 0)), leaves: true, archive: true)
        : Task.CompletedTask;
    private Task Trash() => Trash(Targets);
    private Task Trash(Entry[] rows) => rows.Length > 0 && rows.All(r => r.Source is DraftRow) ? Discard([.. rows.Select(r => (DraftRow)r.Source)])
        : Change(rows, "moved to trash", (store, keys) => store.Mutate(keys, Mutation.Trash), leaves: true);
    private Task ToInbox() => ToInbox(Targets);
    private Task ToInbox(Entry[] rows)
    {
        // A kept row would still say that it is outside the inbox.
        viewed.Release([.. rows.Select(r => r.Thread).OfType<ThreadKey>()]);
        return Change(rows, "moved to the inbox", (store, keys) => store.Mutate(keys, Mutation.MoveTo("inbox")),
            leaves: place.View == View.Archive && Query == "");
    }

    private static string StarLabel(Entry[] rows) => rows.Length > 0 && rows.All(r => r.Starred) ? "Remove star" : "Star";
    private Task ToggleStar() => ToggleStar(Targets);
    private Task ToggleStar(Entry[] rows)
    {
        bool on = rows.Any(r => !r.Starred);
        return Change(rows, on ? "starred" : "no longer starred", (store, keys) => store.Mutate(keys, Mutation.Star(on)));
    }

    private static string ReadLabel(Entry[] rows) => rows.Any(r => r.Unread) ? "Mark as read" : "Mark as unread";
    private Task ToggleRead() => ToggleRead(Targets);
    private Task ToggleRead(Entry[] rows)
    {
        bool read = rows.Any(r => r.Unread);
        viewed.Settle([.. rows.Select(r => r.Thread).OfType<ThreadKey>()]);
        return Change(rows, read ? "marked as read" : "marked as unread", (store, keys) => store.Mutate(keys, Mutation.Read(read)));
    }

    // Use the displayed flags, which can be newer than the list's copy.
    private ReaderVisit.ActionTarget? ReaderTarget(Entry[] rows) =>
        MailShown && (panes || detail) && readerPane.Visibility == Visibility.Visible && composer == null &&
        rows is [{ Thread: ThreadKey thread } row] && shown?.Thread == thread
            ? viewed.Target(thread, row.Unread, row.Starred) : null;

    // While a menu or time picker is open, sync can remove the highlighted
    // conversation and move selection to its neighbor. Never apply an action
    // chosen for the original row to that replacement.
    private Func<bool> CheckSelection(Entry[] rows, bool readerAction = false)
    {
        var origin = (mail, AccountId, place, Query);
        var editor = composer;
        var target = readerAction ? ReaderTarget(rows) : null;
        static (string, string, ThreadKey?, long?, FollowUp?) Id(Entry item) =>
            (item.Key.Account, item.Key.Id, item.Thread, (item.Source as DraftRow)?.Revision, (item.Source as Row)?.FollowUp);
        var expected = rows.Select(Id).ToHashSet();
        return () =>
        {
            if (closing) return false;
            var current = Targets;
            if (origin == (mail, AccountId, place, Query) && editor == composer && expected.SetEquals(current.Select(Id)) &&
                (target == null || target == ReaderTarget(current))) return true;
            Notify("The selection changed. Choose the message again.");
            return false;
        };
    }

    // CheckSelection protects the keys. A sync can also add mail to the same
    // thread. Keep the read and star direction promised by the original label.
    private Func<Task> OnMenuRows(Entry[] rows, Func<Entry[], Task> change) => () =>
    {
        if (!rows.Any(r => r.Source is Row) ||
            FilingSelection.Matches(rows.Select(r => r.Source).OfType<Row>(), Targets.Select(r => r.Source).OfType<Row>()))
            return change(rows);
        Notify("The conversation changed. Choose the message again.");
        return Task.CompletedTask;
    };

    private delegate MenuFlyoutItem MenuChoice(string name, Func<Task> run, string keys = "");

    private MenuChoice ForRows(Entry[] rows) => ForSelection(CheckSelection(rows, readerAction: true));

    private MenuChoice ForSelection(Func<bool> check) =>
        (name, run, keys) => Choice(name, () => check() ? run() : Task.CompletedTask, keys);

    // Menus cannot share their items, so each one gets its own.
    private MenuFlyoutItem[] SnoozeChoices(MenuChoice item) =>
    [
        item("For an hour", () => Snooze(DateTime.Now.AddHours(1))),
        item("Until tomorrow morning", () => Snooze(DateTime.Today.AddDays(1).AddHours(9))),
        // The Monday after today, which is a week away on a Monday.
        item("Until next Monday", () => Snooze(DateTime.Today.AddDays(7 - ((int)DateTime.Today.DayOfWeek + 6) % 7).AddHours(9))),
        item("Choose a time…", SnoozeUntil)
    ];

    private MenuFlyoutItem[] CategoryChoices(MenuChoice item) => [.. new (string Name, string? Category)[]
    {
        ("Important", "important"), ("Needs reply", "needsReply"), ("Waiting", "waiting"), ("Newsletters", "newsletters"), ("Other", "other"),
        ("Choose automatically", null)
    }.Select(c => item(c.Name, () => Classify(c.Category)))];

    private MenuFlyoutItem[] LabelChoices(MenuChoice item) => [item("Add a label…", () => Label(true)), item("Remove a label…", () => Label(false)),
        item("Local labels and exceptions…", LocalLabels)];

    private async Task SnoozeUntil()
    {
        var rows = Targets;
        if (!rows.Any(row => row.Thread != null)) { Notify("Select a message first."); return; }
        var check = CheckSelection(rows, readerAction: true);
        if (await ChooseTime("Snooze until") is long at && check()) await Snooze(rows, at);
    }

    private Task Snooze(DateTime until) => Snooze(Targets, new DateTimeOffset(until).ToUnixTimeSeconds());

    private Task Snooze(Entry[] rows, long at) =>
        Change(rows, "snoozed until " + When(at), (store, keys) => store.Snooze(keys, at), leaves: true);

    // Rows that leave the list go at once, so the next key already finds the next row. If the change fails, the reload brings them back.
    private async Task Change(Entry[] rows, string done, Func<Mail, ThreadKey[], Task<Receipt>> write, bool leaves = false, bool archive = false)
    {
        var keys = rows.Select(r => r.Thread).OfType<ThreadKey>().Distinct().ToArray();
        if (keys.Length == 0) { Notify("Select a message first."); return; }
        var store = mail;
        // A draft on the page gives way. One beside the list can stay open.
        if (alone || (composer != null && !panes && !await Leave())) return;
        // Saving the draft takes time, in which other work can start or the store can change.
        if (closing || alone || store != mail || (archive && !CanFinish(rows)) || keys.Any(key => chosen != null && key.AccountId != chosen) ||
            changes.Add(store, keys, done, reread: !leaves, archive: archive, unified: chosen == null) is not ConversationChange change) return;
        archived = null;
        if (leaves) viewed.Release(keys);
        await InTurn(change, async () =>
        {
            CancellationTokenSource? hold = null;
            Entry? neighbor = null;
            try
            {
                if (leaves && place == Inbox && Query == "")
                {
                    // Don't let a waiting sync put the row back while the edit is queued.
                    hold = pages.Start();
                    if (archive && rows is [{ Source: Row }] && results.Matches(mail, accounts, AccountId, Query))
                        archived = ArchivedRow<Entry>.Capture(change, Rows.ToArray(), r => r.Thread, more.Visibility == Visibility.Visible);
                    if (!archive || rows is not [var singleRow] || !RemoveFocusedRow(singleRow))
                    {
                        var gone = rows.Select(r => r.Key).ToHashSet();
                        Merge(Rows.Where(r => !gone.Contains(r.Key)), tryRealized: archive && !detail);
                    }
                    else neighbor = FocusedRow;
                    if (panes && composer == null) _ = Run(() => Read(Selected));
                }
                if (leaves && detail && !panes) Return();
                var writing = change.Write(write);
                // Undo is there already, and the commands belong to the row that is selected now.
                UpdateCommands();
                var position = (windowInput, results.Position(listInput));
                int count = await writing;
                if (count > 0)
                {
                    // A slow write can outlast the original scroll correction. Preserve
                    // focus across the notice only if the user hasn't moved on.
                    if (neighbor != null && endPositioning == null && change.Current && !notice.IsOpen &&
                        position == (windowInput, results.Position(listInput)) && ReferenceEquals(neighbor, FocusedRow) &&
                        RowTop(neighbor, visible: true) is double top) HoldRow(neighbor, top);
                    Changed(change, count, done);
                }
                else if (change.Current && MatchesMailbox(change) && !change.Overshadowed) Notify("Nothing to change.");
            }
            finally { if (hold != null) pages.Finish(hold); }
        });
    }

    // Runs one write of the queue, and refreshes the list once no other waits.
    private async Task InTurn(QueuedWrite write, Func<Task> work)
    {
        var origin = results.SelectionVersion;
        var input = navigationInput;
        try
        {
            try { await work(); }
            finally
            {
                // A preview has already selected the row. A later selection or new list takes precedence.
                bool previewed = write == restoring;
                if (previewed) restoring = null;
                var refresh = write.End();
                // A timed reversal can expire while hidden behind an edit
                // that eventually fails or changes nothing.
                if (last is Reversal reversal && (reversal.Until <= Now || !MatchesMailbox(reversal))) last = null;
                if (refresh is not ListRefresh next) UpdateCommands();
                else if (write.Store == mail)
                {
                    var restore = previewed || sidebarThread != null && input != navigationInput
                        ? null : results.RestoreSelection(origin, next.Restore);
                    if (write is ConversationUndo undo)
                        await changes.RefreshAfterUndo(undo, () => Load(reread: next.Reread, restore: restore));
                    else await Load(reread: next.Reread, restore: restore);
                }
            }
        }
        catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
        {
            changes.Failed();
            throw;
        }
    }

    private void OfferChange(Receipt result, ThreadKey[] keys, string done)
    {
        if (closing) return;
        keys = result.ChangedKeys ?? keys;
        if (chosen != null && keys.Any(key => key.AccountId != chosen))
        {
            if (done == "archived") done = "marked done";
            Notify(result.Changed == 1 ? $"Conversation {done} in another account."
                : $"{result.Changed} conversations {done} in another account.");
            return;
        }
        Changed(changes.Offer(mail, keys, result.ReceiptId, archive: done == "archived", unified: chosen == null), result.Changed, done);
    }

    // Silent if Undo has moved on to a later step or already claimed this one, because the button would promise the wrong thing.
    private void Changed(ConversationChange change, int count, string done)
    {
        var message = change.Describe(count, done);
        lastLabelUndo = null;
        if (last != change || !MatchesMailbox(change)) return;
        if (!change.Overshadowed) NotifyUndo(message, change);
        UpdateCommands();
    }

    // The notice goes away by itself. Undo stays on its key and in the menus until something replaces it or its time is over.
    private void Offer(string message, Func<Task> run, long? until = null, Func<string>? completion = null,
        Func<string?>? retryMessage = null, int noticeSeconds = 20, string? account = null, SendUndo? send = null)
    {
        var step = new Reversal(run, until, completion, retryMessage) { Account = send?.Item.AccountId ?? account, Send = send };
        if (!MatchesMailbox(step)) return;
        lastLabelUndo = null;
        last = step;
        NotifyUndo(message, step, until, noticeSeconds);
        UpdateCommands();
    }

    // The button takes back what its notice names, even while a later change waits.
    private void NotifyUndo(string message, IUndoStep step, long? until = null, int noticeSeconds = 20)
    {
        var send = (step as Reversal)?.Send;
        var button = Action(send?.ActionLabel ?? "Undo", () => Undo(step), quiet: true);
        button.Tag = step;
        if (send != null)
        {
            button.Content = new TextBlock { Text = send.ActionLabel, TextWrapping = TextWrapping.Wrap };
            Name(button, send.ActionLabel, "Z");
        }
        ShowNotice(message, InfoBarSeverity.Informational, button, Math.Min(until ?? long.MaxValue, Now + noticeSeconds));
    }

    // While the editor hands a send to the store, the previous ticket is still
    // current. A generic keyboard/toolbar Undo must never withdraw that message.
    private Task Undo() => finishing ? Task.CompletedTask : Undo(last);

    private async Task Undo(IUndoStep? step)
    {
        if (closing || alone || (step == null && changes.UndoPending)) return;
        if (step is ConversationChange change)
        {
            if (MatchesMailbox(change) && changes.TakeBack(change) is ConversationUndo undo) await TakeBack(undo);
            else if (step == last)
            {
                last = null;
                UpdateCommands();
                Notify("Nothing to undo.");
            }
            return;
        }
        if (acting && step != null) return;
        if (step is not Reversal(var run, var until, var completion, var retryMessage) || step != last || !MatchesMailbox(step) || until <= Now)
        {
            if (step != null && step == last) last = null;
            UpdateCommands();
            Notify("Nothing to undo.");
            return;
        }
        var store = mail;
        acting = true;
        try
        {
            last = null;
            await run();
            if (!closing && store == mail && MatchesMailbox(step)) Notify(completion?.Invoke() ?? Undone);
        }
        catch (Exception e) when (last == null && store == mail && !closing && retryMessage?.Invoke() is string issue)
        {
            if (!MatchesMailbox(step)) return;
            last = step;
            var retry = Action("Retry", () => Undo(step), quiet: true);
            retry.Tag = step;
            ShowNotice(issue + " " + Explain(e), InfoBarSeverity.Error, retry, until);
        }
        finally
        {
            acting = false;
            UpdateCommands();
        }
    }

    // The change can still be on its way. Its undo then waits for the receipt, and does nothing if there is none.
    private async Task TakeBack(ConversationUndo undo)
    {
        bool undone = false;
        await InTurn(undo, async () =>
        {
            var cached = archived;
            archived = null;
            Entry[] current = cached == null ? [] : Rows.ToArray();
            if (cached == null || place != Inbox || Query != "" || !MailShown || panes || detail || composer != null ||
                today != DateTime.Today || !results.Matches(mail, accounts, AccountId, Query) ||
                list.SelectedItems.Count != 1 || Selected?.Thread is not ThreadKey prior ||
                cached.Preview(undo, mail, current) is not Entry[] back)
            {
                var writing = undo.Write();
                UpdateCommands();
                undone = await writing;
                return;
            }

            var hold = pages.Start();
            restoring = undo;
            var pending = undo.Write();
            try
            {
                bool focused = FocusedRow != null;
                // Within a day the restored row takes the place of its successor.
                list.UpdateLayout();
                int at = Array.IndexOf(back, cached.Row);
                double? top = at >= 0 && at + 1 < back.Length && Selected is Entry successor &&
                    back[at + 1].Key == successor.Key && successor.Heading == cached.Row.Heading
                    ? RowTop(successor, visible: true) : null;
                // Undo explicitly focuses the restored row. Do not make an
                // intermediate stop on the previously selected row.
                Merge(back, [cached.Row.Thread!], keepFocus: false);
#if SPOKE_BENCHMARK
                benchmark.Restored();
#endif
                // Reinsertion can rebind the successor's container during layout.
                if (focused) FocusList(cached.Row);
                else list.ScrollIntoView(cached.Row);
                if (top is double y) HoldRow(cached.Row, y, restoreFocus: focused);
                UpdateCommands();
            }
            finally
            {
                try { undone = await pending; }
                finally
                {
                    pages.Finish(hold);
                    if (!undone && restoring == undo)
                        Merge(cached.Rollback(current, Rows), cached.OwnsSelection(Selected, list.SelectedItems.Count) ? [prior] : null,
                            followRestore: ReferenceEquals(FocusedRow, cached.Row));
                }
            }
        });
        if (undone && !closing && undo.Store == mail && undo.Current && !changes.Busy && !undo.Overshadowed)
        {
            if (last is ConversationChange previous && MatchesMailbox(previous) && previous.Notice is string message)
            {
                if (previous.ArchiveNumber == 1) message = "Done 1: " + message;
                NotifyUndo(Undone + " " + message, previous);
                UpdateCommands();
            }
            else Notify(Undone);
        }
    }

    // Drafts deleted from the list. Their text and files are kept until Undo is no longer possible.
    private async Task Discard(DraftRow[] rows)
    {
        if (!await Leave()) return;
        var store = mail;
        var lost = new DiscardUndo(store);
        string? issue = null;
        try
        {
            foreach (var row in rows)
            {
                // A version that the list didn't show stays.
                var draft = await store.OpenDraft(row.AccountId, row.Id, Seen(row.AccountId, row.Id, row.Revision));
                var sender = await store.Identity(draft);
                var asks = await DraftTracking.Read(store, draft);
                if (closing || store != mail) return;
                var session = new DraftSession(store, draft, sender, stored: true);
                try { await session.Discard(); }
                catch (MailException) when (session.DiscardPending)
                {
                    lost.Remember(draft, sender, asks, unconfirmed: true);
                    break;
                }
                lost.Remember(draft, sender, asks);
            }
        }
        catch (Exception e) when (lost.Count > 0)
        {
            issue = "Stopped before finishing the selection. " + Explain(e);
        }
        finally
        {
            await AfterDiscard(store, lost, () => Load(), _ => Load(), issue);
        }
    }

    // The engine may have discarded the only stored copy. A failed refresh
    // must not prevent Undo, even when only part of a selection was removed.
    private async Task AfterDiscard(Mail store, DiscardUndo lost, Func<Task> refresh,
        Func<Draft?, Task> show, string? issue = null)
    {
        if (closing || store != mail) return;
        try { await refresh(); }
        catch (Exception e) when (lost.Count > 0)
        {
            issue ??= "Couldn’t refresh the list. " + Explain(e);
        }
        if (closing || store != mail || lost.Count == 0) return;
        var message = lost.Unconfirmed
            ? "Discard status unknown. Undo checks Drafts before restoring."
            : lost.Count == 1 ? "Draft discarded." : $"{lost.Count} drafts discarded.";
        Offer(issue == null ? message : message + " " + issue, async () =>
        {
            var copy = await lost.Restore();
            if (closing || store != mail) return;
            await show(copy);
        }, completion: () => RestoredDrafts(lost), retryMessage: () => lost.CanRetry ? "Couldn’t finish restoring drafts." : null);
    }

    private static string RestoredDrafts(DiscardUndo lost)
    {
        var message = lost.Restored == 0 ? "" : lost.Detached ? "Restored as new mail in Drafts. " : "Restored to Drafts. ";
        if (lost.Refused > 0)
            message = $"Restored {lost.Restored} of {lost.Count}. Check Drafts and Outbox for changes. ";
        else if (lost.Unchanged > 0)
            message += "The unconfirmed draft was still in Drafts. ";
        if (lost.HadTimes) message += "Set send times and reminders again. ";
        if (!lost.KeptTracking) message += "Check receipt and image settings before sending.";
        return message.TrimEnd();
    }

    private async Task Classify(string? category)
    {
        var keys = Targets.Select(r => r.Thread).OfType<ThreadKey>().Distinct().ToArray();
        foreach (var key in keys) await mail.Classify(key, category);
        await Load(reread: true);
        if (keys.Length > 0) Notify(keys.Length == 1 ? "Category changed." : $"{keys.Length} categories changed.");
    }

    private async Task Label(bool apply)
    {
        var rows = Targets;
        var check = CheckSelection(rows);
        var box = Input("Label");
        if (await Ask(apply ? "Add a label" : "Remove a label", box, apply ? "Add" : "Remove") && box.Text.Trim() is { Length: > 0 } name && check())
            await Change(rows, apply ? $"labeled {name}" : $"no longer labeled {name}", (store, keys) => store.Mutate(keys, Mutation.SetLabel(name, apply)));
    }

    private async Task Summarize()
    {
        if (closing || finishing || dialog != null || !MailShown || Conversation is not ThreadKey key) return;
        var store = mail;
        var editor = composer;
        ConversationVisit? Visit() => ConversationVisit.Of(mail, Conversation, results, viewed);
        // The number of the list changes only once it loads. The folder and search text can be ahead of it.
        var origin = (Visit(), AccountId, place, Query, panes, detail);
        // Claimed before the question about local suggestions, so a newer request also replaces one that still waits for an answer.
        var source = suggestions.Start();
        bool Current() => !closing && !finishing && MailShown && composer == editor && suggestions.Active(source) &&
            origin == (Visit(), AccountId, place, Query, panes, detail) && Scope.Any(a => a.Id == key.AccountId);
        // An open reader that hasn't loaded this conversation shows none of its messages.
        Message[]? OnScreen() => composer != null || !panes && !detail ? null : ReadingThread(store, key) ?
            [.. reader.Children.OfType<History>().SelectMany(h => h.Earlier), .. reader.Children.OfType<Letter>().Select(l => l.Message)] : [];
        try
        {
            if (await Review.Summarize(store, key, () => AllowLocal(key.AccountId, Current), Current, OnScreen, source.Token) is not var (text, sources))
                return;
            if (sources.Length == 0) Notify("There is no text to summarize.");
            else await Show(new() { Title = "Summary", Content = ReviewContent(sources, Theme.Text(text)), CloseButtonText = "Close" });
        }
        // A problem with a conversation that was left is not about what is on screen now.
        catch (Exception) when (!Current()) { }
        finally { suggestions.Finish(source); }
    }
}
