using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// What commands do to conversations, and how to take it back.
internal sealed partial class Workspace
{
    private (Func<Task> Run, long? Until, Func<string>? Completion)? last;
    private bool acting;

    private Task Archive() => Archive(Targets);
    private Task Archive(Entry[] rows) => Change(rows, "archived", keys => mail.Mutate(keys, Mutation.Archive), leaves: true);
    private Task Trash() => Trash(Targets);
    private Task Trash(Entry[] rows) => rows.Length > 0 && rows.All(r => r.Source is DraftRow) ? Discard([.. rows.Select(r => (DraftRow)r.Source)])
        : Change(rows, "moved to trash", keys => mail.Mutate(keys, Mutation.Trash), leaves: true);
    private Task ToInbox() => Change(Targets, "moved to the inbox", keys => mail.Mutate(keys, Mutation.MoveTo("inbox")));

    private static string StarLabel(Entry[] rows) => rows.Length > 0 && rows.All(r => r.Starred) ? "Remove star" : "Star";
    private Task ToggleStar() => ToggleStar(Targets);
    private Task ToggleStar(Entry[] rows)
    {
        bool on = rows.Any(r => !r.Starred);
        return Change(rows, on ? "starred" : "no longer starred", keys => mail.Mutate(keys, Mutation.Star(on)));
    }

    private static string ReadLabel(Entry[] rows) => rows.Any(r => r.Unread) ? "Mark as read" : "Mark as unread";
    private Task ToggleRead() => ToggleRead(Targets);
    private Task ToggleRead(Entry[] rows)
    {
        bool read = rows.Any(r => r.Unread);
        return Change(rows, read ? "marked as read" : "marked as unread", keys => mail.Mutate(keys, Mutation.Read(read)));
    }

    // Menus cannot share their items, so each one gets its own.
    private MenuFlyoutItem[] SnoozeChoices() =>
    [
        Choice("For an hour", () => Snooze(DateTime.Now.AddHours(1))),
        Choice("Until tomorrow morning", () => Snooze(DateTime.Today.AddDays(1).AddHours(9))),
        // The Monday after today, which is a week away on a Monday.
        Choice("Until next Monday", () => Snooze(DateTime.Today.AddDays(7 - ((int)DateTime.Today.DayOfWeek + 6) % 7).AddHours(9))),
        Choice("Choose a time…", SnoozeUntil)
    ];

    private MenuFlyoutItem[] CategoryChoices() => [.. new (string Name, string? Category)[]
    {
        ("Important", "important"), ("Needs reply", "needsReply"), ("Waiting", "waiting"), ("Newsletters", "newsletters"), ("Other", "other"),
        ("Choose automatically", null)
    }.Select(c => Choice(c.Name, () => Classify(c.Category)))];

    private MenuFlyoutItem[] LabelChoices() => [Choice("Add a label…", () => Label(true)), Choice("Remove a label…", () => Label(false)),
        Choice("Local labels and exceptions…", LocalLabels)];

    private async Task SnoozeUntil()
    {
        if (await ChooseTime("Snooze until") is long at) await Snooze(DateTimeOffset.FromUnixTimeSeconds(at).LocalDateTime);
    }

    private Task Snooze(DateTime until)
    {
        long at = new DateTimeOffset(until).ToUnixTimeSeconds();
        return Change(Targets, "snoozed until " + When(at), keys => mail.Snooze(keys, at), leaves: true);
    }

    // Rows that leave the list go at once. If the change fails, the reload brings them back.
    private async Task Change(Entry[] rows, string done, Func<ThreadKey[], Task<Receipt>> apply, bool leaves = false)
    {
        var keys = rows.Select(r => r.Thread).OfType<ThreadKey>().Distinct().ToArray();
        if (keys.Length == 0) { Notify("Select a message first."); return; }
        // A draft on the page gives way. One beside the list can stay open.
        if (acting || (composer != null && !panes && !await Leave())) return;
        acting = true;
        CancellationTokenSource? hold = null;
        try
        {
            if (leaves && place == Inbox && Query == "")
            {
                // Don't let a waiting sync put the row back while the edit is queued.
                hold = pages.Start();
                var gone = rows.Select(r => r.Key).ToHashSet();
                Merge(Rows.Where(r => !gone.Contains(r.Key)));
                if (panes && composer == null) _ = Run(() => Read(Selected));
            }
            if (leaves && detail && !panes) Return();
            var result = await apply(keys);
            if (result.Changed == 0) { Notify("Nothing to change."); return; }
            OfferChange(result, keys, done);
        }
        finally
        {
            if (hold != null) pages.Finish(hold);
            acting = false;
            await Load(reread: !leaves);
        }
    }

