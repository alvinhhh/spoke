namespace Spoke;

public static class Review
{
    public static void CheckIdentity(Draft draft, Account account, string? threadId)
    {
        if (draft == null || draft.AccountId != account.Id || draft.ThreadId != threadId || string.IsNullOrWhiteSpace(draft.Id))
            throw new MailException("wrongAccount");
    }

    // Every source must be a message the reader can open in this thread. One unknown source fails the whole suggestion.
    public static Message[] Sources(Suggestion suggestion, Message[] thread)
    {
        var ids = suggestion.SourceIds.Distinct().ToArray();
        var found = thread.Where(m => ids.Contains(m.Id)).ToArray();
        return found.Length == ids.Length ? found : throw new MailException("conflict");
    }

    // A command from the list needs a snapshot. An open reader already has one.
    public static async Task<(string Text, Message[] Sources)?> Summarize(Mail mail, ThreadKey key, Func<Task<bool>> allow,
        Func<bool> current, Func<Message[]?> shown, CancellationToken ct)
    {
        if (!current() || !await allow() || !current()) return null;
        var before = shown() ?? await mail.Thread(key, ct);
        if (!current()) return null;
        if (before.Length == 0 || before.Any(m => (m.AccountId, m.ThreadId) != (key.AccountId, key.ThreadId)))
            throw new MailException("conflict");
        var summary = await mail.Summary(key, ct, before);
        if (!current()) return null;
        // A body may have finished downloading without a revision change.
        var latest = await mail.Thread(key, ct);
        if (!current()) return null;
        var visible = shown() ?? latest;
        if (!SameMail(before, latest) || !SameMail(visible, latest)) throw new MailException("conflict");
        return (summary.Text, Cited(summary, key, visible));
    }

    // Summaries leave out unsent mail. Read and star changes give a message a new revision, but not a new text.
    private static bool SameMail(Message[] a, Message[] b)
    {
        static IEnumerable<(string, string, string, string, long, string)> Sent(Message[] messages) => messages
            .Where(m => !m.IsUnsent())
            .Select(m => (m.AccountId, m.ThreadId, m.Id, m.From, m.At, m.Body));
        return Sent(a).SequenceEqual(Sent(b));
    }

    public static Message[] Cited(Suggestion summary, ThreadKey key, Message[] thread)
    {
        var sources = (summary.Facts ?? []).Select(f => f.Source).Distinct().ToArray();
        var found = thread.Where(m => !m.IsUnsent() && sources.Contains(new SummarySource(m.AccountId, m.ThreadId, m.Id, m.Revision))).ToArray();
        return (summary.Text.Length == 0) == (sources.Length == 0) &&
            sources.All(s => s != null && (s.AccountId, s.ThreadId) == (key.AccountId, key.ThreadId)) && found.Length == sources.Length &&
            sources.Select(s => s.MessageId).ToHashSet().SetEquals(summary.SourceIds) ? found : throw new MailException("conflict");
    }

    public static bool CanApply(Draft original, Draft current, Suggestion suggestion,
        Message[] before, Message[] latest, long now) =>
        original.Id == current.Id && original.AccountId == current.AccountId && original.ThreadId == current.ThreadId &&
        current.Revision == original.Revision && suggestion.Revision == current.Revision &&
        !(suggestion.ExpiresAt <= now) && (current.ThreadId == null) == (latest.Length == 0) &&
        latest.All(m => m.AccountId == current.AccountId && m.ThreadId == current.ThreadId) &&
        before.Select(m => (m.AccountId, m.ThreadId, m.Id, m.Revision, m.Body))
            .SequenceEqual(latest.Select(m => (m.AccountId, m.ThreadId, m.Id, m.Revision, m.Body))) &&
        suggestion.SourceIds.All(id => latest.Any(m => m.Id == id));
}

public static class Composition
{
    public const int DraftPageSize = 20;
    public const int LastDraftOffset = 10000;

