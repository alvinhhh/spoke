using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record FormattedLink([property: JsonRequired] int Slot, [property: JsonRequired] string Host,
    [property: JsonRequired] string Url)
{
    public override string ToString() => "FormattedLink(<redacted>)";
}

[JsonConverter(typeof(FormattedLinksConverter))]
public readonly struct FormattedLinks : IEquatable<FormattedLinks>
{
    private readonly FormattedLink[]? items;
    internal FormattedLinks(FormattedLink[] links) => items = links;
    public int Count => items?.Length ?? 0;
    public FormattedLink this[int index] => (items ?? [])[index];
    public bool Equals(FormattedLinks other) => items.AsSpan().SequenceEqual(other.items);
    public override bool Equals(object? obj) => obj is FormattedLinks other && Equals(other);
    public override int GetHashCode() => Count == 0 ? 0 : HashCode.Combine(Count, this[0]);
}

internal sealed class FormattedLinksConverter : JsonConverter<FormattedLinks>
{
    public override FormattedLinks Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        using var field = JsonDocument.ParseValue(ref reader);
        var value = field.RootElement;
        if (value.ValueKind != JsonValueKind.Array || value.GetArrayLength() is 0 or > MessageLinks.Limit) return default;
        try
        {
            // Each entry must contain exactly one of each required property.
            foreach (var entry in value.EnumerateArray())
                if (entry.ValueKind != JsonValueKind.Object || entry.EnumerateObject().Count() != 3) return default;
            var links = value.Deserialize<FormattedLink[]>(options)!;
            int previous = -1;
            foreach (var link in links)
            {
                if (link.Slot <= previous || link.Slot >= MessageLinks.Limit || WebLink.Address(link.Host, link.Url) == null)
                    return default;
                previous = link.Slot;
            }
            return new(links);
        }
        catch (JsonException) { return default; }
    }

    public override void Write(Utf8JsonWriter writer, FormattedLinks links, JsonSerializerOptions options) =>
        throw new NotSupportedException();
}

// Keep plain ordinals intact. Only the formatted renderer can supply the slots it actually placed.
public sealed class ReaderLinks
{
    private readonly Message source;
    private readonly int plainCount;
    private readonly List<FormattedLink> extra = [];
    private readonly Dictionary<int, int> bySlot = [];
    public int Count => plainCount + extra.Count;

    public ReaderLinks(Message message, uint visibleSlots = 0)
    {
        source = message;
        plainCount = MessageLinks.CanReview(message) ? message.WebLinks.Count : 0;
        if (visibleSlots == 0 || message.ReaderHtml == null || !MessageLinks.Eligible(message) ||
            string.IsNullOrWhiteSpace(message.Folder) || message.IsUnsent()) return;

        var links = message.FormattedLinks;
        for (int i = 0; i < links.Count; i++)
            if ((visibleSlots & (1u << links[i].Slot)) == 0) return;

        for (int i = 0; i < links.Count; i++)
        {
            var link = links[i];
            int index = 0;
            while (index < Count && this[index].Url != link.Url) index++;
            if (index == Count) extra.Add(link);
            bySlot.Add(link.Slot, index);
        }
    }

    public int? IndexFor(int slot) => bySlot.TryGetValue(slot, out int index) ? index : null;

    public (string Host, string Url) this[int index]
    {
        get
        {
            if (index < plainCount) return (source.WebLinks[index].Host, source.WebLinks[index].Url);
            var link = extra[index - plainCount];
            return (link.Host, link.Url);
        }
    }

    // A flag sync may advance the revision before the dialog opens. Bind the dialog
    // to that revision, but still require the content used to build its controls.
    public bool Matches(Message message) => source.AccountId == message.AccountId && source.ThreadId == message.ThreadId &&
        source.Id == message.Id && source.Body == message.Body && source.WebLinks.Equals(message.WebLinks) &&
        source.ReaderHtml == message.ReaderHtml && source.FormattedLinks.Equals(message.FormattedLinks) &&
        source.Pictures == message.Pictures && source.Folder == message.Folder && MessageLinks.Eligible(message);

    public Uri? Resolve(Message reviewed, Message current, int index)
    {
        if ((uint)index >= Count || !MessageLinks.SameSource(reviewed, current) || !Matches(reviewed) || !Matches(current)) return null;
        if (index < plainCount) return MessageLinks.Resolve(reviewed, current, index);
        var link = extra[index - plainCount];
        return WebLink.Address(link.Host, link.Url);
    }
}
