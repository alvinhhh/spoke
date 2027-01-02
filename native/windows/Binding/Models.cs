using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record Account(string Id, string Provider, string Email, string Name, string[] Aliases, string Signature, bool Sample)
{
    // Null for a provider this version does not know. Nothing takes it for another one, because a sign-in belongs to its provider.
    [JsonIgnore] public Provider? Kind => Provider switch
    {
        "gmail" => Spoke.Provider.Gmail, "graph" => Spoke.Provider.Graph, "imap" => Spoke.Provider.Imap, "pop3" => Spoke.Provider.Pop3, _ => null
    };
    // Signs in at its own two servers with an app password.
    [JsonIgnore] public bool Standard => Kind is Spoke.Provider.Imap or Spoke.Provider.Pop3;
    // Any other mailbox is searched on this device only.
    [JsonIgnore] public bool SearchesOnline => !Sample && Kind is Spoke.Provider.Gmail or Spoke.Provider.Graph;
    // Gmail can let a mailbox send from addresses it doesn't own. The engine knows which of them are verified.
    [JsonIgnore] public bool LooksUpSenders => !Sample && Kind == Spoke.Provider.Gmail;
}
public sealed record ThreadKey(string AccountId, string ThreadId);
public sealed record ComposeSource(string Id, string? Version = null);
public sealed record Attachment(string Name, string Mime, string Data)
{
    public override string ToString() => "Attachment(<redacted>)";
}
public sealed record AttachmentPreview(string Text)
{
    public override string ToString() => "AttachmentPreview(<redacted>)";
}
public sealed record AttachmentVersion(long Bytes, string Version, bool CanPreviewText = false)
{
    public override string ToString() => "AttachmentVersion(<redacted>)";
}
public sealed record Message(string AccountId, string Id, string ThreadId, string InternetId, string InReplyTo,
    string[] References, string From, string SenderName, string[] To, string[] Cc, string ReplyTo,
    string Subject, string Body, long At, bool Unread, bool Starred, string Folder,
    string[] Labels, Attachment[] Attachments, string Revision, string[]? Bcc = null,
    [property: JsonConverter(typeof(BodyRunsConverter))] BodyRun[]? BodyRuns = null,
    int RemoteImages = 0, int SuspectedTrackers = 0, bool ReceiptRequested = false,
    AttachmentVersion?[]? AttachmentInfo = null)
{
    internal bool IsUnsent() => Folder.Equals("drafts", StringComparison.OrdinalIgnoreCase) ||
        Folder.Equals("outbox", StringComparison.OrdinalIgnoreCase);

    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public bool? CanReplyAll { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? ComposeVersion { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? ContentVersion { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public MessageLinks WebLinks { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public FormattedLinks FormattedLinks { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public MessagePictures? Pictures { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting), JsonConverter(typeof(ReaderHtmlConverter))]
    public string? ReaderHtml { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting), JsonConverter(typeof(HtmlVersionConverter))]
    public int? HtmlVersion { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public bool NeedsHtmlRefresh { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public bool CanRequestHtml { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public string? HtmlRefreshIssue { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public string? FormatSender { get; init; }
    // False for mail stored before Spoke noted where its pictures go.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
    public bool ImagesScanned { get; init; }
    // Both come from the sender's own headers and are unverified. See MessageSource.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull), JsonConverter(typeof(SendingAppConverter))]
    public SendingApp? SentWith { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
    public bool AutoSubmitted { get; init; }
    public override string ToString() => "Message(<redacted>)";

    public AttachmentVersion? FileAt(int index) =>
        AttachmentInfo?.Length == Attachments.Length && (uint)index < Attachments.Length &&
        AttachmentInfo[index] is { Bytes: >= 0 } file && !string.IsNullOrWhiteSpace(file.Version) ? file : null;
}
public sealed record Draft(string Id, string AccountId, string? ThreadId, string To, string Cc, string Bcc,
    string Subject, string Body, Attachment[] Attachments, long? SendAt, long? RemindAt, [property: JsonRequired] long Revision)
{
    // The engine's own record that this draft started as a new message, and not as a forward, a reply or a copy. Some answers leave it out,
    // so it takes no part in comparing two versions. It is never sent back, and the engine checks its record again before queuing.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public bool NewComposition { get => marks.New; init => marks = marks with { New = value }; }
    // This draft was queued as separate messages before. Under the same rules, and the engine refuses an unconfirmed group by itself.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public bool WasSeparate { get => marks.Separate; init => marks = marks with { Separate = value }; }
    private readonly Marks marks;
    private readonly record struct Marks(bool New, bool Separate)
    {
        public bool Equals(Marks other) => true;
        public override int GetHashCode() => 0;
    }
    public override string ToString() => "Draft(<redacted>)";
    // Nothing was written yet: no text and no file, or only the signature the mailbox puts into a reply. The engine refuses to queue it.
    // Runs for every edit, so text that starts with anything else is answered without a copy.
    public bool IsEmptyReply(string signature)
    {
        if (ThreadId == null || Attachments.Length > 0) return false;
        var text = Body.AsSpan().Trim();
        if (text.IsEmpty || text is "--") return true;
        int end = text.IndexOfAny('\r', '\n');
        if (end < 0 || text[..end].TrimEnd() is not "--") return false;
        var signed = DraftSession.Plain(signature.Trim());
        return signed.Length > 0 && DraftSession.Plain(text[end..].Trim().ToString()) == signed;
    }
    internal bool Matches(Draft expected) => this with { Attachments = expected.Attachments } == expected &&
        Attachments != null && Attachments.SequenceEqual(expected.Attachments);
}
public sealed record Row(string AccountId, string ThreadId, string Sender, string Subject, string Preview,
    long At, bool Unread, bool Starred, int Count, bool HasAttachments, string Category, string Reason, string Folder, bool HasDraft = false,
    [property: JsonConverter(typeof(SearchMatchConverter))] SearchMatch? SearchMatch = null, FollowUp? FollowUp = null,
    [property: JsonPropertyName("inInbox")] bool? InboxMembership = null, bool Related = false,
    // Grows with each new message the engine sees reach this mailbox's Inbox while it runs.
    // Missing or 0 means it has not seen this one arrive.
    long? InboxArrival = null,
    long? InboxThrough = null,
    long? InboxCandidate = null)
{
    [JsonIgnore] public ThreadKey Key => new(AccountId, ThreadId);
    [JsonIgnore] public bool InInbox => InboxMembership ?? Folder == "inbox";
    public bool HasNewMessagesSince(Row previous) => At > previous.At || Count > previous.Count;
}
public sealed record MailPage(Row[] Rows, bool More, bool Incomplete, bool Offline, long Version, bool CanTryRelated = false,
    string? ShorterQuery = null, string[]? OfflineAccounts = null)
{
    public bool IsOffline(string accountId) => Offline || OfflineAccounts?.Contains(accountId) == true;

    // Only carry coverage over rows kept in the same view. Keep the last page's
    // cursor and never infer a scope-wide outage from separate mailbox failures.
    public MailPage WithEarlierCoverage(MailPage? earlier)
    {
        if (earlier == null) return this;
        var disconnected = OfflineAccounts;
        if (!Offline && earlier.OfflineAccounts is { Length: > 0 } previous)
            disconnected = previous.Union(OfflineAccounts ?? []).ToArray();
        return this with
        {
            OfflineAccounts = disconnected,
            Incomplete = Incomplete || earlier.Incomplete || earlier.Offline
        };
    }
}
public sealed record Receipt([property: JsonPropertyName("receipt")] string ReceiptId, int Changed)
{
    // Present for a partial batch, for example when another device filed a row first.
    public ThreadKey[]? ChangedKeys { get; init; }
}
// ToPreview and FromPreview are for display in Outbox and the open conversation only.
// Keep both out of notifications and identify a queued message by its account, draft and ticket.
// FromPreview never picks a sender: Identity does.
// SeparateCount is only there while one ticket stands for several copies. The engine makes the copies all at once, each an item of its own,
// so none of them has been sent while there still is a count, whatever the state.
public sealed record Outgoing(string AccountId, string DraftId, string Subject, long Due, string State, string Ticket = "",
    string? ThreadId = null, bool DoneAfterSend = false, string? ToPreview = null, string? FromPreview = null, bool NeedsSignIn = false,
    int? SeparateCount = null)
{
    public const string SignInNote = "Sign in again to send";
    // Only a waiting message is held up by the sign-in. Any other delivery state matters more.
    [JsonIgnore] public bool AwaitsSignIn => NeedsSignIn && State == "queued";
    [JsonIgnore] public bool IsQueuedReply => State == "queued" && !string.IsNullOrWhiteSpace(AccountId) &&
        !string.IsNullOrWhiteSpace(ThreadId);
    [JsonIgnore] public string FilingNote => DoneAfterSend && IsQueuedReply ? "Done after sending" : "";
    [JsonIgnore] public bool IsSeparate => SeparateCount > 1;
    // How many messages leave when this item does.
    [JsonIgnore] public int Messages => SeparateCount is > 1 and int count ? count : 1;
    [JsonIgnore] public string SeparateNote => IsSeparate ? $"{Messages} separate messages" : "";
    // The engine stopped before it made any copy, because the original draft was no longer as it was queued. Trying again is never offered.
    [JsonIgnore] public string? HeldNote => IsSeparate && State is "failed" or "uncertain"
        ? $"Spoke hasn’t sent any of these {Messages} messages. The original draft may have been changed or sent somewhere else. " +
            "Check Drafts and Sent at your mail provider before you send it again." : null;
    // Empty when the engine leaves the address out.
    [JsonIgnore] public string ToLine => AddressLine("To ", ToPreview);
    [JsonIgnore] public string FromLine => AddressLine("From ", FromPreview);
    // The note goes first, so a long address can't push it out of a narrow row.
    [JsonIgnore] public string RowDetail => Joined(SeparateNote, FilingNote, ToLine, FromLine);

    // Give the normal delivery attempt its first minute before showing a delay.
    public string? OverdueLabel(long now) => State == "queued" && !NeedsSignIn && Due <= now - 60
        ? IsQueuedReply ? "Reply overdue" : "Overdue"
        : null;

    // The chosen time is kept, but nothing leaves at that time until somebody signs in.
    public string WaitingText(Func<long, string> when, long now) =>
        AwaitsSignIn ? $"{SignInNote} · {(IsQueuedReply ? "Reply queued" : "Queued")} for {when(Due)}"
        : OverdueLabel(now) is { } late ? $"{late} · {when(Due)}. Spoke retries automatically while open and online."
        : IsQueuedReply ? $"Reply queued · {when(Due)}"
        : Due > now ? $"Scheduled for {when(Due)}" : "Waiting to send";
    public string QueuedNotice(bool scheduled, bool done, Func<long, string> when) =>
        IsSeparate ? (scheduled && !AwaitsSignIn ? $"Sends {when(Due)}" : scheduled ? $"Queued for {when(Due)}" : "Queued") +
            $" as {SeparateNote}." + (AwaitsSignIn ? $" {SignInNote}." : "")
        : AwaitsSignIn ? (scheduled ? $"Queued for {when(Due)}. " : "Queued. ") + SignInNote + (done ? " · Done after sending." : ".")
        : scheduled ? (done ? $"Sends {when(Due)} · Done after sending." : $"Sends {when(Due)}.")
        : done ? "Queued · Done after sending." : "Queued.";
    public string MovedNotice(Func<long, string> when) => QueuedNotice(true, FilingNote.Length > 0, when);

    private static string AddressLine(string label, string? address) =>
        string.IsNullOrWhiteSpace(address) ? "" : label + address.ReplaceLineEndings(" ").Trim();
    private static string Joined(params string[] parts) => string.Join(" · ", parts.Where(s => s.Length > 0));

    // Keep one summary per filing action. Only the reply whose time we show can supply its recipient and sender.
    public static Dictionary<ThreadKey, string> ReplyNotices(IEnumerable<Outgoing> items, Func<long, string> when)
    {
        string Describe(IGrouping<string, Outgoing> group)
        {
            var next = group.First();
            var due = when(next.Due);
            var count = group.Count();
            var label = next.AwaitsSignIn
                ? $"{SignInNote} · {(count == 1 ? "Reply queued for" : $"{count} replies queued, first for")} {due}"
                : count == 1 ? $"Reply queued · {due}" : $"{count} replies queued · Next {due}";
            var detail = Joined(next.FilingNote, next.ToLine);
            // Leave room for the conversation and Open Outbox, even with a long recipient list.
            const int limit = 120;
            if (detail.Length > limit)
            {
                var text = new System.Globalization.StringInfo(detail);
                if (text.LengthInTextElements > limit) detail = text.SubstringByTextElements(0, limit) + "…";
            }
            // Added after the cut, so the whole address can be checked. The mailbox address never stands in for a missing one.
            return Joined(label, detail, string.IsNullOrWhiteSpace(next.Ticket) ? "" : next.FromLine);
        }

        return items.Where(item => item.IsQueuedReply).GroupBy(item => new ThreadKey(item.AccountId, item.ThreadId!))
            .ToDictionary(thread => thread.Key, thread => string.Join("\n",
                thread.OrderBy(item => item.Due).GroupBy(item => item.FilingNote).Select(Describe)));
    }

    // The summary can span filing groups. Never turn its first time or recipient into a choice of send.
    // Only the text includes the sender and the sign-in note. A change to either alone must not invalidate a ticket.
    public static Dictionary<ThreadKey, (string Text, Outgoing? Item)> ReaderReplies(Outgoing[] items, Func<long, string> when, long now)
    {
        var pending = items.Where(item => item.State != "submitted").ToLookup(item => (item.AccountId, item.ThreadId));
        var drafts = items.ToLookup(item => (item.AccountId, item.DraftId));
        Outgoing? Single(ThreadKey key)
        {
            var group = pending[(key.AccountId, key.ThreadId)];
            if (group.Count() != 1) return null;
            var item = group.First();
            return item.IsQueuedReply && item.Due > now && Timeline.Local(item.Due, System.Globalization.CultureInfo.CurrentCulture) != null &&
                !string.IsNullOrWhiteSpace(item.DraftId) && !string.IsNullOrWhiteSpace(item.Ticket) &&
                !string.IsNullOrWhiteSpace(item.ToPreview) && drafts[(item.AccountId, item.DraftId)].Count() == 1
                ? item with { FromPreview = null, NeedsSignIn = false } : null;
        }
        return ReplyNotices(items, when).ToDictionary(pair => pair.Key, pair => (pair.Value, Single(pair.Key)));
    }

    // A withdrawal can outlive the reader. Only reopen its exact saved revision and pin the
    // sender for DraftSession.Open, including when the reply was sent from an alias.
    public async Task<string?> RestoredSender(Mail store, Draft draft, Func<bool> current)
    {
        if (!IsQueuedReply || draft.AccountId != AccountId || draft.Id != DraftId || draft.ThreadId != ThreadId ||
            draft.Revision < 0 || !current()) return null;
        var saved = await store.OpenDraft(AccountId, DraftId, draft.Revision);
        if (!current() || !saved.Matches(draft)) return null;
        var sender = await store.Identity(saved);
        return current() && !string.IsNullOrWhiteSpace(sender) ? sender : null;
    }

    public override string ToString() => "Outgoing(<redacted>)";
}
// Without text and files, which load when a draft opens. The preview is a short untrusted excerpt, empty unless it was asked for.
public sealed record DraftRow(string AccountId, string Id, [property: JsonRequired] long Revision, string Subject, string To, long Updated, bool HasAttachments,
    string Preview = "", bool HasCc = false, bool HasBcc = false, string? CcPreview = null, string? BccPreview = null)
{
    internal bool HasPreview => !string.IsNullOrEmpty(Preview) || CcPreview != null || BccPreview != null;
    public override string ToString() => "DraftRow(<redacted>)";
}
public sealed record DraftPage([property: JsonRequired] DraftRow[] Rows, [property: JsonRequired] bool More);
public sealed record MailboxOverview([property: JsonRequired] DraftPage Drafts,
    [property: JsonRequired] Dictionary<string, DeliveryIssues> Delivery, [property: JsonRequired] Outgoing[] Outbox,
    [property: JsonRequired] Dictionary<string, string> Searches)
{
    public override string ToString() => "MailboxOverview(<redacted>)";
}
// The state is conflict, missing, rejected, unconfirmed or retrying. The last two settle without the user.
public sealed record DraftTrouble(string DraftId, string State);
public sealed record UncertainSend(string DraftId, string InternetId, string? AccountId = null);
public sealed record EarlierSend(string DraftId, long? SentAt = null);
public sealed record DeliveryIssues(DraftTrouble[] Drafts, UncertainSend[] Uncertain, EarlierSend[] Earlier)
{
    public string? Draft(string id) => Drafts.FirstOrDefault(d => d.DraftId == id)?.State;
}
public sealed record Suggestion(string Text, string[] SourceIds, long Revision, string? ProposalId = null, long? ExpiresAt = null,
    string? Message = null, ModelWarning[]? Warnings = null, SummaryFact[]? Facts = null);
// Only a summary has these. Each names the exact version of the message it was taken from.
public sealed record SummaryFact(SummarySource Source);
public sealed record SummarySource(string AccountId, string ThreadId, string MessageId, string Revision);
// A text to insert into messages of one mailbox. Its ID and revision go back as they came.
public sealed record Snippet(string Id, string AccountId, long Revision, string Name, string Text);
public sealed record Reminder(string DraftId, string ThreadId, long Due, string State);
public sealed record ParsedSearch(string? From, string? To, string? Subject, string? Text, bool HasAttachment, bool Unread, bool Starred);
public sealed record SyncPage(bool More, int Changed, string? OutgoingError = null, bool Incomplete = false, bool Limited = false,
    long? ResumeAt = null, bool Partial = false)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWriting)]
    public string? ReaderImageVersion { get; init; }
}
public sealed record Changes(long Version, ThreadKey[] Keys, bool Reset, bool DraftMarkersOnly = false)
{
    public bool AffectsMessages(ThreadKey key) => Reset || (!DraftMarkersOnly && Keys.Contains(key));
}
public sealed record BrowserSession(string Url, string Session);
public sealed class GoogleTokens
{
    public required string AccessToken { get; init; }
    public required string RefreshToken { get; init; }
    public required long ExpiresAt { get; init; }
}
// A malformed optional snapshot must not hide the rest of the mailbox status.
internal sealed class HistoryTotalConverter : JsonConverter<long?>
{
    public override long? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt64(out long total)) return total;
        reader.Skip();
        return null;
    }

    public override void Write(Utf8JsonWriter writer, long? value, JsonSerializerOptions options)
    {
        if (value is long total) writer.WriteNumberValue(total);
        else writer.WriteNullValue();
    }
}

public sealed record MailStatus(int Failed, bool Incomplete, bool LocalAI, bool Offline, int Pending, long? RetryAfter, int LostEdits = 0, string? OutgoingError = null,
    AddressChange? AddressChange = null, long? LastSyncedAt = null, long? InboxCheckedAt = null,
    bool HistoryPending = false, long? HistoryMessages = null, long? HistoryChecked = null, bool HistoryStalled = false,
    long? HistoryRetryAfter = null, long? HistoryResumeAt = null,
    [property: JsonConverter(typeof(HistoryTotalConverter))] long? HistoryTotal = null, bool FolderListPaused = false)
{
    // A listing delay never blocks a fresh Inbox check or a queued send.
    internal bool HistoryFailure(long now) => HistoryStalled &&
        (HistoryRetryAfter is not > 0 || HistoryRetryAfter - 86400 > now);

    internal string? HistoryPause(long now, CultureInfo culture)
    {
        if (!HistoryStalled || HistoryFailure(now) || HistoryRetryAfter is not long at || at <= now ||
            Timeline.Local(at, culture) is not DateTime local) return null;
        var title = FolderListPaused ? "Folder list paused until" :
            HistoryPending ? "Some folders paused until" : "Older mail paused until";
        return $"{title} {local.ToString("t", culture)}";
    }

    internal long? GmailTotal(Provider? provider) =>
        provider == Provider.Gmail && HistoryPending && HistoryTotal is long total &&
        (HistoryChecked ?? HistoryMessages) is long count && total > 0 && count >= 0 && count <= total ? total : null;

    public string? HistoryNote(long now, CultureInfo culture, bool providerPaused = false, Provider? provider = null,
        bool menu = false)
    {
        if (!HistoryPending && !HistoryStalled) return null;
        bool paused = Offline || providerPaused || RetryAfter > now;
        var issue = HistoryFailure(now) ? "Some folders couldn’t update" : paused ? null : HistoryPause(now, culture);
        if (!HistoryPending && (FolderListPaused || issue != null)) return issue;
        bool checking = HistoryChecked >= 0;
        var title = checking ? "Mail recheck" : "Older mail";
        var note = paused ? $"{title} paused" : $"{title} pending";
        if (HistoryPending && !paused && issue == null && HistoryResumeAt is long at &&
            at > 0 && at > now && at - 60 <= now && Timeline.Local(at, culture) is DateTime local)
            note = $"{title} resumes after {local.ToString("T", culture)}";
        if (HistoryPending && (checking ? HistoryChecked : HistoryMessages) is long count && count >= 0)
        {
            var noun = count == 1 ? "message" : "messages";
            var suffix = checking ? "checked" : "on device";
            var total = GmailTotal(provider);
            note += menu && total > count ? "\n" : " · ";
            note += $"{count.ToString("N0", culture)} {noun} {suffix}";
            if (total is long size && size > count) note += $" · {size.ToString("N0", culture)} in Gmail";
        }
        return issue == null ? note : $"{note} · {issue}";
    }

    public string? LastSyncNote(Account account, long now, CultureInfo culture)
    {
        if (account.Sample) return null;
        string? Note(long? timestamp, string label)
        {
            if (timestamp is not long at || at <= 0 || at > now) return null;
            return Timeline.Local(at, culture) is DateTime local ? label + local.ToString("g", culture) : null;
        }
        return Note(InboxCheckedAt, "Inbox checked ") ?? Note(LastSyncedAt, "Last synced ");
    }
}
// A verified sign-in found another primary address for the same account. It waits here until the user confirms it or it expires.
// Everything goes back as it came. The challenge is never shown.
public sealed record AddressChange(string AccountId, string PreviousAddress, string NewAddress, string Challenge, long ExpiresAt)
{
    // Only for the mailbox as it is listed now. An offer for another mailbox or an earlier address counts as none.
    public bool Fits(Account account, long now) =>
        account is { Sample: false, Kind: Provider.Gmail or Provider.Graph } && !string.IsNullOrWhiteSpace(account.Id) &&
        AccountId == account.Id && PreviousAddress == account.Email && !string.IsNullOrWhiteSpace(NewAddress) &&
        NewAddress != PreviousAddress && !string.IsNullOrEmpty(Challenge) && ExpiresAt > now;
}
public enum View { Inbox, All, Starred, Sent, Trash, Snoozed, Important, NeedsReply, Waiting, Newsletters, Reminders, FollowUps, Archive, UnreadInbox }
public enum ComposeMode { New, Reply, ReplyAll, Forward }
public sealed record ReplyContext([property: JsonRequired] string Sender, [property: JsonRequired] bool ParentVerified,
    [property: JsonRequired] string Preview)
{
    public override string ToString() => "ReplyContext(<redacted>)";
}
// Recipients can only have changed in a reply that is resumed.
// OtherReply is only there for a new one, when the conversation may already have a reply.
public sealed record ReplyStart([property: JsonRequired] Draft Draft, [property: JsonRequired] bool Resumed,
    [property: JsonRequired] bool RecipientsChanged, string? OtherReply = null, ReplyContext? ReplyContext = null)
{
    public override string ToString() => "ReplyStart(<redacted>)";
}
// Where the other reply is, Outbox or else Drafts, and why a second one is a risk.
public sealed record ReplyWarning(bool Outbox, string Text)
{
    // A state this version doesn't know is refused. Passing over it could send a second reply.
    public static ReplyWarning For(string state) => state switch
    {
        "drafts" => new(false, "Another reply to this conversation is in Drafts."),
        "outbox" => new(true, "Another reply to this conversation is in Outbox."),
        "uncertain" => new(true, "A reply may already have been sent. Check Outbox first."),
        "withdrawn" => new(false, "An earlier version may have been sent. Check Drafts and Sent first."),
        _ => throw new MailException("native")
    };
}
// Older engines supply only the original and the required newer count.
public sealed record ReplySource([property: JsonRequired] Message Message, [property: JsonRequired] int Newer, int Earlier = 0)
{
    [JsonIgnore] public string NewerNotice => Newer switch
    {
        <= 0 => "", 1 => "1 newer message in this conversation", _ => $"{Newer} newer messages in this conversation"
    };
    private static string Count(int count, string when) => $"{count} {when} " + (count == 1 ? "message" : "messages");

    [JsonIgnore] public string ConversationLabel => (Earlier, Newer) switch
    {
        (> 0, 0) => "Show " + Count(Earlier, "earlier"),
        (0, > 0) => "Show " + Count(Newer, "newer"),
        _ => "Show conversation"
    };
    [JsonIgnore] public string ConversationHelp
    {
        get
        {
            var counts = (Earlier, Newer) switch
            {
                (> 0, > 0) => $"{Count(Earlier, "earlier")} and {Count(Newer, "newer")}. ",
                (> 0, _) => Count(Earlier, "earlier") + ". ",
                (_, > 0) => Count(Newer, "newer") + ". ",
                _ => ""
            };
            return counts + "Opens the conversation, newest first.";
        }
    }
}
// Some stored messages of a reply's conversation, newest first. Both have to be there, so that older messages are never left out silently.
public sealed record ConversationPage([property: JsonRequired] Message[] Messages, [property: JsonRequired] bool More)
{
    internal const int Most = 8;
}
public enum SavedReply { Cancel, Continue, New }
public enum Provider { Gmail, Graph, Imap, Pop3 }
public sealed record Mutation
{
    private Mutation(string kind) => Kind = kind;
    public string Kind { get; }
    public string? Folder { get; private init; }
    public string? Label { get; private init; }
    public bool? Value { get; private init; }
    public static Mutation Archive => new("archive");
    public static Mutation Trash => new("trash");
    public static Mutation MoveTo(string folder) => new("move") { Folder = folder };
    public static Mutation Star(bool value) => new("star") { Value = value };
    public static Mutation Read(bool value) => new("read") { Value = value };
    public static Mutation SetLabel(string label, bool value) => new("label") { Label = label, Value = value };
}

public sealed class MailException(string code) : Exception(code switch
{
    "offline" => "Offline. Showing mail stored on this device.",
    "conflict" => "Mail changed. Refresh and check the latest version.",
    "uncertain" => "Delivery is uncertain. Check Sent before trying again.",
    "smtpLogin" => "Sending paused. Sign in again to the outgoing server.",
    "smtpUnavailable" => "Outgoing server unavailable. Queued messages will retry.",
    "signInTimeout" => "Sign-in timed out. Try again.",
    "signInBrowser" => "Couldn’t open the browser. Check your default browser and try again.",
    "googleClient" => "Google didn’t recognize this app. Check for an update to Spoke.",
    "googleRequest" => "Google couldn’t complete sign-in. Try again or check for an update.",
    "unauthorized" => "Reconnect this account to refresh mail.",
    "syncBusy" => "Sync is in progress. Try again when it finishes.",
    "addressChanged" => "The provider reports a new address for this mailbox. Sign in again in Settings.",
    "addressStale" => "This address change is no longer available. Sign in again in Settings to check the address.",
    "wrongAccount" => "The account doesn’t match. Choose the original account.",
    "unsent" => "This account has unsent mail.",
    "native" => "This version of Spoke needs a matching mail engine. Reinstall the app.",
    "profileInUse" => "This profile is already open. Close the other copy of Spoke and try again.",
    "storage" => "Cannot open or save local mail. Check the Windows profile and available disk space.",
    "invalid" => "Check the address, date and attachment size.",
    "denied" => "Mail access wasn’t allowed. Sign in again and allow it, or ask your administrator.",
    "suggestionsOff" => "Local suggestions are off for this mailbox. You can turn them on in Settings.",
    "rateLimited" => "The mail provider asked Spoke to slow down. It tries again automatically.",
    "chooseSender" => "Choose which address to send from.",
    "senderUnavailable" => "This mailbox can no longer send from the draft’s address. It can be copied to a draft with the primary address.",
    "tooLarge" => "Attachments can total 18 MB per message. Remove a file first.",
    "changed" => "The draft changed. Review it again.",
    "attaching" => "Files are still being added. Wait or cancel them first.",
    "emptyReply" => "Write a reply or attach a file before sending.",
    "replyTargetChanged" => "This conversation changed. Check the latest message.",
    "loadBeforeForward" => "Load the full message before forwarding it.",
    "originalGone" => "The original message for this reply couldn’t be identified on this device.",
    "originalChanged" => "The original message changed after this reply was started. Check the conversation.",
    "conversationGone" => "No messages from this conversation are available on this device.",
    "conversationChanged" => "This conversation changed. Try again to load it from the newest message.",
    "snippetName" => "Enter a name of up to 80 characters.",
    "snippetText" => "Enter a text of up to 10,000 characters.",
    "snippetHidden" => "There are hidden characters in this snippet, which can come along with pasted text. Remove them to save it.",
    "snippetLimit" => "This mailbox already has 100 snippets. Delete one to make room.",
    "snippetTaken" => "Another snippet has this name. Choose a different one.",
    "snippetChanged" => "This snippet changed in the meantime. Choose another name to keep your text as well.",
    "snippetGone" => "This snippet was deleted in the meantime. Save again to keep your text.",
    "address" => "Enter a complete email address.",
    "unregistered" => "Sign-in for this provider is unavailable.",
    "providerBridge" => "This provider needs its own bridge app, so Spoke can’t connect to it directly.",
    "providerClosed" => "This provider doesn’t let other mail apps connect.",
    "providerSignIn" => "This provider only allows a sign-in that Spoke doesn’t support yet.",
    "addressInUse" => "This address is already connected. To use other servers, remove that mailbox first.",
    "certificate" => "A mail server’s certificate isn’t valid, so Spoke didn’t sign in there. Check the server names or ask your provider.",
    "serverNames" => "Enter the names of both servers, such as mail.example.org, without https:// or a port.",
    "serverUsers" => "Enter the user name for both servers. It is usually the email address.",
    "serverPassword" => "Enter the app password.",
    "serverOffline" => "Couldn’t connect to both servers. Check their names and your internet connection.",
    "serverRefused" => "A server didn’t accept the user name or the app password.",
    "serverDenied" => "A server doesn’t allow this access. Check your provider’s settings for other mail apps.",
    "serverInvalid" => "Check the server names and user names.",
    "serverUnsupported" => "Spoke can’t use one of these servers. Ask your provider for its IMAP, POP3 and SMTP settings.",
    "trackingAddress" => "Enter a public address such as https://images.example.org, without a path or sign-in name.",
    "trackingBusy" => "This mailbox is syncing. Try again in a moment.",
    "trackingUnknown" => "Couldn’t check this draft’s receipt, image and “Sent with Spoke” choices.",
    "trackingUnsaved" => "The delivery options for this draft aren’t saved. Try again.",
    "trackingChanged" => "The image service for this mailbox changed, so this draft adds no tracked image. You can choose it again.",
    "deliveryChanged" => "The delivery options changed. Check them and send again.",
    "groupConfirmationRequired" => "This message was last set to go out separately. Confirm sending one message to everyone.",
    "trackingLost" => "The text is back, but a receipt or image choice couldn’t be restored. Check it before you send.",
    "imageService" => "The image service gave no usable answer. The result shown is from before.",
    "imageKept" => "The image service didn’t confirm the deletion. The image can stay active until you try again or it expires.",
    "imageGone" => "This image expired or was already deleted.",
    "imageChanged" => "This tracking link changed or ended. Choose a message from the list again.",
    "imageSample" => "Sample mail never contacts an image service.",
    "unavailable" => "This operation is unavailable. Check the connection or account settings.",
    _ => "Couldn’t complete the mail operation."
})
{
    public string Code { get; } = code;
    internal OpenStep OpenFailure { get; init; }
    internal int SqliteCode { get; init; }
    public string SignInMessage => Code switch
    {
        "offline" => "Check your connection and try signing in again.",
        "rateLimited" => "Wait a few minutes, then try signing in again.",
        "unauthorized" => "Sign-in failed. Try again.",
        _ => Message
    };
}

internal static class Wire
{
    private static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        Converters = { new JsonStringEnumConverter(JsonNamingPolicy.CamelCase) }
    };

    internal static string Encode(object request) => JsonSerializer.Serialize(request, Options);

    // Pass a null-terminated buffer to the native API without turning a key or the complete request
    // into an immutable .NET string. Clear both arrays, including on cancellation and failure.
    internal static string CallBytes(IEngine engine, ulong id, object request, CancellationToken ct, Action? onDispatch = null)
    {
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(request, Options);
        byte[]? terminated = null;
        try
        {
            terminated = new byte[json.Length + 1];
            json.CopyTo(terminated, 0);
            System.Security.Cryptography.CryptographicOperations.ZeroMemory(json);
            ct.ThrowIfCancellationRequested();
            onDispatch?.Invoke();
            return engine.CallBytes(id, terminated);
        }
        finally
        {
            System.Security.Cryptography.CryptographicOperations.ZeroMemory(json);
            if (terminated != null) System.Security.Cryptography.CryptographicOperations.ZeroMemory(terminated);
        }
    }

    private sealed class ThreadResponse
    {
        public required bool Ok { get; init; }
        public Message[]? Data { get; init; }
        public string? Error { get; init; }
    }

    private static Exception Failure(string? code) =>
        code == "cancelled" ? new OperationCanceledException() : new MailException(code ?? "internal");

    internal static T Decode<T>(string json)
    {
        // Decode the messages directly instead of building a document for the whole conversation first.
        if (typeof(T) == typeof(Message[]))
        {
            var thread = JsonSerializer.Deserialize<ThreadResponse>(json, Options) ?? throw new MailException("internal");
            if (!thread.Ok) throw Failure(thread.Error);
            return (T)(object)(thread.Data ?? throw new MailException("internal"));
        }

        using var doc = JsonDocument.Parse(json);
        var root = doc.RootElement;
        if (!root.GetProperty("ok").GetBoolean()) throw Failure(root.GetProperty("error").GetString());
        var data = root.GetProperty("data");
        if (typeof(T) == typeof(Unit) && data.ValueKind == JsonValueKind.Null) return default!;
        return Read<T>(data);
    }

    internal static T Read<T>(JsonElement value) => value.Deserialize<T>(Options) ?? throw new MailException("internal");
}

internal readonly struct Unit;
