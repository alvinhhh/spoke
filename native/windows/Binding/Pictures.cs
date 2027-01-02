using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// Offsets count UTF-16 code units in Message.Body. Only the engine sees image URLs.
public sealed record MessagePicture([property: JsonRequired] int Offset, string? Alt, [property: JsonRequired] bool Remote)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public int? SameAs { get; internal init; }
    public override string ToString() => "MessagePicture(<redacted>)";
}

// Value equality keeps a freshly read, unchanged message from replacing the selected text and the pictures already shown.
[JsonConverter(typeof(MessagePicturesConverter))]
public sealed record MessagePictures(string Version, string? Sender, MessagePicture[] Items)
{
    internal const int Limit = 64;
    internal int GroupKey(int index) => Items[index].SameAs ?? index;

    // Only group placements waiting in this pass. The original may be hidden or already shown.
    public IEnumerable<IGrouping<int, int>> LoadGroups(IEnumerable<int> waiting) => waiting.GroupBy(GroupKey);

    public bool Equals(MessagePictures? other) =>
        other != null && Version == other.Version && Sender == other.Sender && Items.AsSpan().SequenceEqual(other.Items);
    public override int GetHashCode() => HashCode.Combine(Version, Sender, Items.Length);
    public override string ToString() => "MessagePictures(<redacted>)";
}

// A malformed optional field leaves the message readable.
internal sealed class MessagePicturesConverter : JsonConverter<MessagePictures>
{
    private sealed record Item([property: JsonRequired] int Offset, string? Alt, [property: JsonRequired] bool Remote, JsonElement SameAs = default);
    private sealed record Layout([property: JsonRequired] string Version, string? Sender, [property: JsonRequired] Item[] Items);

    public override MessagePictures? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        using var field = JsonDocument.ParseValue(ref reader);
        try
        {
            if (field.RootElement.Deserialize<Layout>(options) is not { Items: { Length: > 0 and <= MessagePictures.Limit } items } layout ||
                string.IsNullOrWhiteSpace(layout.Version) || items.Any(item => item is not { Offset: >= 0 })) return null;

            // Check the original fields so even a malformed reference cannot become the start of a chain.
            var pictures = new MessagePicture[items.Length];
            for (int i = 0; i < items.Length; i++)
            {
                var item = items[i];
                pictures[i] = new(item.Offset, item.Alt, item.Remote)
                {
                    SameAs = item.Remote && item.SameAs.ValueKind == JsonValueKind.Number && item.SameAs.TryGetInt32(out int first) &&
                        first >= 0 && first < i && items[first] is { Remote: true, SameAs.ValueKind: JsonValueKind.Undefined } ? first : null
                };
            }
            return new(layout.Version, string.IsNullOrWhiteSpace(layout.Sender) ? null : layout.Sender, pictures);
        }
        catch (JsonException) { return null; }
    }

    public override void Write(Utf8JsonWriter writer, MessagePictures value, JsonSerializerOptions options) =>
        JsonSerializer.Serialize(writer, new { value.Version, value.Sender, value.Items }, options);
}

public sealed record ReaderImageSettings([property: JsonRequired] bool Always, [property: JsonRequired] string[] Senders)
{
    public bool Formatted { get; init; } = true;
    public string[] FormattedSenders { get; init; } = [];
    public override string ToString() => "ReaderImageSettings(<redacted>)";
}

// The engine checks both the sender and the image hosts. Spam and Trash always require a click.
public sealed record ReaderImagePolicy([property: JsonRequired] bool Allowed, [property: JsonRequired] bool OnceOnly)
{
    public bool LoadsByItself => Allowed && !OnceOnly;
    public bool OffersLasting => !Allowed && !OnceOnly;
}

// UI-thread state for a single visit. Covering the reader with Settings cancels pending requests.
public sealed class PictureRequest
{
    private bool lasting;

    public bool Once { get; private set; }
    public void AskOnce() => Once = true;
    // Saving a rule is an explicit request even in the split preview.
    public void AskAllowed() => lasting = true;
    public void End() => Once = lasting = false;

    public bool Loads(ReaderImagePolicy? policy, bool opened) => Once || policy?.LoadsByItself == true && (lasting || opened);
    // Checked again right before each remote request. A request waits while the person is in another window.
    public bool Sends(ReaderImagePolicy? policy, bool opened, bool active) => active && Loads(policy, opened);
    public bool OffersLoad(ReaderImagePolicy? policy, bool opened) => policy != null && !Loads(policy, opened);
    // A failed policy read can keep displayed images but cannot authorize a new fetch.
    public bool Keeps(ReaderImagePolicy? policy) => Once || policy is not { LoadsByItself: false };
}

