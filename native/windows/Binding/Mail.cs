using System.Buffers;
using System.Buffers.Text;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

internal enum OpenStep : uint
{
    None, Input, Directory, LockFile, InUse, Catalog, Mailbox, Schema, Recovery, Sample, Startup, Readers, Internal
}

internal static class Native
{
    const string Lib = "spoke";
    internal static readonly int PageLockError;
    static Native()
    {
        if (OperatingSystem.IsWindows()) PageLockError = WindowsPageLocks.Prepare();
    }

    // The C API takes 44 Base64 bytes followed by a NUL. Encode before queuing
    // so the caller can immediately clear its copy. Keep the buffer in one place
    // until the native call returns, then wipe it even if loading the DLL failed.
    internal static async Task<T> WithKey<T>(byte[] key, Func<byte[], T> open)
    {
        var buffer = GC.AllocateArray<byte>(45, pinned: true);
        try
        {
            if (key.Length != 32 || Base64.EncodeToUtf8(key, buffer.AsSpan(0, 44),
                out _, out int written) != OperationStatus.Done || written != 44)
                throw new ArgumentException("Expected a 32-byte key.", nameof(key));
            return await Task.Run(() => open(buffer)).ConfigureAwait(false);
        }
        finally { CryptographicOperations.ZeroMemory(buffer); }
    }

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern nint spoke_build();
    [StructLayout(LayoutKind.Sequential)]
    private readonly struct OpenStatus
    {
        public readonly ulong Handle;
        public readonly OpenStep Step;
        public readonly int SqliteCode;
    }

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern OpenStatus spoke_open_with_status([MarshalAs(UnmanagedType.LPUTF8Str)] string path,
        [In] byte[] key, byte includeSamples);

    internal static NativeEngine OpenProfile(string path, byte[] secret, bool sample)
    {
        var result = spoke_open_with_status(path, secret, sample ? (byte)1 : (byte)0);
        if (result.Handle != 0) return new NativeEngine(result.Handle);
        throw new MailException(result.Step == OpenStep.InUse ? "profileInUse" : "storage")
        {
            OpenFailure = result.Step,
            SqliteCode = result.SqliteCode
        };
    }

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern nint spoke_call(ulong handle, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl, EntryPoint = "spoke_call")]
    internal static extern nint CallBytes(ulong handle, ulong id, [In] byte[] json);
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void spoke_cancel(ulong handle, ulong id);
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void spoke_close(ulong handle);
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void spoke_free(nint response);
}

// One open store. The contract tests substitute it to script provider results that sample mail cannot produce.
internal interface IEngine
{
    string Call(ulong id, string json);
    string CallBytes(ulong id, byte[] json);
    void Cancel(ulong id);
    void Close();
}

internal sealed class NativeEngine(ulong handle) : IEngine
{
    public string Call(ulong id, string json) => Result(Native.spoke_call(handle, id, json));
    public string CallBytes(ulong id, byte[] json) => Result(Native.CallBytes(handle, id, json));
    private static string Result(nint ptr)
    {
        if (ptr == 0) throw new MailException("internal");
        try { return Marshal.PtrToStringUTF8(ptr) ?? throw new MailException("internal"); }
        finally { Native.spoke_free(ptr); }
    }
    public void Cancel(ulong id) => Native.spoke_cancel(handle, id);
    public void Close() => Native.spoke_close(handle);
}

public sealed partial class Mail : IAsyncDisposable
{
    private readonly IEngine engine;
    private readonly Lock gate = new();
    private readonly SemaphoreSlim edits = new(1), refresh = new(1);
    private readonly Dictionary<string, TaskCompletionSource> pulls = new(StringComparer.Ordinal);
    private readonly CancellationTokenSource lifetime = new();
    private readonly TaskCompletionSource drained = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int pending;
    private ulong serial;
    private Task? closing;

    internal Mail(IEngine engine) => this.engine = engine;

    public static Task<Mail> Open(string path, byte[] key, bool sample = false)
    {
        if (!Path.IsPathFullyQualified(path) || path.Contains('\0') || key.Length != 32)
            throw new ArgumentException("Expected absolute path and 32-byte key.");
        return Native.WithKey(key, secret =>
        {
#if SPOKE_BENCHMARK
            const string expected = "spoke.v1.benchmark";
#else
            const string expected = "spoke.v1.mail";
#endif
            if (Marshal.PtrToStringUTF8(Native.spoke_build()) != expected) throw new MailException("native");
            return new Mail(Native.OpenProfile(path, secret, sample));
        });
    }

    // A pull holds refresh only for admission. Wait outside it so a duplicate
    // account cannot block a different mailbox from taking the second slot.
    private async Task EnterPull(string accountId, CancellationToken ct)
    {
        while (true)
        {
            await refresh.WaitAsync(ct).ConfigureAwait(false);
            Task wait;
            try
            {
                lock (gate)
                {
                    if (pulls.TryGetValue(accountId, out var current)) wait = current.Task;
                    else if (pulls.Count == 2) wait = Task.WhenAny(pulls.Values.Select(p => p.Task));
                    else
                    {
                        pulls.Add(accountId, new(TaskCreationOptions.RunContinuationsAsynchronously));
                        return;
                    }
                }
            }
            finally { refresh.Release(); }
            await wait.WaitAsync(ct).ConfigureAwait(false);
        }
    }

