using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class BodyTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("message body typography and literal text", Typography),
        ("invalid message formatting falls back to plain text", Fallback),
        ("incoming image and receipt notices", Notices)
    ];

    private static Message Read(object data) => Wire.Decode<Message>(Wire.Encode(new { ok = true, data }));

    private static Task Typography()
    {
        const string body = " 📬Hi\r\n\t<img src='https://example.org'> ";
        var message = Read(new
        {
            body,
            bodyRuns = new[]
            {
                new { start = 1, length = 2, style = 9 },
                new { start = 3, length = 2, style = 18 },
                new { start = 8, length = 4, style = 4 }
            }
        });
        var parts = message.BodyParts().ToArray();
        That(parts.SequenceEqual([(" ", 0), ("📬", BodyRun.Heading | BodyRun.Bold), ("Hi", BodyRun.Quote | BodyRun.Italic),
            ("\r\n\t", 0), ("<img", BodyRun.Monospace), (" src='https://example.org'> ", 0)]), "Adjacent spans and gaps use UTF-16 offsets");
        That(string.Concat(parts.Select(p => p.Text)) == body, "Preserve whitespace, markup and addresses verbatim");
        var runs = Enumerable.Range(0, 1024).Select(i => new BodyRun(i, 1, 31)).ToArray();
        var limit = Read(new { body = new string('x', runs.Length), bodyRuns = runs });
        That(limit.BodyParts().Count(p => p.Style == 31) == 1024, "The full budget and all five flags are valid");
        return Task.CompletedTask;
    }

    private static Task Fallback()
    {
        const string body = "A📬BC";
        void Plain(object? bodyRuns)
        {
            var message = Read(new { body, bodyRuns });
            That(message.BodyParts().SequenceEqual([(body, 0)]), "A bad run discards all formatting and keeps all text");
        }
        Plain(null);
        Plain(Array.Empty<BodyRun>());
        Plain("bold");
        Plain(new object?[] { null });
        Plain(new[] { new { length = 1, style = 1 } });
        Plain(new[] { new { start = 0, length = 1, style = "1" } });
        Plain(new[] { new { start = 0, length = 1L + int.MaxValue, style = 1 } });
        BodyRun[] invalid =
        [
            new(-1, 1, 1), new(1, 0, 1), new(1, -1, 1), new(4, 2, 1), new(1, int.MaxValue, 1),
            new(int.MaxValue, 1, 1), new(1, 1, 1), new(2, 1, 1), new(3, 1, 0), new(3, 1, 33), new(3, 1, -1)
        ];
        foreach (var bad in invalid) Plain(new BodyRun[] { new(0, 1, 1), bad });
        Plain(new BodyRun[] { new(0, 3, 1), new(1, 2, 2) });
        Plain(new BodyRun[] { new(4, 1, 1), new(0, 1, 2) });
        var excess = Read(new { body = new string('x', 1025), bodyRuns = Enumerable.Range(0, 1025).Select(i => new BodyRun(i, 1, 1)) });
        That(excess.BodyParts().Single() == (excess.Body, 0), "Reject an oversized list even when all individual spans fit");
        return Task.CompletedTask;
    }

    private static Task Notices()
    {
        var older = Read(new { body = "" });
        That(older is { RemoteImages: 0, SuspectedTrackers: 0, ReceiptRequested: false } &&
            older.PrivacyNotice() == "" && older.TrackingDetails() == "",
            "No notices for older messages");
        var incoming = Read(new { body = "Hi", remoteImages = 2, suspectedTrackers = 1, receiptRequested = true });
        That(incoming.TrackingDetails() == "1 possible tracking image blocked." &&
            incoming.PrivacyNotice() == "1 remote image blocked. Read receipt requested. Spoke won’t send one automatically.",
            "Keep the tracker count in details and the image and receipt notices visible");
        var trackers = older with { RemoteImages = 2, SuspectedTrackers = 2 };
        That(trackers.PrivacyNotice() == "" && trackers.TrackingDetails() == "2 possible tracking images blocked.",
            "Trackers alone leave no inline notice");
        That((older with { RemoteImages = 1 }).PrivacyNotice() == "1 remote image blocked.", "An image alone says nothing about tracking");
        That((older with { ReceiptRequested = true }).PrivacyNotice() == "Read receipt requested. Spoke won’t send one automatically.",
            "Receipt requests don’t require images");
        return Task.CompletedTask;
    }
}
