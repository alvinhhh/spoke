using System.Collections.Concurrent;
using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Writing style and prepared replies. All mail here is made up, and only the engine on this computer or a script answers.
internal static class WritingTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("writing requests of one mailbox", Requests), ("only suggestions on this device", Routes), ("sent messages as examples", Examples),
        ("sent messages in pages", Pages), ("style needs a choice and consent", Consent), ("rules for prepared replies", Rules),
        ("prepared reply waits for review", Waits), ("prepared reply for another editor", Unfit), ("prepared reply overtaken", Overtaken),
        ("suggestion warnings and retained text", ReviewEdits), ("suggestion warning checks overtaken", ReviewChanged)
    ];

    private const string Kim = "kim@client.example", Lee = "lee@client.example", Words = "Friday works for me.", Signed = "\n\n-- \nBest,\nSam";
    private static readonly Account Work = new("w", "graph", "sam@work.example", "Sam", ["studio@work.example"], "Best,\nSam", false);
    private static readonly Message Question = new("w", "m1", "t", "m1", "", [], Kim, "Kim", ["sam@work.example"], [], "", "Quote",
        "Does Friday work for you?", 100, true, false, "inbox", [], [], "r1");
    private static readonly Draft Reply = new("d1", "w", "t", Kim, "", "", "Re: Quote", Signed, [], null, null, 0);

    private static Message Letter(string id, string body, long at = 100, string to = Kim) => Question with
    {
        Id = id, ThreadId = id, From = "Sam <sam@work.example>", To = [to], Body = body, At = at, Unread = false, Folder = "sent"
    };
    private static WritingExample Example(string id, string to = Kim) => WritingExample.From(Letter(id, "Hi Kim,\n\nSee you Friday.", to: to), Work)!;
    private static T Field<T>(JsonElement request, string name) => Wire.Read<T>(request.GetProperty(name));

    private static object Settings(string route = "local", string account = "w", int used = 0, long? day = null) => new
    {
        accountId = account, route,
        predraft = new
        {
            enabled = true, paused = false, dailyLimit = 10, excludedSenders = new[] { "news.example" }, day, used, seen = new[] { ulong.MaxValue }
        }
    };

    private static async Task Requests()
    {
        var asked = new ConcurrentQueue<string>();
        var style = new WritingStyle("w", Kim, Greeting.Hi, true, [Greeting.None, Greeting.Hi, Greeting.Hi]);
        var (owner, saved) = ("w", style);
        await using var mail = new Mail(new Script().On("getAI", r => Answer(r, Settings(account: owner)))
            .On("getStyle", r => Answer(r, new { saved.AccountId, profiles = new[] { saved, saved with { Recipient = null } } }))
            .On("style", r => Answer(r, saved)).On("editStyle", r => Answer(r, saved))
            .On("clearStyle", r => Answer(r, null)).On("setPredraft", r => Answer(r, null)));
        object? Answer(JsonElement request, object? data)
        {
            asked.Enqueue(request.GetRawText());
            return data;
        }
        var client = mail.Writing(Work);
        That(await client.State() is { Local: true, Rules: { Enabled: true, Paused: false, DailyLimit: 10, ExcludedSenders: ["news.example"] },
            Styles: [{ Recipient: null }, { Recipient: Kim, Learned: "2 Hi, 1 without a greeting" }] }, "Settings, and the style for everyone first");
        await client.Configure(new(true, false, 5, [Kim]));
        await client.Pause(true);
        await client.Learn([Example("a"), Example("b")], Kim, consent: true);
        await client.Learn([Example("a")], null, consent: true);
        await client.Edit(style with { Greeting = Greeting.Hello, ParagraphBreak = false });
        await client.Erase();
        That(asked.SequenceEqual([
            """{"op":"getAI","accountId":"w"}""",
            """{"op":"getStyle","accountId":"w"}""",
            """{"op":"setPredraft","accountId":"w","enabled":true,"paused":false,"dailyLimit":5,"excludedSenders":["kim@client.example"]}""",
            """{"op":"getAI","accountId":"w"}""",
            """{"op":"getStyle","accountId":"w"}""",
            """{"op":"setPredraft","accountId":"w","enabled":true,"paused":true,"dailyLimit":10,"excludedSenders":["news.example"]}""",
            """{"op":"style","accountId":"w","messageIds":["a","b"],"recipient":"kim@client.example","consent":true}""",
            """{"op":"style","accountId":"w","messageIds":["a"],"consent":true}""",
            """{"op":"editStyle","accountId":"w","profile":{"accountId":"w","recipient":"kim@client.example","greeting":"hello","paragraphBreak":false,"examples":["none","hi","hi"]}}""",
            """{"op":"clearStyle","accountId":"w"}"""]), "Requests as the engine reads them");

        // Whatever comes back has to be about this mailbox.
        saved = style with { AccountId = "h" };
        await Fails("wrongAccount", () => client.State());
        await Fails("wrongAccount", () => client.Learn([Example("a")], null, consent: true));
        await Fails("wrongAccount", () => client.Edit(style));
        owner = "h";
        await Fails("wrongAccount", () => client.Pause(true));
        int before = asked.Count;
        await Fails("wrongAccount", () => client.Edit(saved));
        That(asked.Count == before, "A style of another mailbox is not even sent");
    }

    // One mailbox that has a reply ready for the question, with the engine's rules for using it.
    private sealed class Mailbox
    {
        public string Route = "local";
        public string[] Sources = ["m1"];
        public Message[] Thread = [Question];
        // The code that an operation fails with, if any.
        public Func<string, string?> Refusal = _ => null;
        public Draft? Stored;
        public readonly Recorder Engine;
        public readonly Mail Mail;
        public string[] Asked => [.. Engine.Calls.Select(c => c.Op).Where(op => op != "identity")];

        public Mailbox()
        {
            var script = new Script();
            void On(string op, Func<JsonElement, object?> reply) =>
                script.On(op, r => Refusal(op) is string code ? throw new MailException(code) : reply(r));
            On("identity", _ => "sam@work.example");
            On("getAI", _ => Settings(Route));
            On("getStyle", _ => null);
            On("thread", _ => Thread);
            object Suggestion() => new
            {
                proposalId = "p1", text = Words + Signed, message = Words, sourceIds = Sources, revision = 0,
                expiresAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 900, warnings = new[] { new { kind = "commitment", text = Words } }
            };
            On("predraft", _ => Suggestion());
            On("suggest", _ => Suggestion());
            On("suggestionWarnings", r =>
            {
                Fits(r);
                return new[] { new { kind = "amount", text = "$500" } };
            });
            On("checkSuggestion", r => { Fits(r); return null; });
            On("applySuggestion", r =>
            {
                var draft = Fits(r);
                var message = r.TryGetProperty("editedBody", out var edited) ? edited.GetString()! : Words;
                return Stored = draft with { Body = message.TrimEnd() + draft.Body, Revision = draft.Revision + 1 };
            });
            On("cancelSuggestion", _ => null);
            On("save", r =>
            {
                var draft = Field<Draft>(r, "draft");
                if (Stored?.Revision >= draft.Revision && Stored.Body != draft.Body) throw new MailException("conflict");
                return Stored = draft;
            });
            Engine = new(script);
            Mail = new(Engine);
        }

        // Made for a reply to Kim alone in which nothing is written yet.
        private static Draft Fits(JsonElement r)
        {
            That(Field<string>(r, "accountId") == "w" && Field<string>(r, "proposalId") == "p1", "One proposal of this mailbox");
            var draft = Field<Draft>(r, "draft");
            bool empty = draft.Body.Length == 0 || draft.Body.StartsWith("\n\n-- \n", StringComparison.Ordinal);
            return empty && draft is { To: Kim, Cc: "", Bcc: "" } ? draft : throw new MailException("conflict");
        }

        public Task<Form> Open(Func<Draft, Draft>? change = null) => Form.Open(Mail, change == null ? Reply : change(Reply));
        public Task<PreparedReply?> Ask(Form form, CancellationToken ct = default) => Mail.Writing(Work).Offer(form.Session, ct);
    }

    private static async Task Routes()
    {
        foreach (var route in new[] { "disabled", "chatGptPlan", "codex", "claudeCode", "another" })
        {
            var box = new Mailbox { Route = route };
            That(await box.Mail.Writing(Work).State() is { Local: false, Rules.Enabled: false, Styles: [] }, route + " counts as off");
            That(await box.Ask(await box.Open()) == null && box.Asked is ["getAI", "getAI"], route + " is asked for nothing");
        }
    }

    private static Task Examples()
    {
        WritingExample? From(Message message) => WritingExample.From(message, Work);
        That(From(Letter("a", " Hi Kim,\r\n\r\nSee you Friday.\r\n\r\nBest,\r\nSam\r\nWork Studio")) is
            { AccountId: "w", Id: "a", At: 100, To: Kim, Person: Kim, Subject: "Quote", Text: "Hi Kim,\nSee you Friday." }, "Without the signature");
        foreach (var end in new[]
        {
            "-- ", "___", "> Earlier", "| Earlier", "<div>", "From: Kim", "Sent from my phone", "Get Outlook for iOS", "-----Original Message-----",
            "Begin forwarded message:", "On Monday, Kim wrote:", "On Monday Kim <kim@client.example> wrote", "Kim Lee wrote:"
        })
            That(From(Letter("a", $"Hi Kim,\n{end}\nNot my words"))?.Text == "Hi Kim,", "Stops at " + end);
        That(From(Letter("a", "On Friday I can come.\nSent from the office")) is { Text: "On Friday I can come." },
            "Goes on past words that only begin like a quote");

        foreach (var letter in new[]
        {
            Letter("a", "Hi") with { From = "STUDIO@WORK.EXAMPLE" }, Letter("a", "Hi") with { Folder = "SentItems" },
            Letter("a", "Hi") with { Folder = "archive", Labels = ["SENT"] }
        })
            That(From(letter) != null, "Sent from an own address");
        foreach (var letter in new[]
        {
            Letter("a", "Hi") with { AccountId = "h" }, Letter("a", "Hi") with { From = Kim },
            Letter("a", "Hi") with { From = "sam@work.example, " + Kim }, Letter("a", "Hi") with { Folder = "drafts" },
            Letter("a", "> Only quoted"), Letter("a", "Best,\nSam"), Letter("a", " \n")
        })
            That(From(letter) == null, "Nothing the engine would refuse or learn nothing from");

        That(From(Letter("a", "Hi", to: "Kim Lee <Kim@Client.example>")) is { Person: Kim, To: "Kim Lee <Kim@Client.example>" },
            "One person, whatever the spelling");
        foreach (var letter in new[]
        {
            Letter("a", "Hi") with { To = [Kim, Lee] }, Letter("a", "Hi") with { Cc = [Lee] }, Letter("a", "Hi") with { To = [] },
            Letter("a", "Hi", to: Kim + ", " + Lee)
        })
            That(From(letter) is { Person: null }, "Not to one person alone");
        That(WritingExample.Together([Example("a"), Example("b")]) == Kim && WritingExample.Together([Example("a"), Example("b", Lee)]) == null &&
            WritingExample.Together([]) == null, "The person that all of them went to");

        foreach (var (text, address) in new (string, string?)[]
        {
            (Kim, Kim), (" Kim <kim@client.example> ", Kim), ("<kim@client.example>", Kim), (Kim + "; " + Lee, null), ("kim", null),
            ("@client.example", null), ("kim@", null), ("kim@client@example", null), ("Kim <kim@client.example", null), ("kim@client .example", null),
            ("lee@x <kim@client.example>", null)
        })
            That(WritingExample.Address(text) == address, "Address in " + text);
        return Task.CompletedTask;
    }

    private static async Task Pages()
    {
        var asked = new ConcurrentQueue<string>();
        var owner = "w";
        Row Conversation(string id) => new(owner, id, "Kim", "Quote", "", 1, false, false, 1, false, "", "", "sent");
        Row[] Rows(int offset) => offset switch { 0 => [Conversation("received")], 1 => [Conversation("older"), Conversation("newer")], _ => [] };
        Message[] Messages(string thread) => thread switch
        {
            "older" => [Letter("a", "Hi Kim,\nOne", at: 5)], "newer" => [Question, Letter("b", "Hi Kim,\nTwo", at: 9)], _ => [Question]
        };
        await using var mail = new Mail(new Script().On("list", r =>
        {
            asked.Enqueue(r.GetRawText());
            return new MailPage(Rows(Field<int>(r, "offset")), true, false, false, 1);
        }).On("thread", r => Messages(Field<string>(r, "threadId"))));
        var client = mail.Writing(Work);
        var page = await client.Sent(0, default);
        That(page is ([{ Id: "b", Text: "Hi Kim,\nTwo" }, { Id: "a" }], 3, true), "Own messages with the newest first, past a page that has none");
        That(asked.SequenceEqual(["""{"op":"list","accountId":"w","view":"sent","limit":20,"offset":0}""",
            """{"op":"list","accountId":"w","view":"sent","limit":20,"offset":1}"""]), "Sent mail of this mailbox only");
        That(await client.Sent(page.Next, default) is ([], 3, false), "An empty page is the end, whatever it says about more");
        using var closed = new CancellationTokenSource();
        closed.Cancel();
        await Canceled(client.Sent(0, closed.Token));
        owner = "h";
        await Fails("wrongAccount", () => client.Sent(0, default));
    }

    private static async Task Consent()
    {
        var engine = new Recorder(new Script());
        await using var mail = new Mail(engine);
        var client = mail.Writing(Work);
        await Fails("denied", () => client.Learn([Example("a")], null, consent: false));
        await Fails("invalid", () => client.Learn([], null, consent: true));
        WritingExample[] many = [.. Enumerable.Range(0, WritingExample.Most + 1).Select(i => Example("e" + i))];
        await Fails("invalid", () => client.Learn(many, null, consent: true));
        await Fails("wrongAccount", () => client.Learn([Example("a"), Example("b") with { AccountId = "h" }], null, consent: true));
        await Fails("wrongAccount", () => client.Learn([Example("a"), Example("b", Lee)], Kim, consent: true));
        That(engine.Calls.Length == 0, "Nothing is learned without a choice of own messages and consent");
        var off = new Script();
        foreach (var op in new[] { "style", "editStyle", "setPredraft" }) off.On(op, _ => throw new MailException("denied"));
        await using var refused = new Mail(off.On("clearStyle", _ => null));
        client = refused.Writing(Work);
        await Fails("suggestionsOff", () => client.Learn([Example("a")], null, consent: true));
        await Fails("suggestionsOff", () => client.Edit(new("w", null, Greeting.Hi, true, [])));
        await Fails("suggestionsOff", () => client.Configure(new(true, false, 5, [])));
        // What was learned can be erased in any case.
        await client.Erase();
    }

    private static async Task Rules()
    {
        That(PreparedRules.Entries(" Kim@client.example\r\nnews.example; @ads.example, kim@CLIENT.example\r\r") is
            ["Kim@client.example", "news.example", "@ads.example"], "One entry each, without blanks and repetitions");
        string? Unreadable(params string[] entries) => new PreparedRules(true, false, 5, entries).Unreadable;
        That(Unreadable(Kim, "Kim <kim@client.example>", "news.example", "@ads.example", "a-1.example") == null, "Addresses and domains");
        foreach (var entry in new[] { "example", "https://news.example/", "-a.example", "a..example", "@", "kim@", "two words.example" })
            That(Unreadable("news.example", entry) == entry, "Names the entry " + entry);

        const long day = 20_000;
        await using var mail = new Mail(new Script().On("getAI", _ => Settings(used: 3, day: day)).On("getStyle", _ => null)
            .On("setPredraft", _ => throw new MailException("invalid")));
        var clock = new Clock(day * 86_400 + 5);
        var client = new Mail.MailboxWriting(mail, Work) { Clock = clock };
        That(await client.State() is { Used: 3 } now && now.Resets.ToUnixTimeSeconds() == (day + 1) * 86_400, "Used today, until midnight in UTC");
        clock.Now = (day + 1) * 86_400;
        That((await client.State()).Used == 0, "The count starts over with the day");
        await Fails("invalid", () => client.Configure(new(true, false, 5, ["not an entry"])));
    }

    private static async Task Waits()
    {
        var box = new Mailbox();
        var form = await box.Open(d => d with { Attachments = [new("plan.txt", "text/plain", "cGxhbg==")] });
        var opened = form.Session.Current;
        var ready = (await box.Ask(form))!;
        That(ready.Message == Words && ready.Proposal.Result.Text == Words + Signed && ready.Proposal.Original == opened &&
            Review.Sources(ready.Proposal.Result, ready.Proposal.Thread) is [{ Id: "m1" }], "The whole text and its source for the review");
        That(box.Asked is ["getAI", "predraft", "thread", "checkSuggestion"], "Prepared, and then checked against this draft");
        That(box.Engine.Calls.Single(c => c.Op == "predraft").Request.GetRawText() == """{"op":"predraft","accountId":"w","threadId":"t"}""" &&
            Field<Draft>(box.Engine.Calls[^1].Request, "draft") is { Revision: 0, Attachments: [] }, "Without the files");
        That(box.Stored == null && form.Session is { Saved: 0, Dirty: false } && form.Body.Text == Signed.Replace('\n', '\r'),
            "Nothing is written or stored for it");

        // Another subject keeps it. It is asked for again before the review, because the draft has a new revision.
        await form.Type(form.Subject, "Friday");
        That(!await form.Session.Apply(ready.Proposal, null, default) && !box.Asked.Contains("applySuggestion"), "Not for a draft that moved on");
        ready = (await box.Ask(form))!;
        box.Engine.Clear();
        That(await form.Session.IsCurrent(ready.Proposal, default) && await form.Session.Apply(ready.Proposal, null, default), "Used after the review");
        await Dispatcher.Settle();
        await form.Autosave;
        var used = Field<Draft>(box.Engine.Calls.Single(c => c.Op == "applySuggestion").Request, "draft");
        That(used is { Subject: "Friday", Attachments.Length: 1 } && box.Stored is { Subject: "Friday", Attachments.Length: 1 } &&
            box.Stored.Body == Words + Signed && form.Body.Text == (Words + Signed).Replace('\n', '\r'), "The reviewed text in the complete draft");
        That(box.Asked.All(op => op is "thread" or "applySuggestion" or "save"), "Nothing is sent");

        var other = new Mailbox();
        form = await other.Open();
        ready = (await other.Ask(form))!;
        await form.Session.Reject(ready.Proposal);
        That(other.Engine.Calls[^1].Request.GetRawText() == """{"op":"cancelSuggestion","accountId":"w","proposalId":"p1"}""" &&
            other.Stored == null && form.Session.Current == Reply, "Dismissing it leaves the draft alone");
    }

    private static async Task ReviewEdits()
    {
        const string edit = "I can pay $500.\n\n-- \nBest,";
        foreach (bool prepared in new[] { false, true })
        {
            var box = new Mailbox();
            var form = await box.Open(d => d with
            {
                Attachments = [new("plan.txt", "text/plain", "cGxhbg==")], SendAt = 500, RemindAt = 900
            });
            var session = form.Session;
            var original = session.Current;
            var proposal = prepared ? (await box.Ask(form))!.Proposal : await session.Suggest("", default);
            if (!prepared)
            {
                var asked = box.Engine.Calls.Single(c => c.Op == "suggest").Request;
                That(Field<bool>(asked, "hasAttachments") && Field<Draft>(asked, "draft").Attachments.Length == 0 &&
                    !asked.GetRawText().Contains("plan.txt") && !asked.GetRawText().Contains("cGxhbg=="),
                    "A suggestion reviews references to attachments without receiving their names or data");
            }
            That(proposal is { Message: Words, Retained: Signed, Result.Warnings: [{ Kind: "commitment", Text: Words }] },
                "The suggestion names its message, retained signature and warning separately");
            box.Engine.Clear();
            That(await session.SuggestionWarnings(proposal, edit, default) is [{ Kind: "amount", Text: "$500" }],
                "Preview checks an edit without accepting it");
            var preview = box.Engine.Calls.Single().Request;
            That(box.Asked is ["suggestionWarnings"] && Field<string>(preview, "editedBody") == edit &&
                Field<bool>(preview, "hasAttachments") && Field<Draft>(preview, "draft").Attachments.Length == 0 &&
                !preview.GetRawText().Contains("cGxhbg==") && box.Stored == null && session.Current == original,
                "A preview passes only file presence and leaves the draft untouched");
            var attempts = await Task.WhenAll(session.Apply(proposal, edit, default), session.Apply(proposal, edit, default));
            await Dispatcher.Settle();
            await form.Autosave;
            var applied = box.Engine.Calls.Single(c => c.Op == "applySuggestion").Request;
            That(attempts is [true, false] && Field<string>(applied, "editedBody") == edit && box.Stored != null &&
                box.Stored.Matches(original with { Revision = 1, Body = edit + Signed }) &&
                session.Current.Matches(box.Stored) && !box.Asked.Contains("save"),
                "One apply keeps every field and the full signature even after a partial signature in the edit");
        }
    }

    private static async Task ReviewChanged()
    {
        var box = new Mailbox();
        var form = await box.Open();
        var proposal = (await box.Ask(form))!.Proposal;
        box.Engine.Clear();
        Task<ModelWarning[]> Check(string message) => form.Session.SuggestionWarnings(proposal, message, default);
        var limit = new string('a', 16_383) + "🎈";
        That(!Proposal.TooLong(limit), "Count characters, not UTF-16 code units");
        await Fails("invalid", () => Check(limit + "!"));
        That(box.Asked.Length == 0, "A long edit does not start a preview");
        box.Refusal = op => op == "suggestionWarnings" ? "conflict" : null;
        await Fails("conflict", () => Check("New mail"));
        box.Refusal = _ => null;
        using var cancel = new CancellationTokenSource();
        box.Engine.Before = op => { if (op == "suggestionWarnings") cancel.Cancel(); };
        await Canceled(form.Session.SuggestionWarnings(proposal, "Earlier edit", cancel.Token));
        That(box.Stored == null && form.Session.Current == Reply, "Failed and canceled previews leave the draft untouched");

        var window = SynchronizationContext.Current!;
        using var typed = new ManualResetEventSlim();
        box.Engine.Before = op =>
        {
            if (op != "suggestionWarnings") return;
            window.Post(_ => { form.Body.Text = "Newer text"; typed.Set(); }, null);
            typed.Wait(TimeSpan.FromSeconds(5));
        };
        await Fails("changed", () => Check("Late edit"));
        await Dispatcher.Settle();
        await form.Autosave;
        That(box.Stored?.Body == "Newer text" && !box.Asked.Contains("applySuggestion"), "A late preview cannot replace newer text");
    }

    private static async Task Unfit()
    {
        foreach (var (scenario, change) in new (string, Func<Draft, Draft>)[]
        {
            ("Own words", d => d with { Body = "My own words" + Signed }), ("A new message", d => d with { ThreadId = null }),
            ("A copy", d => d with { Cc = Lee }), ("A hidden copy", d => d with { Bcc = Lee }),
            ("Two recipients", d => d with { To = Kim + ", " + Lee }), ("No recipient", d => d with { To = "" })
        })
        {
            var box = new Mailbox();
            That(await box.Ask(await box.Open(change)) == null && box.Asked.Length == 0, scenario + " asks for nothing, so nothing is counted");
        }

        // The review shows what would be stored in this very draft, also if its signature is not the current one.
        foreach (var body in new[] { "", "\n\n-- \nAn older signature" })
        {
            var box = new Mailbox();
            That((await box.Ask(await box.Open(d => d with { Body = body })))?.Proposal.Result.Text == Words + body, "The draft’s own signature");
        }

        async Task Nothing(string scenario, Mailbox box, Func<Draft, Draft>? change = null)
        {
            var form = await box.Open(change);
            var before = form.Session.Current;
            That(await box.Ask(form) == null && form.Session.Current == before && box.Stored == null, scenario);
        }
        foreach (var code in new[] { "denied", "unavailable", "rateLimited", "conflict" })
        {
            await Nothing("Nothing is ready: " + code, new() { Refusal = op => op == "predraft" ? code : null });
            await Nothing("It no longer fits: " + code, new() { Refusal = op => op == "checkSuggestion" ? code : null });
        }
        await Nothing("Made for another person", new(), d => d with { To = Lee });
        await Nothing("A source that is not in the conversation", new() { Sources = ["m1", "elsewhere"] });

        var broken = new Mailbox { Refusal = op => op == "predraft" ? "storage" : null };
        var reply = await broken.Open();
        await Fails("storage", () => broken.Ask(reply));
        var mixed = new Mailbox { Thread = [Question with { AccountId = "h" }] };
        reply = await mixed.Open();
        await Fails("wrongAccount", () => mixed.Ask(reply));
        mixed.Engine.Clear();
        await Fails("wrongAccount", () => mixed.Mail.Writing(Work with { Id = "h" }).Offer(reply.Session, default));
        That(mixed.Asked.Length == 0, "A draft of another mailbox asks for nothing");
    }

    private static async Task Overtaken()
    {
        var window = SynchronizationContext.Current!;
        foreach (var moment in new[] { "getAI", "predraft", "thread", "checkSuggestion" })
        {
            var box = new Mailbox();
            var form = await box.Open();
            using var typed = new ManualResetEventSlim();
            box.Engine.Before = op =>
            {
                if (op != moment) return;
                box.Engine.Before = null;
                window.Post(_ => { form.Body.Text = "I typed this"; typed.Set(); }, null);
                typed.Wait(TimeSpan.FromSeconds(5));
            };
            That(await box.Ask(form) == null, "Typing during " + moment + " wins");
            await Dispatcher.Settle();
            await form.Autosave;
            That(form.Body.Text == "I typed this" && box.Stored?.Body == "I typed this" && form.Copies == 0, "The typed text is what gets stored");
        }

        var closing = new Mailbox();
        var left = await closing.Open();
        using var source = new CancellationTokenSource();
        closing.Engine.Before = op => { if (op == "predraft") source.Cancel(); };
        await Canceled(closing.Ask(left, source.Token));
        That(closing.Asked is ["getAI", "predraft"] && left.Session.Current == Reply, "An editor that closes ends it");

        var answered = new Mailbox();
        var open = await answered.Open();
        var ready = (await answered.Ask(open))!;
        answered.Thread = [Question, Question with { Id = "m2", Body = "Or rather Monday?" }];
        That(!await open.Session.IsCurrent(ready.Proposal, default) && !await open.Session.Apply(ready.Proposal, null, default) &&
            !answered.Asked.Contains("applySuggestion") && answered.Stored == null, "New mail ends a reply that was ready");
    }

    // With the real library and its sample mail.
    public static async Task Native()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var client = mail.Writing(store.Work);
        That(await client.State() is { Local: false, Rules: { Enabled: false, DailyLimit: 0 }, Used: 0, Styles: [] }, "Everything starts off");
        var examples = (await client.Sent(0, default)).Items;
        const string maya = "maya@paper.example";
        var chosen = examples.Where(e => e.Person == maya).ToArray();
        That(chosen.Length == 2 && chosen.Length < examples.Length && examples.All(e => e.AccountId == "work"), "Sent mail of this mailbox");
        That(chosen.All(e => e.Text.StartsWith("Hi Maya,\n", StringComparison.Ordinal) && !e.Text.Contains("Northwind Studio")), "Without the signature");
        await Fails("suggestionsOff", () => client.Learn(chosen, null, consent: true));
        await mail.SetLocalAI("work", true);
        var learned = await client.Learn(chosen, maya, consent: true);
        That(learned is { Recipient: maya, Greeting: Greeting.Hi, ParagraphBreak: true, Learned: "2 Hi" }, "A style for one person");
        That(await client.Learn(examples, null, consent: true) is { Recipient: null, Greeting: Greeting.Hi } all && all.Examples.Length == examples.Length,
            "A style for everyone");

        var form = await Form.Open(mail, await mail.Compose("work", ComposeMode.Reply, "quote"));
        async Task<bool> Begins(string text) => (await form.Session.Suggest("", default)).Result.Text.StartsWith(text, StringComparison.Ordinal);
        That(await Begins("Hi,\n\nThanks for the USD 650 quote."), "Suggestions use it");
        var edited = await client.Edit(learned with { Greeting = Greeting.Hello, ParagraphBreak = false });
        That(edited is { Recipient: maya, Greeting: Greeting.Hello, ParagraphBreak: false, Learned: "2 Hi" } && await Begins("Hello, Thanks for the USD 650 quote."),
            "A corrected style");
        That(store.Engine.Calls.All(c => !c.Request.GetRawText().Contains("Thanks for making time")),
            "Messages to learn from are named, never copied into a request");

        await store.Restart();
        client = store.Mail.Writing(store.Work);
        That((await client.State()).Styles is [{ Recipient: null, Greeting: Greeting.Hi }, { Recipient: maya, Greeting: Greeting.Hello }],
            "Kept across a restart");
        var personal = store.Mail.Writing(store.Accounts.Single(a => a.Id == "personal"));
        That(await personal.State() is { Local: false, Styles: [] }, "Not for the other mailbox");
        await Fails("wrongAccount", () => personal.Learn(chosen, null, consent: true));
        await client.Erase();
        That(await client.State() is { Local: true, Styles: [] }, "Erased for this mailbox");
        await client.Learn(chosen, null, consent: true);
        foreach (bool on in new[] { false, true }) await store.Mail.SetLocalAI("work", on);
        That((await client.State()).Styles.Length == 0, "Turning suggestions off erases it as well");
    }

    public static async Task NativeReplies()
    {
        // The native engine charges by UTC day and uses the system clock. Only a
        // midnight crossing invalidates the running totals. Start with fresh mail
        // in that case, without retrying a failed offer or dismissal assertion.
        if (!await RepliesInOneDay())
            That(await RepliesInOneDay(), "The UTC day changed twice during the daily limit test");
    }

    private static async Task<bool> RepliesInOneDay()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var client = mail.Writing(store.Work);
        async Task<Form> Open(string thread) => await Form.Open(mail, await mail.Compose("work", ComposeMode.Reply, thread));
        Task<PreparedReply?> Ask(Form editor) => client.Offer(editor.Session, default);

        var form = await Open("layouts");
        That(await Ask(form) == null, "Off to begin with");
        await Fails("suggestionsOff", () => client.Configure(new(true, false, 2, [])));
        await mail.SetLocalAI("work", true);
        That(await Ask(form) == null, "Local suggestions alone prepare nothing");
        await client.Configure(new(true, false, 2, []));
        var day = DateTimeOffset.UtcNow.Date;
        var ready = (await Ask(form))!;
        That(ready.Message.Length > 0 && ready.Proposal.Result.Text == ready.Message + form.Session.Current.Body &&
            Review.Sources(ready.Proposal.Result, ready.Proposal.Thread).Length > 0, "Ready with its source and this mailbox’s signature");
        That((await Ask(form))!.Proposal.Result.ProposalId == ready.Proposal.Result.ProposalId, "Asked for twice, same proposal");
        var state = await client.State();
        if (DateTimeOffset.UtcNow.Date != day) return false;
        That(state.Used == 1, $"Asked for twice, expected one charge, got {state.Used}");
        That((await mail.Drafts()).Rows.Length == 0 && store.Engine.Count("save") == 0 && form.Session is { Saved: 0, Dirty: false },
            "Nothing is stored before the review");
        That(await form.Session.Apply(ready.Proposal, null, default), "Used after the review");
        await Dispatcher.Settle();
        await form.Autosave;
        var row = (await mail.Drafts()).Rows.Single();
        That((await mail.OpenDraft("work", row.Id)).Body == ready.Proposal.Result.Text && (await mail.Outbox()).Length == 0,
            "Stored as a draft and not sent");
        That(await Ask(await Open("layouts")) == null, "Not offered again once it was used");

        var marks = await Open("marks");
        var dismissed = (await Ask(marks))!.Proposal;
        await marks.Session.Reject(dismissed);
        var offered = await Ask(marks);
        That(offered == null, offered?.Proposal.Result.ProposalId == dismissed.Result.ProposalId
            ? "The dismissed proposal was offered again" : "A new proposal replaced the dismissed reply");
        state = await client.State();
        if (DateTimeOffset.UtcNow.Date != day) return false;
        That(state.Used == 2, $"After dismissal, expected two charges, got {state.Used}");

        form = await Open("launch");
        var atLimit = await Ask(form);
        if (DateTimeOffset.UtcNow.Date != day) return false;
        That(atLimit == null, "The daily limit");
        await client.Configure(new(true, false, 3, []));
        That(await Ask(marks) == null, "The daily limit must not hide a replacement for the dismissed reply");
        That(await Ask(form) != null, "A higher limit");
        await client.Pause(true);
        That(await Ask(form) == null, "A pause also holds back what was ready");
        await client.Pause(false);
        That(await Ask(form) != null, "The prepared reply returns after a pause");
        state = await client.State();
        That(state.Rules is { Enabled: true, DailyLimit: 3 }, "Resuming keeps the higher limit");
        if (DateTimeOffset.UtcNow.Date != day) return false;
        That(state.Used == 3, $"After resuming, expected three charges, got {state.Used}");
        await Fails("invalid", () => client.Configure(new(true, false, 3, ["not an entry"])));
        await client.Configure(new(true, false, 3, ["northwind.example"]));
        That(await Ask(form) == null, "An excluded domain");
        await client.Configure(new(true, false, 3, []));
        ready = (await Ask(form))!;
        await form.Type(form.Body, "My own answer");
        That(!await form.Session.Apply(ready.Proposal, null, default) && form.Body.Text == "My own answer" && await Ask(form) == null, "Own words win");

        await mail.SetLocalAI("work", false);
        That(await client.State() is { Local: false, Rules.Enabled: false }, "Turning suggestions off ends it");
        return true;
    }
}
