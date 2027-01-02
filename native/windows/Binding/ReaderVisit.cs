namespace Spoke;

// The version of a message that was on screen.
public sealed record ViewedMessage(string Id, string Revision);

public enum MessageLoadReason { Manual, Automatic, SenderRule }

// A later visit to the same thread must not accept results from the previous visit.
public sealed record ConversationVisit(Mail Store, ThreadKey Thread, long List, long Selection, long? Reader)
{
    public static ConversationVisit? Of(Mail store, ThreadKey? thread, SearchSession results, ReaderVisit reader) =>
        thread == null ? null : new(store, thread, results.Generation, results.SelectionVersion, reader.Number(thread));
}

// Decides which mail is read because the person opened its conversation. A refresh or a selected neighbor doesn't count.
// Each visit counts once, so later mail and a manual choice stay as they are. UI thread only.
public sealed class ReaderVisit
{
    private long visit;
    private ThreadKey? thread, opened, read;
    private Message[]? loaded;
    private bool settled;
    private readonly Dictionary<string, HtmlAttempt> requestedHtml = [];
    private readonly HashSet<(string Id, Dispatch Result)> retriedHtml = [];
    private readonly Dictionary<string, Func<Account, bool>> htmlRecovery = [];
    private readonly Dictionary<string, (ConversationVisit Visit, HtmlContent Content, MessageLoadReason Reason)> pendingHtml = [];
    private readonly Dictionary<string, (HtmlRequest Request, string Version)> hydrated = [];
    private (ThreadKey Key, long List)? kept;
    // A replacement can keep the message ID while changing every image URL.
    private HashSet<(string Id, string Version)>? current, included;

    // Can come before or after Start.
    public void Open(ThreadKey? key)
    {
        opened = read = key;
        if (key != null) Include(key);
    }
    public void Cancel()
    {
        visit++;
        opened = read = null;
        requestedHtml.Clear();
        retriedHtml.Clear();
        htmlRecovery.Clear();
        pendingHtml.Clear();
        hydrated.Clear();
    }

    // A refresh can change the action a toggle promises without changing the thread.
    public readonly record struct ActionTarget(long Visit, ThreadKey Thread, bool Unread, bool Starred);
    public ActionTarget? Target(ThreadKey key, bool unread, bool starred) =>
        thread == key ? new ActionTarget(visit, key, unread, starred) : null;

    // Stays the same while a refresh changes the conversation.
    public long? Number(ThreadKey key) => thread == key ? visit : null;

    // Whether the person opened what the reader shows. This lasts for the whole visit.
    public bool Reads(ThreadKey key) => thread == key && read == key;

    // Mail that a refresh adds is left out until the person opens the conversation again or asks for that mail.
    public bool Includes(ThreadKey key, Message message) =>
        thread == key && message.AccountId == key.AccountId && message.ThreadId == key.ThreadId &&
        message.Pictures is { } layout && current?.Contains((message.Id, layout.Version)) == true &&
        included?.Contains((message.Id, layout.Version)) == true;
    public void Include(ThreadKey key)
    {
        if (thread == key) included = current == null ? null : [.. current];
    }
    public void Include(ThreadKey key, Message message)
    {
        if (thread != key || message.AccountId != key.AccountId || message.ThreadId != key.ThreadId ||
            message.Pictures is not { } layout) return;
        var entry = (message.Id, layout.Version);
        if (current?.Contains(entry) == true) included?.Add(entry);
    }

    // Take consumes the open before layout can settle. Keep only that letter
    // eligible until it is visible and a download can actually start.
    internal readonly record struct HtmlContent(string? Version, string? Revision);
    private static HtmlContent Content(Message message) =>
        new(message.ContentVersion, string.IsNullOrWhiteSpace(message.ContentVersion) ? message.Revision : null);

    private bool Matches(ConversationVisit? origin, Message message) =>
        origin != null && origin.Reader == visit && origin.Thread == thread &&
        message.AccountId == origin.Thread.AccountId && message.ThreadId == origin.Thread.ThreadId;

