using System.Buffers;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;

namespace Spoke.LocalSignIn;

internal sealed record Request
{
    public override string ToString() => "Request (redacted)";
    public required string ClientId { get; init; }
    public string? Hint { get; init; }
    public string? Subject { get; init; }
    public byte[]? Cache { get; init; }
    public required bool ForceRefresh { get; init; }
}

internal sealed record Browse(string Url)
{
    public override string ToString() => "Browse (redacted)";
}
internal sealed record Answer
{
    public required string Callback { get; init; }
    public override string ToString() => "Answer (redacted)";
}
internal sealed record Token(string AccessToken, string Subject, long ExpiresAt, byte[] Cache)
{
    public override string ToString() => "Token (redacted)";
}
internal sealed record Problem(string Error);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase, AllowDuplicateProperties = false,
    UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow, RespectNullableAnnotations = true)]
[JsonSerializable(typeof(Request))]
[JsonSerializable(typeof(Browse))]
[JsonSerializable(typeof(Answer))]
[JsonSerializable(typeof(Token))]
[JsonSerializable(typeof(Problem))]
internal sealed partial class Json : JsonSerializerContext;

// The only failures that leave the process. They carry a code and never a message.
internal sealed class Failure(string code) : Exception(code)
{
    public string Code { get; } = code;
}

// Newline-delimited JSON, in both directions at most Limit bytes a line with its newline.
internal sealed class Channel(Stream input, Stream output)
{
    public const int Limit = 1 << 20;
    // The default encoder would write "+" and "&" as six bytes each. Only a JSON parser reads these lines.
    private static readonly JsonWriterOptions Plain = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
    private readonly byte[] buffer = new byte[Limit];
    private int filled;

    // Null when the app closed its end between two lines.
    public async Task<T?> Read<T>(JsonTypeInfo<T> type, CancellationToken ct) where T : class
    {
        var searched = 0;
        while (true)
        {
            var end = buffer.AsSpan(searched, filled - searched).IndexOf((byte)'\n');
            if (end >= 0)
            {
                end += searched;
                T? value;
                try { value = JsonSerializer.Deserialize(buffer.AsSpan(0, end), type); }
                catch (JsonException) { throw new Failure("unavailable"); }
                buffer.AsSpan(end + 1, filled - end - 1).CopyTo(buffer);
                filled -= end + 1;
                return value ?? throw new Failure("unavailable");
            }
            searched = filled;
            if (filled == Limit) throw new Failure("unavailable");
            // Console input can block synchronously on Unix. The main task must
            // still be able to reach its deadline and exit with the reader blocked.
            var count = await Task.Run(async () => await input.ReadAsync(buffer.AsMemory(filled), ct), ct).WaitAsync(ct);
            if (count == 0) return filled == 0 ? null : throw new Failure("unavailable");
            filled += count;
        }
    }

    public async Task Write<T>(T value, JsonTypeInfo<T> type)
    {
        var line = new ArrayBufferWriter<byte>();
        using (var writer = new Utf8JsonWriter(line, Plain))
            JsonSerializer.Serialize(writer, value, type);
        line.Write("\n"u8);
        if (line.WrittenCount > Limit) throw new Failure("unavailable");
        await output.WriteAsync(line.WrittenMemory);
        await output.FlushAsync();
    }
}
