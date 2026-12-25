namespace Spoke;

public sealed record LabelRule(string Label, string? Sender = null, string? Domain = null, string? Recipient = null,
    string? Subject = null, bool? HasAttachment = null, bool Enabled = false, string? Id = null);
public sealed record LabelUndo(string Receipt, string Label, int Count, long At);
public sealed record RuleList(LabelRule[] Rules, LabelRule[] Suggestions, LabelUndo[] Undo);
public sealed record MessageLabels(string MessageId, string[] Labels, string[] Exceptions);
public sealed record RuleMatch(string MessageId, string ThreadId, string Sender, string Subject, long At);
public sealed record AppliedLabels(int Count, string Receipt);
internal sealed record MatchPage(RuleMatch[] Matches, bool HasMore);
internal sealed record SavedRule(LabelRule Rule);
internal sealed record ThreadLabels(MessageLabels[] Messages);
internal sealed record LabelChange(bool Changed);
internal sealed record LabelCount(int Count);

// A selection always refers to the displayed page, even if another mailbox or rule is open by the time it runs.
// The engine checks eligibility again in the same transaction as the change.
public sealed class RulePreview
{
    private readonly Mail store;

    internal RulePreview(Mail store, string accountId, LabelRule? rule, string? sender, MatchPage page)
    {
        this.store = store;
        (AccountId, Rule, Sender, Matches, HasMore) = (accountId, rule, sender, Array.AsReadOnly(page.Matches), page.HasMore);
    }

    public string AccountId { get; }
    public LabelRule? Rule { get; }
    public string? Sender { get; }
    public IReadOnlyList<RuleMatch> Matches { get; }
    public bool HasMore { get; }

    internal string[] Selection(Mail owner, int[] indices, bool cleanup)
    {
        if (store != owner) throw new MailException("wrongAccount");
        if (cleanup != (Sender != null) || indices.Length is < 1 or > 100 || indices.Any(i => i < 0 || i >= Matches.Count))
            throw new MailException("invalid");
        var ids = indices.Select(i => cleanup ? Matches[i].ThreadId : Matches[i].MessageId).ToArray();
        if (ids.Any(string.IsNullOrEmpty) || ids.Distinct().Count() != ids.Length) throw new MailException("invalid");
        return ids;
    }
}

public enum AchievementAction { Status, Enable, Disable, Reset }
public sealed record Milestone(uint Days, bool Earned);
public sealed record InboxAchievements(bool Enabled, bool Complete, ulong InboxCount, uint Days, uint Streak, uint Best,
    bool Today, Milestone[] Milestones);