    // Stale results are dropped, except when the engine has already stored something the caller must know about.
    private async Task<T> Call<T>(object request, CancellationToken token = default, SemaphoreSlim? lane = null, bool stored = false,
        bool sensitive = false, Action<T>? prepare = null, string? pullAccount = null, Action? onDispatch = null)
    {
        ulong id;
#if SPOKE_BENCHMARK
        var timing = new BenchmarkCall();
#endif
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(closing != null, this);
            id = checked(++serial);
            pending++;
        }
        try
        {
            using var link = CancellationTokenSource.CreateLinkedTokenSource(token, lifetime.Token);
            var ct = link.Token;
            if (pullAccount != null) await EnterPull(pullAccount, ct).ConfigureAwait(false);
            else if (lane != null) await lane.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                // Exclusive refresh work prevents new admissions while outstanding pulls finish.
                if (lane == refresh && pullAccount == null)
                {
                    Task idle;
                    lock (gate) idle = Task.WhenAll(pulls.Values.Select(p => p.Task));
                    await idle.WaitAsync(ct).ConfigureAwait(false);
                }
                Task cancellation = Task.CompletedTask;
                T data;
                try
                {
                    data = await Task.Run(() =>
                    {
#if SPOKE_BENCHMARK
                        timing.Start();
#endif
                        using var cancel = ct.Register(() => cancellation = Task.Run(() => engine.Cancel(id)));
                        ct.ThrowIfCancellationRequested();
                        string result;
                        if (sensitive) result = Wire.CallBytes(engine, id, request, ct, onDispatch);
                        else
                        {
                            string json = Wire.Encode(request);
#if SPOKE_BENCHMARK
                            timing.Encode(json);
#endif
                            ct.ThrowIfCancellationRequested();
                            onDispatch?.Invoke();
                            result = engine.Call(id, json);
                        }
#if SPOKE_BENCHMARK
                        timing.Return();
#endif
                        if (!stored) ct.ThrowIfCancellationRequested();
                        var decoded = Wire.Decode<T>(result);
#if SPOKE_BENCHMARK
                        timing.Finish(decoded, result);
#endif
                        if (prepare != null)
                        {
                            ct.ThrowIfCancellationRequested();
#if SPOKE_BENCHMARK
                            long preparationStarted = BenchmarkClock.Now;
#endif
                            prepare(decoded);
#if SPOKE_BENCHMARK
                            timing.PreparedReader(preparationStarted);
#endif
                        }
                        return decoded;
                    }, ct).ConfigureAwait(false);
                }
                finally { await cancellation.ConfigureAwait(false); }
                if (!stored) ct.ThrowIfCancellationRequested();
                return data;
            }
            finally
            {
                if (pullAccount == null) lane?.Release();
                else
                {
                    lock (gate)
                    {
                        pulls[pullAccount].SetResult();
                        pulls.Remove(pullAccount);
                    }
                }
            }
        }
        finally
        {
            lock (gate)
                if (--pending == 0 && closing != null) drained.TrySetResult();
        }
    }

    // The engine says "denied" both here and when a provider refuses access to mail. Only here do suggestions have to be turned on.
    private async Task<T> Assist<T>(object request, CancellationToken token = default, SemaphoreSlim? lane = null)
    {
        try { return await Call<T>(request, token, lane).ConfigureAwait(false); }
        catch (MailException e) when (e.Code == "denied") { throw new MailException("suggestionsOff"); }
    }

    public ValueTask DisposeAsync()
    {
        lock (gate)
        {
            if (pending == 0) drained.TrySetResult();
            closing ??= Task.Run(async () =>
            {
                lifetime.Cancel();
                await drained.Task.ConfigureAwait(false);
                engine.Close();
                lifetime.Dispose();
                edits.Dispose();
                refresh.Dispose();
            });
            return new(closing);
        }
    }

    public Task<Account[]> Accounts() => Call<Account[]>(new { op = "accounts" });
    // Used for new drafts. Existing drafts keep the signature they have.
    public Task<Account> SetSignature(string accountId, string text) => Call<Account>(new { op = "signature", accountId, text }, lane: edits);
    public Task<Account[]> Sample() => Call<Account[]>(new { op = "sample" }, lane: edits);
    public Task<MailPage> List(string? accountId = null, View view = View.Inbox, string? query = null,
        int limit = 50, int offset = 0, CancellationToken ct = default) =>
        Call<MailPage>(new { op = "list", accountId, view, query, limit, offset }, ct);
    public Task<Message[]> Thread(ThreadKey key, CancellationToken ct = default) =>
        Call<Message[]>(new { op = "thread", key.AccountId, key.ThreadId }, ct);
    // Preparation runs on the same worker as decoding, before the result can reach the window.
    public Task<Message[]> Thread(ThreadKey key, CancellationToken ct, Action<Message[]> prepare) =>
        Call<Message[]>(new { op = "thread", key.AccountId, key.ThreadId }, ct, prepare: prepare);
    public Task<Attachment> Attachment(Message message, int index, CancellationToken ct = default)
    {
        var file = message.FileAt(index) ?? throw new MailException("conflict");
        return Call<Attachment>(new { op = "attachment", message.AccountId, messageId = message.Id, index, fileVersion = file.Version }, ct);
    }
    public Task<AttachmentPreview> PreviewAttachment(Message message, int index, CancellationToken ct = default)
    {
        var file = message.FileAt(index);
        if (file?.CanPreviewText != true) throw new MailException("conflict");
        return Call<AttachmentPreview>(new { op = "previewAttachment", message.AccountId, messageId = message.Id, index, fileVersion = file.Version }, ct);
    }
    public Task<Receipt> Mutate(ThreadKey[] keys, Mutation action) =>
        Call<Receipt>(new { op = "mutate", keys, action }, lane: edits);
    // Opening a conversation marks what it showed. Drafts, newer mail and versions that weren't on screen stay as they are.
    public Task<Receipt> MarkViewedRead(ThreadKey key, ViewedMessage[] messages) =>
        Call<Receipt>(new { op = "markViewedRead", key.AccountId, key.ThreadId, messages }, lane: edits);
    public Task<Receipt> Snooze(ThreadKey[] keys, long until) =>
        Call<Receipt>(new { op = "snooze", keys, until }, lane: edits);
    public Task Undo(string receipt) => Call<Unit>(new { op = "undo", receipt }, lane: edits);
    public Task<Draft> Compose(string accountId, ComposeMode mode = ComposeMode.New, string? threadId = null, string? sender = null,
        ComposeSource? expectedSource = null) =>
        Call<Draft>(new { op = "compose", accountId, mode, threadId, sender, expectedSource }, lane: edits);
    // For a person who chose Reply or Reply all. Continues the reply they already saved for the latest message, if there is one.
    public Task<ReplyStart> BeginReply(string accountId, ComposeMode mode, string threadId, string? sender = null,
        ComposeSource? expectedSource = null) =>
        Call<ReplyStart>(new { op = "beginReply", accountId, threadId, mode, sender, expectedSource }, lane: edits);
    // Only reads what is stored here. The usual words for these codes are about connections and drafts.
    public async Task<ReplySource> ReplySource(ThreadKey key, string draftId, CancellationToken ct = default)
    {
        ReplySource source;
        try { source = await Call<ReplySource>(new { op = "replySource", key.AccountId, key.ThreadId, draftId }, ct).ConfigureAwait(false); }
        catch (MailException e) when (e.Code == "unavailable") { throw new MailException("originalGone"); }
        catch (MailException e) when (e.Code == "conflict") { throw new MailException("originalChanged"); }
        if (source.Message is not { Id.Length: > 0 } message || message.AccountId != key.AccountId || message.ThreadId != key.ThreadId)
            throw new MailException("wrongAccount");
        if (!Reviewable(message) || source.Newer < 0 || source.Earlier < 0) throw new MailException("originalChanged");
        return source;
    }
    // The stored messages around a reply, newest first and without drafts. It also works for a reply whose original is unknown, and never
    // says which message that was. The next page follows the last message of the one before.
    public async Task<ConversationPage> ReplyConversation(ThreadKey key, string draftId, Message? after = null, CancellationToken ct = default)
    {
        if (after != null && (after.AccountId != key.AccountId || after.ThreadId != key.ThreadId)) throw new MailException("wrongAccount");
        ConversationPage page;
        try
        {
            page = await Call<ConversationPage>(new { op = "replyConversation", key.AccountId, key.ThreadId, draftId, messageId = after?.Id }, ct)
                .ConfigureAwait(false);
        }
        catch (MailException e) when (e.Code == "unavailable" && after == null) { throw new MailException("conversationGone"); }
        // With a page on screen, nothing more to read means that the conversation is no longer the same.
        catch (MailException e) when (e.Code is "unavailable" or "conflict") { throw new MailException("conversationChanged"); }
        if (page.Messages is not { Length: > 0 and <= ConversationPage.Most }) throw new MailException("conversationChanged");
        var newer = after;
        var seen = new HashSet<string>(StringComparer.Ordinal);
        if (after != null) seen.Add(after.Id);
        foreach (var message in page.Messages)
        {
            if (message is not { Id.Length: > 0 } || message.AccountId != key.AccountId || message.ThreadId != key.ThreadId)
                throw new MailException("wrongAccount");
            // A message out of order could be there twice, or hide that another one is missing.
            if (!Reviewable(message) || !seen.Add(message.Id) || newer != null && !Follows(message, newer)) throw new MailException("conversationChanged");
            newer = message;
        }
        return page;
    }
    private static bool Reviewable(Message message) => !string.IsNullOrWhiteSpace(message.Id) && message.Folder != "drafts" &&
        message.Bcc is not { Length: > 0 } && message.Attachments != null && message.Attachments.All(a => a?.Data == "");
    // The engine orders IDs by their UTF-8 bytes.
    private static bool Follows(Message message, Message newer) => message.At < newer.At || message.At == newer.At &&
        Encoding.UTF8.GetBytes(message.Id).AsSpan().SequenceCompareTo(Encoding.UTF8.GetBytes(newer.Id)) < 0;
    // Where a mailbox may send from, its primary address first. Never use this to decide who wrote a message.
    public async Task<SenderOptions> SenderOptions(Account account, string? draftId = null, CancellationToken ct = default)
    {
        if (!account.LooksUpSenders) return new(account.Id, account.Email, account.Sample ? [account.Email, .. account.Aliases] : [account.Email]);
        var options = await Call<SenderOptions>(new { op = "senderOptions", accountId = account.Id, draftId }, ct).ConfigureAwait(false);
        options.Check(account, draftId);
        return options;
    }
    // For a saved draft whose address can no longer send. The sender is that address. The engine answers with a new draft, without times or
    // tracking, that sends from the primary address. The original stays as it is.
    public async Task<Draft> CopyFromPrimary(Account account, Draft draft, string sender, long expectedRevision)
    {
        if (draft.AccountId != account.Id) throw new MailException("wrongAccount");
        var copy = await Call<Draft>(new { op = "copyFromPrimary", draft.AccountId, draftId = draft.Id, sender, expectedRevision }, lane: edits)
            .ConfigureAwait(false);
        if (string.IsNullOrWhiteSpace(copy.Id) || copy.Id == draft.Id || copy.AccountId != draft.AccountId || copy.ThreadId != draft.ThreadId)
            throw new MailException("wrongAccount");
        if (!copy.Matches(draft with { Id = copy.Id, Revision = 1, SendAt = null, RemindAt = null })) throw new MailException("conflict");
        return copy;
    }
    public Task<string> Identity(Draft draft) => Call<string>(new { op = "identity", draft.AccountId, draft });
    // Writes to a draft name the stored revision they follow, or NotStored. If another one is stored, the engine answers conflict and changes
    // nothing. Saving the same revision with the same content again is allowed. Null leaves the check out.
    public const long NotStored = -1;
    public Task<Draft> Save(Draft draft, long? expectedRevision = null) =>
        Call<Draft>(new { op = "save", draft, expectedRevision }, lane: edits);
    // Recovery must stay bound to the exact message that was answered. Starting
    // a normal reply here would silently choose the newest message instead.
    public Task<Draft> RecoverDraft(Draft draft, string sender, string? recoveryId = null) =>
        RecoverDraft(draft, sender, recoveryId ?? Guid.NewGuid().ToString("N"), null, undoDiscard: false);

    // Undo can restore a reply even when its delivery choices couldn't be read.
    internal async Task<Draft> RecoverDraft(Draft draft, string sender, string recoveryId, TrackingSettings? restoreDelivery,
        bool undoDiscard)
    {
        var copy = await Call<Draft>(new { op = "recoverDraft", draft, sender, recoveryId, restoreDelivery,
            undoDiscard = undoDiscard ? true : (bool?)null },
            lane: edits).ConfigureAwait(false);
        if (string.IsNullOrWhiteSpace(copy.Id) || copy.Id == draft.Id || copy.AccountId != draft.AccountId ||
            copy.ThreadId != null && copy.ThreadId != draft.ThreadId) throw new MailException("wrongAccount");
        var expected = draft with { Id = copy.Id, ThreadId = copy.ThreadId, Revision = 1, SendAt = null, RemindAt = null };
        if (!copy.Matches(expected)) throw new MailException("conflict");
        return copy;
    }
    public async Task<MailboxOverview> Overview(string? accountId = null, int limit = 50, int offset = 0, CancellationToken ct = default,
        bool includePreview = false)
    {
        var overview = await Call<MailboxOverview>(new { op = "mailboxOverview", accountId, limit, offset,
            includePreview = includePreview ? true : (bool?)null }, ct).ConfigureAwait(false);
        // The delivery map has one entry per mailbox, including those with no warnings.
        bool Allowed(string id) => overview.Delivery.ContainsKey(id);
        if ((accountId == null ? overview.Searches.Count != 0 : overview.Delivery.Count != 1 || !Allowed(accountId)) ||
            overview.Delivery.Any(pair => pair.Value.Uncertain.Any(send => send.AccountId != pair.Key)) ||
            overview.Drafts.Rows.Any(row => !Allowed(row.AccountId) || !includePreview && row.HasPreview) ||
            overview.Outbox.Any(item => !Allowed(item.AccountId)))
            throw new MailException("wrongAccount");
        return overview;
    }
    public Task<DraftPage> Drafts(string? accountId = null, int limit = 50, int offset = 0, CancellationToken ct = default,
        bool includePreview = false) =>
        // Left out unless wanted, so that a plain read stays the same request.
        Call<DraftPage>(new { op = "draftRows", accountId, limit, offset, includePreview = includePreview ? true : (bool?)null }, ct);

    [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
    private sealed class DraftCcResult
    {
        public required string AccountId { get; init; }
        public required string DraftId { get; init; }
        public required long Revision { get; init; }
        public required string CcPreview { get; init; }
    }

    public async Task<string> DraftCc(DraftRow row, CancellationToken ct = default)
    {
        if (!row.HasCc || string.IsNullOrWhiteSpace(row.AccountId) || string.IsNullOrWhiteSpace(row.Id) || row.Revision < 0)
            throw new MailException("invalid");
        var result = await Call<DraftCcResult>(new { op = "draftCc", row.AccountId, draftId = row.Id, expectedRevision = row.Revision },
            ct).ConfigureAwait(false);
        if (result.AccountId != row.AccountId || result.DraftId != row.Id) throw new MailException("wrongAccount");
        if (result.Revision != row.Revision) throw new MailException("changed");
        var cc = result.CcPreview;
        if (string.IsNullOrWhiteSpace(cc)) throw new MailException("internal");
        int length = cc.EnumerateRunes().Take(502).Count();
        if (length > 501 || length == 501 && !cc.EndsWith('…')) throw new MailException("internal");
        var line = DraftLine.Excerpt(cc, 501);
        return line.Length > 0 ? line : throw new MailException("internal");
    }

    public async Task<DraftPage> ThreadDrafts(ThreadKey key, int limit = 100, int offset = 0, CancellationToken ct = default,
        bool includePreview = false)
    {
        if (limit is < 1 or > 200 || offset is < 0 or > 10000) throw new MailException("invalid");
        var page = await Call<DraftPage>(new { op = "threadDraftRows", key.AccountId, key.ThreadId, limit, offset, includePreview },
            ct).ConfigureAwait(false);
        if (page.Rows == null || page.Rows.Length > limit || page.Rows.Any(row => row == null || row.AccountId != key.AccountId ||
            string.IsNullOrWhiteSpace(row.Id) || row.Revision < 0 || row.To == null || row.Subject == null ||
            !includePreview && row.HasPreview || row.CcPreview != null && !row.HasCc || row.BccPreview != null && !row.HasBcc))
            throw new MailException("wrongAccount");
        if (page.More && page.Rows.Length == 0 || page.Rows.DistinctBy(row => row.Id).Count() != page.Rows.Length)
            throw new MailException("conflict");
        return page;
    }
    // A draft row doesn't carry a thread ID. The engine checks the thread and revision together when it reads the full draft.
    public async Task<ReplyStart> OpenThreadDraft(ThreadKey key, DraftRow row, bool requireSingle, CancellationToken ct = default)
    {
        if (row.AccountId != key.AccountId || string.IsNullOrWhiteSpace(row.Id) || row.Revision < 0)
            throw new MailException("wrongAccount");
        var start = await Call<ReplyStart>(new { op = "openThreadDraft", key.AccountId, key.ThreadId, draftId = row.Id,
            expectedRevision = row.Revision, requireSingle }, ct).ConfigureAwait(false);
        if (!start.Resumed || start.OtherReply != null ||
            start.ReplyContext is { } context && (string.IsNullOrWhiteSpace(context.Sender) || context.Preview == null))
            throw new MailException("conflict");
        var draft = start.Draft;
        if (draft == null || draft.AccountId != key.AccountId || draft.ThreadId != key.ThreadId || draft.Id != row.Id)
            throw new MailException("wrongAccount");
        // SQL substr counts Unicode scalars. Only copy previews append an ellipsis.
        static bool Listed(string full, string listed, bool ellipsis = false)
        {
            if (full == null || listed == null) return false;
            if (full == listed) return true;
            if (ellipsis && !listed.EndsWith('…')) return false;
            var prefix = ellipsis ? listed[..^1] : listed;
            return full.Length > prefix.Length && full.StartsWith(prefix, StringComparison.Ordinal) &&
                prefix.EnumerateRunes().Count() == 500;
        }
        static bool Copies(string full, bool present, string? preview) =>
            full != null && (full.Trim(' ').Length != 0) == present &&
            (preview == null || present && Listed(full, preview, ellipsis: true));
        if (draft.Attachments == null || draft.Revision != row.Revision || !Listed(draft.To, row.To) ||
            !Listed(draft.Subject, row.Subject) || !Copies(draft.Cc, row.HasCc, row.CcPreview) ||
            !Copies(draft.Bcc, row.HasBcc, row.BccPreview) ||
            start.ReplyContext != null && row.Preview is { Length: > 0 } && row.Preview != start.ReplyContext.Preview)
            throw new MailException("changed");
        return start;
    }
    public Task<Draft> OpenDraft(string accountId, string draftId, CancellationToken ct = default) =>
        Call<Draft>(new { op = "openDraft", accountId, draftId }, ct);
    // Only the version that the person saw, such as in the list. Any other one has to be looked at first.
    public async Task<Draft> OpenDraft(string accountId, string draftId, long seenRevision, CancellationToken ct = default)
    {
        var draft = await OpenDraft(accountId, draftId, ct).ConfigureAwait(false);
        if (draft.AccountId != accountId || draft.Id != draftId) throw new MailException("wrongAccount");
        return draft.Revision == seenRevision ? draft : throw new MailException("changed");
    }
    public Task<DeliveryIssues> DeliveryIssues(string accountId, CancellationToken ct = default) =>
        Call<DeliveryIssues>(new { op = "deliveryIssues", accountId }, ct);
    // The upload itself happens in the next sync.
    public Task RetryDraft(string accountId, string draftId) => Call<Unit>(new { op = "retryDraft", accountId, draftId }, lane: edits);
    // For a draft that was also changed at the provider. The other version stays, and this one continues as a draft of its own.
    public Task<Draft> KeepLocal(string accountId, string draftId) => Call<Draft>(new { op = "keepLocal", accountId, draftId }, lane: edits);
    // Returns an unconfirmed message to editing. It may already have arrived, so the user must confirm this first.
    public Task Abandon(string accountId, string draftId, string internetId) =>
        Call<JsonElement>(new { op = "abandon", accountId, draftId, internetId, confirmed = true }, lane: edits);
    public Task Discard(string accountId, string draftId, long? expectedRevision = null) =>
        Call<Unit>(new { op = "discard", accountId, draftId, expectedRevision }, lane: edits);
    // Without undoSeconds the engine holds a message for 10 seconds. A scheduled one leaves at its own time, so it never names a delay.
    // acknowledgeGroup is the person's answer for this revision of a draft that was queued separately before.
    public Task<Outgoing> Queue(Draft draft, string? sender = null, long? expectedRevision = null, bool acknowledgeMissing = false,
        int? undoSeconds = null, bool acknowledgeGroup = false) =>
        Call<Outgoing>(new { op = "queue", draft, sender, expectedRevision, acknowledgeMissing,
            undoSeconds = draft.SendAt == null ? undoSeconds : null, acknowledgeGroup = acknowledgeGroup ? true : (bool?)null }, lane: edits);
    // The engine archives original inbox messages after submission; the same ticket supports cancellation before delivery.
    public Task<Outgoing> QueueAndDone(Draft draft, string? sender = null, long? expectedRevision = null, bool acknowledgeMissing = false,
        int? undoSeconds = null, bool acknowledgeGroup = false) =>
        Call<Outgoing>(new { op = "queueAndDone", draft, sender, expectedRevision, acknowledgeMissing,
            undoSeconds = draft.SendAt == null ? undoSeconds : null, acknowledgeGroup = acknowledgeGroup ? true : (bool?)null }, lane: edits);
    private sealed record DeliveryChoice([property: JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? Origin,
        bool Pixel, bool Receipt, bool SpokeFooter);
    // One message for each person in To. The count and the delivery choices are those that were confirmed, and the engine queues nothing
    // if either differs from what it finds. One ticket withdraws or moves all of them until the first one starts.
    public async Task<Outgoing> QueueSeparately(Draft draft, string sender, int recipientCount, TrackingSettings delivery,
        long? expectedRevision = null, bool acknowledgeMissing = false, int? undoSeconds = null)
    {
        if (delivery.AccountId != draft.AccountId) throw new MailException("wrongAccount");
        var queued = await Call<Outgoing>(new { op = "queueSeparately", draft, sender, expectedRevision, acknowledgeMissing,
            undoSeconds = draft.SendAt == null ? undoSeconds : null, recipientCount,
            delivery = new DeliveryChoice(delivery.Origin, delivery.Pixel, delivery.Receipt, delivery.SpokeFooter) },
            lane: edits).ConfigureAwait(false);
        return queued.SeparateCount == recipientCount ? queued : throw new MailException("internal");
    }
    internal Task<Dictionary<string, long>> DeliverySchedule() =>
        Call<Dictionary<string, long>>(new { op = "deliverySchedule" });
    public Task<Outgoing[]> Outbox(string? accountId = null) => Call<Outgoing[]>(new { op = "outbox", accountId });
    public async Task<Draft> CancelSend(Outgoing item)
    {
        if (string.IsNullOrWhiteSpace(item.Ticket)) throw new MailException("conflict");
        var draft = await Call<Draft>(new { op = "cancelSend", item.AccountId, item.DraftId, item.Ticket },
            lane: edits).ConfigureAwait(false);
        if (draft.AccountId != item.AccountId || draft.Id != item.DraftId) throw new MailException("wrongAccount");
        return draft;
    }
    // The engine refuses a new send time that is closer than this many seconds.
    public const int RescheduleLead = 10;
    // Moves one queued message to another time without taking it out of the queue. The answer carries a new
    // ticket, so anything that still names the old one, such as its Undo, is over.
    public async Task<Outgoing> RescheduleSend(Outgoing item, long until)
    {
        if (string.IsNullOrWhiteSpace(item.Ticket)) throw new MailException("conflict");
        var moved = await Call<Outgoing>(new { op = "rescheduleSend", item.AccountId, item.DraftId, item.Ticket, until },
            lane: edits).ConfigureAwait(false);
        if (moved.AccountId != item.AccountId || moved.DraftId != item.DraftId) throw new MailException("wrongAccount");
        if (moved.State != "queued" || moved.Due != until || string.IsNullOrWhiteSpace(moved.Ticket) ||
            moved.Ticket == item.Ticket || moved.ThreadId != item.ThreadId || moved.DoneAfterSend != item.DoneAfterSend ||
            moved.SeparateCount != item.SeparateCount)
            throw new MailException("internal");
        return moved;
    }
    // What became of this one send: queued, sending, failed, uncertain, submitted or withdrawn.
    public Task<string> SendState(Outgoing item) => Call<string>(new { op = "sendState", item.AccountId, item.DraftId, item.Ticket });
    public Task Tick() => Call<Unit>(new { op = "tick" }, lane: edits);
    public Task<Changes> Changes(long since) => Call<Changes>(new { op = "changes", since });
    // Removing can also withdraw a sign-in at its provider, which takes as long as the network does. It shares the lane of
    // sync, so edits go on meanwhile. The caller still has to delete the stored credential, even if the window is closing.
    public async Task Remove(string accountId, bool discardUnsent = false)
    {
        await endpointChanges.WaitAsync().ConfigureAwait(false);
        try { await Call<Unit>(new { op = "remove", accountId, discardUnsent }, lane: refresh, stored: true).ConfigureAwait(false); }
        finally { endpointChanges.Release(); }
    }
    public Task<Account> Connect(Provider provider, string token, string? expectedId, CancellationToken ct = default) =>
        Call<Account>(new { op = "connect", provider, token, expectedId }, ct, refresh, stored: true);
    public Task<SyncPage> Sync(string accountId, string token, CancellationToken ct = default, bool inboxFirst = false) =>
        Call<SyncPage>(new { op = "sync", accountId, token, inboxFirst = inboxFirst ? true : (bool?)null },
            ct, refresh, pullAccount: accountId);
    // What the engine knows about the provider of an address. Nothing connects yet.
    public Task<MailSettings> MailSettings(string email, CancellationToken ct = default) =>
        Call<MailSettings>(new { op = "mailSettings", email }, ct);
    // For IMAP and POP3. The engine signs in at both servers before it stores anything. A new mailbox is registered at once.
    // One that was already connected comes with a receipt, and its sync stays as it was until ResumeStandard.
    internal sealed record PreparedAccount(Account Account, string? Receipt);
    internal Task<PreparedAccount> PrepareStandard(MailServerSettings settings, ServerPassword appPassword, string? expectedId, CancellationToken ct) =>
        Call<PreparedAccount>(new { op = "prepareStandard", settings, appPassword, expectedId }, ct, refresh, stored: true, sensitive: true);
    // Only after the vault holds the new password. The caller can no longer cancel then.
    internal Task ResumeStandard(string accountId, string receipt) =>
        Call<Unit>(new { op = "resumeStandard", accountId, receipt }, lane: refresh, stored: true);
    public Task<MailServerSettings> ServerSettings(string accountId) => Call<MailServerSettings>(new { op = "serverSettings", accountId });
    public Task<SyncPage> SyncStandard(string accountId, string appPassword, bool background = false, CancellationToken ct = default) =>
        Call<SyncPage>(new { op = "syncStandard", accountId, appPassword = ServerPassword.Stored(appPassword), background },
            ct, refresh, sensitive: true, pullAccount: accountId);
    public Task<SyncPage> RemoteSearch(string accountId, string token, string query, CancellationToken ct) =>
        Call<SyncPage>(new { op = "remoteSearch", accountId, token, query }, ct, refresh);
    public Task SetLocalAI(string accountId, bool enabled) =>
        Call<Unit>(new { op = "setLocalAI", accountId, enabled }, lane: edits);
    internal Task<EndpointStatus> EndpointStatus(string accountId, CancellationToken ct) =>
        Call<EndpointStatus>(new { op = "endpoint", accountId, action = "status" }, ct);
    // Without a draft ID this is what the drafts of the mailbox follow. The rest is in Tracking.cs.
    internal async Task<TrackingSettings> TrackingStatus(string accountId, string? draftId, CancellationToken ct = default)
    {
        var settings = await Call<TrackingSettings>(new { op = "tracking", accountId, action = "status", draftId }, ct).ConfigureAwait(false);
        return settings.AccountId == accountId ? settings : throw new MailException("wrongAccount");
    }
    public Task<Suggestion> Suggest(Draft draft, string instruction, CancellationToken ct = default) =>
        Assist<Suggestion>(new
        {
            op = "suggest", draft.AccountId, draft.ThreadId, instruction, draft = draft with { Attachments = [] },
            hasAttachments = draft.Attachments.Length > 0
        }, ct);
    internal Task<ModelWarning[]> SuggestionWarnings(Draft draft, string proposalId, string editedBody, CancellationToken ct) =>
        Assist<ModelWarning[]>(new
        {
            op = "suggestionWarnings", draft.AccountId, proposalId, draft = draft with { Attachments = [] },
            hasAttachments = draft.Attachments.Length > 0, editedBody
        }, ct);
    // Stores the result. The returned revision is the one that the next write follows.
    public Task<Draft> ApplySuggestion(Draft draft, string proposalId, string? editedBody, long? expectedRevision = null) =>
        Assist<Draft>(new { op = "applySuggestion", draft.AccountId, proposalId, draft, editedBody, expectedRevision }, lane: edits);
    public Task CancelSuggestion(string accountId, string proposalId) =>
        Call<Unit>(new { op = "cancelSuggestion", accountId, proposalId });
    public Task<Suggestion> Summary(ThreadKey key, CancellationToken ct, Message[]? visible = null) =>
        Assist<Suggestion>(new
        {
            op = "summary", key.AccountId, key.ThreadId,
            messages = visible?.Where(m => !m.IsUnsent()).Select(m => new
            {
                m.Id, m.Revision, m.ContentVersion, bodyMissing = m.Labels.Contains("spoke:body-unavailable")
            }).ToArray()
        }, ct);
    public Task<MailStatus> Status(string accountId) => Call<MailStatus>(new { op = "status", accountId });
    // Only after the user has seen both addresses. It takes its turn with sign-in, removal and sync, which use the same address.
    public async Task<Account> ConfirmAddress(Account account, AddressChange change, TimeProvider? time = null)
    {
        await accountChanges.WaitAsync().ConfigureAwait(false);
        try
        {
            if (!change.Fits(account, (time ?? TimeProvider.System).GetUtcNow().ToUnixTimeSeconds())) throw new MailException("addressStale");
            var updated = await Call<Account>(new { op = "confirmAddress", change.AccountId, change.PreviousAddress, change.NewAddress, change.Challenge },
                lane: refresh, stored: true).ConfigureAwait(false);
            return !updated.Sample && updated.Id == account.Id && updated.Kind == account.Kind && updated.Email == change.NewAddress
                ? updated : throw new MailException("wrongAccount");
        }
        // The usual words for these codes are about drafts and messages.
        catch (MailException e) when (e.Code is "changed" or "conflict" or "invalid" or "unavailable") { throw new MailException("addressStale"); }
        finally { accountChanges.Release(); }
    }
    public Task DismissLostEdits(string accountId) => Call<Unit>(new { op = "dismissLostEdits", accountId }, lane: edits);
    public Task Retry(string accountId) => Call<Unit>(new { op = "retry", accountId }, lane: edits);
    public Task<Reminder[]> Reminders(string accountId) => Call<Reminder[]>(new { op = "reminders", accountId });
    public Task Dismiss(string accountId, string draftId) => Call<Unit>(new { op = "dismiss", accountId, draftId }, lane: edits);
    public Task Classify(ThreadKey key, string? category) =>
        Call<Unit>(new { op = "classify", key.AccountId, key.ThreadId, category }, lane: edits);
    public async Task<SavedSearch[]> SavedSearches(Account[] accounts, string? accountId)
    {
        if (accountId != null && !accounts.Any(a => a.Id == accountId)) throw new MailException("wrongAccount");
        if (accounts.Length == 0) return [];
        // The switcher hides the account ID when one mailbox remains. Scope
        // the read to that mailbox even during an account list refresh.
        var scope = accounts.Length == 1 ? accounts[0].Id : accountId;
        var rows = await Call<SavedSearchRow[]>(new { op = "savedSearches", accountId = scope });
        return rows.Select(row => new SavedSearch(accounts, accountId, row)).ToArray();
    }

    public Task EditSavedSearch(string[] accountIds, string name, string query, bool remove) =>
        Call<Unit>(new { op = "editSavedSearch", accountIds, name, query, remove }, lane: edits);

    public Task<Dictionary<string, string>> Searches(string accountId) =>
        Call<Dictionary<string, string>>(new { op = "searches", accountId });
    // A null query removes the saved search.
    public Task SaveSearch(string accountId, string name, string? query) =>
        Call<Unit>(new { op = "saveSearch", accountId, name, query }, lane: edits);
    public Task<ParsedSearch> DescribeSearch(string accountId, string text, CancellationToken ct = default) =>
        Assist<ParsedSearch>(new { op = "searchFilters", accountId, text }, ct);
    public Task<RuleList> Rules(string accountId, CancellationToken ct = default) =>
        Call<RuleList>(new { op = "rules", accountId, action = "list" }, ct);
    public async Task<LabelRule> SaveRule(string accountId, LabelRule rule) =>
        (await Call<SavedRule>(new { op = "rules", accountId, action = "save", rule }, lane: edits).ConfigureAwait(false)).Rule;
    public Task DeleteRule(string accountId, string id) =>
        Call<JsonElement>(new { op = "rules", accountId, action = "delete", id }, lane: edits);
    public async Task<RulePreview> PreviewRule(string accountId, LabelRule rule, CancellationToken ct = default) =>
        new(this, accountId, rule, null, await Call<MatchPage>(new { op = "rules", accountId, action = "preview", rule }, ct).ConfigureAwait(false));
    public Task<AppliedLabels> ApplyRule(RulePreview page, int[] selected) =>
        Call<AppliedLabels>(new { op = "rules", page.AccountId, action = "apply", page.Rule, messageIds = page.Selection(this, selected, false) }, lane: edits);
    public async Task<int> UndoLabels(string accountId, string receipt) =>
        (await Call<LabelCount>(new { op = "rules", accountId, action = "undo", receipt }, lane: edits).ConfigureAwait(false)).Count;
    public async Task<MessageLabels[]> Labels(ThreadKey key, CancellationToken ct = default) =>
        (await Call<ThreadLabels>(new { op = "rules", key.AccountId, action = "labels", key.ThreadId }, ct).ConfigureAwait(false)).Messages;
    public async Task<bool> CorrectLabel(string accountId, string messageId, string label, bool restore) =>
        (await Call<LabelChange>(new { op = "rules", accountId, action = restore ? "restore" : "remove", messageId, label },
            lane: edits).ConfigureAwait(false)).Changed;
    public async Task<RulePreview> PreviewCleanup(string accountId, string sender, CancellationToken ct = default) =>
        new(this, accountId, null, sender, await Call<MatchPage>(new { op = "rules", accountId, action = "cleanup", sender }, ct).ConfigureAwait(false));
    public Task<Receipt> ArchiveCleanup(RulePreview page, int[] selected) =>
        Call<Receipt>(new { op = "cleanupArchive", page.AccountId, page.Sender, threadIds = page.Selection(this, selected, true) }, lane: edits);
    // Even status can record an empty day, so keep it in order with disable and reset.
    public Task<InboxAchievements> Achievements(string accountId, AchievementAction action, DateTimeOffset localTime) =>
        Call<InboxAchievements>(new { op = "achievements", accountId, action, offsetMinutes = (int)localTime.Offset.TotalMinutes }, lane: edits);

    // Every snippet call returns the mailbox's whole list. The first one of a new mailbox also stores its starters, so all of them
    // take their turn with the edits.
    public Task<Snippet[]> Snippets(string accountId) => Snippets(new { op = "snippets", accountId, action = "list" }, accountId);
    public Task<Snippet[]> AddSnippet(string accountId, string name, string text) =>
        Snippets(new { op = "snippets", accountId, action = "save", name, text }, accountId);
    // The mailbox, ID and revision come from the snippet as it was read, so a change reaches that snippet or nothing.
    public Task<Snippet[]> SaveSnippet(Snippet seen, string name, string text) =>
        Snippets(new { op = "snippets", seen.AccountId, action = "save", seen.Id, seen.Revision, name, text }, seen.AccountId);
    public Task<Snippet[]> DeleteSnippet(Snippet seen) =>
        Snippets(new { op = "snippets", seen.AccountId, action = "delete", seen.Id, seen.Revision }, seen.AccountId);
    private async Task<Snippet[]> Snippets(object request, string accountId)
    {
        var all = await Call<Snippet[]>(request, lane: edits).ConfigureAwait(false);
        return all.All(s => s.AccountId == accountId) ? all : throw new MailException("wrongAccount");
    }
    // The caller gets the session even if sign-in was canceled meanwhile, because it has to be ended.
    public Task<BrowserSession> GoogleStart(string clientId, string? loginHint, CancellationToken ct) =>
        Call<BrowserSession>(new { op = "googleStart", clientId, loginHint }, ct, stored: true);
    public Task GoogleCancel(string session) => Call<JsonElement>(new { op = "googleCancel", session });
    public Task<GoogleTokens> GoogleFinish(string session, CancellationToken ct) =>
        Call<GoogleTokens>(new { op = "googleFinish", session }, ct);
    public Task<GoogleTokens> GoogleRefresh(string clientId, string refreshToken, CancellationToken ct) =>
        Call<GoogleTokens>(new { op = "googleRefresh", clientId, refreshToken }, ct);
}
