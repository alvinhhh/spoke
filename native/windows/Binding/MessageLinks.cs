using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record WebLink([property: JsonRequired] int Start, [property: JsonRequired] int Length,
    [property: JsonRequired] string Host, [property: JsonRequired] string Url)
{
    [JsonInclude, JsonPropertyName("repeats"), JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
    internal RepeatStarts Repeats { get; init; }

    public override string ToString() => "WebLink(<redacted>)";

    // An exact substring can still be a prefix or part of a longer URL.
    // Check the supplied span only. The mail parser owns link discovery.
    internal bool WholeLiteral(string body, int start)
    {
        if (start < 0 || start > body.Length - Length || !body.AsSpan(start, Length).SequenceEqual(Url)) return false;
        char opener = start == 0 ? ' ' : body[start - 1];
        if (!char.IsWhiteSpace(opener) && !"<\"(['".Contains(opener)) return false;
        int end = start + Length;
        if (opener == '<') return end < body.Length && body[end] == '>';
        char? closer = opener switch { '[' => ']', '\'' => '\'', _ => null };
        for (; end < body.Length; end++)
        {
            char next = body[end];
            if (char.IsWhiteSpace(next) || next is '<' or '>' or '"') return true;
            if (next == '.' && end + 1 < body.Length && body[end + 1] == '.') return false;
            if (next == closer) closer = null;
            else if (!".,!?;:)".Contains(next)) return false;
        }
        return true;
    }

    internal Uri? Destination(string body)
    {
        if (Length is <= 0 or > 2048 || Url == null || Length != Url.Length || !WholeLiteral(body, Start)) return null;
        return Address(Host, Url);
    }

    internal static Uri? Address(string host, string url)
    {
        const string scheme = "https://";
        if (url is not { Length: <= 2048 } || !url.StartsWith(scheme, StringComparison.Ordinal) ||
            url.Any(c => c is < '!' or > '~' or '\\') || host is not { Length: >= 4 and <= 253 }) return null;

        // Uri folds default ports and may hide empty user info. Check the literal authority too.
        var authority = url.AsSpan(scheme.Length);
        int end = authority.IndexOfAny('/', '?', '#');
        if (end >= 0) authority = authority[..end];
        if (!authority.Equals(host, StringComparison.OrdinalIgnoreCase)) return null;
        var labels = host.Split('.');
        if (labels.Length < 2 || labels[^1].Length < 2 || !labels[^1].All(char.IsAsciiLetterLower) ||
            labels[^1] is "localhost" or "local" or "internal" or "home" or "lan" or "arpa" or "onion" or "invalid") return null;
        foreach (var label in labels)
            if (label.Length is 0 or > 63 || label[0] == '-' || label[^1] == '-' ||
                label.Any(c => !char.IsAsciiLetterLower(c) && !char.IsAsciiDigit(c) && c != '-')) return null;

        // A normalized path can point somewhere other than the literal address on screen.
        var path = url.AsSpan(scheme.Length + host.Length);
        int query = path.IndexOfAny('?', '#');
        if (query >= 0) path = path[..query];
        foreach (var range in path.Split('/'))
        {
            var segment = path[range];
            if (segment.Length is > 0 and <= 6 && segment.IndexOfAny('.', '%') >= 0 &&
                segment.ToString().Replace("%2e", ".", StringComparison.OrdinalIgnoreCase) is "." or "..") return null;
        }
        return Uri.TryCreate(url, UriKind.Absolute, out var uri) && uri.IsWellFormedOriginalString() &&
            uri.Scheme == Uri.UriSchemeHttps && uri.HostNameType == UriHostNameType.Dns &&
            uri.Host == host && uri.IdnHost == host && uri.UserInfo.Length == 0 && uri.IsDefaultPort ? uri : null;
    }
}

// An omitted array and an empty array describe the same link.
[JsonConverter(typeof(RepeatStartsConverter))]
internal readonly struct RepeatStarts(int[] starts) : IEquatable<RepeatStarts>
{
    private readonly int[]? values = starts;
    public ReadOnlySpan<int> Values => values;
    public bool Equals(RepeatStarts other) => Values.SequenceEqual(other.Values);
    public override bool Equals(object? obj) => obj is RepeatStarts other && Equals(other);
    public override int GetHashCode()
    {
        var hash = new HashCode();
        foreach (int start in Values) hash.Add(start);
        return hash.ToHashCode();
    }
}

internal sealed class RepeatStartsConverter : JsonConverter<RepeatStarts>
{
    public override RepeatStarts Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType != JsonTokenType.StartArray) throw new JsonException();
        List<int> starts = [];
        while (reader.Read())
        {
            if (reader.TokenType == JsonTokenType.EndArray) return new([.. starts]);
            if (starts.Count == MessageLinks.RepeatLimit || reader.TokenType != JsonTokenType.Number ||
                !reader.TryGetInt32(out int start)) throw new JsonException();
            starts.Add(start);
        }
        throw new JsonException();
    }

    public override void Write(Utf8JsonWriter writer, RepeatStarts repeats, JsonSerializerOptions options)
    {
        writer.WriteStartArray();
        foreach (int start in repeats.Values) writer.WriteNumberValue(start);
        writer.WriteEndArray();
    }
}

