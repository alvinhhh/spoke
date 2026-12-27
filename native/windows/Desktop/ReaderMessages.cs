namespace Spoke.Desktop;

// Parts belong to one read result, never to another revision or visit.
internal sealed record ReaderBody(Message Message, (string Text, int Style, int? LinkIndex)[] Parts, bool CanReview)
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
            if ((message.BodyRuns is not { Length: > 0 } && message.WebLinks.Count == 0) || reuse(message)) continue;
            ct.ThrowIfCancellationRequested();
            var parts = MessageLinks.ReaderParts(message, true, out bool canReview).ToArray();
            ct.ThrowIfCancellationRequested();
            if (bodies.Length == 0) bodies = new ReaderBody?[messages.Length - newest];
            bodies[i - newest] = new(message, parts, canReview);
        }
        return new(messages, newest, bodies);
    }
}
