using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Client rules checked without the native library. Provider results are scripted because sample mail never reaches a provider.
internal static class ContractTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("wire format", WireFormat), ("stale responses", StaleResponses), ("error messages", ErrorMessages),
        ("draft conflicts in status", ConflictShapes), ("search filters", Filters), ("attachment total", AttachmentTotal),
        ("sync progress without focus", SyncProgress), ("sync back-off", SyncBackOff), ("provider rate limit", RateLimit),
        ("sync overlap and cancellation", SyncOverlap), ("sign-in canceled after connect", ConnectRace),
        ("compose sender and thread", ComposeRules), ("proposal applied once", ProposalApplied),
        ("stale proposal", ProposalStale), ("edits during a proposal", ProposalRace), ("suggestion sources and access", SuggestionAccess)
    ];

    private static readonly Account Work = new("w", "graph", "sam@work.example", "Sam", ["studio@work.example"], "", false);
    private static readonly Account Home = new("h", "gmail", "sam@home.example", "Sam", [], "", false);
    private static readonly Account Sample = new("s", "gmail", "sam@sample.example", "Sam", [], "", true);
    private const long Start = 2_000_000_000;

    private static Draft NewDraft(string? thread = "t", long revision = 0) =>
        new("d1", "w", thread, "kim@client.example", "", "", "Quote", "Hello", [], null, null, revision);
    private static Message NewMessage(string id, string body = "Can you confirm?") =>
        new("w", id, "t", id, "", [], "kim@client.example", "Kim", ["sam@work.example"], [], "", "Quote", body, Start, false, false,
            "inbox", [], [], "r1");
    private static T Field<T>(JsonElement request, string name) => Wire.Read<T>(request.GetProperty(name));

    private static Task WireFormat()
    {
        var archive = Wire.Encode(new { op = "mutate", keys = new[] { new ThreadKey("work", "quote") }, action = Mutation.Archive });
        That(archive == """{"op":"mutate","keys":[{"accountId":"work","threadId":"quote"}],"action":{"kind":"archive"}}""", "Archive");
        That(Wire.Encode(new { mode = ComposeMode.ReplyAll, view = View.NeedsReply }) ==
            """{"mode":"replyAll","view":"needsReply"}""", "Enum names");
        That(Wire.Decode<Receipt>("""{"ok":true,"data":{"receipt":"opaque","changed":1}}""").ReceiptId == "opaque", "Receipt");
        var page = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[{"accountId":"w/a","threadId":"a","sender":"A","subject":"Quote","preview":"",
              "at":4102444800,"unread":true,"starred":false,"count":1,"hasAttachments":false,"category":"","reason":"","folder":"inbox"}],
              "more":false,"offline":true,"incomplete":true,"version":4}}
            """);
        That(page.Offline && page.Incomplete && page.Rows[0].At == 4102444800 && page.Rows[0].Key != new ThreadKey("w", "a/a"),
            "Partial offline page and opaque keys");
        var old = Wire.Decode<Suggestion>("""{"ok":true,"data":{"text":"Yes","sourceIds":["m"],"revision":2}}""");
        var bound = Wire.Decode<Suggestion>("""{"ok":true,"data":{"text":"Yes","sourceIds":[],"revision":2,"proposalId":"p"}}""");
        That(old.ProposalId == null && bound.ProposalId == "p", "Proposal ID is optional");
        return Task.CompletedTask;
    }

    private static Task StaleResponses()
    {
        var slot = new QuerySlot();
        var old = slot.Start();
        var next = slot.Start();
        That(old.IsCancellationRequested && !slot.Active(old), "Drop the older response");
        slot.Finish(old);
        That(slot.Active(next), "Cleaning up the older search keeps the current one");
        slot.Finish(next);
        return Task.CompletedTask;
    }

    private static async Task ErrorMessages()
    {
        string[] codes = ["invalid", "unavailable", "conflict", "uncertain", "wrongAccount", "offline", "unauthorized", "unsent",
            "storage", "internal", "denied", "rateLimited", "chooseSender", "tooLarge", "changed"];
        foreach (var code in codes)
        {
            var engine = new Script().On("tick", _ => throw new MailException(code));
            await using var mail = new Mail(engine);
            await Fails(code, mail.Tick);
        }
        That(codes.Select(c => new MailException(c).Message).Distinct().Count() == codes.Length, "Each code has its own message");
        That(new MailException("newCode").Message == new MailException("internal").Message, "Unknown codes stay readable");
        That(Connection.GraphScopes.SequenceEqual(["User.Read", "Mail.ReadWrite", "Mail.Send"]), "Graph profile and mail permissions");
    }

    private static Task ConflictShapes()
    {
        var draft = Wire.Encode(NewDraft(revision: 3));
        var other = Wire.Encode(NewDraft(revision: 4) with { Body = "Other" });
        MailStatus Read(string conflicts) => Wire.Decode<MailStatus>($$$"""
            {"ok":true,"data":{"conflicts":{{{conflicts}}},"failed":1,"incomplete":false,"localAI":true,"offline":false,"pending":2,"retryAfter":null}}
            """);
        That(Read("[]").ConflictingDrafts.Length == 0, "No conflicts");
        That(Read($"[{draft}]").ConflictingDrafts is [{ Revision: 3 }], "Plain drafts");
        That(Read("[{\"at\":1,\"draft\":" + draft + ",\"stored\":" + other + "}]").ConflictingDrafts is [{ Body: "Hello" }, { Body: "Other" }],
            "Both versions in a wrapper");
        That(Read("""["d1",{"draftId":"d1"}]""").ConflictingDrafts.Length == 0, "IDs alone hold no text");
        var status = Read("[]");
        That(status is { Failed: 1, Pending: 2, LocalAI: true, RetryAfter: null }, "Counts");
        return Task.CompletedTask;
    }

    private static Task Filters()
    {
        var full = new SearchFilters("Kim Lee", "sam@work.example", "Corrected quote", "price 650",
            new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 24), true, true, true);
        var query = full.ToQuery();
        That(query == """
            from:"Kim Lee" to:"sam@work.example" subject:"Corrected quote" after:2026-12-01 before:2026-12-24 has:attachment is:unread is:starred price 650
            """, "Visible query");
        That(SearchFilters.Parse(query) == full, "Round trip");
        var culture = Thread.CurrentThread.CurrentCulture;
        try
        {
            // Thai uses the Buddhist calendar. The query must stay Gregorian.
            Thread.CurrentThread.CurrentCulture = System.Globalization.CultureInfo.GetCultureInfo("th-TH");
            That(full.ToQuery() == query && SearchFilters.Parse(query) == full, "Dates ignore the display calendar");
        }
        finally { Thread.CurrentThread.CurrentCulture = culture; }
        That(SearchFilters.Parse("""filename:plan "exact words" after:soon from:a from:b""") ==
            new SearchFilters(From: "a", Words: """filename:plan "exact words" after:soon from:b"""), "Unknown terms are kept");
        That(new SearchFilters(From: " \" ").ToQuery() == "" && new SearchFilters(From: "a\"b").ToQuery() == "from:\"a b\"",
            "Quotes cannot escape a filter");
        return Task.CompletedTask;
    }

    private static Task AttachmentTotal()
    {
        Attachment File(int bytes) => new("a.bin", "application/octet-stream", Convert.ToBase64String(new byte[bytes]));
        That(new[] { 0, 1, 2, 3, 4 }.All(n => Attachments.Size(File(n)) == n), "Decoded size");
        var full = NewDraft() with { Attachments = [File(9_000_000), File(8_999_999)] };
        Attachments.Check(full, 1);
        var session = new DraftSession(new Mail(new Script()), full, "sam@work.example");
        try { session.Attach(File(2)); throw new InvalidOperationException("Accepted more than 18 MB"); }
        catch (MailException e) when (e.Code == "tooLarge") { }
        That(ReferenceEquals(session.Current, full), "The refused file leaves the draft alone");
        session.Attach(File(1));
        That(Attachments.Size(session.Current) == 18_000_000 && session.Dirty, "Exactly 18 MB");
        return Task.CompletedTask;
    }

    // Provider work as the engine reports it: queued mail leaves only during sync.
    private sealed class Provider
    {
        public readonly Clock Clock = new(Start);
        public readonly List<string> Synced = [];
        public readonly List<Outgoing> Outbox = [];
        public Func<string, SyncPage> Sync = _ => new(false, 0);
        public long? RetryAfter;
        public readonly Mail Mail;
        public readonly SyncPump Pump;

        public Provider(Func<Account, CancellationToken, Task<string>>? token = null)
        {
            Mail = new(new Script()
                .On("sync", r =>
                {
                    var id = Field<string>(r, "accountId");
                    That(Field<string>(r, "token") == "token " + id, "Each account syncs with its own token");
                    Synced.Add(id);
                    var page = Sync(id);
                    Outbox.RemoveAll(o => o.AccountId == id && o.Due <= Clock.Now);
                    return page;
                })
                .On("outbox", r => Outbox.Where(o => o.AccountId == Field<string>(r, "accountId")).ToArray())
                .On("status", _ => new { conflicts = Array.Empty<object>(), failed = 0, incomplete = false, localAI = false,
                    offline = false, pending = 0, retryAfter = RetryAfter }));
            Pump = new(Mail, token ?? ((account, _) => Task.FromResult("token " + account.Id)), Clock);
        }

        public async Task<string> Tick(long seconds, Account[]? accounts = null)
        {
            Clock.Now += seconds;
            Synced.Clear();
            await Pump.Run(accounts ?? [Work, Home, Sample], () => Task.CompletedTask, default);
            return string.Join(' ', Synced);
        }
    }

    // The window stays in front the whole time and no mailbox is selected. Only the timer calls.
    private static async Task SyncProgress()
    {
        var provider = new Provider();
        That(await provider.Tick(0) == "w h", "Connected accounts sync, sample mail never does");
        That(await provider.Tick(5) == "", "Quiet until the next interval");
        provider.Outbox.Add(new("h", "d1", "Quote", Start + 15, "queued"));
        That(await provider.Tick(5) == "", "Not due yet");
        That(await provider.Tick(5) == "h" && provider.Outbox.Count == 0, "Due mail leaves on the next tick");
        That(await provider.Tick(30) == "", "Still inside the interval");
        That(await provider.Tick(20) == "w", "The other mailbox keeps its own schedule");
        That(await provider.Tick(20) == "h", "Each mailbox refreshes every minute");
        provider.Sync = _ => new(true, 1);
        That(await provider.Tick(60) == "w w w h h h", "Three pages per mailbox, then the other mailbox");
        That(await provider.Tick(5) == "w w w h h h", "A long first sync continues soon");
        provider.Sync = _ => new(false, 0);
        await provider.Tick(5);
        provider.Pump.Request();
        That(await provider.Tick(1) == "w h", "Refresh does not wait for the interval");
        That(await provider.Tick(60, [Home]) == "h", "A removed account is not used");
    }

    private static async Task SyncBackOff()
    {
        var provider = new Provider();
        provider.Sync = id => id == "w" ? throw new MailException("offline") : new(false, 0);
        That(await provider.Tick(0) == "w h", "One failing mailbox does not stop the other");
        That(provider.Pump.Problem("w") == "offline" && provider.Pump.Problem("h") == null, "Problem belongs to its mailbox");
        That(await provider.Tick(29, [Work]) == "" && await provider.Tick(1, [Work]) == "w", "First retry after 30 seconds");
        That(await provider.Tick(59, [Work]) == "" && await provider.Tick(1, [Work]) == "w", "Then a minute");
        for (int i = 0; i < 6; i++) await provider.Tick(900, [Work]);
        That(await provider.Tick(899, [Work]) == "" && await provider.Tick(1, [Work]) == "w", "Never more than a quarter of an hour");
        provider.Outbox.Add(new("w", "d1", "Quote", Start, "queued"));
        That(await provider.Tick(30, [Work]) == "" && await provider.Tick(30, [Work]) == "w", "Due mail retries each minute");
        provider.Sync = _ => new(false, 0);
        provider.Pump.Request();
        That(await provider.Tick(1, [Work]) == "w" && provider.Pump.Problem("w") == null, "A returning network clears the problem");

        var refused = new Provider((account, _) => account == Work
            ? throw new MailException("unauthorized") : Task.FromResult("token " + account.Id));
        That(await refused.Tick(0) == "h" && refused.Pump.Problem("w") == "unauthorized", "Expired sign-in stays with its account");
    }

    private static async Task RateLimit()
    {
        var provider = new Provider { Sync = _ => throw new MailException("rateLimited"), RetryAfter = Start + 120 };
        await provider.Tick(0, [Work]);
        That(provider.Pump.Problem("w") == "rateLimited" &&
            provider.Pump.PausedUntil("w")?.ToUnixTimeSeconds() == Start + 120, "Pause until the provider's time");
        provider.Outbox.Add(new("w", "d1", "Quote", Start, "queued"));
        provider.Pump.Request();
        That(await provider.Tick(119, [Work]) == "", "Neither Refresh nor due mail breaks the pause");
        provider.RetryAfter = null;
        provider.Sync = _ => new(false, 0);
        That(await provider.Tick(1, [Work]) == "w" && provider.Pump.PausedUntil("w") == null, "Resume on time");

        var unnamed = new Provider { Sync = _ => throw new MailException("rateLimited") };
        await unnamed.Tick(0, [Work]);
        That(await unnamed.Tick(299, [Work]) == "" && await unnamed.Tick(1, [Work]) == "w", "Five minutes when no time was given");
        var delay = new Provider { Sync = _ => throw new MailException("rateLimited"), RetryAfter = 30 };
        await delay.Tick(0, [Work]);
        That(delay.Pump.PausedUntil("w")?.ToUnixTimeSeconds() == Start + 30, "A small value is a delay");
    }

    private static async Task SyncOverlap()
    {
        using var entered = new SemaphoreSlim(0);
        using var release = new ManualResetEventSlim();
        int calls = 0;
        var provider = new Provider();
        provider.Sync = _ =>
        {
            Interlocked.Increment(ref calls);
            entered.Release();
            release.Wait();
            return new(false, 0);
        };
        using var stop = new CancellationTokenSource();
        var first = provider.Pump.Run([Work], () => Task.CompletedTask, stop.Token);
        await entered.WaitAsync();
        await provider.Pump.Run([Work], () => Task.CompletedTask, default);
        That(calls == 1 && provider.Pump.Running, "A slow sync is not started twice");
        stop.Cancel();
        release.Set();
        await Canceled(first);
        That(!provider.Pump.Running && await provider.Tick(1, [Work]) == "w", "A canceled run can start again");
    }

    private static async Task ConnectRace()
    {
        var stored = new List<Account>();
        var removed = new List<string>();
        using var stop = new CancellationTokenSource();
        Action duringConnect = () => { };
        var script = new Script()
            .On("accounts", _ => stored.ToArray())
            .On("connect", _ =>
            {
                duringConnect();
                if (!stored.Contains(Work)) stored.Add(Work);
                return Work;
            })
            .On("remove", r =>
            {
                removed.Add(Field<string>(r, "accountId"));
                stored.RemoveAll(a => a.Id == removed[^1]);
                return null;
            });
        await using var mail = new Mail(script);
        var saved = new List<string>();
        Task<Account> Commit(string? expected, CancellationToken ct, Action<string>? save = null) =>
            Connection.Commit(mail, Spoke.Provider.Graph, "token", expected, save ?? saved.Add, ct);

        That((await Commit(null, default)).Id == "w" && saved is ["w"], "Connect stores its credential");
        stored.Clear();
        saved.Clear();
        duringConnect = stop.Cancel;
        await Canceled(Commit(null, stop.Token));
        That(removed is ["w"] && stored.Count == 0 && saved.Count == 0, "Cancel during connect leaves no account behind");

        stored.Add(Work);
        removed.Clear();
        using var again = new CancellationTokenSource();
        duringConnect = again.Cancel;
        await Canceled(Commit("w", again.Token));
        That(removed.Count == 0 && stored.Count == 1, "Canceling a reconnect keeps the existing mailbox");
        duringConnect = () => { };
        await Fails("wrongAccount", () => Commit("h", default));
        That(removed.Count == 0, "Another mailbox that was already connected stays");
        stored.Clear();
        try { await Commit(null, default, _ => throw new IOException("Disk full")); throw new InvalidOperationException("Ignored a failed save"); }
        catch (IOException) { }
        That(removed is ["w"] && stored.Count == 0, "No account without a stored credential");

        using var early = new CancellationTokenSource();
        early.Cancel();
        await Canceled(Commit(null, early.Token));
        That(stored.Count == 0, "A canceled sign-in never connects");
    }

    private static async Task ComposeRules()
    {
        var senders = new List<string?>();
        await using var mail = new Mail(new Script().On("compose", r =>
        {
            var sender = r.TryGetProperty("sender", out var value) ? value.GetString() : null;
            senders.Add(sender);
            if (sender == null && Field<ComposeMode>(r, "mode") == ComposeMode.Reply) throw new MailException("chooseSender");
            return NewDraft(Field<ComposeMode>(r, "mode") is ComposeMode.Reply or ComposeMode.ReplyAll ? "t" : null);
        }));
        string[]? offered = null;
        var reply = await Composition.Start(mail, Work, ComposeMode.Reply, "t", null, choices =>
        {
            offered = choices;
            return Task.FromResult<string?>(choices[1]);
        });
        That(offered is ["sam@work.example", "studio@work.example"] && senders is [null, "studio@work.example"] && reply?.ThreadId == "t",
            "Ask which address to use, then reply from it");
        senders.Clear();
        That(await Composition.Start(mail, Work, ComposeMode.Reply, "t", null, _ => Task.FromResult<string?>(null)) == null &&
            senders.Count == 1, "Cancel the choice");
        That(await Composition.Start(mail, Work, ComposeMode.Forward, "t", null, _ => throw new InvalidOperationException()) is
            { ThreadId: null }, "A forward starts a new conversation");
        await using var wrong = new Mail(new Script().On("compose", _ => NewDraft("other")));
        await Fails("wrongAccount", () => Composition.Start(wrong, Work, ComposeMode.Reply, "t", null, _ => Task.FromResult<string?>(null)));
        await using var foreign = new Mail(new Script().On("compose", _ => NewDraft(null)));
        await Fails("wrongAccount", () => Composition.Start(foreign, Home, ComposeMode.New, null, null, _ => Task.FromResult<string?>(null)));
    }

    // Stores drafts by revision and binds one proposal, as applySuggestion is specified.
    private sealed class Assistant
    {
        public Draft Stored = NewDraft(revision: 1);
        public Message[] Thread = [NewMessage("m1")];
        public string? ProposalId = "p1";
        public string[] Sources = ["m1"];
        public long? ExpiresAt;
        public bool Stores = true;
        public long Step = 1;
        public string? Refusal;
        public Action DuringApply = () => { };
        public readonly List<JsonElement> Applied = [];
        public readonly List<string> Canceled = [];
        public readonly Form Form;
        public string Text => Form.Body.Text;

        public Assistant()
        {
            var mail = new Mail(new Script()
                .On("save", r =>
                {
                    var draft = Field<Draft>(r, "draft");
                    bool same = draft.Revision == Stored.Revision && draft.Body == Stored.Body;
                    if (!same && draft.Revision <= Stored.Revision) throw new MailException("conflict");
                    return Stored = draft;
                })
                .On("thread", _ => Thread)
                .On("suggest", r => new Suggestion("Confirmed.", Sources, Field<Draft>(r, "draft").Revision, ProposalId, ExpiresAt))
                .On("applySuggestion", r =>
                {
                    Applied.Add(r.Clone());
                    if (Refusal != null) throw new MailException(Refusal);
                    var draft = Field<Draft>(r, "draft");
                    var body = r.TryGetProperty("editedBody", out var edited) ? edited.GetString()! : "Confirmed.";
                    var next = draft with { Body = body, Revision = draft.Revision + Step };
                    if (Stores) Stored = next;
                    DuringApply();
                    return next;
                })
                .On("cancelSuggestion", r => { Canceled.Add(Field<string>(r, "proposalId")); return null; }));
            Form = new(new DraftSession(mail, Stored, "sam@work.example"));
        }
    }

    private static async Task ProposalApplied()
    {
        // The engine may store the result, or return it for the client to save, with or without a new revision.
        foreach (var (stores, step) in new[] { (true, 1L), (false, 1L), (false, 0L) })
        {
            var assistant = new Assistant { Stores = stores, Step = step };
            var form = assistant.Form;
            var proposal = await form.Session.Suggest("Confirm", default);
            That(await form.Session.IsCurrent(proposal, default) && assistant.Text == "Hello", "Nothing changes before the review");
            That(await form.Session.Apply(proposal, null, default), "Apply after the review");
            await Dispatcher.Settle();
            await form.Autosave;
            That(assistant.Text == "Confirmed." && assistant.Stored.Body == "Confirmed." && assistant.Stored.Revision == 2 &&
                !form.Session.Dirty && form.Copies == 0, "Stored once with one new revision");
            var request = assistant.Applied.Single();
            That(Field<string>(request, "proposalId") == "p1" && Field<string>(request, "accountId") == "w" &&
                Field<Draft>(request, "draft").Revision == 1 && !request.TryGetProperty("editedBody", out _), "Bound to the reviewed draft");
            That(!await form.Session.Apply(proposal, null, default) && assistant.Applied.Count == 1, "A proposal applies once");
        }
        var edited = new Assistant();
        That(await edited.Form.Session.Apply(await edited.Form.Session.Suggest("", default), "Confirmed for Friday.", default) &&
            edited.Text == "Confirmed for Friday." && Field<string>(edited.Applied.Single(), "editedBody") == "Confirmed for Friday.",
            "Edits made in the review");
        var older = new Assistant { ProposalId = null };
        That(await older.Form.Session.Apply(await older.Form.Session.Suggest("", default), "Mine", default) &&
            older.Text == "Mine" && older.Stored.Body == "Mine" && older.Applied.Count == 0, "Engine without proposal IDs");
    }

    private static async Task ProposalStale()
    {
        async Task Refused(string scenario, Assistant assistant, Func<Assistant, Task> change, int asked = 0)
        {
            var proposal = await assistant.Form.Session.Suggest("", default);
            await change(assistant);
            var before = assistant.Text;
            That(!await assistant.Form.Session.Apply(proposal, null, default), scenario);
            await assistant.Form.Autosave;
            That(assistant.Form.Session.Current.Body == before && assistant.Stored.Body == before &&
                assistant.Applied.Count == asked && assistant.Form.Copies == 0, scenario + " leaves the draft alone");
        }
        await Refused("Edited draft", new(), a => a.Form.Type(a.Form.Body, "My own words"));
        await Refused("Unsaved typing", new(), a => { a.Form.Body.Text = "Typed a moment ago"; return Task.CompletedTask; });
        await Refused("New message", new(), a => { a.Thread = [.. a.Thread, NewMessage("m2")]; return Task.CompletedTask; });
        await Refused("Changed message", new(), a => { a.Thread = [NewMessage("m1", "Changed")]; return Task.CompletedTask; });
        await Refused("Expired", new() { ExpiresAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() - 1 }, _ => Task.CompletedTask);
        foreach (var code in new[] { "conflict", "invalid", "denied", "unavailable" })
            await Refused("Engine says " + code, new() { Refusal = code }, _ => Task.CompletedTask, asked: 1);
    }

    private static async Task ProposalRace()
    {
        var assistant = new Assistant();
        var form = assistant.Form;
        var proposal = await form.Session.Suggest("", default);
        using var typed = new ManualResetEventSlim();
        var window = SynchronizationContext.Current!;
        assistant.DuringApply = () =>
        {
            window.Post(_ => { form.Body.Text = "I typed this"; typed.Set(); }, null);
            typed.Wait();
        };
        That(!await form.Session.Apply(proposal, null, default), "Typing during the call wins");
        await Dispatcher.Settle();
        await form.Autosave;
        That(form.Body.Text == "I typed this" && assistant.Stored.Body == "I typed this" && assistant.Stored.Revision == 3 &&
            form.Copies == 0, "The edit is stored over the applied text");
    }

    private static async Task SuggestionAccess()
    {
        var unknown = new Assistant { Sources = ["m1", "elsewhere"] };
        await Fails("conflict", () => unknown.Form.Session.Suggest("", default));
        var repeated = new Assistant { Sources = ["m1", "m1"] };
        var proposal = await repeated.Form.Session.Suggest("", default);
        That(Review.Sources(proposal.Result, proposal.Thread) is [{ Id: "m1" }], "Repeated sources are shown once");
        await repeated.Form.Session.Reject(proposal);
        That(repeated.Canceled is ["p1"] && repeated.Text == "Hello", "Keeping the draft withdraws the proposal");
        var older = new Assistant { ProposalId = null };
        await older.Form.Session.Reject(await older.Form.Session.Suggest("", default));
        That(older.Canceled.Count == 0, "Nothing to withdraw without an ID");
        await using var refused = new Mail(new Script().On("suggest", _ => throw new MailException("denied")).On("thread", _ => Array.Empty<Message>()));
        await Fails("denied", () => new DraftSession(refused, NewDraft(null), "sam@work.example").Suggest("", default));
    }
}
