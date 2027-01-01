using Spoke.Desktop;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MessageSourceTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("reported mail apps", Apps),
        ("unknown mail app values are never shown", Unknown),
        ("automated messages are noted separately", Automated),
        ("a changed mail app refreshes an unchanged body", Changed)
    ];

    private static readonly (string Wire, SendingApp App, string Note)[] Known =
    [
        ("claude", SendingApp.Claude, "Reported mail app · Claude"),
        ("chatGpt", SendingApp.ChatGpt, "Reported mail app · ChatGPT"),
        ("codex", SendingApp.Codex, "Reported mail app · Codex"),
        ("appleMail", SendingApp.AppleMail, "Reported mail app · Apple Mail"),
        ("outlook", SendingApp.Outlook, "Reported mail app · Outlook"),
        ("thunderbird", SendingApp.Thunderbird, "Reported mail app · Thunderbird")
    ];

    // The reader decodes whole threads, and other calls decode one message. The body follows the field under test.
    private static Message Read(string fields)
    {
        string item = $$"""{"id":"m",{{fields}}"body":"Hi"}""";
        var one = Wire.Decode<Message>($$"""{"ok":true,"data":{{item}}}""");
        var thread = Wire.Decode<Message[]>($$"""{"ok":true,"data":[{{item}},{"id":"next","body":"Next"}]}""");
        That(thread is [{ Id: "m", Body: "Hi" }, { Id: "next", Body: "Next", SentWith: null, AutoSubmitted: false }] && one.Body == "Hi",
            "The rest of the conversation stays readable");
        That(one.SentWith == thread[0].SentWith && one.AutoSubmitted == thread[0].AutoSubmitted, "Both reads agree");
        return thread[0];
    }

    private static Task Apps()
    {
        That(Known.Select(k => k.App).SequenceEqual(Enum.GetValues<SendingApp>()), "Every known app is covered");
        foreach (var (wire, app, note) in Known)
        {
            var message = Read($"\"sentWith\":\"{wire}\",");
            That(message.SentWith == app && !message.AutoSubmitted, wire);
            That(message.SourceNotes().SequenceEqual([note]), "An app alone says nothing about automation");
            That(Wire.Encode(message).Contains($"\"sentWith\":\"{wire}\""), "Keep the engine's name when writing");
        }
        return Task.CompletedTask;
    }

    private static Task Unknown()
    {
        string[] values =
        [
            "null", "\"\"", "\"Claude\"", "\"chatgpt\"", "\"ChatGPT\"", "\" claude\"", "\"claude \"", "\"claude, codex\"", "\"mutt\"",
            "\"<b>claude</b>\"", "\"claude\\u202e\"", "\"claude\\nVerified sender\"", "\"cl\\u0061ude\"", "\"\\ud800\"",
            $"\"{new string('x', 10_000)}\"", "0", "-1", "1e99", "true", "[\"claude\"]", "{\"name\":\"claude\",\"sentWith\":\"codex\"}"
        ];
        foreach (var value in values)
        {
            var message = Read($"\"sentWith\":{value},");
            That(message.SentWith == null && !message.SourceNotes().Any(), "Show nothing for " + value[..Math.Min(value.Length, 40)]);
        }
        var older = Read("");
        That(older is { SentWith: null, AutoSubmitted: false } && !older.SourceNotes().Any(), "Nothing for older or ordinary mail");
        var written = Wire.Encode(older);
        That(!written.Contains("sentWith") && !written.Contains("autoSubmitted"), "Leave absent fields out when writing");
        That(!(older with { SentWith = (SendingApp)99 }).SourceNotes().Any(), "An undefined app has no label");
        return Task.CompletedTask;
    }

    private static Task Automated()
    {
        var message = Read("\"autoSubmitted\":true,");
        That(message is { SentWith: null, AutoSubmitted: true } && message.SourceNotes().SequenceEqual(["Automated message"]),
            "Automation alone names no app");
        That(!Read("\"autoSubmitted\":false,").SourceNotes().Any(), "No note when the header is absent");
        That(Read("\"sentWith\":\"mutt\",\"autoSubmitted\":true,").SourceNotes().SequenceEqual(["Automated message"]),
            "An unknown app does not hide the other note");
        foreach (var (wire, _, note) in Known)
            That(Read($"\"sentWith\":\"{wire}\",\"autoSubmitted\":true,").SourceNotes().SequenceEqual([note, "Automated message"]),
                "Two notes, the app first");
        That((message with { SentWith = SendingApp.Claude }).PrivacyNotice() == "", "Neither is a privacy notice");
        return Task.CompletedTask;
    }

    // The reader keeps a panel only while the message records are equal, apart from flags.
    private static Task Changed()
    {
        var plain = Read("") with { BodyRuns = [new(0, 2, BodyRun.Bold)] };
        var claude = plain with { SentWith = SendingApp.Claude };
        (Message Before, Message After)[] changes =
        [
            (plain, claude), (claude, plain), (claude, plain with { SentWith = SendingApp.Outlook }),
            (claude, claude with { AutoSubmitted = true }), (claude with { AutoSubmitted = true }, claude)
        ];
        foreach (var (before, after) in changes)
        {
            That(before.Body == after.Body && before.Revision == after.Revision && before != after,
                "A source change alone makes the panel stale");
            var prepared = ReaderMessages.Prepare([after], message => message == before);
            That(ReferenceEquals(prepared.BodyAt(0)?.Message, after), "The replacement panel gets its own prepared body");
        }
        That(claude == claude with { } && ReaderMessages.Prepare([claude with { }], message => message == claude).BodyAt(0) == null,
            "An unchanged source keeps the panel");
        return Task.CompletedTask;
    }
}
