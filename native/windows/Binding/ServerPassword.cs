using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public static class ServerPasswordMode
{
    // Only a known shared password should default to sending one password to both servers.
    public static Task<bool> PreferSeparate(Vault vault, Account account, CancellationToken ct) => Task.Run(() =>
    {
        if (account.Sample || !account.Standard) throw new MailException("wrongAccount");
        byte[]? bytes = null;
        try
        {
            bytes = vault.Load(account.Id);
            ct.ThrowIfCancellationRequested();
            return !ServerPassword.IsShared(bytes);
        }
        catch (Exception e) when (e is MailException { Code: "unauthorized" } or IOException
            or UnauthorizedAccessException or CryptographicException)
        {
            ct.ThrowIfCancellationRequested();
            return true;
        }
        finally { if (bytes != null) CryptographicOperations.ZeroMemory(bytes); }
    }, ct);
}

// The vault and sync callback carry one string per mailbox. LF is forbidden in a password,
// so existing passwords stay literal. A leading LF always requires a complete versioned pair.
[JsonConverter(typeof(ServerPassword.Converter))]
internal sealed class ServerPassword
{
    private static readonly UTF8Encoding Utf8 = new(false, true);
    private readonly string incoming;
    private readonly string? outgoing;

    private ServerPassword(string incoming, string? outgoing, string error, bool incomingOnly = false)
    {
        if (!Valid(incoming) || outgoing != null && !Valid(outgoing)) throw new MailException(error);
        this.incoming = incoming;
        this.outgoing = incomingOnly ? null : outgoing;
    }

    private static bool Valid(ReadOnlySpan<char> value)
    {
        if (value.Length > 1024 || value.IsWhiteSpace()) return false;
        foreach (char c in value) if (char.IsControl(c)) return false;
        try { return Utf8.GetByteCount(value) <= 1024; }
        catch (EncoderFallbackException) { return false; }
    }

    // Check the marker before decoding, even if the rest of a pair is corrupt.
    // A mode check never needs to make an immutable copy of the password.
    internal static bool IsShared(ReadOnlySpan<byte> bytes)
    {
        if (bytes.IsEmpty || bytes[0] == '\n' || bytes.Length > 1024) return false;
        Span<char> text = stackalloc char[bytes.Length];
        try { return Valid(text[..Utf8.GetChars(bytes, text)]); }
        catch (DecoderFallbackException) { return false; }
        finally { text.Clear(); }
    }

    internal static ServerPassword Supplied(string incoming, string? outgoing = null) =>
        new(incoming, outgoing, "serverPassword");

    internal byte[] Encode() => Utf8.GetBytes(outgoing == null ? incoming : $"\n1\n{incoming}\n{outgoing}\n");

    internal static string Decode(byte[] bytes)
    {
        string secret;
        try { secret = Utf8.GetString(bytes); }
        catch (DecoderFallbackException) { throw new MailException("unauthorized"); }
        _ = Stored(secret);
        return secret;
    }

    internal static ServerPassword Stored(string secret, bool incomingOnly = false)
    {
        if (secret is not ['\n', ..]) return new(secret, null, "unauthorized");
        if (secret.Split('\n', 6) is not ["", "1", var incoming, var outgoing, ""])
            throw new MailException("unauthorized");
        return new(incoming, outgoing, "unauthorized", incomingOnly);
    }

    public override string ToString() => "[redacted]";

    internal sealed class Converter : JsonConverter<ServerPassword>
    {
        public override ServerPassword Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options) =>
            throw new NotSupportedException();

        public override void Write(Utf8JsonWriter writer, ServerPassword password, JsonSerializerOptions options)
        {
            if (password.outgoing == null)
            {
                writer.WriteStringValue(password.incoming);
                return;
            }
            writer.WriteStartObject();
            writer.WriteString("incoming", password.incoming);
            writer.WriteString("outgoing", password.outgoing);
            writer.WriteEndObject();
        }
    }
}
