using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ThreadDecodeTests
{
    internal static Task Responses()
    {
        var messages = Wire.Decode<Message[]>("""
            {"data":[
                {"accountId":"work","threadId":"t","id":"z","revision":"r",
                 "body":"📬 https://example.org","bodyRuns":[{"start":0,"length":2,"style":1}],
                 "webLinks":[{"start":3,"length":19,"host":"example.org","url":"https://example.org"}]},
                {"id":"a","body":"Plain","bodyRuns":[{}],"webLinks":[{}]}
            ],"engineNs":123,"commandWaitNs":4,"ok":true}
            """);
        That(messages is [{ Id: "z" }, { Id: "a" }], "Keep the engine's message order");
        That(messages[0].BodyRuns is [{ Start: 0, Length: 2, Style: BodyRun.Bold }] &&
            MessageLinks.CanReview(messages[0]), "Keep formatting and exact UTF-16 link ranges");
        That(messages[1] is { Body: "Plain", BodyRuns.Length: 0, WebLinks.Count: 0 },
            "Unreadable optional metadata leaves the message readable");
        That(Wire.Decode<Message[]>("""{"ok":true,"data":[]}""").Length == 0, "Accept an empty thread");
        var eligibility = Wire.Decode<Message[]>("""
            {"ok":true,"data":[{"id":"group","canReplyAll":true},
                {"id":"one","canReplyAll":false},{"id":"old"}]}
            """);
        That(eligibility.Select(message => message.CanReplyAll).SequenceEqual(new bool?[] { true, false, null }),
            "The reader keeps authoritative reply-all eligibility and distinguishes older messages without the field");

        try
        {
            Wire.Decode<Message[]>("""{"data":[],"error":"cancelled"}""");
            throw new InvalidOperationException("Accepted a response without ok");
        }
        catch (JsonException) { }
        try
        {
            Wire.Decode<Message[]>("""{"ok":false,"error":"cancelled"}""");
            throw new InvalidOperationException("Expected cancellation");
        }
        catch (OperationCanceledException) { }

        static void Error(string json, string code)
        {
            try { Wire.Decode<Message[]>(json); }
            catch (MailException e) when (e.Code == code) { return; }
            throw new InvalidOperationException($"Expected {code}");
        }
        Error("""{"ok":true}""", "internal");
        Error("""{"ok":true,"data":null}""", "internal");
        Error("""{"ok":false,"error":"offline"}""", "offline");
        Error("""{"ok":false,"error":null}""", "internal");
        return Task.CompletedTask;
    }
}
