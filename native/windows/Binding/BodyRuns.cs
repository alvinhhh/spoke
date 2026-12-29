using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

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

    public static string PrivacyNotice(this Message message, int loaded = 0)
    {
        List<string> notes = [];
        // Hidden images and possible trackers are never offered, so they still count once the others are loaded.
        int blocked = message.RemoteImages - loaded;
        if (blocked > 0) notes.Add(blocked == 1 ? "1 remote image blocked." : $"{blocked} remote images blocked.");
        if (message.SuspectedTrackers > 0)
            notes.Add(message.SuspectedTrackers == 1 ? "1 possible tracker." : $"{message.SuspectedTrackers} possible trackers.");
        if (message.ReceiptRequested) notes.Add("Read receipt requested. Spoke won’t send one automatically.");
        return string.Join(' ', notes);
    }
}
