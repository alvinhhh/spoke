namespace Spoke;

// Owned by the window's dispatcher. An Outbox read can pass a write waiting for the edits
// lane. Keep each decision pending through its receipt, including Undo's lost-answer check.
internal sealed class OutboxEdits
{
    internal readonly record struct Receipt(string? Issue = null, int Drafts = 0, bool TimeChanged = false)
    {
        public string Message(string? editorIssue = null)
        {
            string? draft = Drafts switch
            {
                0 => null,
                1 => "Message moved to Drafts.",
                _ => $"{Drafts} messages moved to Drafts."
            };
            string? time = TimeChanged ? "Send time updated." : null;
            return string.Join(" ", new[] { Issue, draft, time, editorIssue }.Where(text => text != null));
        }
    }

    private readonly HashSet<Task<Receipt>> pending = [];
    private int reopening;
    public bool Busy => pending.Count != 0;

    // Capture before dismissing dialogs or waiting for other edits. A refusal during either
    // wait belongs to this close attempt, but must not block a later one.
    public async Task<Receipt> Drain()
    {
        var results = await Task.WhenAll(pending);
        var issues = results.Select(r => r.Issue).OfType<string>().Distinct().ToArray();
        return new(issues.Length == 0 ? null : string.Join(" ", issues), results.Sum(r => r.Drafts),
            results.Any(r => r.TimeChanged));
    }

    public async Task<bool> CanClose(Func<Task> settle, Func<Task<bool>> ready, Action<Receipt> onEdits)
    {
        // A withdrawal can already be committed while the editor waits on the sender
        // or a refreshed list. Include it without making shutdown wait for the UI.
        var opening = reopening;
        var edits = Drain();
        await settle();
        var result = await edits;
        // While closing, normal continuations skip reopening the editor.
        // Keep the receipt in case the user cancels a later close prompt.
        onEdits(result with { Drafts = result.Drafts + opening });
        return result.Issue == null && await ready();
    }

    // Read every mailbox after pending edits settle. Keeping the window open can help
    // a queued send at any time, but cannot resolve a missing sign-in.
    public static async Task<bool> ConfirmExit(Mail store, Func<int, long, Task<bool>> confirm)
    {
        var waiting = (await store.Outbox()).Where(item => item.State == "queued" && !item.NeedsSignIn).ToArray();
        return waiting.Length == 0 || await confirm(waiting.Sum(item => item.Messages), waiting.Min(item => item.Due));
    }

    private async Task<T> Track<T>(Func<Task<T>> edit, Func<Exception, string> problem, Func<T, Receipt>? success = null,
        Func<T, Task>? reopen = null)
    {
        var result = new TaskCompletionSource<Receipt>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending.Add(result.Task);
        Receipt receipt = default;
        T value;
        try
        {
            value = await edit();
            if (success != null) receipt = success(value);
        }
        catch (Exception e)
        {
            receipt = new(problem(e));
            throw;
        }
        finally
        {
            pending.Remove(result.Task);
            result.SetResult(receipt);
        }
        if (receipt.Drafts != 0 && reopen != null)
        {
            reopening += receipt.Drafts;
            try { await reopen(value); }
            finally { reopening -= receipt.Drafts; }
        }
        return value;
    }

    public static string UndoIssue(SendUndo undo) => undo.Late ? "Too late to undo. Check Outbox and Sent."
        : "Undo status unknown. Check Drafts, Outbox and Sent before sending again.";

    public Task<Draft> Undo(SendUndo undo, Func<Draft, Task>? reopen = null) =>
        Track(undo.Withdraw, _ => UndoIssue(undo), _ => new(Drafts: 1), reopen);

    public Task<Draft> Cancel(Mail store, Outgoing item, Func<Task<bool>>? verify = null, Func<Draft, Task>? reopen = null) => Track(async () =>
    {
        if (verify != null && !await verify()) throw new MailException("conflict");
        return await store.CancelSend(item);
    }, _ => "Couldn’t confirm cancellation. Check Drafts, Outbox and Sent.", _ => new(Drafts: 1), reopen);

    public static string TimeIssue(Exception e) => e switch
    {
        MailException { Code: "invalid" } => "Send time not changed. Choose a later time, before the message’s follow-up reminder.",
        MailException { Code: "conflict" or "uncertain" } => "Send time not changed. The message is already sending or was changed. Check Outbox and Sent.",
        _ => "Couldn’t confirm the new send time. Check Outbox and Sent."
    };

    public Task<Outgoing?> ChangeTime(Mail store, Outgoing item, Func<Task<long?>> choose, Func<Task<bool>>? verify = null) =>
        Track<Outgoing?>(async () =>
        {
            if (await choose() is not long at || at == item.Due) return null;
            if (verify != null && !await verify()) throw new MailException("conflict");
            return await store.RescheduleSend(item, at);
        }, TimeIssue, moved => new(TimeChanged: moved != null));

    public Task<bool> Abandon(Mail store, Outgoing item, string internetId, Func<Task<bool>> confirm, Func<Task>? reopen = null) => Track(async () =>
    {
        if (!await confirm()) return false;
        await store.Abandon(item.AccountId, item.DraftId, internetId);
        return true;
    }, _ => "Couldn’t confirm the return to Drafts. Check Drafts, Outbox and Sent.", changed => new(Drafts: changed ? 1 : 0),
        reopen == null ? null : _ => reopen());

    public Task Retry(Mail store, string account) => Track(async () =>
    {
        await store.Retry(account);
        return true;
    }, _ => "Couldn’t confirm the retry. Check Outbox and account settings.");
}
