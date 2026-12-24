namespace Spoke;

public static class Review
{
    public static void CheckIdentity(Draft draft, Account account, string? threadId)
    {
        if (draft.AccountId != account.Id || draft.ThreadId != threadId || string.IsNullOrEmpty(draft.Id))
            throw new MailException("wrongAccount");
    }

    // Every source must be a message the reader can open in this thread. One unknown source fails the whole suggestion.
    public static Message[] Sources(Suggestion suggestion, Message[] thread)
    {
        var ids = suggestion.SourceIds.Distinct().ToArray();
        var found = thread.Where(m => ids.Contains(m.Id)).ToArray();
        return found.Length == ids.Length ? found : throw new MailException("conflict");
    }

    public static bool CanApply(Draft original, Draft current, Suggestion suggestion,
        Message[] before, Message[] latest, long now) =>
        original.Id == current.Id && original.AccountId == current.AccountId && original.ThreadId == current.ThreadId &&
        current.Revision == original.Revision && suggestion.Revision == current.Revision &&
        !(suggestion.ExpiresAt <= now) && (current.ThreadId == null) == (latest.Length == 0) &&
        latest.All(m => m.AccountId == current.AccountId && m.ThreadId == current.ThreadId) &&
        before.Select(m => (m.Id, m.Revision, m.Body)).SequenceEqual(latest.Select(m => (m.Id, m.Revision, m.Body))) &&
        suggestion.SourceIds.All(id => latest.Any(m => m.Id == id));
}

public static class Composition
{
    // Only replies stay in their thread. A forward starts a new conversation, so the engine returns it without one.
    public static async Task<Draft?> Start(Mail mail, Account account, ComposeMode mode, string? threadId,
        string? sender, Func<string[], Task<string?>> choose)
    {
        while (true)
        {
            try
            {
                var draft = await mail.Compose(account.Id, mode, threadId, sender);
                Review.CheckIdentity(draft, account, mode is ComposeMode.Reply or ComposeMode.ReplyAll ? threadId : null);
                return draft;
            }
            catch (MailException e) when (e.Code == "chooseSender" && sender == null)
            {
                sender = await choose([account.Email, .. account.Aliases]);
                if (sender == null) return null;
            }
        }
    }
}

public static class Attachments
{
    // Encoded as mail, 18 MB stays under the 25 MB message limit that Gmail applies.
    public const long Limit = 18_000_000;

    public static long Size(Attachment file) =>
        file.Data.Length / 4 * 3L - (file.Data.EndsWith("==") ? 2 : file.Data.EndsWith('=') ? 1 : 0);
    public static long Size(Draft draft) => draft.Attachments.Sum(Size);
    public static void Check(Draft draft, long adding = 0)
    {
        if (adding < 0 || Size(draft) + adding > Limit) throw new MailException("tooLarge");
    }
}

// Each request owns its CTS until all awaited work, including cancellation, has returned.
// Access from the window dispatcher only.
public sealed class QuerySlot
{
    private CancellationTokenSource? current;
    public CancellationTokenSource Start()
    {
        Cancel();
        return current = new();
    }
    public void Cancel()
    {
        var previous = current;
        current = null;
        previous?.Cancel();
    }
    public bool Active(CancellationTokenSource source) => source == current && !source.IsCancellationRequested;
    public void Finish(CancellationTokenSource source)
    {
        if (source == current) current = null;
        source.Dispose();
    }
}
