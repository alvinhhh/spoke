using System.Text.Json.Serialization;

namespace Spoke;

public sealed record InboxCounts(
    [property: JsonRequired] ulong Inbox,
    [property: JsonRequired] ulong Important,
    [property: JsonRequired] ulong NeedsReply,
    [property: JsonRequired] ulong Waiting,
    [property: JsonRequired] ulong Newsletters,
    [property: JsonRequired] bool Incomplete)
{
    public ulong For(View view) => view switch
    {
        View.Inbox => Inbox,
        View.Important => Important,
        View.NeedsReply => NeedsReply,
        View.Waiting => Waiting,
        View.Newsletters => Newsletters,
        _ => throw new ArgumentOutOfRangeException(nameof(view))
    };
}

public sealed partial class Mail
{
    public Task<InboxCounts> InboxCounts(string? accountId = null, CancellationToken ct = default) =>
        Call<InboxCounts>(new { op = "inboxCounts", accountId }, ct);
}
