using System.Text.Json.Serialization;

namespace Spoke;

// The conversation list carries the earliest active follow-up. Count includes this one.
public sealed record FollowUp(string DraftId, string Revision, [property: JsonRequired] long Due, uint Count, string? Recipient = null)
{
    public const string StopLabel = "Stop reminder";
    public override string ToString() => "FollowUp(<redacted>)";
    public string Heading(long now) => Due <= now ? "Due" : "Upcoming";
    public string Timing(long now, string time) => Due > now ? $"{time} if no reply" : time;
    [JsonIgnore] public string Extra => Count > 1 ? $" +{Count - 1} more" : "";
    [JsonIgnore] public string To => string.IsNullOrWhiteSpace(Recipient) ? "Recipient unknown" : Recipient.ReplaceLineEndings(" ").Trim();
}

public sealed record FollowUpResult(string ThreadId, string State, string? Receipt = null)
{
    public override string ToString() => "FollowUpResult(<redacted>)";
}

public sealed partial class Mail
{
    public Task<FollowUp[]> FollowUps(ThreadKey key, CancellationToken ct = default) =>
        Call<FollowUp[]>(new { op = "followUp", action = "list", key.AccountId, key.ThreadId }, ct);

    // Use the version shown when the action was chosen, even if another draft has since become earliest.
    public Task<FollowUpResult> EditFollowUp(Row row, long? due = null)
    {
        if (row.FollowUp is not { Count: > 0 } item || string.IsNullOrWhiteSpace(item.DraftId) ||
            string.IsNullOrWhiteSpace(item.Revision)) throw new MailException("conflict");
        return ChangeFollowUp(row.Key, new
        {
            op = "followUp", action = due == null ? "dismiss" : "reschedule",
            row.AccountId, row.ThreadId, item.DraftId, item.Revision, due
        });
    }

    public Task<FollowUpResult> UndoFollowUp(ThreadKey key, string receipt) =>
        ChangeFollowUp(key, new { op = "followUp", action = "undo", key.AccountId, receipt });

    private async Task<FollowUpResult> ChangeFollowUp(ThreadKey key, object request)
    {
        var result = await Call<FollowUpResult>(request, lane: edits, stored: true).ConfigureAwait(false);
        if (result.ThreadId != key.ThreadId || result.State is not ("active" or "dismissed" or "answered"))
            throw new MailException("conflict");
        return result;
    }
}
