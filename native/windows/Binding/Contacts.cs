using System.Net.Mail;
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

    // Different correspondents can have value-equal rows for a shared thread.
    public bool Owns(ContactThread item) => Recent.Any(row => ReferenceEquals(row, item));
}

// The list can show just a name. Once a thread is open, use the messages
// actually in the reader, even when a newer list page has the same thread key.
public readonly record struct ContactSpeaker(string? Email, string? Name)
{
    public override string ToString() => "ContactSpeaker(<redacted>)";

    public bool Matches(ContactProfile profile, string? presentedEmail = null) =>
        (presentedEmail == null || presentedEmail.Equals(profile.Email, StringComparison.OrdinalIgnoreCase)) &&
        (Email == null || Email.Equals(profile.Email, StringComparison.OrdinalIgnoreCase)) &&
        (Name == null || Name == profile.Name);

    public static ContactSpeaker? From(Account owner, Row row, IEnumerable<Message>? newestFirst)
    {
        if (owner.Id != row.AccountId) return null;
        bool Own(string address) => owner.Email.Equals(address, StringComparison.OrdinalIgnoreCase) ||
            owner.Aliases.Contains(address, StringComparer.OrdinalIgnoreCase);
        if (newestFirst == null)
        {
            // Sent rows identify the mailbox, not the correspondent.
            if (row.Folder is "sent" or "drafts" or "spam" or "trash") return new ContactSpeaker();
            if (MailAddress.TryCreate(row.Sender, out var from))
                return Own(from.Address) ? new ContactSpeaker() : new ContactSpeaker(from.Address, null);
            var name = row.Sender.Trim();
            return new ContactSpeaker(null, name.Length == 0 || name == owner.Name ? null : name);
        }

        // contactContext prefers received mail, falling back to To only in
        // sent-only conversations. Never use Reply-To, Cc or a display name.
        bool gmail = owner.Kind == Provider.Gmail, sentOnly = true;
        string? recipient = null;
        foreach (var message in newestFirst)
        {
            if (message.AccountId != row.AccountId || message.ThreadId != row.ThreadId) return null;
            if (message.Folder is "drafts" or "spam" or "trash" ||
                gmail && message.Labels.Contains("DRAFT", StringComparer.OrdinalIgnoreCase)) continue;
            if (message.Folder == "sent" || gmail && message.Labels.Contains("SENT"))
            {
                if (!sentOnly || recipient != null) continue;
                foreach (var field in message.To)
                {
                    var addresses = new MailAddressCollection();
                    if (string.IsNullOrWhiteSpace(field)) continue;
                    try { addresses.Add(field); }
                    catch (FormatException) { continue; }
                    recipient = addresses.FirstOrDefault(a => !Own(a.Address))?.Address;
                    if (recipient != null) break;
                }
                continue;
            }
            sentOnly = false;
            if (MailAddress.TryCreate(message.From, out var sender) && !Own(sender.Address))
                return new ContactSpeaker(sender.Address, null);
        }
        return sentOnly && recipient != null ? new ContactSpeaker(recipient, null) : null;
    }
}

// An action that is still being prepared belongs to one view of a contact. Showing the same row
// with a new read or star state continues that view. Any other change starts another, and so does coming back.
public sealed class ContactView(Row row, ContactSpeaker? speaker, long generation, long selection, bool reading)
{
    public ContactView Continue(Row next, ContactSpeaker? contact, long page, long version, bool inReader)
    {
        if (speaker == contact && generation == page && selection == version && reading == inReader &&
            (ReferenceEquals(row, next) || row with { Unread = next.Unread, Starred = next.Starred } == next))
            return this;
        return new(next, contact, page, version, inReader);
    }
}

public sealed partial class Mail
{
    public Task<Row?> OpenContactConversation(ThreadKey source, ContactProfile profile, ContactThread item,
        Message preview, CancellationToken ct = default)
    {
        if (!profile.Owns(item) || item.ThreadId == source.ThreadId || preview.AccountId != source.AccountId ||
            preview.ThreadId != item.ThreadId || string.IsNullOrWhiteSpace(preview.Id) || preview.IsUnsent())
            throw new MailException("wrongAccount");
        return CachedConversation(new(source.AccountId, item.ThreadId), ct, preview);
    }

    public async Task<Message[]> RelatedMessages(ThreadKey source, ContactProfile profile, ContactThread item,
        CancellationToken ct = default)
    {
        if (!profile.Owns(item) || item.ThreadId == source.ThreadId) throw new MailException("wrongAccount");
        var messages = await Call<Message[]>(new
        {
            op = "contactMessages", source.AccountId, sourceThreadId = source.ThreadId, item.ThreadId, profile.Email
        }, ct).ConfigureAwait(false);
        if (messages.Any(m => m is not { Id.Length: > 0 } || m.AccountId != source.AccountId || m.ThreadId != item.ThreadId))
            throw new MailException("wrongAccount");
        Array.Reverse(messages);
        return messages;
    }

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