// Value equality keeps a freshly decoded, unchanged conversation from replacing the selected text.
[JsonConverter(typeof(MessageLinksConverter))]
public readonly struct MessageLinks : IEquatable<MessageLinks>
{
    internal const int Limit = 32;
    internal const int RepeatLimit = 32;
    private readonly record struct Occurrence(int Start, int End, int LinkIndex);
    private readonly WebLink[]? items;
    internal MessageLinks(WebLink[] links) => items = links;
    public int Count => items?.Length ?? 0;
    public WebLink this[int index] => (items ?? [])[index];
    public bool Equals(MessageLinks other) => items.AsSpan().SequenceEqual(other.items);
    public override bool Equals(object? obj) => obj is MessageLinks other && Equals(other);
    public override int GetHashCode() => Count == 0 ? 0 : HashCode.Combine(Count, this[0]);

    public static bool CanReview(Message message) => Validate(message, 0) != null;

    // Keep the original ordinals even when reviewing a single address.
    public static int[] ReviewIndices(Message message, int? index = null)
    {
        if (Validate(message, index ?? 0) == null) return [];
        return index is int selected ? [selected] : [.. Enumerable.Range(0, message.WebLinks.Count)];
    }

    // Formatting and link ranges are independent. Split at either boundary without
    // changing the UTF-16 offsets used by selection and search highlights.
    public static IEnumerable<(string Text, int Style, int? LinkIndex)> ReaderParts(Message message, bool allowLinks) =>
        ReaderParts(message, allowLinks, out _);

    // Share this rendering decision with the review button. Clicks still validate independently.
    public static IEnumerable<(string Text, int Style, int? LinkIndex)> ReaderParts(Message message, bool allowLinks, out bool canReview)
    {
        var links = allowLinks ? Validate(message, 0)?.Ranges : null;
        canReview = links != null;
        return ReaderParts(message, links);
    }

    private static IEnumerable<(string Text, int Style, int? LinkIndex)> ReaderParts(Message message, List<Occurrence>? links)
    {
        int offset = 0, index = 0;
        foreach (var (text, style) in message.BodyParts())
        {
            if (links == null || index == links.Count)
            {
                yield return (text, style, null);
                continue;
            }
            int start = offset, end = start + text.Length;
            while (offset < end && index < links.Count)
            {
                var link = links[index];
                if (link.Start >= end) break;
                if (offset < link.Start)
                {
                    yield return (text[(offset - start)..(link.Start - start)], style, null);
                    offset = link.Start;
                }
                int next = Math.Min(end, link.End);
                yield return (text[(offset - start)..(next - start)], style, link.LinkIndex);
                offset = next;
                if (offset == link.End) index++;
            }
            if (offset < end) yield return (text[(offset - start)..], style, null);
            offset = end;
        }
    }

    internal static bool Eligible(Message message) => message.Body != null &&
        message.Folder != "drafts" && message.Labels?.Contains("spoke:body-unavailable") != true &&
        !string.IsNullOrWhiteSpace(message.Id) && !string.IsNullOrWhiteSpace(message.AccountId) &&
        !string.IsNullOrWhiteSpace(message.ThreadId) && !string.IsNullOrWhiteSpace(message.Revision);

    private static (Uri Destination, List<Occurrence> Ranges)? Validate(Message message, int index)
    {
        if (message.WebLinks.items is not { Length: > 0 and <= Limit } links || (uint)index >= links.Length ||
            !Eligible(message)) return null;
        var distinct = new HashSet<string>(StringComparer.Ordinal);
        List<Occurrence> ranges = new(links.Length);
        Uri? selected = null;
        int end = 0, remaining = RepeatLimit;
        for (int i = 0; i < links.Length; i++)
        {
            var link = links[i];
            if (link == null || link.Start < end || link.Destination(message.Body) is not Uri uri || !distinct.Add(link.Url)) return null;
            if (i == index) selected = uri;
            end = link.Start + link.Length;
            ranges.Add(new(link.Start, end, i));

            var repeats = link.Repeats.Values;
            if (repeats.Length > remaining) return null;
            remaining -= repeats.Length;
            int previousEnd = end;
            foreach (int start in repeats)
            {
                if (start < previousEnd || !link.WholeLiteral(message.Body, start)) return null;
                previousEnd = start + link.Length;
                ranges.Add(new(start, previousEnd, i));
            }
        }
        // Repeats can interleave with other addresses. Preserve the original review indices.
        if (remaining != RepeatLimit)
        {
            ranges.Sort(static (a, b) => a.Start.CompareTo(b.Start));
            for (int i = 1; i < ranges.Count; i++)
                if (ranges[i].Start < ranges[i - 1].End) return null;
        }
        return (selected!, ranges);
    }

    internal static bool SameSource(Message reviewed, Message current) =>
        reviewed.AccountId == current.AccountId && reviewed.ThreadId == current.ThreadId && reviewed.Id == current.Id &&
        reviewed.Revision == current.Revision && reviewed.Body == current.Body && reviewed.WebLinks.Equals(current.WebLinks);

    public static Uri? Resolve(Message reviewed, Message current, int index)
    {
        if (!SameSource(reviewed, current)) return null;
        return Validate(current, index)?.Destination;
    }
}

// A malformed optional field leaves the original message readable.
internal sealed class MessageLinksConverter : JsonConverter<MessageLinks>
{
    public override MessageLinks Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        using var field = JsonDocument.ParseValue(ref reader);
        var value = field.RootElement;
        if (value.ValueKind != JsonValueKind.Array || value.GetArrayLength() is 0 or > MessageLinks.Limit) return default;
        try { return new(value.Deserialize<WebLink[]>(options)!); }
        catch (JsonException) { return default; }
    }

    public override void Write(Utf8JsonWriter writer, MessageLinks links, JsonSerializerOptions options)
    {
        writer.WriteStartArray();
        for (int i = 0; i < links.Count; i++) JsonSerializer.Serialize(writer, links[i], options);
        writer.WriteEndArray();
    }
}
