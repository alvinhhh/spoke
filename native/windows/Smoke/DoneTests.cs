using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class DoneTests
{
    public static async Task Run()
    {
        Membership();
        var existing = new[] { View.Inbox, View.All, View.Starred, View.Sent, View.Trash, View.Snoozed,
            View.Important, View.NeedsReply, View.Waiting, View.Newsletters, View.Reminders, View.FollowUps };
        That(existing.Select(v => (int)v).SequenceEqual(Enumerable.Range(0, 12)), "existing view identities stay unchanged");
        That((int)View.Archive == 12 && Wire.Encode(new { view = View.Archive }) == """{"view":"archive"}""",
            "Done uses the existing archive wire identifier");
        var engine = new Recorder(new Script().On("list", _ => new MailPage([], false, false, false, 1))
            .On("mutate", _ => new Receipt("restored", 1)));
        await using var mail = new Mail(engine);
        await mail.List("work", View.Archive);
        That(engine.Calls.Single().Request.GetRawText() ==
            """{"op":"list","accountId":"work","view":"archive","limit":50,"offset":0}""",
            "Done navigation requests archived conversations in the chosen mailbox");
        await mail.Mutate([new("work", "t")], Mutation.MoveTo("inbox"));
        That(engine.Calls[^1].Request.GetRawText() ==
            """{"op":"mutate","keys":[{"accountId":"work","threadId":"t"}],"action":{"kind":"move","folder":"inbox"}}""",
            "Move to Inbox keeps the existing move mutation");
    }

    private static void Membership()
    {
        Row Read(string folder, string field = "") => Wire.Decode<Row>(
            "{\"ok\":true,\"data\":{\"accountId\":\"work\",\"threadId\":\"t\",\"folder\":" + Wire.Encode(folder) + field + "}}");
        That(Read("inbox").InInbox && Read("inbox", ",\"inInbox\":null").InInbox,
            "missing and null membership fall back to the inbox folder");
        That(!Read("inbox", ",\"inInbox\":false").InInbox,
            "explicit false overrides the inbox folder");
        That(Read("sent", ",\"inInbox\":true").InInbox,
            "an inbox conversation can have its newest message in Sent");
        foreach (var folder in new[] { "sent", "archive", "trash", "drafts", "Archive projects" })
            That(!Read(folder).InInbox && !Read(folder, ",\"inInbox\":null").InInbox &&
                !Read(folder, ",\"inInbox\":false").InInbox, "non-inbox rows do not offer Done: " + folder);
        var archived = Read("archive", ",\"inInbox\":false");
        That(archived.Folder == "archive" && Wire.Encode(archived).Contains("\"inInbox\":false"),
            "membership decoding preserves raw archive IDs and explicit false");
        var before = Read("inbox") with { At = 50, Count = 2 };
        That(!(before with { Unread = false, Starred = true }).HasNewMessagesSince(before),
            "flag refreshes do not count as new messages");
        That((before with { At = 51 }).HasNewMessagesSince(before) &&
            (before with { Count = 3 }).HasNewMessagesSince(before),
            "newer timestamps and arrivals at the same timestamp invalidate an earlier Done snapshot");
    }
}