    public bool RequestHtml(ConversationVisit? origin, Message message, bool expanded = false, bool senderRule = false)
    {
        if (origin == null || !Matches(origin, message)) return false;
        if (senderRule)
        {
            // The local reread after saving the rule may reveal a cached layout.
            if (Mail.FormattingAddress(origin.Thread, message) == null) return false;
        }
        else if (!(expanded || opened == thread && loaded != null) || !NeedsDownload(message, MessageLoadReason.Automatic) ||
            requestedHtml.ContainsKey(message.Id) || htmlRecovery.ContainsKey(message.Id)) return false;
        var reason = senderRule ? MessageLoadReason.SenderRule : MessageLoadReason.Automatic;
        return pendingHtml.TryAdd(message.Id, (origin, Content(message), reason));
    }

    public bool HasPendingHtml => pendingHtml.Count > 0;

    private static bool NeedsDownload(Message message, MessageLoadReason reason) =>
        Mail.OffersHtmlRefresh(message, queued: true) && !message.IsUnsent() && !message.Labels.Contains("spoke:body-unavailable") &&
        (reason == MessageLoadReason.Automatic
            ? message.NeedsHtmlRefresh && message.HtmlRefreshIssue == null
            : reason == MessageLoadReason.SenderRule);

    public MessageLoadReason? PendingHtml(ConversationVisit? now, Message message, Account? owner = null)
    {
        if (!Matches(now, message) || !pendingHtml.TryGetValue(message.Id, out var pending) ||
            pending.Visit != now || pending.Content != Content(message) || !NeedsDownload(message, pending.Reason)) return null;
        if (pending.Reason == MessageLoadReason.Automatic && htmlRecovery.TryGetValue(message.Id, out var ready) &&
            (owner == null || !ready(owner))) return null;
        return pending.Reason;
    }

    // Only the engine can tell whether cancellation came before or after the cache write.
    internal enum Dispatch { Waiting, Sent, Interrupted, Conflict }
    public sealed class HtmlAttempt
    {
        internal HtmlAttempt(ConversationVisit visit, Message message, MessageLoadReason reason) =>
            (Visit, MessageId, Copy, Revision, Reason) = (visit, message.Id, Content(message), message.Revision, reason);
        internal ConversationVisit Visit { get; }
        internal string MessageId { get; }
        internal HtmlContent Copy { get; }
        internal string Revision { get; }
        internal MessageLoadReason Reason { get; }
        internal Dispatch Result { get; private set; }
        internal void MarkDispatched() => Result = Dispatch.Sent;
        internal void Failed(Dispatch result)
        {
            if (Result == Dispatch.Sent) Result = result;
        }
    }

    public HtmlAttempt? BeginHtml(ConversationVisit? now, Message message, MessageLoadReason reason, Account? owner = null)
    {
        if (now == null || !Matches(now, message) ||
            (reason == MessageLoadReason.Manual ? !Mail.OffersHtmlRefresh(message) : PendingHtml(now, message, owner) != reason))
            return null;
        pendingHtml.Remove(message.Id);
        return requestedHtml[message.Id] = new(now, message, reason);
    }

    private bool SameRequest(ConversationVisit? now, HtmlAttempt attempt, Message message) =>
        now == attempt.Visit && Matches(now, message) && message.Id == attempt.MessageId &&
        ReferenceEquals(requestedHtml.GetValueOrDefault(message.Id), attempt) &&
        NeedsDownload(message, attempt.Reason) && attempt.Copy == Content(message);

    // The failure may precede the first offline status. Keep the attempt spent
    // across redraws and expansions, and share one retry between both errors.
    public bool WaitForHtmlRead(ConversationVisit? now, HtmlAttempt attempt, Message message, Account owner, SyncPump pump, string code)
    {
        if (attempt.Reason != MessageLoadReason.Automatic || code is not ("offline" or "rateLimited") ||
            !SameRequest(now, attempt, message) || !Mail.CanRefreshHtml(owner, attempt.Visit.Thread, message) ||
            pendingHtml.ContainsKey(message.Id) || !htmlRecovery.TryAdd(message.Id, pump.AfterHealthyRead(owner))) return false;
        pendingHtml.Add(message.Id, (attempt.Visit, Content(message), attempt.Reason));
        return true;
    }

