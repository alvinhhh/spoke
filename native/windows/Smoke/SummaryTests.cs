using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SummaryTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("summary of a conversation left while permission is asked", LeftBeforeConsent),
        ("summary of a conversation left while it is read", LeftWhileReading),
        ("summary from the list and across a refresh", StillThere), ("canceled summary", Stopped),
        ("summary cites the versions in the reader", Versions), ("mail that changes during a summary", Changed)
    ];

    private static readonly ThreadKey Key = new("work", "t"), Other = new("work", "other");

    private static Message Item(string id, string revision = "r1", string body = "Hello", string folder = "inbox", string account = "work") =>
        new(account, id, "t", "", "", [], "sam@example.org", "Sam", ["kim@work.example"], [], "", "Plans", body, 10,
            false, false, folder, [], [], revision);

    private static SummaryFact Fact(string id, string revision = "r1", string account = "work", string thread = "t") =>
        new(new SummarySource(account, thread, id, revision));

    private static Suggestion Answer(params SummaryFact[] facts) =>
        new("Hello", [.. facts.Select(f => f.Source.MessageId).Distinct()], 0, Facts: facts);

    // The window's state without its controls. The visit, the slot and the summary itself are the ones the app uses.
    private sealed class Desk : IAsyncDisposable
    {
        private static readonly Account[] Accounts = [];
        public readonly Recorder Engine;
        public readonly Mail Mail;
        public readonly SearchSession Results = new();
        public readonly ReaderVisit Reader = new();
        public readonly QuerySlot Jobs = new();
        public Mail Store;
        public ThreadKey? Selected = Key;
        public Message[] Stored = [Item("a")];
        public Message[]? Shown;
        public Suggestion Reply = Answer(Fact("a"));

        public Desk(bool reading = true)
        {
            Engine = new(new Script().On("thread", _ => Stored).On("summary", _ => Reply));
            Store = Mail = new(Engine);
            Mailbox("work");
            if (!reading) return;
            Reader.Start(Key);
            Reader.Loaded(Key, Shown = Stored);
        }

        public string Asked => string.Join(" ", Engine.Calls.Select(c => c.Op));
        public void Mailbox(string account) => Results.Select(Mail, Accounts, account, "");
        public void Select(ThreadKey key)
        {
            Results.SelectionChanged();
            Selected = key;
        }
        public void Open(ThreadKey key)
        {
            Select(key);
            Reader.Start(key);
        }

        public async Task<(string Text, Message[] Sources)?> Summarize(Task<bool>? allowed = null)
        {
            ConversationVisit? Visit() => ConversationVisit.Of(Store, Selected, Results, Reader);
            var visit = Visit();
            var source = Jobs.Start();
            try
            {
                return await Review.Summarize(Mail, Key, () => allowed ?? Task.FromResult(true),
                    () => Jobs.Active(source) && visit == Visit(), () => Shown, source.Token);
            }
            finally { Jobs.Finish(source); }
        }

        public ValueTask DisposeAsync() => Mail.DisposeAsync();
    }

    private static readonly (string Name, Action<Desk> Leave)[] Exits =
    [
        ("Another conversation", d => d.Open(Other)),
        ("Another conversation and back", d => { d.Open(Other); d.Open(Key); }),
        ("Back to the list and in again", d => { d.Reader.Cancel(); d.Reader.Start(Key); }),
        ("Another row and back", d => { d.Select(Other); d.Select(Key); }),
        ("A row that a refresh put in its place", d => d.Selected = Other),
        ("Another mailbox and back", d => { d.Mailbox("home"); d.Mailbox("work"); }),
        ("Another store", d => d.Store = new(new Script()))
    ];

    private static async Task LeftBeforeConsent()
    {
        (string Name, Action<Desk> Leave)[] exits = [.. Exits, ("A newer request", d => d.Jobs.Start()), ("Turning suggestions off", d => d.Jobs.Cancel())];
        foreach (var (name, leave) in exits)
        {
            await using var desk = new Desk();
            var answer = new TaskCompletionSource<bool>();
            var summary = desk.Summarize(answer.Task);
            leave(desk);
            answer.SetResult(true);
            That(await summary == null && desk.Asked == "", name + ": a late yes reads no mail");
        }

        await using var refused = new Desk();
        That(await refused.Summarize(Task.FromResult(false)) == null && refused.Asked == "", "Neither does a no");
    }

    private static async Task LeftWhileReading()
    {
        foreach (var (name, leave) in Exits)
            foreach (var step in new[] { "summary", "thread" })
            {
                await using var desk = new Desk();
                desk.Engine.Before = op => { if (op == step) leave(desk); };
                That(await desk.Summarize() == null, name + ": nothing is shown");
                That(desk.Asked == (step == "summary" ? "summary" : "summary thread"), name + ": the work ends there");
            }
    }

    private static async Task StillThere()
    {
        await using var list = new Desk(reading: false);
        That(await list.Summarize() is var (text, sources) && text == "Hello" && sources is [{ Id: "a" }], "A selected row needs no reader");
        list.Reader.Start(Other);
        That(await list.Summarize() != null, "The conversation read before it doesn't matter");
        list.Engine.Before = op => { if (op == "summary") list.Select(Other); };
        That(await list.Summarize() == null, "But the selection does");

        await using var reader = new Desk();
        reader.Engine.Before = op =>
        {
            reader.Mailbox("work");
            reader.Reader.Loaded(Key, reader.Stored);
        };
        That(await reader.Summarize() is var (_, shown) && ReferenceEquals(shown.Single(), reader.Shown![0]),
            "A refresh is the same visit, and the sources are the messages on screen");
    }

    private static async Task Stopped()
    {
        foreach (Action<Desk> stop in new Action<Desk>[] { d => d.Jobs.Cancel(), d => d.Jobs.Start() })
        {
            await using var desk = new Desk();
            desk.Engine.Before = op => { if (op == "summary") stop(desk); };
            await Canceled(desk.Summarize());
            That(desk.Asked == "summary", "Nothing follows a canceled call");
        }
    }

    private static async Task Versions()
    {
        async Task Refused(string scenario, Message[]? shown, Message[] stored, Suggestion reply)
        {
            await using var stale = new Desk { Shown = shown, Stored = stored, Reply = reply };
            try { await stale.Summarize(); }
            catch (MailException e) when (e.Code == "conflict") { return; }
            That(false, scenario);
        }
        Message a = Item("a"), b = Item("b");
        await Refused("The reader still has the earlier version of this ID", [a], [Item("a", "r2")], Answer(Fact("a", "r2")));
        await Refused("The summary used an earlier version of this ID", [Item("a", "r2")], [Item("a", "r2")], Answer(Fact("a")));
        await Refused("Also from the list", null, [Item("a", "r2")], Answer(Fact("a")));
        await Refused("The text differs under one revision", [a], [Item("a", body: "Later")], Answer(Fact("a")));
        await Refused("A source that the reader hasn't shown", [a], [a, b], Answer(Fact("a"), Fact("b")));
        await Refused("Unseen mail, even if it isn't a source", [a], [a, b], Answer(Fact("a")));
        await Refused("The reader hasn't loaded", [], [a], Answer(Fact("a")));
        await Refused("The same ID and revision in another mailbox", [a], [a], Answer(Fact("a", account: "home")));
        await Refused("The reader shows that mailbox", [Item("a", account: "home")], [a], Answer(Fact("a")));
        await Refused("Another conversation", [a], [a], Answer(Fact("a", thread: "other")));
        await Refused("One good source doesn't cover a bad one", [a, b], [a, b], Answer(Fact("a"), Fact("b", "r0")));
        await Refused("Sources without versions", [a], [a], new("Hello", ["a"], 0));
        await Refused("No sources", [a], [a], new("Hello", [], 0));
        var draft = Item("d", folder: "Drafts");
        await Refused("A draft can't be a source", [a, draft], [a, draft], Answer(Fact("d")));
        await Refused("A source without a fact", [a, b], [a, b], Answer(Fact("a")) with { SourceIds = ["a", "b"] });

        await using var desk = new Desk
        {
            Shown = [a, b], Stored = [a, Item("b", "r2"), Item("draft", folder: "drafts")], Reply = Answer(Fact("a"), Fact("a"))
        };
        That(await desk.Summarize() is var (_, sources) && sources is [{ Id: "a" }],
            "Several facts share a source. A flag on other mail or a saved draft changes nothing");
    }

    private static async Task Changed()
    {
        await using var desk = new Desk(reading: false);
        // The revision can stay when the missing text of a message is loaded.
        desk.Engine.Before = op => { if (op == "summary") desk.Stored = [Item("a", body: "The whole text")]; };
        await Fails("conflict", () => desk.Summarize());
        That(await desk.Summarize() is var (_, sources) && sources is [{ Body: "The whole text" }], "Asking again uses the later text");
    }
}
