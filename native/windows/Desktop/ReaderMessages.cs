namespace Spoke.Desktop;

// Parts belong to one read result, never to another revision or visit.
internal sealed record ReaderBody(Message Message, (string Text, int Style, int? LinkIndex)[] Parts, bool CanReview, FormattedBody? Formatted)
{
    internal static IEnumerable<(string Text, int Style, int? LinkIndex)> PartsFor(
        Message message, bool allowLinks, ReaderBody? prepared, out bool canReview)
    {
        if (allowLinks && prepared != null && ReferenceEquals(prepared.Message, message))
        {
            canReview = prepared.CanReview;
            return prepared.Parts;
        }
        return MessageLinks.ReaderParts(message, allowLinks, out canReview);
    }
}

internal sealed record ReaderMessages(Message[] Items, int Newest, ReaderBody?[] Bodies)
{
    internal static int NewestIndex(Message[] messages) =>
        Array.FindLastIndex(messages, m => m.Folder != "drafts") is int at and >= 0 ? at : messages.Length - 1;

    internal ReaderBody? BodyAt(int index) =>
        index >= Newest && (uint)(index - Newest) < Bodies.Length ? Bodies[index - Newest] : null;

    internal static ReaderMessages Prepare(Message[] messages, Func<Message, bool> reuse, CancellationToken ct = default)
    {
        ct.ThrowIfCancellationRequested();
        int newest = NewestIndex(messages);
        ReaderBody?[] bodies = [];
        // Older messages stay lazy. Drafts after the latest mail are also displayed in full.
        for (int i = Math.Max(newest, 0); i < messages.Length; i++)
        {
            ct.ThrowIfCancellationRequested();
            var message = messages[i];
            if ((message.BodyRuns is not { Length: > 0 } && message.WebLinks.Count == 0 && message.ReaderHtml == null) || reuse(message)) continue;
            ct.ThrowIfCancellationRequested();
            var parts = MessageLinks.ReaderParts(message, true, out bool canReview).ToArray();
            ct.ThrowIfCancellationRequested();
            if (bodies.Length == 0) bodies = new ReaderBody?[messages.Length - newest];
            bodies[i - newest] = new(message, parts, canReview, FormattedBody.Read(message));
        }
        return new(messages, newest, bodies);
    }
}

// Reader actions name the displayed letter. A list row has no message ID, so
// keep its change cursor until we can verify a thread read against that row.
internal sealed record ComposeTarget(ThreadKey Thread, ComposeSource? Source, bool CanReplyAll, long? ListVersion = null,
    Row? ListedRow = null)
{
    // A page cursor advances for mail in other accounts too. Keep checking
    // changes from the original cursor even when the same row is refreshed.
    internal bool StillSelected(ComposeTarget? current) =>
        this == current || (ListedRow != null && current?.ListedRow == ListedRow &&
            current.Thread == Thread && current.ListVersion > ListVersion);

    // A hidden reader may still hold the previous visit. A visible reader
    // that is loading or has unseen mail cannot use the list as a fallback.
    internal static ComposeTarget? Select(Row row, bool useReader, ComposeTarget? reader, bool unseen, long? listVersion)
    {
        if (useReader) return !unseen && reader?.Thread == row.Key ? reader : null;
        // Temporary Inbox arrival marks can expire without the message changing.
        if (row.InboxArrival.HasValue || row.InboxThrough.HasValue || row.InboxCandidate.HasValue)
            row = row with { InboxArrival = null, InboxThrough = null, InboxCandidate = null };
        return listVersion.HasValue ? new(row.Key, null, false, listVersion, row) : null;
    }

    internal static ComposeTarget? Rendered(ThreadKey key, Message[] messages, int newest)
    {
        if (newest < 0) return null;
        var message = messages[newest];
        if (message.Folder == "drafts" || string.IsNullOrWhiteSpace(message.Id) ||
            (message.AccountId, message.ThreadId) != (key.AccountId, key.ThreadId)) return null;
        return new(key, new(message.Id, message.ComposeVersion), MailShortcuts.CanReplyAll(message));
    }

    internal async Task<ComposeTarget> Resolve(Mail mail, CancellationToken ct)
    {
        if (Source != null) return this;
        if (ListVersion is not long since) throw new MailException("replyTargetChanged");
        Message[] messages;
        try { messages = await mail.Thread(Thread, ct); }
        catch (MailException e) when (e.Code == "unavailable") { throw new MailException("replyTargetChanged"); }
        // Check after reading. A delivery before or during the read must not
        // become the target. Later changes are checked atomically by the engine.
        var changes = await mail.Changes(since);
        ct.ThrowIfCancellationRequested();
        if (changes.Version < since || changes.AffectsMessages(Thread)) throw new MailException("replyTargetChanged");
        return Rendered(Thread, messages, ReaderMessages.NewestIndex(messages)) ?? throw new MailException("replyTargetChanged");
    }
}
