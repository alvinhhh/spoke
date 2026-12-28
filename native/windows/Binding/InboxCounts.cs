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

    public (string Text, string Help) Badge(View view)
    {
        ulong unread = For(view);
        string number = unread.ToString("N0");
        // Keep one coverage marker even when no unread mail has been cached yet.
        string marker = Incomplete && (unread > 0 || view == View.Inbox) ? "*" : "";
        string help = unread switch
        {
            0 => "No unread threads",
            1 => "1 unread thread",
            _ => $"{number} unread threads"
        };
        if (Incomplete) help += " in cached mail. Count may be incomplete.";
        return ((unread == 0 ? "" : number) + marker, help);
    }
}

public sealed partial class Mail
{
    public Task<InboxCounts> InboxCounts(string? accountId = null, CancellationToken ct = default) =>
        Call<InboxCounts>(new { op = "inboxCounts", accountId }, ct);
}
