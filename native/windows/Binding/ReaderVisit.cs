namespace Spoke;

// The version of a message that was on screen.
public sealed record ViewedMessage(string Id, string Revision);

// Decides which mail is read because the person opened its conversation. A refresh or a selected neighbor doesn't count.
// Each visit counts once, so later mail and a manual choice stay as they are. UI thread only.
public sealed class ReaderVisit
{
    private ThreadKey? thread, opened, read;
    private Message[]? loaded;
    private bool settled;
    private (ThreadKey Key, long List)? kept;

    // Can come before or after Start.
    public void Open(ThreadKey? key) => opened = read = key;
    public void Cancel() => opened = read = null;

    // Whether the person opened what the reader shows. This lasts for the whole visit.
    public bool Reads(ThreadKey key) => thread == key && read == key;

    // The reader begins a visit.
    public void Start(ThreadKey? key)
    {
        (thread, loaded, settled) = (key, null, false);
        if (opened != key) opened = null;
        if (read != key) read = null;
    }

    // Also called after each refresh.
    public void Loaded(ThreadKey key, Message[] messages)
    {
        if (thread == key && !settled) loaded = messages;
        if (messages.Length == 0) Release([key]);
    }

    // The person chose read or unread themselves.
    public void Settle(ThreadKey[] keys)
    {
        if (thread != null && keys.Contains(thread)) (loaded, settled) = (null, true);
        // A refresh can restart the visit before it has loaded.
        if (opened != null && keys.Contains(opened)) opened = null;
        Release(keys);
    }

    // What to mark read now, once per visit.
    public ViewedMessage[] Take(ThreadKey key)
    {
        if (thread != key || opened != key || !settled && loaded == null) return [];
        opened = null;
        if (settled) return [];
        // A message without its text hasn't been read.
        var viewed = loaded!.Where(m => m.Unread && m.Folder != "drafts" && !m.Labels.Contains("spoke:body-unavailable") &&
                m.AccountId == key.AccountId && m.ThreadId == key.ThreadId)
            .Select(m => new ViewedMessage(m.Id, m.Revision)).ToArray();
        (loaded, settled) = (null, true);
        return viewed;
    }

    // Mail fetched before a mark was stored still says unread, so fetch it again. New mail in the later answer stays unread.
    public static async Task<T> Fresh<T>(Func<Task> marks, Func<Task<T>> fetch, CancellationToken ct)
    {
        while (true)
        {
            var stored = marks();
            await stored.WaitAsync(ct);
            var result = await fetch();
            if (ct.IsCancellationRequested || marks() == stored) return result;
        }
    }

    // A list of unread mail keeps the row of the open conversation. Each list has its own number, so no other mailbox or search does.
    public void Keep(ThreadKey key, long list) => kept = (key, list);
    public bool Keeps(ThreadKey? key, long list) => key != null && kept == (key, list);
    public void Release() => kept = null;
    public void Release(ThreadKey[] keys)
    {
        if (kept is var (key, _) && keys.Contains(key)) kept = null;
    }

    // The conversation closed. Returns it if this list kept its row.
    public ThreadKey? Close(long list)
    {
        var key = kept is var (closed, its) && its == list ? closed : null;
        kept = null;
        return key;
    }
}
