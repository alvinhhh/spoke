using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record ContactThread(string ThreadId, string Subject, [property: JsonRequired] long At,
    [property: JsonRequired] bool Unread)
{
    public override string ToString() => "ContactThread(<redacted>)";
}

public sealed record ContactProfile(string Name, string Email, ContactThread[] Recent, FollowUp[]? FollowUps = null)
{
    public override string ToString() => "ContactProfile(<redacted>)";
}

public sealed partial class Mail
{
    public async Task<ContactProfile?> ContactContext(ThreadKey key, CancellationToken ct = default)
    {
        // A conversation without a single identifiable contact is a successful null result.
        var data = await Call<JsonElement>(new { op = "contactContext", key.AccountId, key.ThreadId }, ct).ConfigureAwait(false);
        if (data.ValueKind == JsonValueKind.Null) return null;
        var contact = Wire.Read<ContactProfile>(data);
        // This address can populate a draft's To field. Never accept a list or a display name here.
        if (contact.Name == null || string.IsNullOrWhiteSpace(contact.Email) || WritingExample.Address(contact.Email) != contact.Email ||
            contact.Recent is not { Length: <= 5 }) throw new MailException("internal");
        var seen = new HashSet<string>(StringComparer.Ordinal) { key.ThreadId };
        foreach (var item in contact.Recent)
            if (item == null || string.IsNullOrWhiteSpace(item.ThreadId) || !seen.Add(item.ThreadId) || item.Subject == null)
                throw new MailException("internal");
        return contact;
    }
}
