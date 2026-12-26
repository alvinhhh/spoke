namespace Spoke;

// One Undo may cover several drafts. Retain each request until we know its
// outcome so that a lost response cannot duplicate a draft or reset an edit.
public sealed class DiscardUndo(Mail mail)
{
    private sealed record Item(Draft Draft, string Sender, TrackingSettings? Settings, bool Unconfirmed)
    {
        public readonly string Key = Guid.NewGuid().ToString("N");
    }

    private readonly Queue<Item> pending = new();
    public bool CanRetry { get; private set; }
    public bool Detached { get; private set; }
    public bool HadTimes { get; private set; }
    public bool KeptTracking { get; private set; } = true;
    public int Count { get; private set; }
    public int Restored { get; private set; }
    public int Unchanged { get; private set; }
    public int Refused { get; private set; }
    public bool Unconfirmed { get; private set; }

    public void Remember(Draft draft, string sender, TrackingSettings? settings, bool unconfirmed = false)
    {
        pending.Enqueue(new(draft with { Attachments = [.. draft.Attachments] }, sender, settings, unconfirmed));
        Unconfirmed |= unconfirmed;
        Count++;
    }

    // When neither the discard nor the read-back answered, Undo first checks
    // whether the original is still there. It never tries to delete it again.
    private async Task<bool> Missing(Draft draft)
    {
        try
        {
            var live = await mail.OpenDraft(draft.AccountId, draft.Id);
            if (live.Id != draft.Id || live.AccountId != draft.AccountId) throw new MailException("wrongAccount");
            return false;
        }
        catch (MailException e) when (e.Code == "unavailable") { return true; }
    }

    // The workspace serializes Undo. Retry only unconfirmed copies, skipping
    // an item the store refuses so an unrelated draft can still be restored.
    public async Task<Draft?> Restore()
    {
        CanRetry = false;
        if (pending.Count == 0) throw new MailException("changed");
        Draft? last = null;
        while (pending.TryPeek(out var item))
        {
            try
            {
                if (item.Unconfirmed && !await Missing(item.Draft))
                {
                    Unchanged++;
                    pending.Dequeue();
                    continue;
                }
                last = await mail.RecoverDraft(item.Draft, item.Sender, item.Key, item.Settings, undoDiscard: true);
            }
            catch (MailException e) when (e.Code is "wrongAccount" or "senderUnavailable" or "conflict" or "invalid" or "tooLarge")
            {
                Refused++;
                pending.Dequeue();
                continue;
            }
            catch (Exception e) when (e is not (ObjectDisposedException or OperationCanceledException))
            {
                CanRetry = true;
                throw;
            }
            pending.Dequeue();
            Restored++;
            HadTimes |= item.Draft.SendAt != null || item.Draft.RemindAt != null;
            Detached |= item.Draft.ThreadId != null && last.ThreadId == null;
            // A replay can return a draft somebody has edited since recovery.
            // Report a difference without writing over their choice.
            try { KeptTracking &= item.Settings != null && await DraftTracking.Read(mail, last) == item.Settings; }
            catch (Exception e) when (e is not (ObjectDisposedException or OperationCanceledException))
            {
                KeptTracking = false;
            }
        }
        return last;
    }
}