    // Probe without reading text. After a choice was needed, even a page with only one row needs an explicit selection.
    public static async Task<Draft?> ThreadDraft(Mail mail, ThreadKey key,
        Func<DraftPage, int, Task<(DraftRow? Selected, int Move)>> choose, Func<ReplyStart, Task<bool>> approve,
        Func<DraftRow, bool> current, CancellationToken ct)
    {
        var probe = await mail.ThreadDrafts(key, 2, ct: ct);
        if (probe.Rows.Length == 0) throw new MailException("conflict");
        bool single = !probe.More && probe.Rows.Length == 1;
        var row = probe.Rows[0];
        if (!single)
        {
            int offset = 0;
            while (true)
            {
                var page = await mail.ThreadDrafts(key, DraftPageSize, offset, ct, includePreview: true);
                ct.ThrowIfCancellationRequested();
                if (page.Rows.Length == 0) throw new MailException("conflict");
                var (selected, move) = await choose(page, offset);
                ct.ThrowIfCancellationRequested();
                if (move == 0)
                {
                    if (selected == null) return null;
                    if (!page.Rows.Contains(selected)) throw new MailException("conflict");
                    row = selected;
                    break;
                }
                if (move == 1 && page.More && offset < LastDraftOffset) offset += DraftPageSize;
                else if (move == -1 && offset > 0) offset -= DraftPageSize;
                else throw new MailException("conflict");
            }
        }
        async Task<ReplyStart> Read()
        {
            ct.ThrowIfCancellationRequested();
            if (!current(row)) throw new MailException("changed");
            var start = await mail.OpenThreadDraft(key, row, single, ct);
            ct.ThrowIfCancellationRequested();
            if (!current(row)) throw new MailException("changed");
            return start;
        }
        var opened = await Read();
        if (!opened.RecipientsChanged && !row.HasCc && !row.HasBcc && opened.ReplyContext?.ParentVerified != false)
            return opened.Draft;
        if (!await approve(opened)) return null;
        // The sending address and the message used for comparison can change without a draft edit.
        var after = await Read();
        if (after.RecipientsChanged != opened.RecipientsChanged || after.ReplyContext != opened.ReplyContext ||
            !after.Draft.Matches(opened.Draft)) throw new MailException("conflict");
        return after.Draft;
    }

    // Only replies stay in their thread. A forward starts a new conversation, so the engine returns it without one.
    public static async Task<Draft?> Start(Mail mail, Account account, ComposeMode mode, string? threadId,
        string? sender, Func<string[], Task<string?>> choose, ComposeSource? expectedSource = null)
    {
        var draft = await From(mail, account, sender, choose, from => mail.Compose(account.Id, mode, threadId, from, expectedSource));
        if (draft != null)
        {
            Review.CheckIdentity(draft, account, mode is ComposeMode.Reply or ComposeMode.ReplyAll ? threadId : null);
            if (draft.Revision != 0) throw new MailException("conflict");
        }
        return draft;
    }

    // Continues the saved reply to this message, or starts one. Asks first if the saved one goes to other people,
    // or if the conversation may already have another reply. Only a yes to that (another) starts a new one.
    // The result says which of the two it is. The revision alone doesn't, because a saved reply can still have revision 0.
    public static async Task<ReplyStart?> Reply(Mail mail, Account account, ComposeMode mode, string threadId,
        string? sender, Func<string[], Task<string?>> choose, Func<Task<SavedReply>> ask, Func<ReplyWarning, Task<bool>> another,
        ComposeSource? expectedSource = null)
    {
        // An address chosen here also applies to a new reply.
        async Task<string?> Remember(string[] addresses) => sender = await choose(addresses);
        async Task<ReplyStart?> New() =>
            await Start(mail, account, mode, threadId, sender, choose, expectedSource) is Draft fresh ? new(fresh, false, false) : null;
        var start = await From(mail, account, sender, Remember, from => mail.BeginReply(account.Id, mode, threadId, from, expectedSource));
        if (start == null) return null;
        Review.CheckIdentity(start.Draft, account, threadId);
        if (!start.Resumed && start.Draft.Revision != 0) throw new MailException("conflict");
        if (start.OtherReply is string other)
        {
            if (start.Resumed || start.RecipientsChanged) throw new MailException("conflict");
            return await another(ReplyWarning.For(other)) ? await New() : null;
        }
        if (!start.RecipientsChanged) return start;
        if (!start.Resumed) throw new MailException("conflict");
        switch (await ask())
        {
            case SavedReply.Continue:
                // The answer was about this version. Mail that arrived or a draft that changed meanwhile needs a new look.
                ReplyStart again;
                try { again = await mail.BeginReply(account.Id, mode, threadId, sender, expectedSource); }
                catch (MailException e) when (e.Code == "chooseSender") { throw new MailException("conflict"); }
                var before = start.Draft;
                var after = again.Draft;
                if (!again.Resumed || again.OtherReply != null || (after.Id, after.Revision, after.AccountId, after.ThreadId) !=
                    (before.Id, before.Revision, account.Id, threadId) ||
                    (after.To, after.Cc, after.Bcc) != (before.To, before.Cc, before.Bcc))
                    throw new MailException("conflict");
                return again;
            case SavedReply.New: return await New();
            default: return null;
        }
    }

