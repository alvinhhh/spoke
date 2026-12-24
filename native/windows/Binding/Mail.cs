using System.Runtime.InteropServices;
using System.Security.Cryptography;

namespace Spoke;

internal static class Native
{
    const string Lib = "spoke";
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern ulong spoke_open([MarshalAs(UnmanagedType.LPUTF8Str)] string path,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string key);
    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern nint spoke_call(ulong handle, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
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
    void Cancel(ulong id);
    void Close();
}

internal sealed class NativeEngine(ulong handle) : IEngine
{
    public string Call(ulong id, string json)
    {
        nint ptr = Native.spoke_call(handle, id, json);
        if (ptr == 0) throw new MailException("internal");
        try { return Marshal.PtrToStringUTF8(ptr) ?? throw new MailException("internal"); }
        finally { Native.spoke_free(ptr); }
    }
    public void Cancel(ulong id) => Native.spoke_cancel(handle, id);
    public void Close() => Native.spoke_close(handle);
}

public sealed class Mail : IAsyncDisposable
{
    private readonly IEngine engine;
    private readonly Lock gate = new();
    private readonly SemaphoreSlim edits = new(1), refresh = new(1);
    private readonly CancellationTokenSource lifetime = new();
    private readonly TaskCompletionSource drained = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int pending;
    private ulong serial;
    private Task? closing;

    internal Mail(IEngine engine) => this.engine = engine;

    public static Task<Mail> Open(string path, byte[] key)
    {
        if (!Path.IsPathFullyQualified(path) || path.Contains('\0') || key.Length != 32)
            throw new ArgumentException("Expected absolute path and 32-byte key.");
        var copy = key.ToArray();
        return Task.Run(() =>
        {
            try
            {
                var h = Native.spoke_open(path, Convert.ToBase64String(copy));
                return h == 0 ? throw new MailException("storage") : new Mail(new NativeEngine(h));
            }
            finally { CryptographicOperations.ZeroMemory(copy); }
        });
    }

