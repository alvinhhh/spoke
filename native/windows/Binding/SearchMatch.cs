using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public enum MatchField { Body, Subject, Sender, Recipients, Filename, Provider }

// Offsets count UTF-16 code units in SearchMatch.Text.
public readonly record struct MatchRange([property: JsonRequired] int Start, [property: JsonRequired] int Length);

// The newest message of a conversation that fits the whole query, and the passage that does. The row itself stays about the
// latest message, so whatever comes from an older one has to say so.
public sealed record SearchMatch([property: JsonRequired] string MessageId, [property: JsonRequired] long At,
    [property: JsonRequired] string Folder, [property: JsonRequired] bool Earlier, [property: JsonRequired] MatchField Field,
    [property: JsonRequired] string Text, [property: JsonRequired] MatchRange[] Highlights, MatchRange? BodyRange = null,
    bool Quoted = false)
{
    private bool Draft => Folder == "drafts";
    private string Place => Folder switch
    {
        "inbox" or "drafts" => "", "archive" => "Archive", "sent" => "Sent", "trash" => "Trash", "spam" => "Spam", _ => "Other folder"
    };

    // A filter such as is:unread finds the latest message without a passage. The row then says everything already.
    [JsonIgnore] public bool Informative => Field == MatchField.Provider || Highlights.Length > 0 || Earlier || Folder != "inbox";

    // Every page brings a new array. A refresh must not take the same match for a changed row.
    public bool Equals(SearchMatch? other) => other is not null &&
        (MessageId, At, Folder, Earlier, Field, Text) == (other.MessageId, other.At, other.Folder, other.Earlier, other.Field, other.Text) &&
        BodyRange == other.BodyRange && Quoted == other.Quoted && Highlights.SequenceEqual(other.Highlights);
    public override int GetHashCode() => HashCode.Combine(MessageId, At, Text);
    public override string ToString() => "SearchMatch(<redacted>)";

    // Null unless the message is still in this conversation of this account. The text of a draft is not mail that arrived.
    public Message? Source(ThreadKey key, IEnumerable<Message> messages) => messages.FirstOrDefault(m =>
        (m.AccountId, m.ThreadId, m.Id) == (key.AccountId, key.ThreadId, MessageId) && m.At == At && Folder != "drafts" && m.Folder != "drafts");

    // A refresh can change a body before its list row catches up. Only
    // highlight the exact text from the selected passage in this mailbox.
    public MatchRange? InBody(ThreadKey key, Message message)
    {
        if (Field != MatchField.Body || BodyRange is not { } hit || Highlights.Length == 0 ||
            (message.AccountId, message.ThreadId, message.Id, message.At) != (key.AccountId, key.ThreadId, MessageId, At) ||
            Folder == "drafts" || message.Folder == "drafts" || hit.Start < 0 ||
            hit.Length != Highlights[0].Length || hit.Length > message.Body.Length - hit.Start || !Valid()) return null;
        return message.Body.AsSpan(hit.Start, hit.Length).SequenceEqual(Text.AsSpan(Highlights[0].Start, hit.Length)) ? hit : null;
    }

    // Quoted text can be in the latest message but still describe an old offer.
    public bool ShowsLatest(Row row) => row.Folder != "drafts" && (Earlier || Draft || Quoted) &&
        !string.IsNullOrWhiteSpace(row.Preview) && (Field != MatchField.Provider || Flat(row.Preview) != Flat(Text));

    // What to know about the passage before reading it. Empty for the text of the latest message in the inbox.
    public string Context(DateTime today, CultureInfo culture) => string.Join(" · ", new[]
    {
        Draft ? "Draft" : Earlier ? "Earlier match" : "", Earlier ? Time(today, culture) : "", Place,
        Quoted ? "Quoted text" : "",
        Field switch { MatchField.Subject => "Subject", MatchField.Sender => "From", MatchField.Recipients => "To", MatchField.Filename => "File", _ => "" }
    }.Where(s => s.Length > 0));

    // The heading above a row gives the day of the latest message only, so this names its own.
    private string Time(DateTime today, CultureInfo culture)
    {
        if (Timeline.Local(At, culture) is not DateTime at) return "Unknown date";
        return (today.Date - at.Date).Days switch
        {
            < 0 => at.ToString("g", culture),
            0 => at.ToString("t", culture),
            < 7 => culture.DateTimeFormat.GetAbbreviatedDayName(at.DayOfWeek) + " " + at.ToString("t", culture),
            _ => Timeline.Time(at, today, culture)
        };
    }

    public string Spoken(CultureInfo culture)
    {
        var where = Draft ? "Found in a draft" : Earlier ? "Found in an earlier message" : "Found in the latest message";
        if (Earlier) where += " from " + (Timeline.Local(At, culture)?.ToString("g", culture) ?? "an unknown date");
        if (Place != "") where += ", " + Place;
        if (Quoted) where += ", quoted text";
        where += Field switch
        {
            MatchField.Subject => ", subject", MatchField.Sender => ", sender", MatchField.Recipients => ", recipients",
            MatchField.Filename => ", file name", _ => ""
        };
        return where + ": " + Flat(Text);
    }

    // Literal text and hits by turns, starting and ending with literal text. Hits beyond the limit stay literal, and so does
    // everything if one range is wrong.
    public string[] Pieces(int limit)
    {
        var pieces = new string[2 * limit + 1];
        Array.Fill(pieces, "");
        int end = 0, count = Field != MatchField.Provider && Valid() ? Math.Min(limit, Highlights.Length) : 0;
        for (int i = 0; i < count; i++)
        {
            var (start, length) = Highlights[i];
            pieces[2 * i] = Flat(Text[end..start]);
            end = start + length;
            pieces[2 * i + 1] = Flat(Text[start..end]);
        }
        pieces[2 * count] = Flat(Text[end..]);
        return pieces;
    }

    private bool Valid()
    {
        bool Split(int at) => at > 0 && at < Text.Length && char.IsSurrogatePair(Text, at - 1);
        int end = 0;
        foreach (var (start, length) in Highlights)
        {
            if (start < end || length <= 0 || length > Text.Length - start) return false;
            end = start + length;
            if (Split(start) || Split(end)) return false;
        }
        return true;
    }

    // A row has no room for line breaks.
    private static string Flat(string text) => text.ReplaceLineEndings(" ");
}

// An unreadable match must not hide the conversation it belongs to.
internal sealed class SearchMatchConverter : JsonConverter<SearchMatch>
{
    public override SearchMatch? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        using var field = JsonDocument.ParseValue(ref reader);
        try
        {
            return field.RootElement.Deserialize<SearchMatch>(options) is
                { MessageId.Length: > 0, Folder: not null, Text: not null, Highlights: not null } match && Enum.IsDefined(match.Field) ? match : null;
        }
        catch (JsonException) { return null; }
    }

    public override void Write(Utf8JsonWriter writer, SearchMatch match, JsonSerializerOptions options) =>
        JsonSerializer.Serialize(writer, match, options);
}
