using System.Globalization;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SearchMatchTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("provider search preview", Provider)
    ];

    private static Task Provider()
    {
        const string text = "Outlook match · Message text unavailable";
        var culture = CultureInfo.InvariantCulture;
        var searchMatch = new
        {
            messageId = "m", at = 1, folder = "inbox", earlier = false, field = "provider", text, highlights = Array.Empty<object>()
        };
        var row = Wire.Decode<Row>(Wire.Encode(new { ok = true, data = new { accountId = "a", threadId = "t", searchMatch } }));
        var hit = row.SearchMatch ?? throw new InvalidOperationException("Missing provider match");
        That(hit is { Field: MatchField.Provider, Informative: true, BodyRange: null } &&
            hit.Context(DateTime.Today, culture) == "" && hit.Pieces(1).SequenceEqual([text, "", ""]) &&
            hit.Spoken(culture) == "Found in the latest message: " + text, "Show the supplied text once even in Inbox");

        var message = Wire.Decode<Message>(Wire.Encode(new
        {
            ok = true, data = new { accountId = "a", threadId = "t", id = "m", at = 1, folder = "sent", body = text }
        }));
        var earlier = hit with { Earlier = true, Folder = "sent", Highlights = [new(0, 7)], BodyRange = new(0, 7) };
        That(earlier.Spoken(culture).StartsWith("Found in an earlier message from ") &&
            earlier.Spoken(culture).EndsWith(", Sent: " + text), "Keep the earlier message and folder in the accessible name");
        That(earlier.Source(row.Key, [message]) == message && earlier.InBody(row.Key, message) == null &&
            earlier.Pieces(1).SequenceEqual([text, "", ""]), "Locate the message without emphasizing provider text");
        var done = hit with { Folder = "archive" };
        That(done.Context(DateTime.Today, culture) == "Done" && done.Spoken(culture) ==
            "Found in the latest message, Done: " + text, "canonical archive locations use Done in visual and accessible context");
        That((hit with { Folder = "Archive projects" }).Context(DateTime.Today, culture) == "Other folder",
            "a provider folder is not reclassified as canonical Done");
        return Task.CompletedTask;
    }
}
