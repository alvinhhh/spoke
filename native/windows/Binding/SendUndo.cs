namespace Spoke;

// Takes back one queued message before it leaves. The ticket names this send alone: the same draft can be
// withdrawn and queued again, so its ID never stands in for the ticket. Nothing here queues or sends.
public sealed class SendUndo(Mail mail, Outgoing queued, Draft sent, Func<long> clock, int undoSeconds = Appearance.DefaultUndoSeconds)
{
    // A message scheduled for later can still be edited from Outbox when this is over.
    public const int ScheduledSeconds = 20;
    public string ActionLabel => sent.SendAt == null ? "Undo send" : "Cancel and edit";
    // A message sent now keeps the delay it was sent with, whatever Settings says later.
    public int Seconds { get; } = sent.SendAt != null ? ScheduledSeconds : undoSeconds;

    private readonly long started = clock();
    private bool working, closed, unanswered;
    public Mail Store => mail;
    public Outgoing Item => queued;
    public bool Matches(Outgoing item) => Offered && queued.AccountId == item.AccountId
        && queued.DraftId == item.DraftId && queued.Ticket == item.Ticket;
    public long Until => Math.Min(queued.Due, started + Seconds);
    // Without a ticket this send can't be told from a later one of the same draft.
    public bool Offered => queued.Due > started && !string.IsNullOrWhiteSpace(queued.Ticket);
    // The store refused: the message is being delivered, or was taken back somewhere else.
    public bool Late { get; private set; }
    // The last try got no answer, and there is still time for another with the same ticket.
    public bool CanRetry { get; private set; }

    // Credentials can change while Undo is visible. Only the text may
    // change. Withdrawal and expiry always refer to the original ticket.
    private bool held = queued.AwaitsSignIn;

    public string Notice(Func<long, string> when) =>
        (queued with { NeedsSignIn = held }).QueuedNotice(sent.SendAt != null, queued.DoneAfterSend, when) +
        (sent.SendAt != null ? " Edit in Outbox." : "");

    public bool UpdateSignIn(IEnumerable<Outgoing> outbox)
    {
        if (!Offered || working || closed || unanswered || CanRetry || clock() >= Until) return false;
        var current = outbox.FirstOrDefault(Matches);
        if (current is not { State: "queued" } || current.Due != queued.Due || current.AwaitsSignIn == held) return false;
        held = current.AwaitsSignIn;
        return true;
    }

    public async Task<Draft> Withdraw()
    {
        if (working || closed || !Offered) throw new MailException("changed");
        CanRetry = false;
        working = true;
        try
        {
            if (clock() >= Until) throw new MailException("conflict");
            var draft = await mail.CancelSend(queued);
            closed = true;
            return draft;
        }
        catch (Exception e) when (e is not (ObjectDisposedException or OperationCanceledException))
        {
            bool refused = e is MailException { Code: "conflict" or "uncertain" };
            // A refusal settles it, unless an earlier try may have withdrawn the message without its answer arriving.
            if (refused && !unanswered)
            {
                closed = Late = true;
                throw;
            }
            // The ticket's own state, never the draft's, says what became of this send.
            var state = await Ask(() => mail.SendState(queued));
            if (state == "withdrawn")
            {
                closed = true;
                // Opened only exactly as it was sent. A different version is somebody else's work.
                var found = await Ask(() => mail.OpenDraft(queued.AccountId, queued.DraftId));
                if (found?.Matches(sent) == true) return found;
                throw;
            }
            unanswered = state == null;
            closed = refused || state is not (null or "queued" or "failed");
            Late = closed && !unanswered;
            CanRetry = !closed && clock() < Until;
            throw;
        }
        finally { working = false; }
    }

    private static async Task<T?> Ask<T>(Func<Task<T>> read) where T : class
    {
        try { return await read(); }
        catch (Exception e) when (e is not (ObjectDisposedException or OperationCanceledException)) { return null; }
    }
}
