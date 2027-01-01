using System.Collections.Concurrent;
using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class OpenActivityTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("open activity requests and recipient labels", Requests),
        ("open activity names only known clients", Clients),
        ("open activity rejects foreign and malformed results", Boundaries),
        ("open activity cache before explicit refresh", CacheThenRefresh),
        ("open activity scope and lifetime races", ScopeChanges),
        ("open activity stale status after settings change", StatusRace),
        ("open activity setting changes and refresh failure", SettingsAndFailure),
        ("open activity cached conversation targets", Conversations),
        ("sidebar conversation outside loaded pages", OutsidePage)
    ];

    private static readonly Account Work = new("w", "graph", "sam@work.example", "Sam", [], "", false);
    private static readonly Account Home = new("h", "gmail", "sam@home.example", "Sam", [], "", false);
    private static readonly OpenActivityRow Loaded = new("w", "event", "kim@client.example", 1, "Quote", 2_000, 3_000, false, "thread");
    private static OpenActivityPage Page(string? account, params OpenActivityRow[] rows) => new(account, true, false, rows);

    private static async Task Requests()
    {
        var asked = new ConcurrentQueue<string>();
        int dispatcher = Environment.CurrentManagedThreadId;
        await using var mail = new Mail(new Script().On("openActivity", request =>
        {
            That(Environment.CurrentManagedThreadId != dispatcher, "The engine and decoding run off the dispatcher");
            asked.Enqueue(request.GetRawText());
            string? account = request.GetProperty("accountId").GetString();
            return request.GetProperty("statusOnly").GetBoolean() ? Page(account) : Page(account, Loaded);
        }));
        That((await mail.OpenActivity()).Rows is [{ LastLoadAt: 3_000, FirstLoadAt: 2_000 }], "Unix seconds remain distinct");
        await mail.OpenActivity("w", statusOnly: true);
        await mail.OpenActivity("w", refresh: true);
        That(asked.SequenceEqual([
            """{"op":"openActivity","accountId":null,"refresh":false,"statusOnly":false}""",
            """{"op":"openActivity","accountId":"w","refresh":false,"statusOnly":true}""",
            """{"op":"openActivity","accountId":"w","refresh":true,"statusOnly":false}"""
        ]), "All is explicit null; status and refresh are separate operations");
        That(Loaded.To == "To kim@client.example", "One recipient names the address");
        That((Loaded with { RecipientCount = 3 }).To == "3 recipients" &&
            (Loaded with { RecipientCount = 3, Recipient = null }).To == "3 recipients", "Groups never expose an address");
        That((Loaded with { RecipientCount = 0, Recipient = null }).To == "Sent message" &&
            (Loaded with { RecipientCount = 0 }).To == "Sent message", "An unknown recipient count exposes no identity");
        foreach (var raw in new[] { "", " ", " kim@client.example\r\n ", "kim@client.example, lee@client.example", "Kim <kim@client.example>",
            "kim@client.example\0", "kim@client\u202e.example", "kim" })
            That((Loaded with { Recipient = raw }).To == "1 recipient", "Only one plain address is named: " + raw);
        That((Loaded with { Recipient = null }).To == "1 recipient", "An unknown lone address is not invented");
        That(Loaded.ToString() == nameof(OpenActivityRow) && Page(null, Loaded).ToString() == nameof(OpenActivityPage),
            "Record diagnostics omit mail and addresses");
        try { await mail.OpenActivity(refresh: true, statusOnly: true); throw new InvalidOperationException("Expected invalid request"); }
        catch (ArgumentException) { }
        That(asked.Count == 3, "A status check cannot initiate a network refresh");
    }

    private static async Task Clients()
    {
        string? source = null;
        await using var mail = new Mail(new Script().On("openActivity", _ => Page("w", Loaded with { LastLoadSource = source })));
        async Task<OpenActivityRow> Row(string? reported)
        {
            source = reported;
            return (await mail.OpenActivity("w")).Rows.Single();
        }
        foreach (var (reported, label) in new[]
        {
            ("phone", "Possibly a phone"), ("tablet", "Possibly a tablet"), ("computer", "Possibly a computer"), ("proxy", "Possibly an image proxy"),
            ("scanner", "Possibly a scanner"), ("agent", "Possibly an AI agent")
        })
        {
            var row = await Row(reported);
            That(row.LatestClient == label && row.LatestLoad(at => "at " + at) == "Latest image load at 3000 · " + label, reported);
        }
        foreach (var reported in new[] { null, "unknown", "", "Phone", " phone", "opened by Kim" })
        {
            var row = await Row(reported);
            That(row.LatestClient == null && row.LatestLoad(at => "at " + at) == "Latest image load at 3000",
                "A missing or unrecognized client adds no text: " + reported);
        }
        That(!Wire.Encode(Loaded).Contains("lastLoadSource"), "The legacy row has no such field");
    }

    private static async Task Boundaries()
    {
        object answer = Page("h", Loaded with { AccountId = "h" });
        await using var mail = new Mail(new Script().On("openActivity", _ => answer));
        await Fails("wrongAccount", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded with { AccountId = "h" });
        await Fails("wrongAccount", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded with { FirstLoadAt = 0 });
        var legacy = await mail.OpenActivity("w");
        That(legacy.Rows.Single().FirstLoadAt == 0, "The original image service permits an epoch timestamp");
        foreach (var bad in new[]
        {
            Loaded with { RecipientCount = -1 }, Loaded with { FirstLoadAt = -1 },
            Loaded with { FirstLoadAt = 4_000 }
        })
        {
            answer = Page("w", bad);
            await Fails("internal", () => mail.OpenActivity("w"));
        }
        // Wire.Encode omits null properties. A missing subject fails decoding,
        // while an explicit null reaches the row validator.
        var nullSubject = Page("w", Loaded with { Subject = null! });
        answer = nullSubject;
        try
        {
            await mail.OpenActivity("w");
            throw new InvalidOperationException("Expected missing subject");
        }
        catch (JsonException) { }
        answer = JsonSerializer.SerializeToElement(nullSubject, JsonSerializerOptions.Web);
        await Fails("internal", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded with { Subject = "" });
        That((await mail.OpenActivity("w")).Rows is [{ Subject: "" }], "An empty subject is valid");
        answer = Page("w", Loaded, Loaded);
        await Fails("internal", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded with { LastLoadAt = 2_000 }, Loaded with { EventId = "newer" });
        await Fails("internal", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded) with { Enabled = false };
        await Fails("internal", () => mail.OpenActivity("w"));
        answer = Page("w", Loaded);
        await Fails("internal", () => mail.OpenActivity("w", statusOnly: true));
        answer = Page("w", Loaded with { RecipientCount = 0, Recipient = null, Sample = true });
        That((await mail.OpenActivity("w")).Rows is [{ RecipientCount: 0, To: "Sent message", Sample: true }],
            "A sample row with an unknown recipient count is valid");
        answer = Page(null, Loaded, Loaded with { AccountId = "h" });
        That((await mail.OpenActivity()).Rows.Length == 2, "Event IDs are namespaced by mailbox in All");
        try
        {
            Wire.Decode<OpenActivityPage>("""{"ok":true,"data":{"accountId":null,"enabled":true,"rows":[]}}""");
            throw new InvalidOperationException("Expected missing partial flag");
        }
        catch (JsonException) { }
    }

    private static async Task CacheThenRefresh()
    {
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var asked = new ConcurrentQueue<(bool Refresh, bool Status)>();
        await using var mail = new Mail(new Script().On("openActivity", request =>
        {
            bool refresh = request.GetProperty("refresh").GetBoolean(), status = request.GetProperty("statusOnly").GetBoolean();
            asked.Enqueue((refresh, status));
            if (status) return Page(null);
            if (!refresh) return Page(null, Loaded);
            entered.SetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Release explicit refresh");
            return Page(null, Loaded with { LastLoadAt = 4_000 }) with { Partial = true };
        }));
        var session = new OpenActivitySession();
        Account[] accounts = [Work, Home];
        That(session.Select(mail, accounts, null) && !session.Enabled, "The tab starts hidden until status is known");
        await session.Status();
        That(session.Enabled && session.Rows.Length == 0 && !session.Select(mail, accounts, null), "The same layout causes no new status query");
        var entering = session.Enter();
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
            That(session.Busy && session.Rows.SequenceEqual([Loaded]) && !session.Partial,
                "The local cache is already visible while the refresh waits");
            That(asked.SequenceEqual([(false, true), (false, false), (true, false)]), "Only entering the tab asks for a refresh");
        }
        finally { release.Set(); }
        await entering;
        That(!session.Busy && session.Partial && session.Rows is [{ LastLoadAt: 4_000 }], "The completed refresh carries its coverage");
        session.Leave();
        await Dispatcher.Settle();
        That(asked.Count == 3, "Leaving and idle dispatcher work never poll a service");
        await session.Cached();
        That(asked.Last() == (false, false) && asked.Count == 4, "Layout changes can show the local list without contacting a service");
    }

    private static async Task ScopeChanges()
    {
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        bool hold = false;
        var script = new Script().On("openActivity", request =>
        {
            string? account = request.GetProperty("accountId").GetString();
            bool status = request.GetProperty("statusOnly").GetBoolean();
            if (hold)
            {
                hold = false;
                entered.SetResult();
                That(release.Wait(TimeSpan.FromSeconds(10)), "Release old scope");
            }
            return status ? Page(account) : Page(account, Loaded with { AccountId = account ?? "w" });
        });
        await using var mail = new Mail(script);
        var session = new OpenActivitySession();
        Account[] accounts = [Work, Home];
        session.Select(mail, accounts, "w");
        await session.Status();
        await session.Enter();
        That(session.Owns(Loaded), "The presented mailbox owns its row");
        hold = true;
        var old = session.Refresh();
        Task entering = Task.CompletedTask;
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
            session.Select(mail, accounts, "h");
            That(!session.Enabled && session.Rows.Length == 0 && !session.Owns(Loaded), "Switching hides old rows before any await");
            await session.Status();
            entering = session.Enter();
            await Dispatcher.Settle();
            // The local page does not share the service lane held by the old refresh.
            await session.Cached();
            That(session.Rows is [{ AccountId: "h" }], "The new mailbox's local cache can finish first");
        }
        finally { release.Set(); }
        await old;
        await entering;
        That(session.Rows is [{ AccountId: "h" }] && !session.Failed, "The old response cannot repopulate the new mailbox");

        using var lifetime = new CancellationTokenSource();
        session.Select(mail, accounts, "w", lifetime.Token);
        await session.Status();
        await session.Enter();
        lifetime.Cancel();
        session.Reset();
        That(!session.Enabled && session.Rows.Length == 0 && !session.Owns(Loaded), "Disconnect clears activity and conversation actions");

        // An All response can only contain current mailboxes, with the correct sample boundary.
        script.On("openActivity", request => request.GetProperty("statusOnly").GetBoolean()
            ? Page(null) : Page(null, Loaded with { AccountId = "removed" }));
        session.Select(mail, accounts, null);
        await session.Status();
        await session.Enter();
        That(session.Failed && session.Rows.Length == 0, "All rejects rows from removed mailboxes");
        script.On("openActivity", request => request.GetProperty("statusOnly").GetBoolean()
            ? Page(null) : Page(null, Loaded with { Sample = true }));
        await session.Enter();
        That(session.Failed && session.Rows.Length == 0, "Synthetic activity cannot masquerade as a connected mailbox");
    }

    private static async Task SettingsAndFailure()
    {
        bool enabled = true, fail = false;
        int refreshes = 0;
        var script = new Script().On("openActivity", request =>
        {
            bool status = request.GetProperty("statusOnly").GetBoolean();
            if (request.GetProperty("refresh").GetBoolean())
            {
                Interlocked.Increment(ref refreshes);
                if (fail) throw new MailException("offline");
            }
            return !enabled ? new OpenActivityPage("w", false, false, []) : status ? Page("w") : Page("w", Loaded);
        });
        await using var mail = new Mail(script);
        var session = new OpenActivitySession();
        Account[] accounts = [Work];
        session.Select(mail, accounts, "w");
        await session.Status();
        fail = true;
        await session.Enter();
        That(session.Enabled && session.Failed && !session.Busy && session.Rows.SequenceEqual([Loaded]),
            "A failed refresh retains this mailbox's cache with an explicit failure state");
        fail = false;
        await session.Refresh();
        That(!session.Failed && refreshes == 2, "Refresh retries once, without rereading the local list");
        enabled = false;
        session.Reset();
        session.Select(mail, accounts, "w");
        await session.Status();
        await session.Enter();
        await session.Refresh();
        That(!session.Enabled && session.Rows.Length == 0 && refreshes == 2, "Disabled settings hide the tab and suppress refreshes");
        script.On("openActivity", _ => throw new MailException("storage"));
        await session.Status();
        That(!session.Enabled && session.Rows.Length == 0, "Unavailable status does not expose stale activity");
    }

    private static async Task StatusRace()
    {
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        bool first = true;
        await using var mail = new Mail(new Script().On("openActivity", _ =>
        {
            if (!first) return new OpenActivityPage("w", false, false, []);
            first = false;
            entered.SetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Release the earlier enabled status");
            return Page("w");
        }));
        var session = new OpenActivitySession();
        Account[] accounts = [Work];
        session.Select(mail, accounts, "w");
        var previous = session.Status();
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
            session.Reset();
            session.Select(mail, accounts, "w");
            await session.Status();
            That(!session.Enabled, "The changed setting has already hidden the tab");
        }
        finally { release.Set(); }
        await previous;
        That(!session.Enabled && session.Rows.Length == 0, "A late enabled status cannot undo the newer disabled setting");
    }

    private static async Task Conversations()
    {
        That(Loaded.Conversation == new ThreadKey("w", "thread") &&
            (Loaded with { AccountId = "h" }).Conversation == new ThreadKey("h", "thread"), "Conversation IDs remain mailbox-scoped");
        That((Loaded with { ThreadId = null }).Conversation == null, "Rows without a cached target only show details");
        var older = Wire.Decode<OpenActivityPage>("""
            {"ok":true,"data":{"accountId":null,"enabled":true,"partial":false,"rows":[{"accountId":"w","eventId":"e",
              "recipient":null,"recipientCount":0,"subject":"Quote","firstLoadAt":2000,"lastLoadAt":3000,"sample":false}]}}
            """);
        That(older.Rows[0].Conversation == null, "An omitted optional thread ID decodes without creating a target");
        var message = new Message("w", "m", "thread", "m@example.org", "", [], "sam@work.example", "Sam",
            ["kim@client.example"], [], "", "Quote", "Hello", 1_000, false, true, "sent", [], [], "r");
        Message[] messages = [message, message with { Id = "draft", Folder = "drafts", At = 2_000 }];
        var asked = new ConcurrentQueue<string>();
        await using var mail = new Mail(new Script().On("thread", request =>
        {
            asked.Enqueue(request.GetRawText());
            return messages;
        }));
        That(await mail.OpenActivityConversation(Loaded with { ThreadId = null }) == null && asked.Count == 0,
            "A details-only row does not read a conversation");
        That(await mail.OpenActivityConversation(Loaded) is { AccountId: "w", ThreadId: "thread", At: 1_000, Folder: "sent", HasDraft: true, Starred: true },
            "Navigation metadata uses cached mail while preserving the presence of its draft");
        That(asked.Single() == """{"op":"thread","accountId":"w","threadId":"thread"}""", "The existing cached thread request is used");
        messages = [];
        That(await mail.OpenActivityConversation(Loaded) == null, "A conversation evicted after listing has no jump target");
        messages = [message with { AccountId = "h" }];
        await Fails("wrongAccount", () => mail.OpenActivityConversation(Loaded));
        messages = [message with { ThreadId = "other" }];
        await Fails("wrongAccount", () => mail.OpenActivityConversation(Loaded));
    }

    private static async Task OutsidePage()
    {
        var key = Loaded.Conversation!;
        var incoming = new Message("w", "in", "thread", "", "", [], "kim@client.example", "Kim",
            [Work.Email], [], "", "Quote", "Hello", 100, false, false, "inbox", [], [], "1");
        var sent = incoming with { Id = "out", Folder = "sent", From = Work.Email, At = 101 };
        Message[] messages = [incoming, sent];
        var script = new Script().On("thread", _ => messages);
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        Row Other(int n) => new("w", $"other-{n}", "Kim", "Quote", "", 201 - n, false, false, 1, false, "", "", "archive");
        MailPage Page(int offset) => new(Enumerable.Range(offset, 50).Select(Other).ToArray(), true, false, false, 10);
        var first = Page(0);
        var second = Page(50);
        var row = await mail.SidebarRow(key, View.All, first);
        That(row is { Unread: false, Starred: false, Folder: "sent", InInbox: true, Count: 2 } && row.Key == key,
            "A read thread keeps Done when a sent reply follows an inbox message");
        That(engine.Calls.Single().Request.GetRawText() == """{"op":"thread","accountId":"w","threadId":"thread"}""",
            "Only the requested mailbox and thread are read beyond the loaded page");
        messages = [incoming with { Unread = true, Starred = true }, sent];
        That(await mail.SidebarRow(key, View.All, second) is { Unread: true, Starred: true, InInbox: true },
            "Paging or refreshing after Back preserves a manual unread choice and current star");
        messages = [incoming with { Folder = "archive" }, sent];
        That(await mail.SidebarRow(key, View.All, first) is { Unread: false, Starred: false, InInbox: false },
            "Archiving updates inbox membership without dropping the conversation from All mail");
        engine.Clear();
        That(await mail.SidebarRow(key, View.All, second with { Rows = [.. second.Rows, row!] }) == null &&
            await mail.SidebarRow(key, View.All, first with { More = false }) == null &&
            await mail.SidebarRow(key, View.Inbox, first) == null && engine.Calls.Length == 0,
            "The real row wins without a duplicate, and complete pages and unrelated folders stay authoritative");
        var tied = Page(51);
        That(await mail.SidebarRow(key, View.All, tied) is { } last &&
            SelectionWindow.SidebarIndex(tied.Rows.Select(item => item.At), last.At) == 50,
            "A tied timestamp may cross the page boundary without reordering listed conversations");
        messages = [incoming, sent with { At = 190 }];
        var delivered = await mail.SidebarRow(key, View.All, first);
        That(delivered?.Key == key && SelectionWindow.SidebarIndex(first.Rows.Select(item => item.At), delivered.At) == 12,
            "A new reply between page and thread reads keeps the same conversation in date order");
        messages = [incoming, sent with { At = 202 }];
        var tail = second with { More = false };
        That(await mail.SidebarRow(key, View.All, tail, hasPreviousPage: true) is { At: 202 } &&
            await mail.SidebarRow(key, View.All, tail with { Rows = [] }, hasPreviousPage: true) is { At: 202 },
            "Older keeps the selected conversation if it moved ahead of the last page");
        That(await mail.SidebarRow(key, View.All, first) is { } newest &&
            SelectionWindow.SidebarIndex(first.Rows.Select(item => item.At), newest.At) == 0,
            "A thread that became newest stays selectable until the page catches up");
        messages = [incoming with { Folder = "trash" }];
        That(await mail.SidebarRow(key, View.All, first) is { Folder: "trash", InInbox: false } &&
            await mail.SidebarRow(key, View.Trash, first) is { InInbox: false }, "All mail includes messages in Trash");
        messages = [incoming with { Folder = "trash" }, incoming with { Id = "delivery", At = 202 }];
        That(await mail.SidebarRow(key, View.Trash, first) is { Folder: "inbox", InInbox: true },
            "A reply does not remove the earlier trashed message from Trash");
        messages = [incoming];
        That(await mail.SidebarRow(key, View.Trash, first) == null, "Restoring to the inbox leaves Trash");
        messages = [];
        That(await mail.SidebarRow(key, View.All, first) == null, "An empty thread is not retained");
        messages = [incoming with { AccountId = "h" }];
        await Fails("wrongAccount", () => mail.SidebarRow(key, View.All, first));
        script.On("thread", _ => throw new MailException("unavailable"));
        That(await mail.SidebarRow(key, View.All, first) == null, "A deleted thread is not restored from a stale row");
    }
}