internal sealed record ReaderImageData([property: JsonRequired] byte[] Data);

public static class PictureLayout
{
    // Invalid offsets invalidate the image layout without affecting the text.
    public static MessagePictures? ReaderPictures(this Message message)
    {
        if (message.Pictures is not { } pictures || message.Body is not { } body || message.Folder == "drafts" ||
            message.Labels?.Contains("spoke:body-unavailable") == true || string.IsNullOrWhiteSpace(message.Id) ||
            string.IsNullOrWhiteSpace(message.AccountId) || string.IsNullOrWhiteSpace(message.ThreadId)) return null;
        return pictures.Items.All(item => item.Offset <= body.Length &&
            !(item.Offset > 0 && item.Offset < body.Length && char.IsSurrogatePair(body, item.Offset - 1))) ? pictures : null;
    }

    // Keep manifest indices stable. Move pictures inside a link after it so the link stays one keyboard stop.
    public static IEnumerable<(string Text, int Style, int? LinkIndex, int? Picture)> Place(
        MessagePictures pictures, IEnumerable<(string Text, int Style, int? LinkIndex)> parts)
    {
        var order = Enumerable.Range(0, pictures.Items.Length).OrderBy(i => pictures.Items[i].Offset).ToArray();
        int next = 0, offset = 0;
        int? open = null;
        foreach (var (text, style, link) in parts)
        {
            // Before this part, unless it continues the link that the picture is in.
            if (link == null || link != open)
                for (; next < order.Length && pictures.Items[order[next]].Offset <= offset; next++) yield return ("", 0, null, order[next]);
            open = link;
            int start = offset, end = offset + text.Length;
            if (link == null)
                for (; next < order.Length && pictures.Items[order[next]].Offset < end; next++)
                {
                    int at = pictures.Items[order[next]].Offset;
                    if (at > offset) yield return (text[(offset - start)..(at - start)], style, null, null);
                    offset = at;
                    yield return ("", 0, null, order[next]);
                }
            if (offset < end) yield return (text[(offset - start)..], style, link, null);
            offset = end;
        }
        for (; next < order.Length; next++) yield return ("", 0, null, order[next]);
    }

    // A picture takes up one position among the characters around it.
    public static (int Start, int Length) Highlight(IReadOnlyList<int> placed, int start, int length) =>
        (start + placed.Count(at => at <= start), length + placed.Count(at => at > start && at < start + length));

    // Some messages already have the description in their text.
    public static string Description(this MessagePicture picture, string body)
    {
        var alt = picture.Alt?.Trim() ?? "";
        return alt.Length == 0 || body.AsSpan(picture.Offset).TrimStart().StartsWith(alt) ? "" : alt;
    }
}

// How large a picture is shown and how much of it is kept in memory. Sizes on screen are in effective pixels.
public readonly record struct PictureFit(int Width, int Height, int PixelWidth, int PixelHeight)
{
    internal const int MostWidth = 760, MostHeight = 1000, MostAutoHeight = 4000, MostSide = 16384;
    internal const long MostPixels = 25_000_000;
    public long Bytes => 4L * PixelWidth * PixelHeight;

    // Null for a picture that is too large to decode, however small its file is.
    public static PictureFit? For(uint width, uint height, double scale, int maxWidth = MostWidth, int? maxHeight = null)
    {
        if (width is 0 or > MostSide || height is 0 or > MostSide || (long)width * height > MostPixels) return null;
        int limit = maxHeight is int declared ? Math.Clamp(declared, 1, MostHeight) : MostAutoHeight;
        double shrink = Math.Min(1, Math.Min((double)Math.Clamp(maxWidth, 1, MostWidth) / width, (double)limit / height));
        // Tall receipts scroll with the message. Keep the same 2x bitmap ceiling even when they display taller.
        double detail = Math.Min(1, shrink * (double.IsFinite(scale) ? Math.Clamp(scale, 1, 2) : 1));
        detail = Math.Min(detail, 2.0 * MostHeight / height);
        static int Side(uint side, double by) => Math.Max(1, (int)Math.Round(side * by));
        return new(Side(width, shrink), Side(height, shrink), Side(width, detail), Side(height, detail));
    }
}

public enum PictureTone { None, Dark, Light }

// Accumulate a grid of at most 64 by 64 premultiplied BGRA pixels.
public struct PictureSample
{
    private int total, clear, weight, dark, light;

    public void Add(uint bgra)
    {
        total++;
        int alpha = (int)(bgra >> 24);
        if (alpha < 16)
        {
            clear++;
            return;
        }

        // Compare straight sRGB luma without rounding the unpremultiplied channels.
        int r = (byte)(bgra >> 16), g = (byte)(bgra >> 8), b = (byte)bgra;
        int luma = (54 * r + 183 * g + 19 * b) * 255;
        weight += alpha;
        if (luma <= 96 * 256 * alpha) dark += alpha;
        else if (luma >= 160 * 256 * alpha) light += alpha;
    }