    public bool RequeueHtml(ConversationVisit? now, HtmlAttempt attempt, Message message)
    {
        if (!SameRequest(now, attempt, message)) return false;
        // A redraw before dispatch costs nothing. After dispatch, allow one recovery
        // per cause, and only follow a flag edit with the same proven content.
        if (attempt.Result == Dispatch.Sent ||
            (attempt.Result == Dispatch.Conflict && attempt.Revision == message.Revision) ||
            (attempt.Result != Dispatch.Waiting && !retriedHtml.Add((message.Id, attempt.Result)))) return false;
        // A saved rule no longer offers a "format this sender" action. Keep the original choice.
        if (!pendingHtml.TryAdd(message.Id, (attempt.Visit, Content(message), attempt.Reason))) return false;
        requestedHtml.Remove(message.Id);
        return true;
    }

    // A formatting reload replaces the old letter. Carry the explicit open only to the
    // picture layout returned for this UID, never to everything in the new conversation.
    public sealed record HtmlRequest(ConversationVisit Opened, string MessageId);

    public HtmlRequest? Hydrating(ConversationVisit? origin, Message message) =>
        origin != null && Matches(origin, message) && Reads(origin.Thread) &&
        Mail.OffersHtmlRefresh(message) ? new(origin, message.Id) : null;

    // Provider completion and the local read can arrive in either order.
    public void RememberHydrated(HtmlRequest request, ConversationVisit? now, string? version)
    {
        if (now != null && now == request.Opened && now.Reader == visit && Reads(now.Thread) && !string.IsNullOrWhiteSpace(version))
            hydrated[request.MessageId] = (request, version);
    }

    public bool IncludeHydrated(ConversationVisit? now, Message reread)
    {
        if (now == null || !Matches(now, reread) || !Reads(now.Thread) ||
            !hydrated.TryGetValue(reread.Id, out var saved) || now != saved.Request.Opened ||
            reread.ReaderPictures()?.Version != saved.Version || current?.Contains((reread.Id, saved.Version)) != true) return false;
        hydrated.Remove(reread.Id);
        Include(now.Thread, reread);
        return Includes(now.Thread, reread);
    }

    // The reader begins a visit.
    public void Start(ThreadKey? key)
    {
        // Rebuilding an open page is not another explicit open. Keep its
        // original image versions even if a later read added more mail.
        bool rebuilt = key != null && thread == key && opened == null;
        visit++;
        (thread, loaded, settled) = (key, null, false);
        current = null;
        if (!rebuilt) included = null;
        requestedHtml.Clear();
        retriedHtml.Clear();
        htmlRecovery.Clear();
        pendingHtml.Clear();
        hydrated.Clear();
        if (opened != key) opened = null;
        if (read != key) read = null;
    }

    // Also called after each refresh.
    public void Loaded(ThreadKey key, Message[] messages)
    {
        if (thread == key)
        {
            if (!settled) loaded = messages;
            current = [];
            foreach (var id in htmlRecovery.Keys)
                if (pendingHtml.TryGetValue(id, out var retry) && retry.Reason == MessageLoadReason.Automatic &&
                    !messages.Any(m => m.Id == id && Matches(retry.Visit, m) && NeedsDownload(m, retry.Reason)))
                    pendingHtml.Remove(id);
            foreach (var message in messages)
            {
                if (pendingHtml.TryGetValue(message.Id, out var pending) &&
                    (Content(message) != pending.Content || message.ReaderHtml != null && !Mail.OffersHtmlRefresh(message, queued: true)))
                    pendingHtml.Remove(message.Id);
                if (message.AccountId == key.AccountId && message.ThreadId == key.ThreadId && message.Pictures is { } layout)
                    current.Add((message.Id, layout.Version));
            }
            included ??= [.. current];
        }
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
