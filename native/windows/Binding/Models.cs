using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record Account(string Id, string Provider, string Email, string Name, string[] Aliases, string Signature, bool Sample);
public sealed record ThreadKey(string AccountId, string ThreadId);
public sealed record Attachment(string Name, string Mime, string Data);
public sealed record Message(string AccountId, string Id, string ThreadId, string InternetId, string InReplyTo,
    string[] References, string From, string SenderName, string[] To, string[] Cc, string ReplyTo,
    string Subject, string Body, long At, bool Unread, bool Starred, string Folder,
    string[] Labels, Attachment[] Attachments, string Revision, string[]? Bcc = null);
public sealed record Draft(string Id, string AccountId, string? ThreadId, string To, string Cc, string Bcc,
    string Subject, string Body, Attachment[] Attachments, long? SendAt, long? RemindAt, long Revision);
public sealed record Row(string AccountId, string ThreadId, string Sender, string Subject, string Preview,
    long At, bool Unread, bool Starred, int Count, bool HasAttachments, string Category, string Reason, string Folder)
{
    [JsonIgnore] public ThreadKey Key => new(AccountId, ThreadId);
}
public sealed record MailPage(Row[] Rows, bool More, bool Incomplete, bool Offline, long Version);
public sealed record Receipt([property: JsonPropertyName("receipt")] string ReceiptId, int Changed);
public sealed record Outgoing(string AccountId, string DraftId, string Subject, long Due, string State);
public sealed record Suggestion(string Text, string[] SourceIds, long Revision, string? ProposalId = null, long? ExpiresAt = null);
public sealed record Reminder(string DraftId, string ThreadId, long Due, string State);
public sealed record ParsedSearch(string? From, string? To, string? Subject, string? Text, bool HasAttachment, bool Unread, bool Starred);
public sealed record SyncPage(bool More, int Changed);
public sealed record Changes(long Version, ThreadKey[] Keys, bool Reset);
public sealed record BrowserSession(string Url, string Session);
public sealed class GoogleTokens
{
    public required string AccessToken { get; init; }
    public required string RefreshToken { get; init; }
    public required long ExpiresAt { get; init; }
}
public sealed record MailStatus(JsonElement[]? Conflicts, int Failed, bool Incomplete, bool LocalAI, bool Offline, int Pending, long? RetryAfter)
{
    // Each conflict carries one or more complete drafts. Find them at any depth so a wrapper record cannot hide a version.
    [JsonIgnore] public Draft[] ConflictingDrafts => (Conflicts ?? []).SelectMany(Versions).ToArray();

    private static IEnumerable<Draft> Versions(JsonElement value) => value.ValueKind switch
    {
        JsonValueKind.Array => value.EnumerateArray().SelectMany(Versions),
        JsonValueKind.Object when value.TryGetProperty("revision", out var revision) && revision.ValueKind == JsonValueKind.Number &&
            value.TryGetProperty("body", out _) && value.TryGetProperty("accountId", out _) &&
            value.TryGetProperty("attachments", out _) => [Wire.Read<Draft>(value)],
        JsonValueKind.Object => value.EnumerateObject().SelectMany(p => Versions(p.Value)),
        _ => []
    };
}
public enum View { Inbox, All, Starred, Sent, Trash, Snoozed, Important, NeedsReply, Waiting, Newsletters, Reminders }
public enum ComposeMode { New, Reply, ReplyAll, Forward }
public enum Provider { Gmail, Graph }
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
    "unauthorized" => "Reconnect this account to refresh mail.",
    "wrongAccount" => "The account doesn’t match. Choose the original account.",
    "unsent" => "This account has unsent mail.",
    "storage" => "Cannot open or save local mail. Check the Windows profile and available disk space.",
    "invalid" => "Check the address, date and attachment size.",
    "denied" => "This mailbox hasn’t allowed that. Turn on local suggestions in Settings or reconnect the account.",
    "rateLimited" => "The mail provider asked Spoke to slow down. It tries again automatically.",
    "chooseSender" => "Choose which address to send from.",
    "tooLarge" => "Attachments can total 18 MB per message. Remove a file first.",
    "changed" => "The draft changed. Review it again.",
    "unavailable" => "This operation is unavailable. Check the connection or account settings.",
    _ => "Couldn’t complete the mail operation."
})
{
    public string Code { get; } = code;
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

    internal static T Decode<T>(string json)
    {
        using var doc = JsonDocument.Parse(json);
        var root = doc.RootElement;
        if (!root.GetProperty("ok").GetBoolean())
        {
            var code = root.GetProperty("error").GetString();
            if (code == "cancelled") throw new OperationCanceledException();
            throw new MailException(code ?? "internal");
        }
        var data = root.GetProperty("data");
        if (typeof(T) == typeof(Unit) && data.ValueKind == JsonValueKind.Null) return default!;
        return Read<T>(data);
    }

    internal static T Read<T>(JsonElement value) => value.Deserialize<T>(Options) ?? throw new MailException("internal");
}

internal readonly struct Unit;
