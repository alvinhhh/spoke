using System.Security.Cryptography;
using System.Text;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MicrosoftTermsTests
{
    public static Task Run()
    {
        var folder = Directory.CreateTempSubdirectory("spoke-review-");
        try
        {
            string notices = Path.Combine(folder.FullName, "notices.txt");
            string root = Path.Combine(folder.FullName, "profile");
            var bundle = Path.Combine(AppContext.BaseDirectory, "ThirdPartyNotices.txt");
            var digest = Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(bundle)));
            var actual = MicrosoftTerms.Load(bundle, digest, root);
            That(actual is { Accepted: false } && actual.Text.Contains("MICROSOFT .NET LIBRARY") &&
                 actual.Text.Contains("MICROSOFT WINDOWS SOFTWARE DEVELOPMENT KIT") &&
                 actual.Text.Contains("WINDOWS APP SDK", StringComparison.OrdinalIgnoreCase),
                 "the three bundled licenses can be read offline");
            That(!Directory.Exists(root), "reading bundled terms does not create a profile");

            var sdk = Section(30, "windows-sdk license", "Fictional SDK\n    Indented line.");
            var app = Section(9, "license.txt in Microsoft.WindowsAppSDK 2.7.2", "Fictional app SDK");
            var library = Section(34, "dotnet-library license", "Fictional library");
            var other = Section(10, "license.txt in Microsoft.WindowsAppSDK.ML 2.7.2", "Other");
            var complete = app + other + sdk + library;
            const string shown = "Fictional SDK\n    Indented line.\n\n\nFictional app SDK\n\n\nFictional library";
            string Hash() => Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(notices)));
            MicrosoftTerms? Read(string contents)
            {
                File.WriteAllText(notices, contents);
                return MicrosoftTerms.Load(notices, Hash(), root);
            }

            That(MicrosoftTerms.Load(notices, "missing", root) == null, "no file");
            foreach (var partial in new[] { app + library, sdk + library + other, sdk + app, complete + app,
                complete.Replace("Fictional library", "   "), complete.Replace("Text 30:", "Text x:") })
                That(Read(partial) == null, "missing, malformed, empty or ambiguous license");
            That(Read(complete.Replace("\n", "\r\n"))?.Text == shown.Replace("SDK\n    ", "SDK\r\n    "),
                "CRLF file preserves internal line endings");
            That(Read(complete) is { Accepted: false, Text: shown }, "show just the three exact bodies in review order");
            That(!Directory.Exists(root), "review without acceptance leaves no profile");
            var terms = Read(complete)!;
            That(!terms.Accepted && terms.Accept(), "explicit decision persists");
            var receipt = Directory.GetFiles(root).Single();
            That(File.ReadAllBytes(receipt).SequenceEqual(SHA256.HashData(Encoding.UTF8.GetBytes(shown))), "digest only");
            That(Read(complete)!.Accepted, "second launch");
            That(Read(complete.Replace("Other", "Changed").Replace("Text 30:", "Text 40:"))!.Accepted,
                "unrelated notices and numbering do not invalidate a decision");
            That(!Read(complete.Replace("Indented", "Different"))!.Accepted, "changed terms require review");
            That(Read(app + library) == null, "missing section blocks even with a receipt");
            That(Read(complete)!.Accepted, "restored bundle");
            string expected = Hash();
            File.WriteAllText(notices, complete[..^10]);
            That(MicrosoftTerms.Load(notices, expected, root) == null, "truncated release file with all three headings");
            File.Delete(notices);
            That(MicrosoftTerms.Load(notices, expected, root) == null, "missing release file despite receipt");
            File.WriteAllText(receipt, "invalid");
            That(Read(complete) is { Accepted: false } fresh && fresh.Accept(), "replace invalid receipt on acceptance only");
            File.Delete(receipt);
            Directory.CreateDirectory(receipt);
            That(Read(complete) is { Accepted: false } blocked && !blocked.Accept() && !blocked.Accepted,
                "storage failure keeps mail closed");
            That(Directory.GetFiles(root).Length == 0, "no temporary receipt left");
            return Task.CompletedTask;
        }
        finally { folder.Delete(recursive: true); }
    }

    private static string Section(int number, string title, string body) =>
        $"Text {number}: {title}\n{new string('-', 72)}\n\n{body}\n\n\n";
}
