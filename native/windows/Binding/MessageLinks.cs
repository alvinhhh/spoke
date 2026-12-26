using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record WebLink([property: JsonRequired] int Start, [property: JsonRequired] int Length,
    [property: JsonRequired] string Host, [property: JsonRequired] string Url)
{
    public override string ToString() => "WebLink(<redacted>)";

    internal Uri? Destination(string body)
    {
        const string scheme = "https://";
        if (Start < 0 || Length is <= 0 or > 2048 || Start > body.Length - Length ||
            Url == null || Length != Url.Length || !body.AsSpan(Start, Length).SequenceEqual(Url) ||
            !Url.StartsWith(scheme, StringComparison.OrdinalIgnoreCase) ||
            Url.Any(c => c is < '!' or > '~' or '\\') || Host is not { Length: >= 4 and <= 253 }) return null;

        // Uri folds default ports and may hide empty user info. Check the literal authority too.
        var authority = Url.AsSpan(scheme.Length);
        int end = authority.IndexOfAny('/', '?', '#');
        if (end >= 0) authority = authority[..end];
        if (!authority.Equals(Host, StringComparison.OrdinalIgnoreCase)) return null;
        var labels = Host.Split('.');
        if (labels.Length < 2 || labels[^1].Length < 2 || !labels[^1].All(char.IsAsciiLetterLower)) return null;
        foreach (var label in labels)
            if (label.Length is 0 or > 63 || label[0] == '-' || label[^1] == '-' ||
                label.Any(c => !char.IsAsciiLetterLower(c) && !char.IsAsciiDigit(c) && c != '-')) return null;

        return Uri.TryCreate(Url, UriKind.Absolute, out var uri) && uri.IsWellFormedOriginalString() &&
            uri.Scheme == Uri.UriSchemeHttps && uri.HostNameType == UriHostNameType.Dns &&
            uri.Host == Host && uri.IdnHost == Host && uri.UserInfo.Length == 0 && uri.IsDefaultPort ? uri : null;
    }
}

// Value equality keeps a freshly decoded, unchanged conversation from replacing the selected text.
[JsonConverter(typeof(MessageLinksConverter))]
public readonly struct MessageLinks : IEquatable<MessageLinks>
{
    internal const int Limit = 32;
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
    public static IEnumerable<(string Text, int Style, int? LinkIndex)> ReaderParts(Message message, bool allowLinks)
    {
        var links = allowLinks && CanReview(message) ? message.WebLinks : default;
        int offset = 0, index = 0;
        foreach (var (text, style) in message.BodyParts())
        {
            if (index == links.Count)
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
                int next = Math.Min(end, link.Start + link.Length);
                yield return (text[(offset - start)..(next - start)], style, index);
                offset = next;
                if (offset == link.Start + link.Length) index++;
            }
            if (offset < end) yield return (text[(offset - start)..], style, null);
            offset = end;
        }
    }

    private static Uri? Validate(Message message, int index)
    {
        if (message.WebLinks.items is not { Length: > 0 and <= Limit } links || (uint)index >= links.Length || message.Body == null ||
            message.Folder == "drafts" || message.Labels?.Contains("spoke:body-unavailable") == true ||
            string.IsNullOrWhiteSpace(message.Id) || string.IsNullOrWhiteSpace(message.AccountId) ||
            string.IsNullOrWhiteSpace(message.ThreadId) || string.IsNullOrWhiteSpace(message.Revision)) return null;
        var distinct = new HashSet<string>(StringComparer.Ordinal);
        Uri? selected = null;
        int end = 0;
        for (int i = 0; i < links.Length; i++)
        {
            var link = links[i];
            if (link == null || link.Start < end || link.Destination(message.Body) is not Uri uri || !distinct.Add(link.Url)) return null;
            if (i == index) selected = uri;
            end = link.Start + link.Length;
        }
        return selected;
    }

    public static Uri? Resolve(Message reviewed, Message current, int index)
    {
        if (reviewed.AccountId != current.AccountId ||
            reviewed.ThreadId != current.ThreadId || reviewed.Id != current.Id || reviewed.Revision != current.Revision ||
            reviewed.Body != current.Body || !reviewed.WebLinks.Equals(current.WebLinks)) return null;
        return Validate(current, index);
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
