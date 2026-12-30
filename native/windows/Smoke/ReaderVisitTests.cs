using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ReaderVisitTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("only opened mail is marked read", Opened), ("mail left alone by an opened conversation", LeftAlone),
        ("delayed reader actions stay with their visit and flags", DelayedActions),
        ("a manual unread choice survives opening", Manual), ("read conversation kept beside an unread list", Kept),
        ("kept row stays in its own list", OneList), ("moving on from a kept row", MovingOn),
        ("page fetched before opened mail was marked", Overtaken), ("opened mail request", Request), ("mark as read setting", Setting)
    ];

    private const long List = 7;
    private static readonly ThreadKey Key = new("work", "t"), Other = new("work", "other");

    private static Message Item(string id, bool unread = true, string folder = "inbox", string revision = "r1") =>
        new("work", id, "t", "", "", [], "sam@example.org", "Sam", ["kim@work.example"], [], "", "Plans", "Hello", 10,
            unread, false, folder, [], [], revision);

    private static ReaderVisit Shown(params Message[] messages)
    {
        var visit = new ReaderVisit();
        visit.Start(Key);
        visit.Loaded(Key, messages);
        return visit;
    }

    private static Task DelayedActions()
    {
        var visit = Shown(Item("a"));
        var target = visit.Target(Key, unread: true, starred: false);
        visit.Loaded(Key, [Item("a")]);
        That(target != null && target == visit.Target(Key, true, false), "An unchanged refresh keeps the action");
        That(target != visit.Target(Key, false, false) && target != visit.Target(Key, true, true),
            "A refresh cannot reverse the promised read or star action");
        var home = new ThreadKey("home", Key.ThreadId);
        That(visit.Target(home, true, false) == null && visit.Target(Other, true, false) == null,
            "The selection must match the shown conversation and account");
        visit.Cancel();
        That(target != visit.Target(Key, true, false), "Back can leave the same row selected");
        var beforeSwitch = visit.Target(Key, true, false);
        visit.Start(home);
        That(beforeSwitch != visit.Target(home, true, false), "Identical thread IDs in different accounts are distinct");
        visit.Start(Key);
        That(beforeSwitch != visit.Target(Key, true, false), "Reopening the original conversation starts a new visit");
        return Task.CompletedTask;
    }

    private static Task Opened()
    {
        var visit = Shown(Item("a"));
        That(visit.Take(Key) is [], "A conversation that the list selected by itself stays unread");
        visit.Loaded(Key, [Item("a"), Item("b")]);
        That(visit.Take(Key) is [], "So does one that was refreshed");
        visit.Open(Key);
        That(visit.Take(Other) is [], "Opening one conversation marks no other");
        That(visit.Take(Key).Select(m => m.Id).SequenceEqual(["a", "b"]), "Opening it later marks what is on screen");

        // A click can come before or after the selection turns the reader.
        foreach (bool first in new[] { true, false })
        {
            visit = new();
            visit.Start(Other);
            visit.Loaded(Other, [Item("x") with { ThreadId = "other" }]);
            if (first) visit.Open(Key);
            That(visit.Take(Other) is [], "The previous conversation isn't marked");
            visit.Start(Key);
            if (!first) visit.Open(Key);
            That(visit.Take(Key) is [], "Nothing is marked before it has loaded");
            visit.Loaded(Key, [Item("a")]);
            That(visit.Take(Key) is [{ Id: "a", Revision: "r1" }], "The loaded version is marked");
        }

        visit = new();
        visit.Open(Key);
        visit.Start(Other);
        visit.Start(Key);
        visit.Loaded(Key, [Item("a")]);
        That(visit.Take(Key) is [], "Moving on before it loads forgets the request");
        visit.Open(Key);
        visit.Cancel();
        That(visit.Take(Key) is [], "A read that failed or was left marks nothing");
        return Task.CompletedTask;
    }

    private static Task LeftAlone()
    {
        var visit = Shown(Item("read", unread: false), Item("draft", folder: "drafts"), Item("sent", folder: "sent"), Item("a", revision: ""),
            Item("partial") with { Labels = ["UNREAD", "spoke:body-unavailable"] }, Item("foreign") with { AccountId = "home" }, Item("moved") with { ThreadId = "other" });
        visit.Open(Key);
        That(visit.Take(Key) is [{ Id: "sent", Revision: "r1" }, { Id: "a", Revision: "" }],
            "Read mail, drafts, missing text and other conversations are left out, and each version goes along as it was loaded");

        Message[] refreshed = [Item("a", unread: false), Item("new"), Item("partial", revision: "r2")];
        visit.Loaded(Key, refreshed);
        That(visit.Take(Key) is [], "New mail and a body downloaded during the visit stay unread");
        visit.Open(Key);
        That(visit.Take(Key) is [], "Even after another click on the open conversation");
        visit.Open(Key);
        visit.Start(Key);
        visit.Loaded(Key, refreshed);
        That(visit.Take(Key) is [{ Id: "new" }, { Id: "partial", Revision: "r2" }],
            "The next visit marks the downloaded version");
        return Task.CompletedTask;
    }

    private static Task Manual()
    {
        var visit = Shown(Item("a"));
        visit.Open(Key);
        That(visit.Take(Key).Length == 1, "Opened");
        visit.Settle([Key]);
        visit.Loaded(Key, [Item("a", revision: "r2")]);
        visit.Open(Key);
        That(visit.Take(Key) is [], "Mark as unread holds while the conversation stays open");

        visit = new();
        visit.Open(Key);
        visit.Start(Key);
        visit.Settle([Key]);
        visit.Loaded(Key, [Item("a")]);
        That(visit.Take(Key) is [], "Also when chosen before the conversation has loaded");
        visit = new();
        visit.Open(Key);
        visit.Start(Key);
        visit.Settle([Key]);
        visit.Start(Key);
        visit.Loaded(Key, [Item("a")]);
        That(visit.Take(Key) is [], "Or when a refresh takes over that first read");

        visit = new();
        visit.Open(Key);
        visit.Start(Key);
        visit.Settle([Other]);
        visit.Loaded(Key, [Item("a")]);
        That(visit.Take(Key).Length == 1, "A choice for another conversation doesn't count");
        return Task.CompletedTask;
    }

    private static Task Kept()
    {
        static ReaderVisit Read()
        {
            var opened = Shown(Item("a"));
            opened.Open(Key);
            That(opened.Take(Key).Length == 1 && !opened.Keeps(Key, List) && opened.Close(List) == null,
                "With the setting off, nothing is kept");
            opened.Keep(Key, List);
            return opened;
        }
        var visit = Read();
        visit.Loaded(Key, [Item("a", unread: false)]);
        That(visit.Keeps(Key, List) && !visit.Keeps(Key, List + 1) && !visit.Keeps(Other, List) && !visit.Keeps(null, List),
            "A refresh keeps it, but only in the list it was opened from");
        visit.Release([Other]);
        That(visit.Keeps(Key, List), "Archiving another conversation changes nothing");
        visit.Release([Key]);
        That(!visit.Keeps(Key, List), "Archiving it or a failed write takes its row away");
        visit = Read();
        visit.Settle([Key]);
        That(!visit.Keeps(Key, List), "Marking it by hand does too");
        visit = Read();
        visit.Loaded(Key, []);
        That(!visit.Keeps(Key, List), "And so does its removal");
        visit = Read();
        That(visit.Close(List) == Key && !visit.Keeps(Key, List) && visit.Close(List) == null, "Closing it hands over the row once");
        visit = Read();
        That(visit.Close(List + 1) == null && !visit.Keeps(Key, List), "Another list has no row to take out");

        static string Page(string page, string before, char row)
        {
            var rows = page.ToList();
            Listing.Keep(rows, before.ToList(), before.IndexOf(row), row, c => c);
            return string.Concat(rows);
        }
        That(Page("ac", "abc", 'b') == "abc" && Page("nac", "abc", 'b') == "nabc", "The row goes back between its neighbors, below newer mail");
        That(Page("bc", "abc", 'a') == "abc" && Page("abd", "abc", 'c') == "abcd", "At either end, above older mail that filled the page");
        That(Page("c", "abc", 'b') == "bc" && Page("", "b", 'b') == "b", "Also when its neighbors are gone");
        That(Page("abc", "abc", 'b') == "abc", "A row that is still listed isn't added again");
        return Task.CompletedTask;
    }

    private static async Task OneList()
    {
        await using var mail = new Mail(new Recorder(new Script()));
        Account[] accounts = [];
        var results = new SearchSession();
        results.Select(mail, accounts, "work", "is:unread");
        var visit = Shown(Item("a"));
        visit.Keep(Key, results.Generation);
        That(!results.Select(mail, accounts, "work", "is:unread") && visit.Keeps(Key, results.Generation), "A refresh is still the same list");
        results.Select(mail, accounts, "home", "is:unread");
        That(!visit.Keeps(Key, results.Generation), "Another account never shows the row");
        results.Select(mail, accounts, "work", "is:unread");
        That(!visit.Keeps(Key, results.Generation) && visit.Close(results.Generation) == null, "Nor does the first one after coming back");
    }

    private static Task MovingOn()
    {
        // The last of three unread conversations is open, and marking it read removes it from the page.
        var rows = "ab".ToList();
        Listing.Keep(rows, "abc".ToList(), 2, 'c', row => row);
        int open = rows.IndexOf('c');
        That(rows[MailShortcuts.NextIndex(rows.Count, open, -1, -1)] == 'b', "K goes to the neighbor instead of skipping it");
        That(rows[MailShortcuts.NextIndex(rows.Count, open, -1, 1)] == 'c', "J stays at the end");
        return Task.CompletedTask;
    }

    private static async Task Overtaken()
    {
        // The engine's answer is fixed when each fetch starts, and the test decides when it arrives.
        bool unread = true;
        var mark = Task.CompletedTask;
        var fetches = new List<(bool Unread, TaskCompletionSource<bool> Page)>();
        Task<bool> Fetch()
        {
            fetches.Add((unread, new()));
            return fetches[^1].Page.Task;
        }
        void Arrive(int at) => fetches[at].Page.SetResult(fetches[at].Unread);
        Task<bool> Load(CancellationToken ct = default) => ReaderVisit.Fresh(() => mark, Fetch, ct);

        var page = Load();
        Arrive(0);
        That(await page && fetches.Count == 1, "Without a mark the first page is shown, still unread");

        // The mark is still being stored when the page arrives.
        page = Load();
        var write = new TaskCompletionSource();
        mark = write.Task;
        Arrive(1);
        await Dispatcher.Settle();
        That(!page.IsCompleted && fetches.Count == 2, "The earlier page isn't shown, and the next one waits for the mark");
        unread = false;
        write.SetResult();
        await Dispatcher.Settle();
        Arrive(2);
        That(!await page && fetches.Count == 3, "U then offers unread, because the page has the mark");

        // The mark is stored before the page arrives.
        unread = true;
        page = Load();
        unread = false;
        mark = Task.FromResult(0);
        Arrive(3);
        await Dispatcher.Settle();
        That(!page.IsCompleted && fetches.Count == 5, "A finished mark replaces the earlier page too");
        unread = true;
        Arrive(4);
        That(!await page, "The later page is shown as it was fetched");

        page = Load();
        Arrive(5);
        That(await page && fetches.Count == 6, "New mail or a manual unread choice after the mark stays unread");

        using var left = new CancellationTokenSource();
        mark = new TaskCompletionSource().Task;
        page = Load(left.Token);
        left.Cancel();
        await Canceled(page);
        That(fetches.Count == 6, "A replaced page doesn't wait for the mark");
    }

    private static async Task Request()
    {
        var engine = new Recorder(new Script().On("markViewedRead", _ => new { receipt = "r", changed = 1 }));
        await using var mail = new Mail(engine);
        That(await mail.MarkViewedRead(Key, [new("a", "r1"), new("b", "")]) is { ReceiptId: "r", Changed: 1 }, "The same receipt as other changes");
        That(engine.Calls.Single().Request.GetRawText() ==
            """{"op":"markViewedRead","accountId":"work","threadId":"t","messages":[{"id":"a","revision":"r1"},{"id":"b","revision":""}]}""",
            "One conversation, with the exact versions that were shown");
    }

    private static Task Setting() => StandIn.WithVault((_, vault) =>
    {
        That(vault.LoadAppearance().MarkReadWhenOpened, "On by default");
        That(JsonSerializer.Deserialize<Appearance>("""{"ReadingPane":true,"Compact":true}""") is { MarkReadWhenOpened: true, Compact: true },
            "And for profiles from before the setting");
        vault.SaveAppearance(new Appearance(ReadingPane: true) with { MarkReadWhenOpened = false });
        That(vault.LoadAppearance() is { MarkReadWhenOpened: false, ReadingPane: true }, "Turning it off survives a restart");
        That(!(vault.LoadAppearance() with { Compact = true }).MarkReadWhenOpened, "Changing the view keeps it off");
        return Task.CompletedTask;
    });

    public static async Task Native()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var quote = new ThreadKey("work", "quote");
        async Task<bool> Listed() => (await mail.List("work", View.UnreadInbox, "", 200)).Rows.Any(row => row.Key == quote);
        await mail.Mutate([quote], Mutation.Read(false));
        bool starred = (await mail.Thread(quote)).Any(m => m.Starred);
        var star = await mail.Mutate([quote], Mutation.Star(!starred));

        var visit = new ReaderVisit();
        visit.Open(quote);
        visit.Start(quote);
        visit.Loaded(quote, await mail.Thread(quote));
        var viewed = visit.Take(quote);
        That(viewed.Length > 0 && await Listed(), "The conversation starts unread");
        That((await mail.MarkViewedRead(quote, [.. viewed.Select(m => m with { Revision = m.Revision + "x" })])).Changed == 0 && await Listed(),
            "Versions that were never shown stay unread");
        That((await mail.MarkViewedRead(quote, viewed)).Changed == 1 && !await Listed(), "Opened mail leaves the unread inbox");
        That((await mail.Thread(quote)).All(m => !m.Unread || m.Folder == "drafts"), "Every shown message is read");
        That((await mail.MarkViewedRead(quote, viewed)).Changed == 0, "Nothing is left to change");

        await mail.Undo(star.ReceiptId);
        var after = await mail.Thread(quote);
        That(after.Any(m => m.Starred) == starred && after.All(m => !m.Unread || m.Folder == "drafts"),
            "Undo still takes back the earlier star, and the mail stays read");
    }
}
