namespace Spoke;

// Owned by the window's dispatcher. An Outbox read can pass a write waiting for the edits
// lane. Keep each decision pending through its receipt, including Undo's lost-answer check.
internal sealed class OutboxEdits
{
    private readonly HashSet<Task<string?>> pending = [];
    public bool Busy => pending.Count != 0;

    // Capture before dismissing dialogs or waiting for other edits. A refusal during either
    // wait belongs to this close attempt, but must not block a later one.
    public async Task<string?> Drain()
    {
        var issues = await Task.WhenAll(pending);
        return issues.FirstOrDefault(issue => issue != null);
    }

    public async Task<bool> CanClose(Func<Task> settle, Func<Task<bool>> ready, Action<string> warn)
    {
        var edits = Drain();
        await settle();
        if (await edits is not string issue) return await ready();
        warn(issue);
        return false;
    }

    private async Task<T> Track<T>(Func<Task<T>> edit, Func<Exception, string> problem)
    {
        var result = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending.Add(result.Task);
        string? issue = null;
        try { return await edit(); }
        catch (Exception e)
        {
            issue = problem(e);
            throw;
        }
        finally
        {
            pending.Remove(result.Task);
            result.SetResult(issue);
        }
    }

    public static string UndoIssue(SendUndo undo) => undo.Late ? "Too late to undo. Check Outbox and Sent."
        : "Undo status unknown. Check Drafts, Outbox and Sent before sending again.";

    public Task<Draft> Undo(SendUndo undo) => Track(undo.Withdraw, _ => UndoIssue(undo));

    public Task<Draft> Cancel(Mail store, Outgoing item, Func<Task<bool>>? verify = null) => Track(async () =>
    {
        if (verify != null && !await verify()) throw new MailException("conflict");
        return await store.CancelSend(item);
    }, _ => "Couldn’t confirm cancellation. Check Drafts, Outbox and Sent.");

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
        }, TimeIssue);

    public Task<bool> Abandon(Mail store, Outgoing item, string internetId, Func<Task<bool>> confirm) => Track(async () =>
    {
        if (!await confirm()) return false;
        await store.Abandon(item.AccountId, item.DraftId, internetId);
        return true;
    }, _ => "Couldn’t confirm the return to Drafts. Check Drafts, Outbox and Sent.");

    public Task Retry(Mail store, string account) => Track(async () =>
    {
        await store.Retry(account);
        return true;
    }, _ => "Couldn’t confirm the retry. Check Outbox and account settings.");
}