    // Stale results are dropped, except when the engine has already stored something the caller must know about.
    private async Task<T> Call<T>(object request, CancellationToken token = default, SemaphoreSlim? lane = null, bool stored = false)
    {
        ulong id;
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
            if (lane != null) await lane.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                Task cancellation = Task.CompletedTask;
                T data;
                try
                {
                    data = await Task.Run(() =>
                    {
                        string json = Wire.Encode(request);
                        using var cancel = ct.Register(() => cancellation = Task.Run(() => engine.Cancel(id)));
                        ct.ThrowIfCancellationRequested();
                        string result = engine.Call(id, json);
                        if (!stored) ct.ThrowIfCancellationRequested();
                        return Wire.Decode<T>(result);
                    }, ct).ConfigureAwait(false);
                }
                finally { await cancellation.ConfigureAwait(false); }
                if (!stored) ct.ThrowIfCancellationRequested();
                return data;
            }
            finally { lane?.Release(); }
        }
        finally
        {
            lock (gate)
                if (--pending == 0 && closing != null) drained.TrySetResult();
        }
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
    public Task<Account[]> Sample() => Call<Account[]>(new { op = "sample" }, lane: edits);
    public Task<MailPage> List(string? accountId = null, View view = View.Inbox, string? query = null,
        int limit = 50, int offset = 0, CancellationToken ct = default) =>
        Call<MailPage>(new { op = "list", accountId, view, query, limit, offset }, ct);
    public Task<Message[]> Thread(ThreadKey key, CancellationToken ct = default) =>
        Call<Message[]>(new { op = "thread", key.AccountId, key.ThreadId }, ct);
    public Task<Attachment> Attachment(string accountId, string messageId, int index, CancellationToken ct = default) =>
        Call<Attachment>(new { op = "attachment", accountId, messageId, index }, ct);
    public Task<Receipt> Mutate(ThreadKey[] keys, Mutation action) =>
        Call<Receipt>(new { op = "mutate", keys, action }, lane: edits);
    public Task<Receipt> Snooze(ThreadKey[] keys, long until) =>
        Call<Receipt>(new { op = "snooze", keys, until }, lane: edits);
    public Task Undo(string receipt) => Call<Unit>(new { op = "undo", receipt }, lane: edits);
    public Task<Draft> Compose(string accountId, ComposeMode mode = ComposeMode.New, string? threadId = null, string? sender = null) =>
        Call<Draft>(new { op = "compose", accountId, mode, threadId, sender }, lane: edits);
    public Task<string> Identity(Draft draft) => Call<string>(new { op = "identity", draft.AccountId, draft });
    public Task<Draft> Save(Draft draft) => Call<Draft>(new { op = "save", draft }, lane: edits);
    public Task<Draft[]> Drafts(string? accountId = null) => Call<Draft[]>(new { op = "drafts", accountId });
    public Task Discard(string accountId, string draftId) => Call<Unit>(new { op = "discard", accountId, draftId }, lane: edits);
    public Task<Outgoing> Queue(Draft draft) => Call<Outgoing>(new { op = "queue", draft }, lane: edits);
    public Task<Outgoing[]> Outbox(string? accountId = null) => Call<Outgoing[]>(new { op = "outbox", accountId });
    public Task<Draft> CancelSend(string accountId, string draftId) =>
        Call<Draft>(new { op = "cancelSend", accountId, draftId }, lane: edits);
    public Task Tick() => Call<Unit>(new { op = "tick" }, lane: edits);
    public Task<Changes> Changes(long since) => Call<Changes>(new { op = "changes", since });
    public Task Remove(string accountId, bool discardUnsent = false) =>
        Call<Unit>(new { op = "remove", accountId, discardUnsent }, lane: edits);
    public Task<Account> Connect(Provider provider, string token, string? expectedId, CancellationToken ct = default) =>
        Call<Account>(new { op = "connect", provider, token, expectedId }, ct, refresh, stored: true);
    public Task<SyncPage> Sync(string accountId, string token, CancellationToken ct = default) =>
        Call<SyncPage>(new { op = "sync", accountId, token }, ct, refresh);
    public Task<SyncPage> RemoteSearch(string accountId, string token, string query, CancellationToken ct) =>
        Call<SyncPage>(new { op = "remoteSearch", accountId, token, query }, ct, refresh);
    public Task SetLocalAI(string accountId, bool enabled) =>
        Call<Unit>(new { op = "setLocalAI", accountId, enabled }, lane: edits);
    public Task<Suggestion> Suggest(Draft draft, string instruction, CancellationToken ct = default) =>
        Call<Suggestion>(new { op = "suggest", draft.AccountId, draft.ThreadId, instruction, draft }, ct);
    public Task<Draft> ApplySuggestion(Draft draft, string proposalId, string? editedBody) =>
        Call<Draft>(new { op = "applySuggestion", draft.AccountId, proposalId, draft, editedBody }, lane: edits);
    public Task CancelSuggestion(string accountId, string proposalId) =>
        Call<Unit>(new { op = "cancelSuggestion", accountId, proposalId });
    public Task<Suggestion> Summary(ThreadKey key, CancellationToken ct) =>
        Call<Suggestion>(new { op = "summary", key.AccountId, key.ThreadId }, ct);
    public Task<MailStatus> Status(string accountId) => Call<MailStatus>(new { op = "status", accountId });
    public Task Retry(string accountId) => Call<Unit>(new { op = "retry", accountId }, lane: edits);
    public Task<Reminder[]> Reminders(string accountId) => Call<Reminder[]>(new { op = "reminders", accountId });
    public Task Dismiss(string accountId, string draftId) => Call<Unit>(new { op = "dismiss", accountId, draftId }, lane: edits);
    public Task Classify(ThreadKey key, string? category) =>
        Call<Unit>(new { op = "classify", key.AccountId, key.ThreadId, category }, lane: edits);
    public Task<Dictionary<string, string>> Searches(string accountId) =>
        Call<Dictionary<string, string>>(new { op = "searches", accountId });
    // A null query removes the saved search.
    public Task SaveSearch(string accountId, string name, string? query) =>
        Call<Unit>(new { op = "saveSearch", accountId, name, query }, lane: edits);
    public Task<ParsedSearch> DescribeSearch(string accountId, string text, CancellationToken ct = default) =>
        Call<ParsedSearch>(new { op = "searchFilters", accountId, text }, ct);
    public Task<BrowserSession> GoogleStart(string clientId, CancellationToken ct) =>
        Call<BrowserSession>(new { op = "googleStart", clientId }, ct);
    public Task<GoogleTokens> GoogleFinish(string session, CancellationToken ct) =>
        Call<GoogleTokens>(new { op = "googleFinish", session }, ct);
    public Task<GoogleTokens> GoogleRefresh(string clientId, string refreshToken, CancellationToken ct) =>
        Call<GoogleTokens>(new { op = "googleRefresh", clientId, refreshToken }, ct);
}
