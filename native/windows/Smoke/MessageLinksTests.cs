using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MessageLinksTests
{
    private const string Host = "press.example.com";
    private const string Url = "https://press.example.com/print/brief?set=2#proofs";

    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("reader links use literal UTF-16 body ranges", Literal),
        ("inline review preserves formatting and selects one original link", InlineReview),
        ("reader ranges and review availability share message eligibility", ReaderAvailability),
        ("repeated links retain their original review actions", RepeatedReview),
        ("repeated links have a separate message-wide limit", RepeatLimit),
        ("invalid link metadata leaves mail inert", Malformed),
        ("reader rejects ambiguous web destinations", Addresses),
        ("link review belongs to the displayed message revision", Current)
    ];

    private static Message Read(string body, object? webLinks = null) => Wire.Decode<Message>(Wire.Encode(new
    {
        ok = true, data = new { accountId = "a", threadId = "t", id = "m", revision = "r", body, webLinks }
    }));

    private static WebLink Link(string url, int start = 0, string host = Host) => new(start, url.Length, host, url);
    private static object Repeated(string url, int start, object repeats) =>
        new { start, length = url.Length, host = Host, url, repeats };

    private static Task Literal()
    {
        const string prefix = " 📬\r\n ";
        const string second = "https://PRESS.example.com?next=a%2Fb&x=3";
        string body = prefix + Url + "\n" + second + " ";
        var old = Read(body);
        That(old.WebLinks.Count == 0 && !MessageLinks.CanReview(old), "No automatic detection in old messages");
        var message = Read(body, new[] { Link(Url, prefix.Length), Link(second, prefix.Length + Url.Length + 1) });
        That(MessageLinks.CanReview(message) && message.WebLinks.Count == 2 && message.Body == body, "Keep exact ranges and text");
        That(MessageLinks.Resolve(message, message, 0)?.OriginalString == Url &&
            MessageLinks.Resolve(message, message, 1)?.OriginalString == second, "Preserve query, case, fragment and missing slash");
        That(!message.ToString().Contains(Host) && !message.WebLinks[0].ToString().Contains(Host), "Keep addresses out of diagnostics");
        That(!Wire.Encode(message).Contains("webLinks"), "Derived links are read-only mail metadata");
        const string literal = "https://PRESS.example.com//print//brief?set=2";
        That(MessageLinks.CanReview(Read(literal, new[] { Link(literal) })), "Preserve repeated path separators");
        string longest = Url.PadRight(2048, 'x');
        That(MessageLinks.CanReview(Read(longest, new[] { Link(longest) })), "Accept the URL limit");
        return Task.CompletedTask;
    }

    private static Task InlineReview()
    {
        const string prefix = "📬\r\n ";
        const string second = "https://PRESS.example.com/layouts/wide?proof=2#captions";
        string body = prefix + Url + "\n" + second + " " + Url;
        int first = prefix.Length, next = first + Url.Length + 1;
        var message = Read(body, new[] { Link(Url, first), Link(second, next) }) with
        {
            BodyRuns = [
                new(first - 1, 5, BodyRun.Bold),
                new(first + 4, 3, BodyRun.Italic | BodyRun.Heading),
                new(next - 3, second.Length + 4, BodyRun.Monospace)
            ]
        };
        var rendering = MessageLinks.ReaderParts(message, true, out bool canReview);
        That(canReview, "Review availability is ready before body enumeration");
        var parts = rendering.ToArray();
        That(string.Concat(parts.Select(p => p.Text)) == body &&
            parts.SelectMany(p => Enumerable.Repeat(p.Style, p.Text.Length)).SequenceEqual(
                message.BodyParts().SelectMany(p => Enumerable.Repeat(p.Style, p.Text.Length))),
            "Link boundaries preserve selection text, highlights and every style");
        var expected = new int?[body.Length];
        Array.Fill(expected, 0, first, Url.Length);
        Array.Fill(expected, 1, next, second.Length);
        That(parts.SelectMany(p => Enumerable.Repeat(p.LinkIndex, p.Text.Length)).SequenceEqual(expected),
            "Only supplied ranges are clickable, including one link split across styles");
        var original = MessageLinks.ReaderParts(message, false, out bool originalCanReview);
        That(!originalCanReview && original.All(p => p.LinkIndex == null), "Keep composer originals inert");
        That(MessageLinks.ReviewIndices(message).SequenceEqual(new[] { 0, 1 }) &&
            MessageLinks.ReviewIndices(message, 0).Single() == 0 &&
            MessageLinks.ReviewIndices(message, 1).Single() == 1 &&
            MessageLinks.Resolve(message, message, 1)?.OriginalString == second,
            "The overview lists both addresses and a direct review keeps its same-host ordinal");
        That(MessageLinks.ReviewIndices(message, -1).Length == 0 && MessageLinks.ReviewIndices(message, 2).Length == 0 &&
            MessageLinks.Resolve(message, message with { Revision = "changed" }, 1) == null,
            "An invalid index never falls back to the overview and a stale link cannot resolve");
        var single = Read(Url, new[] { Link(Url) }) with { BodyRuns = [new(0, -1, BodyRun.Bold)] };
        That(MessageLinks.ReaderParts(single, true).Single() == (Url, 0, 0),
            "A whole-body URL stays clickable with invalid formatting");
        return Task.CompletedTask;
    }

    private static Task ReaderAvailability()
    {
        var valid = Read(Url, new[] { Link(Url) });
        Message[] unavailable =
        [
            Read(Url), valid with { Folder = "drafts" }, valid with { Labels = ["spoke:body-unavailable"] },
            valid with { AccountId = "" }, valid with { ThreadId = "" }, valid with { Id = "" },
            valid with { Revision = "" }
        ];
        foreach (var message in unavailable)
        {
            var parts = MessageLinks.ReaderParts(message, true, out bool canReview).ToArray();
            That(!canReview && parts.All(p => p.LinkIndex == null) && string.Concat(parts.Select(p => p.Text)) == Url,
                "Ineligible messages retain their full body without inline or overview actions");
        }
        return Task.CompletedTask;
    }

    private static Task RepeatedReview()
    {
        const string prefix = "📬 ", gap = " 📝\r\n", second = Url + "2";
        string body = prefix + string.Join(gap, Url, second, Url, second, Url, Url);
        int a = prefix.Length, b = a + Url.Length + gap.Length;
        int c = b + second.Length + gap.Length, d = c + Url.Length + gap.Length;
        int e = d + second.Length + gap.Length, f = e + Url.Length + gap.Length;
        Message Decode(int last) => Read(body, new[]
        {
            Repeated(Url, a, new[] { c, last }), Repeated(second, b, new[] { d })
        });
        var message = Decode(e) with { BodyRuns = [new(c + 2, 5, BodyRun.Bold)] };
        var parts = MessageLinks.ReaderParts(message, true, out bool canReview).ToArray();
        var expected = new int?[body.Length];
        foreach (int start in new[] { a, c, e }) Array.Fill(expected, 0, start, Url.Length);
        foreach (int start in new[] { b, d }) Array.Fill(expected, 1, start, second.Length);
        That(canReview && string.Concat(parts.Select(p => p.Text)) == body &&
            parts.SelectMany(p => Enumerable.Repeat(p.LinkIndex, p.Text.Length)).SequenceEqual(expected) &&
            parts.Any(p => p.LinkIndex == 0 && p.Style == BodyRun.Bold && p.Text == Url.Substring(2, 5)),
            "Mark interleaved UTF-16 ranges across formatting and leave the unlisted copy plain");
        That(MessageLinks.ReaderParts(message, false).All(p => p.LinkIndex == null) &&
            MessageLinks.ReviewIndices(message).SequenceEqual(new[] { 0, 1 }) &&
            MessageLinks.ReviewIndices(message, 2).Length == 0, "Only unique addresses have review actions");
        var fresh = Decode(e);
        That(message.WebLinks.Equals(fresh.WebLinks) && message.WebLinks.GetHashCode() == fresh.WebLinks.GetHashCode() &&
            MessageLinks.Resolve(message, fresh, 0)?.OriginalString == Url &&
            MessageLinks.Resolve(message, fresh, 1)?.OriginalString == second,
            "A fresh download keeps both original destinations");
        var changed = Decode(f);
        That(MessageLinks.CanReview(changed) && !message.WebLinks.Equals(changed.WebLinks) &&
            MessageLinks.Resolve(message, changed, 1) == null,
            "Moving a repeat alone invalidates the whole review");
        var empty = Read(Url, new[] { Repeated(Url, 0, Array.Empty<int>()) });
        That(empty.WebLinks.Equals(Read(Url, new[] { Link(Url) }).WebLinks) &&
            !Wire.Encode(empty.WebLinks[0]).Contains("repeats"), "Empty repeats behave like an old payload");
        return Task.CompletedTask;
    }

    private static Task RepeatLimit()
    {
        var urls = Enumerable.Range(0, 32).Select(i => Url + i.ToString("D2")).ToArray();
        int step = urls[0].Length + 1;
        string body = string.Join(" ", urls.Concat(urls).Append(urls[0]));
        var links = urls.Select((url, i) => Repeated(url, i * step, new[] { (32 + i) * step })).ToArray();
        var full = Read(body, links);
        That(MessageLinks.ReviewIndices(full).Length == 32 &&
            MessageLinks.ReaderParts(full, true).Count(p => p.LinkIndex != null) == 64,
            "Accept 32 addresses plus 32 repeats");
        links[0] = Repeated(urls[0], 0, new[] { 32 * step, 64 * step });
        Inert(body, links);
        Inert(string.Join(" ", Enumerable.Repeat(Url, 34)),
            new[] { Repeated(Url, 0, Enumerable.Range(1, 33).Select(i => i * (Url.Length + 1)).ToArray()) });
        return Task.CompletedTask;
    }

    private static void Inert(string body, object field)
    {
        var message = Read(body, field);
        var parts = MessageLinks.ReaderParts(message, true, out bool canReview).ToArray();
        That(message.Body == body && !canReview && !MessageLinks.CanReview(message) && MessageLinks.Resolve(message, message, 0) == null &&
            MessageLinks.ReviewIndices(message).Length == 0 && MessageLinks.ReviewIndices(message, 0).Length == 0 &&
            parts.All(p => p.LinkIndex == null) && string.Concat(parts.Select(p => p.Text)) == body,
            "Malformed metadata must leave the entire body readable without actions");
    }

    private static Task Malformed()
    {
        int step = Url.Length + 1;
        string copies = string.Join(" ", Url, Url, Url);
        foreach (string tail in new[] { "/other", "7", "%20more", "&extra=true", "..", "📝" })
        {
            Inert(Url + tail, new[] { Link(Url) });
            Inert(Url + " " + Url + tail, new[] { Repeated(Url, 0, new[] { step }) });
        }
        Inert("<" + Url, new[] { Link(Url, 1) });
        Inert("prefix" + Url, new[] { Link(Url, 6) });
        foreach (string body in new[] { $"<{Url}>", $"({Url}).", $"[{Url}]", $"'{Url}'" })
            That(MessageLinks.CanReview(Read(body, new[] { Link(Url, 1) })), "Accept surrounding prose punctuation");
        foreach (object repeats in new object[]
        {
            step, new[] { step.ToString() }, new int?[] { null }, new[] { step + 0.5 }, new[] { 1L + int.MaxValue },
            new[] { -1 }, new[] { int.MaxValue }, new[] { 0 }, new[] { step - 1 }, new[] { 2 * step + 1 },
            new[] { step, step }, new[] { 2 * step, step }
        }) Inert(copies, new[] { Repeated(Url, 0, repeats) });
        Inert(copies, new[] { Repeated(Url, step, new[] { 0 }) });
        Inert(Url + " " + Url.ToUpperInvariant(), new[] { Repeated(Url, 0, new[] { step }) });
        const string outer = "https://press.example.com/go/" + Url;
        int nested = outer.Length - Url.Length;
        Inert(Url + " " + outer, new[] { Repeated(Url, 0, new[] { step + nested }), Link(outer, step) });
        int last = step + outer.Length + 1;
        Inert(Url + " " + outer + " " + outer, new[]
        {
            Repeated(Url, 0, new[] { last + nested }), Repeated(outer, step, new[] { last })
        });
        Inert(Url, "link");
        Inert(Url, Array.Empty<WebLink>());
        Inert(Url, new object?[] { null });
        Inert(Url, new[] { new { length = Url.Length, host = Host, url = Url } });
        Inert(Url, new[] { new { start = "0", length = Url.Length, host = Host, url = Url } });
        Inert(Url, new[] { new { start = 0, length = 1L + int.MaxValue, host = Host, url = Url } });
        var item = Link(Url);
        WebLink[] bad =
        [
            item with { Start = -1 }, item with { Start = int.MaxValue }, item with { Length = int.MaxValue },
            item with { Length = 0 }, item with { Length = Url.Length - 1 }, item with { Url = null! }, item with { Host = null! },
            item with { Url = Url[..^1] + "x" }
        ];
        foreach (var invalid in bad) Inert(Url, new[] { invalid });
        Inert("📬" + Url, new[] { Link(Url, 1) });
        Inert(Url + " " + Url, new[] { item, Link(Url, Url.Length + 1) });
        Inert(Url + " " + Url + "2", new[] { Link(Url + "2", Url.Length + 1), item });
        Inert(Url + "2", new[] { item, Link(Url + "2") });
        var urls = Enumerable.Range(0, 33).Select(i => Url + i.ToString("D2")).ToArray();
        var links = urls.Select((url, i) => Link(url, i * (url.Length + 1))).ToArray();
        string full = string.Join(" ", urls);
        That(MessageLinks.CanReview(Read(full, links[..32])), "Use only the supplied destinations up to the limit");
        Inert(full, links);
        return Task.CompletedTask;
    }

    private static Task Addresses()
    {
        static void Refuse(string url, string host = Host)
        {
            var message = Read(url, new[] { Link(url, host: host) });
            That(MessageLinks.Resolve(message, message, 0) == null && !MessageLinks.CanReview(message),
                "The literal authority and the native URI must both be safe and agree");
        }
        foreach (string url in new[]
        {
            "http://" + Host, "file://" + Host, "https://@" + Host, "https://user:pass@" + Host,
            "https://" + Host + ":443", "https://" + Host + ":8443", "https://" + Host + ":",
            "https://" + Host + "@other.example.com", "https://" + Host + "\\@other.example.com",
            "https://" + Host + "/a\rb", "https://" + Host + "/é", "https://" + Host + "/a b",
            "https://" + Host + "/bad%xy", "https://press%2eexample.com", Url.PadRight(2049, 'x')
        }) Refuse(url);
        foreach (string host in new[]
        {
            "localhost", "127.0.0.1", "[::1]", "127.1", "bad..com", "bad_.com", "-bad.com", "bad-.com",
            "bad.com.", "bad.123", "u@" + Host, Host + ":443", new string('a', 64) + ".com"
        }) Refuse("https://" + host, host);
        Refuse(Url, "other.example.com");
        Refuse(Url, Host.ToUpperInvariant());
        return Task.CompletedTask;
    }

    private static Task Current()
    {
        string body = Url + " " + Url + "2";
        var reviewed = Read(body, new[] { Link(Url) });
        var fresh = Read(body, new[] { Link(Url) });
        var parts = MessageLinks.ReaderParts(reviewed, true, out bool canReview).ToArray();
        That(canReview && parts.Any(p => p.LinkIndex == 0), "Render review actions before the message changes");
        That(reviewed.WebLinks.Equals(fresh.WebLinks) && MessageLinks.Resolve(reviewed, fresh, 0) != null,
            "A fresh decode of the same link retains selection");
        Message[] changed =
        [
            fresh with { AccountId = "b" }, fresh with { ThreadId = "u" }, fresh with { Id = "n" },
            fresh with { Folder = "drafts" }, fresh with { Labels = ["spoke:body-unavailable"] },
            fresh with { Revision = "s" }, fresh with { Body = body + " " }, Read(body),
            Read(body, new[] { Link(Url + "2", Url.Length + 1) })
        ];
        foreach (var message in changed)
            That(MessageLinks.Resolve(reviewed, message, 0) == null, "A stale review must not resolve");
        That(MessageLinks.Resolve(reviewed, fresh, -1) == null && MessageLinks.Resolve(reviewed, fresh, 1) == null,
            "An action belongs to an existing entry");
        return Task.CompletedTask;
    }
}