    // A full circular photo leaves about 21% clear. Allow midtone accents
    // beside lettering without backing a mixed dark and light design.
    public readonly PictureTone Ink =>
        weight == 0 || clear * 4 < total ? PictureTone.None :
        dark * 2 >= weight && dark >= light * 3 ? PictureTone.Dark :
        light * 2 >= weight && light >= dark * 3 ? PictureTone.Light : PictureTone.None;

    public static PictureTone Backdrop(PictureTone ink, bool darkReader) => (ink, darkReader) switch
    {
        (PictureTone.Dark, true) => PictureTone.Light,
        (PictureTone.Light, false) => PictureTone.Dark,
        _ => PictureTone.None
    };
}

// All decoded pictures share this, however many messages are open.
public sealed class PictureBudget(long limit)
{
    private readonly Lock gate = new();
    private long used;

    public bool TryTake(long bytes)
    {
        lock (gate)
        {
            if (bytes < 0 || bytes > limit - used) return false;
            used += bytes;
            return true;
        }
    }

    public void Return(long bytes) { lock (gate) used = Math.Max(0, used - bytes); }
}

public sealed partial class Mail
{
    internal const int MostImageBytes = 4 * 1024 * 1024;

    public Task<ReaderImageSettings> ReaderImages(string accountId, CancellationToken ct = default) =>
        Call<ReaderImageSettings>(new { op = "readerImages", accountId, action = "status" }, ct);
    // Reads only what is stored. This never contacts a site.
    public Task<ReaderImagePolicy> ImagePolicy(Message message, CancellationToken ct = default)
    {
        if (message.ReaderPictures() is not { } pictures) throw new MailException("conflict");
        return Call<ReaderImagePolicy>(new { op = "readerImages", message.AccountId, action = "policy", messageId = message.Id, version = pictures.Version }, ct);
    }
    public Task<ReaderImageSettings> AlwaysLoadImages(string accountId, bool always) =>
        Call<ReaderImageSettings>(new { op = "readerImages", accountId, action = "setMailbox", always }, lane: edits);
    public Task<ReaderImageSettings> SetFormatted(string accountId, bool formatted) =>
        Call<ReaderImageSettings>(new { op = "readerImages", accountId, action = "setFormatted", formatted }, lane: edits);
    public Task<ReaderImageSettings> SetFormattedSender(string accountId, string sender, bool allowed) =>
        Call<ReaderImageSettings>(new { op = "readerImages", accountId, action = "setFormattedSender", sender, allowed }, lane: edits);
    // The engine takes the address and the sites from the message itself.
    public Task<ReaderImageSettings> AllowImageSender(Message message)
    {
        if (message.ReaderPictures() is not { Sender: not null } pictures) throw new MailException("conflict");
        return Call<ReaderImageSettings>(new { op = "readerImages", message.AccountId, action = "allowSender", messageId = message.Id, version = pictures.Version },
            lane: edits);
    }
    public Task<ReaderImageSettings> RemoveImageSender(string accountId, string sender) =>
        Call<ReaderImageSettings>(new { op = "readerImages", accountId, action = "removeSender", sender }, lane: edits);

    // Fetch a waiting ordinal, even when the first occurrence in the message isn't displayed.
    public async Task LoadReaderImageGroup(Message message, IGrouping<int, int> group, bool once,
        Func<int, byte[], Task> place, CancellationToken ct)
    {
        if (message.Pictures is not { } pictures || group.Any(i => (uint)i >= pictures.Items.Length || pictures.GroupKey(i) != group.Key))
            throw new MailException("conflict");
        // Stay on the caller's context for each placement in the reader.
        var data = await LoadReaderImage(message, group.First(), once, ct);
        foreach (int index in group)
        {
            ct.ThrowIfCancellationRequested();
            await place(index, data);
        }
    }

    // Once is for a person who asked for the pictures of this message. Otherwise the engine checks its policy again.
    public async Task<byte[]> LoadReaderImage(Message message, int index, bool once, CancellationToken ct = default)
    {
        if (message.ReaderPictures() is not { } pictures || (uint)index >= pictures.Items.Length) throw new MailException("conflict");
        var image = await Call<ReaderImageData>(new
        {
            op = "readerImages", message.AccountId, action = "load", messageId = message.Id, version = pictures.Version, index,
            once = once && pictures.Items[index].Remote
        }, ct).ConfigureAwait(false);
        return image.Data is { Length: > 0 and <= MostImageBytes } data ? data : throw new MailException("unavailable");
    }
}
