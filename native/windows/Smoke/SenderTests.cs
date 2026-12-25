using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Which addresses a mailbox may send from, and what happens to a draft whose address is no longer one of them.
internal static class SenderTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("sender lookup only for connected Gmail", Lookup), ("refused sender lookups", RefusedLookups),
        ("shared addresses told apart", SharedAddresses), ("reply from a looked up address", ReplySender),
        ("draft opens only with its chosen address", ChosenSender), ("draft with a revoked address", Revoked),
        ("copy with the primary address", Copied), ("refused copies with the primary address", RefusedCopies),
        ("sending from a revoked address", RefusedSend)
    ];
    private const string Old = "old@team.example", Team = "team@work.example";
    private static readonly Account Work = new("w", "gmail", "sam@work.example", "Sam", ["stale@work.example"], "", false);
    private static readonly Account Home = new("h", "gmail", "sam@home.example", "Sam", [], "", false);
    private static readonly Draft Stored = new("d1", "w", "t", "kim@client.example", "", "", "Quote", "Hello",
        [new("terms.txt", "text/plain", "YQ==")], 2_000_000_000, 2_000_000_100, 3);
    private static string? Text(JsonElement request, string name) => request.TryGetProperty(name, out var value) ? value.GetString() : null;

    private static async Task Lookup()
    {
        var engine = new Recorder(new Script().On("senderOptions", _ => new SenderOptions("w", Work.Email, [Work.Email, Team])));
        await using var mail = new Mail(engine);
        That((await mail.SenderOptions(Work with { Sample = true })).Addresses.SequenceEqual([Work.Email, "stale@work.example"]), "Sample aliases");
        foreach (var provider in new[] { "graph", "imap", "pop3", "other" })
            That((await mail.SenderOptions(Work with { Provider = provider }, "d1")) is { PreviousSender: null } only &&
                only.Addresses.SequenceEqual([Work.Email]), "Only the primary address: " + provider);
        That(engine.Calls.Length == 0, "Those need no lookup");
        That((await mail.SenderOptions(Work)).Addresses.SequenceEqual([Work.Email, Team]), "Listed aliases don't count for Gmail");
        await mail.SenderOptions(Work, "d1");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual(
            ["""{"op":"senderOptions","accountId":"w"}""", """{"op":"senderOptions","accountId":"w","draftId":"d1"}"""]), "Exact requests");
    }

    private static async Task RefusedLookups()
    {
        var good = new SenderOptions("w", Work.Email, [Work.Email, Team], Old);
        object answer = good;
        await using var mail = new Mail(new Script().On("senderOptions", _ => answer));
        That((await mail.SenderOptions(Work, "d1")).PreviousSender == Old, "The earlier address of a draft");
        await Fails("internal", () => mail.SenderOptions(Work));
        foreach (var foreign in new[] { good with { AccountId = "h" }, good with { Email = Home.Email }, good with { Addresses = [] },
            good with { Addresses = [Team, Work.Email] } })
        {
            answer = foreign;
            await Fails("wrongAccount", () => mail.SenderOptions(Work, "d1"));
        }
        foreach (var broken in new[] { good with { Addresses = [Work.Email, Team, "TEAM@work.example"] }, good with { PreviousSender = "Team@work.example" },
            good with { PreviousSender = Work.Email }, good with { PreviousSender = "" }, good with { Addresses = [Work.Email, null!] },
            good with { Addresses = [Work.Email, "Team <team@work.example>"] }, good with { Addresses = [Work.Email, "team\u202E@work.example"] },
            good with { Addresses = [Work.Email, "team"] } })
        {
            answer = broken;
            await Fails("internal", () => mail.SenderOptions(Work, "d1"));
        }
        answer = new { accountId = "w", email = Work.Email };
        bool refused = false;
        try { await mail.SenderOptions(Work); }
        catch (JsonException) { refused = true; }
        That(refused, "A missing list is not taken for an empty one");
    }

    private static async Task SharedAddresses()
    {
        await using var mail = new Mail(new Script().On("senderOptions", r => Text(r, "accountId") == "w"
            ? new SenderOptions("w", Work.Email, [Work.Email, "Help@team.example", Home.Email])
            : new SenderOptions("h", Home.Email, [Home.Email, "help@team.example", "only@home.example"])));
        var all = await SenderChoice.For(mail, [Work, Home]);
        That(all.Select(c => (c.Account.Id, c.Address)).SequenceEqual([("w", Work.Email), ("w", "Help@team.example"), ("w", Home.Email),
            ("h", Home.Email), ("h", "help@team.example"), ("h", "only@home.example")]), "Every address keeps its mailbox");
        var names = all.Select(c => c.Label(all)).ToArray();
        That(names[0] == Work.Email && names[5] == "only@home.example", "An address of one mailbox stands alone");
        That(names[1].Contains(Work.Email) && names[4].Contains(Home.Email) && names[2].Contains(Work.Email) && !names[3].Contains(Work.Email) &&
            names.Distinct(StringComparer.OrdinalIgnoreCase).Count() == names.Length, "A shared one names its mailbox");
        var own = await SenderChoice.For(mail, [Work]);
        That(own.All(c => c.Account == Work && c.Label(own) == c.Address), "One mailbox offers only its own choices");
    }

    private static async Task ReplySender()
    {
        var engine = new Recorder(new Script().On("senderOptions", _ => new SenderOptions("w", Work.Email, [Work.Email, Team])).On("beginReply", r =>
            Text(r, "sender") == null ? throw new MailException("chooseSender") : new ReplyStart(Stored with { Revision = 0 }, false, false)));
        await using var mail = new Mail(engine);
        Task<ReplyStart?> Reply(string? sender, Func<string[], Task<string?>> choose) => Composition.Reply(mail, Work, ComposeMode.Reply, "t", sender,
            choose, () => throw new InvalidOperationException(), _ => throw new InvalidOperationException());
        foreach (int index in new[] { 0, 1 })
        {
            engine.Clear();
            That(await Reply(null, offered => Task.FromResult<string?>(offered[index])) is { Draft.AccountId: "w" }, "Opens in the receiving mailbox");
            That(engine.Calls.Select(c => c.Op).SequenceEqual(["beginReply", "senderOptions", "beginReply"]) &&
                Text(engine.Calls[2].Request, "sender") == new[] { Work.Email, Team }[index], "The choice is named, also for the primary address");
        }
        engine.Clear();
        That(await Reply(null, _ => Task.FromResult<string?>(null)) == null && engine.Count("beginReply") == 1, "Cancel starts nothing");
        engine.Clear();
        await Reply(Work.Email, _ => throw new InvalidOperationException());
        That(engine.Calls.Length == 1 && engine.Count("beginReply") == 1 && Text(engine.Calls[0].Request, "sender") == Work.Email, "A given primary address is kept");
    }

    private static async Task ChosenSender()
    {
        await using var mail = new Mail(new Script().On("identity", _ => Team));
        That((await DraftSession.Open(mail, Stored, chosen: "Team@work.example")).Sender == Team, "The chosen address");
        var opened = await DraftSession.Open(mail, Stored, stored: true);
        That(opened.Sender == Team, "No choice");
        That(opened.FromLine(Work) == $"{Team} · through {Work.Email}", "A saved reply names the mailbox");
        opened.VerifyChosen("TEAM@work.example");
        await Fails("wrongAccount", () => { opened.VerifyChosen(Work.Email); return Task.CompletedTask; });
        await Fails("wrongAccount", () => { _ = opened.FromLine(Home); return Task.CompletedTask; });
        await Fails("wrongAccount", () => DraftSession.Open(mail, Stored, chosen: Work.Email));
    }

    // Saves what it is given. The earlier address stays bound to the first draft.
    private static Script Engine(Func<object> copy) => new Script()
        .On("identity", r => r.GetProperty("draft").GetProperty("id").GetString() == "d1" ? Old : Work.Email)
        .On("senderOptions", r => new SenderOptions("w", Work.Email, [Work.Email, Team], Text(r, "draftId") == "d1" ? Old : null))
        .On("save", r => Wire.Read<Draft>(r.GetProperty("draft"))).On("copyFromPrimary", _ => copy());
    private static Draft Copy(string body) => Stored with { Id = "d2", Body = body, Revision = 1, SendAt = null, RemindAt = null };

    private static async Task Revoked()
    {
        var engine = new Recorder(Engine(() => throw new InvalidOperationException()));
        await using var mail = new Mail(engine);
        var fresh = await DraftSession.Open(mail, Stored with { Revision = 0 });
        That(!await fresh.SenderGone(Work) && engine.Count("senderOptions") == 0, "An unsaved draft is not looked up");
        var session = await DraftSession.Open(mail, Stored);
        That(await session.SenderGone(Work) && session.Sender == Old && session.Current == Stored, "The draft keeps its address");
        That(!await (await DraftSession.Open(mail, Copy("Hello"))).SenderGone(Work), "Another draft is not affected");
        That(engine.Count("copyFromPrimary") == 0 && engine.Count("save") == 0, "Finding out changes nothing");
        await using var other = new Mail(new Script().On("identity", _ => Team)
            .On("senderOptions", _ => new SenderOptions("w", Work.Email, [Work.Email], Old)));
        var mixed = await DraftSession.Open(other, Stored);
        await Fails("wrongAccount", () => mixed.SenderGone(Work));
    }

    private static async Task Copied()
    {
        var engine = new Recorder(Engine(() => Copy("Hello again")));
        await using var mail = new Mail(engine);
        var form = await Form.Open(mail, Stored);
        await Dispatcher.Settle();
        engine.Clear();
        // Typed, and not noticed by a control event yet.
        form.Body.Text = "Hello again";
        var copy = await form.Session.CopyFromPrimary(Work);
        That(engine.Calls.Select(c => c.Op).SequenceEqual(["save", "copyFromPrimary"]), "Saves first, and neither queues nor discards");
        var asked = engine.Calls[1].Request;
        That(asked.GetRawText() == """{"op":"copyFromPrimary","accountId":"w","draftId":"d1","sender":"old@team.example","expectedRevision":4}""",
            "Names the earlier address and the saved revision");
        That(copy is { Id: "d2", ThreadId: "t", Body: "Hello again", SendAt: null, RemindAt: null, Attachments: [{ Name: "terms.txt" }] }, "Same content");
        That(form.Session is { Current: { Id: "d1", Revision: 4, SendAt: not null }, Sender: Old, Dirty: false }, "The original is unchanged");
        That((await DraftSession.Open(mail, copy, stored: true, chosen: Work.Email)).Sender == Work.Email, "The copy sends from the primary address");
        await form.Type(form.Body, "Later");
        That(form.Session.Saved == 5, "The original can still be edited");
    }

    private static async Task RefusedCopies()
    {
        Func<object> answer = () => throw new MailException("conflict");
        var engine = new Recorder(Engine(() => answer()));
        await using var mail = new Mail(engine);
        var session = await DraftSession.Open(mail, Stored);
        await Fails("conflict", () => session.CopyFromPrimary(Work));
        await Fails("wrongAccount", () => session.CopyFromPrimary(Home));
        That(engine.Count("copyFromPrimary") == 1, "Another mailbox is never asked");
        var good = Copy("Hello");
        foreach (var (code, wrong) in new[]
        {
            ("wrongAccount", good with { Id = "d1" }), ("wrongAccount", good with { Id = " " }), ("wrongAccount", good with { AccountId = "h" }),
            ("wrongAccount", good with { ThreadId = null }), ("conflict", good with { Body = "Other" }), ("conflict", good with { To = "x@y.example" }),
            ("conflict", good with { SendAt = Stored.SendAt }), ("conflict", good with { RemindAt = Stored.RemindAt }),
            ("conflict", good with { Attachments = [] }), ("conflict", good with { Revision = 3 })
        })
        {
            answer = () => wrong;
            await Fails(code, () => session.CopyFromPrimary(Work));
        }
        answer = () => good;
        That((await session.CopyFromPrimary(Work)).Id == "d2" && session.Current == Stored, "Works again after a failure");
    }

    private static async Task RefusedSend()
    {
        var engine = new Recorder(Engine(() => Copy("Hello")).On("queue", _ => throw new MailException("senderUnavailable")));
        await using var mail = new Mail(engine);
        var session = await DraftSession.Open(mail, Stored);
        await Fails("senderUnavailable", () => session.Queue(session.Current));
        That(engine.Count("queue") == 1 && Text(engine.Calls.Single(c => c.Op == "queue").Request, "sender") == Old && engine.Count("copyFromPrimary") == 0,
            "Neither retried nor sent from another address");
        That((await session.CopyFromPrimary(Work)).Id == "d2" && engine.Count("queue") == 1, "The draft stays usable, and a copy is not sent");
    }
}
