using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

namespace Spoke;

public sealed class MicrosoftTerms
{
    private static readonly string[] Titles =
        ["windows-sdk license", "license.txt in Microsoft.WindowsAppSDK 2.7.2", "dotnet-library license"];

    public string Text { get; }
    public bool Accepted { get; private set; }
    private readonly string receipt;
    private readonly byte[] version;

    private MicrosoftTerms(string text, string root)
    {
        Text = text;
        receipt = Path.Combine(root, "microsoft-terms.sha256");
        // Only the text presented to the user identifies a decision. Numbering and unrelated notices can change.
        version = SHA256.HashData(Encoding.UTF8.GetBytes(text));
        if (File.Exists(receipt) && new FileInfo(receipt).Length == version.Length)
            Accepted = File.ReadAllBytes(receipt).AsSpan().SequenceEqual(version);
    }

    public static MicrosoftTerms? Load(string path, string? bundledHash, string root)
    {
        if (!Path.IsPathFullyQualified(root) || string.IsNullOrEmpty(bundledHash)) return null;
        try
        {
            var bytes = File.ReadAllBytes(path);
            if (Convert.ToHexString(SHA256.HashData(bytes)) != bundledHash) return null;
            var notices = new UTF8Encoding(false, true).GetString(bytes);
            var headers = Regex.Matches(notices, @"^Text [0-9]+: ([^\r\n]+)\r?\n-{72}\r?\n\r?\n", RegexOptions.Multiline);
            var bodies = new string[Titles.Length];
            for (int i = 0; i < headers.Count; i++)
            {
                var header = headers[i];
                int index = Array.IndexOf(Titles, header.Groups[1].Value);
                if (index < 0) continue;
                if (bodies[index] != null) return null;
                int end = i + 1 < headers.Count ? headers[i + 1].Index : notices.Length;
                var body = notices[(header.Index + header.Length)..end].TrimEnd('\r', '\n');
                if (string.IsNullOrWhiteSpace(body) || body.Contains('\0')) return null;
                bodies[index] = body;
            }
            if (bodies.Any(body => body == null)) return null;
            return new MicrosoftTerms(string.Join("\n\n\n", bodies), root);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or DecoderFallbackException)
        {
            return null;
        }
    }

    public bool Accept()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(receipt)!);
            var temp = receipt + "." + Guid.NewGuid().ToString("N");
            try
            {
                File.WriteAllBytes(temp, version);
                File.Move(temp, receipt, overwrite: true);
            }
            finally { File.Delete(temp); }
            Accepted = true;
            return true;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            return false;
        }
    }
}
