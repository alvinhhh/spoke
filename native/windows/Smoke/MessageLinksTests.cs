using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MessageLinksTests
{
    private const string Host = "press.example.com";
    private const string Url = "https://press.example.com/print/brief?set=2#proofs";

    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("reader links use literal UTF-16 body ranges", Literal),
        ("invalid link metadata leaves mail inert", Malformed),
        ("reader rejects ambiguous web destinations", Addresses),
        ("link review belongs to the displayed message revision", Current)
    ];

    private static Message Read(string body, object? webLinks = null) => Wire.Decode<Message>(Wire.Encode(new
    {
        ok = true, data = new { accountId = "a", threadId = "t", id = "m", revision = "r", body, webLinks }
    }));

    private static WebLink Link(string url, int start = 0, string host = Host) => new(start, url.Length, host, url);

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

    private static Task Malformed()
    {
        static void Inert(string body, object field)
        {
            var message = Read(body, field);
            That(message.Body == body && !MessageLinks.CanReview(message) && MessageLinks.Resolve(message, message, 0) == null,
                "Malformed metadata must leave the entire body readable without actions");
        }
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
