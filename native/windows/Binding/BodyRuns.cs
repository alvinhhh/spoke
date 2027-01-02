using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// A damaged optional fragment must not prevent opening the text.
internal sealed class ReaderHtmlConverter : JsonConverter<string>
{
    public override string? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType == JsonTokenType.String)
        {
            string? html = reader.GetString();
            return html is { Length: > 0 } && System.Text.Encoding.UTF8.GetByteCount(html) <= 512 * 1024 ? html : null;
        }
        reader.Skip();
        return null;
    }

    public override void Write(Utf8JsonWriter writer, string value, JsonSerializerOptions options) => throw new NotSupportedException();
}

// Unknown or malformed versions must leave the saved receipt readable.
internal sealed class HtmlVersionConverter : JsonConverter<int?>
{
    public override int? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt32(out int version)) return version;
        reader.Skip();
        return null;
    }

    public override void Write(Utf8JsonWriter writer, int? value, JsonSerializerOptions options) => throw new NotSupportedException();
}

// Offsets count UTF-16 code units in Message.Body, including all whitespace.
public readonly record struct BodyRun([property: JsonRequired] int Start, [property: JsonRequired] int Length, [property: JsonRequired] int Style)
{
    public const int Bold = 1, Italic = 2, Monospace = 4, Heading = 8, Quote = 16;
    internal const int Known = Bold | Italic | Monospace | Heading | Quote;
    internal const int Limit = 1024;
}

// An unreadable formatting field must not prevent opening the conversation.
internal sealed class BodyRunsConverter : JsonConverter<BodyRun[]>
{
    public override BodyRun[] Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        using var field = JsonDocument.ParseValue(ref reader);
        var value = field.RootElement;
        if (value.ValueKind != JsonValueKind.Array || value.GetArrayLength() > BodyRun.Limit) return [];
        try { return value.Deserialize<BodyRun[]>(options) ?? []; }
        catch (JsonException) { return []; }
    }

    public override void Write(Utf8JsonWriter writer, BodyRun[] runs, JsonSerializerOptions options) =>
        JsonSerializer.Serialize(writer, runs, options);
}

public static class MessageBody
{
    private static bool Valid(string body, BodyRun[] runs)
    {
        bool Split(int at) => at > 0 && at < body.Length && char.IsSurrogatePair(body, at - 1);
        if (runs.Length > BodyRun.Limit) return false;
        int end = 0;
        foreach (var run in runs)
        {
            if (run.Start < end || run.Length <= 0 || run.Length > body.Length - run.Start ||
                run.Style == 0 || (run.Style & ~BodyRun.Known) != 0) return false;
            end = run.Start + run.Length;
            if (Split(run.Start) || Split(end)) return false;
        }
        return true;
    }

    // Validate the entire list before emitting any styled text. Gaps are literal body text.
    public static IEnumerable<(string Text, int Style)> BodyParts(this Message message)
    {
        var body = message.Body;
        if (message.BodyRuns is not { Length: > 0 } runs || !Valid(body, runs))
        {
            yield return (body, 0);
            yield break;
        }
        int end = 0;
        foreach (var run in runs)
        {
            if (run.Start > end) yield return (body[end..run.Start], 0);
            yield return (body.Substring(run.Start, run.Length), run.Style);
            end = run.Start + run.Length;
        }
        if (end < body.Length) yield return (body[end..], 0);
    }

    public static string TrackingDetails(this Message message) => message.SuspectedTrackers switch
    {
        <= 0 => "",
        1 => "1 possible tracking image blocked.",
        var count => $"{count} possible tracking images blocked."
    };

    public static string PrivacyNotice(this Message message, int loaded = 0, int pending = 0)
    {
        List<string> notes = [];
        // Possible trackers are reported separately in message details.
        int blocked = message.RemoteImages - loaded - pending - message.SuspectedTrackers;
        if (blocked > 0) notes.Add(blocked == 1 ? "1 remote image blocked." : $"{blocked} remote images blocked.");
        if (message.ReceiptRequested) notes.Add("Read receipt requested. Spoke won’t send one automatically.");
        return string.Join(' ', notes);
    }
}