    private void OfferChange(Receipt result, ThreadKey[] keys, string done)
    {
        var store = mail;
        Offer(result.Changed == 1 ? $"Conversation {done}." : $"{result.Changed} conversations {done}.", async () =>
        {
            await store.Undo(result.ReceiptId);
            if (store == mail) await Load(reread: true, restore: keys);
        });
    }

    // The notice goes away by itself. Undo stays on its key and in the menus until something replaces it or its time is over.
    private void Offer(string message, Func<Task> run, long? until = null, Func<string>? completion = null)
    {
        lastLabelUndo = null;
        last = (run, until, completion);
        Notify(message, action: "Undo", run: Undo, until: Math.Min(until ?? long.MaxValue, Now + 20));
        UpdateCommands();
    }

    private async Task Undo()
    {
        if (acting) return;
        if (last is not (var run, var until, var completion) || until <= Now)
        {
            last = null;
            UpdateCommands();
            Notify("Nothing to undo.");
            return;
        }
        acting = true;
        try
        {
            last = null;
            await run();
            Notify(completion?.Invoke() ?? "Undone.");
        }
        finally
        {
            acting = false;
            UpdateCommands();
        }
    }

    // Drafts deleted from the list. Their text and files are kept until Undo is no longer possible.
    private async Task Discard(DraftRow[] rows)
    {
        if (!await Leave()) return;
        var lost = new List<(Draft Draft, string Sender, TrackingSettings? Asks)>();
        try
        {
            foreach (var row in rows)
            {
                // A version that the list didn't show stays.
                var draft = await mail.OpenDraft(row.AccountId, row.Id, Seen(row.AccountId, row.Id, row.Revision));
                var sender = await mail.Identity(draft);
                var asks = await DraftTracking.Read(mail, draft);
                await mail.Discard(row.AccountId, row.Id, draft.Revision);
                lost.Add((draft, sender, asks));
            }
        }
        finally
        {
            await Load();
            bool detached = false;
            if (lost.Count > 0) Offer(lost.Count == 1 ? "Draft discarded." : $"{lost.Count} drafts discarded.", async () =>
            {
                bool kept = true;
                foreach (var (draft, sender, asks) in lost)
                {
                    var copy = await DraftSession.Recreate(mail, draft, sender);
                    detached |= draft.ThreadId != null && copy.ThreadId == null;
                    kept &= await DraftTracking.Restore(mail, copy, asks);
                }
                await Load();
                if (!kept) throw new MailException("trackingLost");
            }, completion: () => RestoredDrafts(detached, lost.Any(i => i.Draft.SendAt != null || i.Draft.RemindAt != null)));
        }
    }

    private static string RestoredDrafts(bool detached, bool timing) =>
        (detached ? "Restored as new mail in Drafts." : "Restored to Drafts.") +
        (timing ? " Set send times and reminders again." : "");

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
        var box = Input("Label");
        if (await Ask(apply ? "Add a label" : "Remove a label", box, apply ? "Add" : "Remove") && box.Text.Trim() is { Length: > 0 } name)
            await Change(rows, apply ? $"labeled {name}" : $"no longer labeled {name}", keys => mail.Mutate(keys, Mutation.SetLabel(name, apply)));
    }

    private async Task DismissReminder()
    {
        if (Targets is not [{ Source: Reminder reminder } row]) return;
        await mail.Dismiss(row.Key.Account, reminder.DraftId);
        CheckAlerts();
        if (!panes) Return();
        await Load();
        Notify("Reminder dismissed.");
    }

    private async Task Summarize()
    {
        if (Conversation is not ThreadKey key || !await AllowLocal(key.AccountId)) return;
        var source = suggestions.Start();
        try
        {
            var messages = await mail.Thread(key, source.Token);
            var result = await mail.Summary(key, source.Token);
            var sources = Review.Sources(result, messages);
            if (suggestions.Active(source) && Conversation == key)
                await Show(new() { Title = "Summary", Content = ReviewContent(sources, Theme.Text(result.Text)), CloseButtonText = "Close" });
        }
        finally { suggestions.Finish(source); }
    }
}