    // Null means that no address was chosen.
    private static async Task<T?> From<T>(Mail mail, Account account, string? sender, Func<string[], Task<string?>> choose,
        Func<string?, Task<T>> call) where T : class
    {
        while (true)
        {
            try { return await call(sender); }
            catch (MailException e) when (e.Code == "chooseSender" && sender == null)
            {
                sender = await choose((await mail.SenderOptions(account)).Addresses);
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

    // A file can grow after its size was checked, so reading stops at the limit too.
    internal static async Task<string> Read(Stream input, CancellationToken ct)
    {
        using var bytes = new MemoryStream();
        var part = new byte[81_920];
        while (await input.ReadAsync(part, ct) is > 0 and var count)
        {
            if (bytes.Length + count > Limit) throw new MailException("tooLarge");
            bytes.Write(part, 0, count);
        }
        return Convert.ToBase64String(bytes.GetBuffer(), 0, (int)bytes.Length);
    }
}

// A file someone chose to attach. Nothing of it has been read yet.
public sealed record IncomingFile(string Name, string Type, Func<CancellationToken, Task<long>> Size, Func<CancellationToken, Task<Stream>> Open);

// The chosen files that are not in the draft. Without a failure, someone canceled the rest.
public sealed record AddedFiles(IncomingFile[] Missing, Exception? Failure = null);

// Each request owns its CTS until all awaited work, including cancellation, has returned.
// Access from the window dispatcher only.
public sealed class QuerySlot
{
    private CancellationTokenSource? current;
    private TaskCompletionSource? idle;
    public CancellationTokenSource Start()
    {
        var previous = current;
        var request = current = new CancellationTokenSource();
        previous?.Cancel();
        return request;
    }
    public void Cancel()
    {
        var previous = current;
        Release();
        previous?.Cancel();
    }

    // A superseded request may complete synchronously inside Cancel. Wait for
    // the slot to clear and let the dispatcher finish replacing the row first.
    public bool IsIdle => current == null;
    public async Task<bool> WaitForIdle(Func<bool> active)
    {
        while (active())
        {
            if (IsIdle) return true;
            await (idle ??= new(TaskCreationOptions.RunContinuationsAsynchronously)).Task;
        }
        return false;
    }

    // All callers run on the UI thread. A background refresh must not cancel
    // a page the person just requested, including the wait after a keypress.
    public async Task<bool> RefreshWhenIdle(Func<bool> active, Func<Task<bool>> reload)
    {
        // A newer foreground page may also take over while the refresh is
        // already fetching. Retry after it finishes, unless the store left.
        while (active())
        {
            if (!IsIdle) await WaitForIdle(active);
            else if (await reload()) return true;
        }
        return false;
    }

    private void Release()
    {
        current = null;
        idle?.TrySetResult();
        idle = null;
    }
    public bool Active(CancellationTokenSource source) => source == current && !source.IsCancellationRequested;
    public void Finish(CancellationTokenSource source)
    {
        if (source == current) Release();
        source.Dispose();
    }
}
