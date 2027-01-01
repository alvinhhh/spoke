using System.Text.Json.Serialization;

namespace Spoke;

public sealed record OpenActivityRow(
    [property: JsonRequired] string AccountId,
    [property: JsonRequired] string EventId,
    [property: JsonRequired, JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? Recipient,
    [property: JsonRequired] int RecipientCount,
    [property: JsonRequired] string Subject,
    [property: JsonRequired] long FirstLoadAt,
    [property: JsonRequired] long LastLoadAt,
    [property: JsonRequired] bool Sample,
    string? ThreadId = null,
    string? LastLoadSource = null)
{
    public override string ToString() => nameof(OpenActivityRow);

    [JsonIgnore] public string To => RecipientCount == 0 ? "Sent message"
        : RecipientCount == 1 && !string.IsNullOrWhiteSpace(Recipient)
        ? "To " + Recipient.ReplaceLineEndings(" ").Trim()
        : RecipientCount.ToString("N0") + (RecipientCount == 1 ? " recipient" : " recipients");

    // What asked for the latest image, which is not necessarily a reader. Only these words are ever shown, never the response itself.
    [JsonIgnore] public string? LatestClient => LastLoadSource switch
    {
        "phone" => "Possibly a phone",
        "tablet" => "Possibly a tablet",
        "computer" => "Possibly a computer",
        "proxy" => "Possibly an image proxy",
        "scanner" => "Possibly a scanner",
        "agent" => "Possibly an AI agent",
        _ => null
    };

    public string LatestLoad(Func<long, string> time) =>
        "Latest image load " + time(LastLoadAt) + (LatestClient is string client ? " · " + client : "");

    [JsonIgnore] public ThreadKey? Conversation => string.IsNullOrWhiteSpace(ThreadId) ? null : new(AccountId, ThreadId);
}

public sealed record OpenActivityPage(
    [property: JsonRequired, JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? AccountId,
    [property: JsonRequired] bool Enabled,
    [property: JsonRequired] bool Partial,
    [property: JsonRequired] OpenActivityRow[] Rows)
{
    public override string ToString() => nameof(OpenActivityPage);
}

public sealed partial class Mail
{
    private sealed record OpenActivityRequest(string Op,
        [property: JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? AccountId, bool Refresh, bool StatusOnly);

    public async Task<OpenActivityPage> OpenActivity(string? accountId = null, bool refresh = false, bool statusOnly = false,
        CancellationToken ct = default)
    {
        if (refresh && statusOnly) throw new ArgumentException("A status request cannot refresh activity.");
        return await Call<OpenActivityPage>(new OpenActivityRequest("openActivity", accountId, refresh, statusOnly), ct,
            lane: refresh ? this.refresh : null, prepare: page =>
            {
                if (page.AccountId != accountId) throw new MailException("wrongAccount");
                if (page.Rows == null || (!page.Enabled || statusOnly) && page.Rows.Length != 0)
                    throw new MailException("internal");
                var keys = new HashSet<(string, string)>();
                long previous = long.MaxValue;
                foreach (var row in page.Rows)
                {
                    if (row == null || string.IsNullOrWhiteSpace(row.AccountId) || string.IsNullOrWhiteSpace(row.EventId) ||
                        accountId != null && row.AccountId != accountId) throw new MailException("wrongAccount");
                    if (row.Subject == null || row.RecipientCount < 0 || row.FirstLoadAt < 0 || row.LastLoadAt < row.FirstLoadAt ||
                        row.LastLoadAt > previous || !keys.Add((row.AccountId, row.EventId))) throw new MailException("internal");
                    previous = row.LastLoadAt;
                }
            }).ConfigureAwait(false);
    }

    public Task<Row?> OpenActivityConversation(OpenActivityRow activity, CancellationToken ct = default) =>
        activity.Conversation is { } key ? CachedConversation(key, ct) : Task.FromResult<Row?>(null);

    // Only a single read from the start can establish that a conversation is
    // absent. It may have moved ahead of the last page as new mail arrived.
    public async Task<Row?> SidebarRow(ThreadKey key, View view, MailPage page, bool hasPreviousPage = false,
        CancellationToken ct = default)
    {
        if (view is not (View.All or View.Trash) || (!hasPreviousPage && !page.More) ||
            page.Rows.Any(row => row.Key == key)) return null;
        Row? row;
        try { row = await CachedConversation(key, ct, requireTrash: view == View.Trash).ConfigureAwait(false); }
        catch (MailException e) when (e.Code == "unavailable") { return null; }
        return row is { Count: > 0 } ? row : null;
    }

    // Both sidebar tabs can open mail outside the current page. Prepare its
    // list metadata on the worker that reads the conversation.
    private async Task<Row?> CachedConversation(ThreadKey key, CancellationToken ct, Message? preview = null,
        bool requireTrash = false)
    {
        Row? row = null;
        await Thread(key, ct, messages =>
        {
            if (messages.Any(message => message.AccountId != key.AccountId || message.ThreadId != key.ThreadId))
                throw new MailException("wrongAccount");
            if (messages.Length == 0 || requireTrash && !messages.Any(message => message.Folder == "trash")) return;
            var latest = messages.LastOrDefault(message => message.Folder != "drafts") ?? messages[^1];
            if (preview != null && (latest.IsUnsent() || latest.Id != preview.Id || latest.Revision != preview.Revision))
                return;
            row = new(key.AccountId, key.ThreadId, string.IsNullOrWhiteSpace(latest.SenderName) ? latest.From : latest.SenderName,
                latest.Subject, "", latest.At, messages.Any(message => message.Unread), messages.Any(message => message.Starred),
                messages.Count(message => message.Folder != "drafts"), messages.Any(message => message.Attachments.Length > 0),
                "", "", latest.Folder, messages.Any(message => message.Folder == "drafts"),
                InboxMembership: messages.Any(message => message.Folder == "inbox"));
        }).ConfigureAwait(false);
        return row;
    }
}

// Access from the window dispatcher only. Selection clears the previous mailbox
// synchronously; canceled or superseded responses cannot repopulate it.
public sealed class OpenActivitySession
{
    private readonly QuerySlot status = new(), activity = new();
    private (Mail Store, Account[] Accounts, string? Id, CancellationToken Lifetime)? scope;
    private long generation;
    public long Generation => generation;
    public bool Enabled { get; private set; }
    public bool Busy { get; private set; }
    public bool Partial { get; private set; }
    public bool Failed { get; private set; }
    public OpenActivityRow[] Rows { get; private set; } = [];
    public event Action? Changed;
    public bool Owns(OpenActivityRow row) => Enabled && scope is { } selected &&
        !selected.Lifetime.IsCancellationRequested && Rows.Contains(row);

    public bool Select(Mail store, Account[] accounts, string? accountId, CancellationToken lifetime = default)
    {
        var next = (store, accounts, accountId, lifetime);
        if (scope == next) return false;
        Reset();
        scope = next;
        return true;
    }

    public void Reset()
    {
        generation++;
        scope = null;
        status.Cancel();
        activity.Cancel();
        (Enabled, Busy, Partial, Failed, Rows) = (false, false, false, false, []);
        Changed?.Invoke();
    }

    public void Leave()
    {
        activity.Cancel();
        Busy = false;
    }

    public async Task Status()
    {
        if (scope is not { } selected || selected.Lifetime.IsCancellationRequested) return;
        long visit = generation;
        var source = status.Start();
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(source.Token, selected.Lifetime);
        bool Current() => generation == visit && status.Active(source) && !linked.IsCancellationRequested;
        try
        {
            var page = await selected.Store.OpenActivity(selected.Id, statusOnly: true, ct: linked.Token);
            if (!Current()) return;
            Enabled = page.Enabled;
            if (!Enabled)
            {
                activity.Cancel();
                (Rows, Partial, Failed, Busy) = ([], false, false, false);
            }
            Changed?.Invoke();
        }
        catch (Exception) when (!Current()) { }
        catch (Exception)
        {
            activity.Cancel();
            (Enabled, Rows, Partial, Failed, Busy) = (false, [], false, false, false);
            Changed?.Invoke();
        }
        finally { status.Finish(source); }
    }

    // Entering presents the local cache before the one explicit service request.
    public Task Enter() => Load(cachedFirst: true, refreshAfter: true);
    public Task Cached() => Load(cachedFirst: true, refreshAfter: false);
    public Task Refresh() => Load(cachedFirst: false, refreshAfter: true);

    private async Task Load(bool cachedFirst, bool refreshAfter)
    {
        if (!Enabled || scope is not { } selected || selected.Lifetime.IsCancellationRequested) return;
        long visit = generation;
        var source = activity.Start();
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(source.Token, selected.Lifetime);
        bool Current() => generation == visit && activity.Active(source) && !linked.IsCancellationRequested;
        void Present(OpenActivityPage page)
        {
            if (page.Rows.Any(row => !selected.Accounts.Any(a => a.Id == row.AccountId && a.Sample == row.Sample)))
                throw new MailException("wrongAccount");
            (Enabled, Partial, Rows) = (page.Enabled, page.Partial, page.Rows);
            Changed?.Invoke();
        }
        (Busy, Failed) = (true, false);
        Changed?.Invoke();
        try
        {
            if (cachedFirst)
            {
                var cached = await selected.Store.OpenActivity(selected.Id, ct: linked.Token);
                if (!Current()) return;
                Present(cached);
                if (!Enabled || !refreshAfter) return;
            }
            var page = await selected.Store.OpenActivity(selected.Id, refresh: true, ct: linked.Token);
            if (Current()) Present(page);
        }
        catch (Exception) when (!Current()) { }
        catch (Exception)
        {
            Failed = true;
        }
        finally
        {
            if (Current())
            {
                Busy = false;
                Changed?.Invoke();
            }
            activity.Finish(source);
        }
    }
}
