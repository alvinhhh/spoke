using System.Collections.Concurrent;
using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.Globalization;
using System.Text.Json;
using Spoke.Desktop;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Client rules checked without the native library. Provider results are scripted because sample mail never reaches a provider.
internal static class ContractTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("wire format", WireFormat), ("stale responses", StaleResponses), ("error messages", ErrorMessages),
        ("store keys are wiped after open", StoreKey), ("SQLCipher page lock allowance", PageLocks),
        ("draft recovery", DraftRecovery), ("search filters", Filters), ("search scope changes", SearchScopes),
        ("saving signatures during mailbox changes", SignatureDuringReload),
        ("inbox arrivals", Arrivals),
        ("inbox arrivals in the same second", ArrivalsInOneSecond),
        ("shorter local search", ShorterLocalSearch), ("local search while typing", SearchTyping), ("attachment total", AttachmentTotal),
        ("date headings", DateHeadings), ("draft rows told apart", DraftLines), ("draft previews on request", DraftPreviews),
        ("show Cc for one listed draft", DraftCc), ("return to a saved draft after reordering", SavedDraftReturn),
        ("opening a draft in its conversation", ThreadDrafts), ("choosing a conversation draft", ThreadDraftChoice),
        ("confirming saved draft recipients", ThreadDraftApproval), ("leaving a pending draft", ThreadDraftCanceled),
        ("mailbox overview and account boundaries", Overview), ("inbox preview by usable width", InboxWidths),
        ("queued replies by mailbox and conversation", QueuedReplies),
        ("outbox recipients are only displayed", OutboxRecipients),
        ("outbox senders are only displayed", OutboxSenders),
        ("queued mail that needs a sign-in makes no promise", OutboxSignIn),
        ("grouped result pages", GroupedPages), ("list updates in place", InPlace), ("row place after Done and Undo", RowPlace),
        ("mailbox labels", Labels),
        ("last completed mailbox sync", LastCompletedSync),
        ("account menu sync details", MailboxNotes), ("account menu sign-in", MailboxSignIn),
        ("sync progress without focus", SyncProgress), ("sync back-off", SyncBackOff), ("provider rate limit", RateLimit),
        ("open mailbox settings after reconnect", SettingsReconnect),
        ("Gmail read budget", SyncReadBudget), ("one delivery schedule per tick", SyncDeliverySchedule),
        ("due mail during a long import", SyncDueDuringImport),
        ("reconnect during sync", SyncReconnect), ("per-account sync cancellation", SyncAccountCancellation),
        ("sync overlap and cancellation", SyncOverlap), ("mailbox pull limits and cancellation", PullLimits),
        ("sign-in canceled after connect", ConnectRace),
        ("Google sign-in ends its session", GoogleSession), ("provider access pages", ProviderAccessPages),
        ("edits during a slow removal", SlowRemoval),
        ("interrupted mailbox removal", InterruptedRemoval), ("removal and sign-in", RemoveAndSignIn),
        ("reconnect during a token refresh", ReconnectDuringRefresh),
        ("compose from the rendered message", RenderedSource), ("compose from a list snapshot", ListedSource),
        ("compose sender and thread", ComposeRules), ("saved reply continued or replaced", SavedReplies),
        ("saved reply after a sender choice", SavedReplySender), ("saved reply that is gone or foreign", SavedReplyRefused),
        ("another reply in the conversation", OtherReplies), ("another reply that is unknown or foreign", OtherReplyRefused),
        ("original of a reply", ReplyOriginal), ("proposal applied once", ProposalApplied),
        ("stale proposal", ProposalStale), ("edits during a proposal", ProposalRace),
        ("edits while saving a second draft", CopyWhileTyping), ("untrusted draft copies", CheckRecovered),
        ("draft writes name what they follow", ExpectedRevisions), ("unseen draft versions stay", UnseenVersions),
        ("saved revision 0 is not a new draft", SavedZero), ("draft opened as it was listed", ListedVersion), ("suggestion sources and access", SuggestionAccess),
        ("snippet requests stay in one mailbox", SnippetRequests), ("snippet text survives problems", SnippetProblems),
        ("snippet deletion and undo", SnippetUndo), ("snippet inserted as one edit", SnippetInserted)
    ];

    private static readonly Account Work = new("w", "graph", "sam@work.example", "Sam", ["studio@work.example"], "", false);
    private static readonly Account Home = new("h", "gmail", "sam@home.example", "Sam", [], "", false);
    private static readonly Account Sample = new("s", "gmail", "sam@sample.example", "Sam", [], "", true);
    // The same mailbox as sample mail, which may use all of its own addresses.
    private static readonly Account Aliased = Work with { Sample = true };
    private const long Start = 2_000_000_000;

    private static Draft NewDraft(string? thread = "t", long revision = 0) =>
        new("d1", "w", thread, "kim@client.example", "", "", "Quote", "Hello", [], null, null, revision);
    private static Message NewMessage(string id, string body = "Can you confirm?") =>
        new("w", id, "t", id, "", [], "kim@client.example", "Kim", ["sam@work.example"], [], "", "Quote", body, Start, false, false,
            "inbox", [], [], "r1");
    private static T Field<T>(JsonElement request, string name) => Wire.Read<T>(request.GetProperty(name));

    private static async Task SignatureDuringReload()
    {
        var signed = Work with { Signature = "Thanks" };
        Account[] accounts = [Work, Home];
        var old = new TaskCompletionSource<Account[]>();
        var reads = 0;
        var loading = Mailboxes.ReadCurrent(() => accounts,
            () => ++reads == 1 ? old.Task : Task.FromResult<Account[]>([signed]));
        accounts = Mailboxes.WithSignature(accounts, Work, signed)!;
        old.SetResult([Work]);
        That(await loading is [{ Signature: "Thanks" }] && reads == 2,
            "A delayed removal snapshot did not replace a newer signature");

        var latest = Work with { Name = "Studio" };
        var onlyWork = Mailboxes.WithSignature([latest], Work, signed);
        That(onlyWork is [{ Name: "Studio", Signature: "Thanks" }],
            "A signature saved after removal updates only the surviving mailbox");
        That(Mailboxes.WithSignature([Home], Work, signed) == null &&
            Mailboxes.WithSignature([Work with { Email = Home.Email }], Work, signed) == null,
            "A delayed save does not recreate or modify a replacement mailbox");

        var stale = new TaskCompletionSource<Account[]>();
        Account[]? visible = [Home];
        var switched = Mailboxes.ReadCurrent(() => visible, () => stale.Task);
        visible = null;
        stale.SetResult([Home]);
        That(await switched == null, "Closing the store discarded its last account read");
    }

    private static Task ProviderAccessPages()
    {
        That(ProviderAccess.For(Home) is [{ Page.AbsoluteUri: "https://myaccount.google.com/linkedapps" }],
            "Google opens connected apps without an account hint");
        That(ProviderAccess.For(Work) is [
            { Label: "Work or school account", Page.AbsoluteUri: "https://myapplications.microsoft.com/" },
            { Label: "Personal Microsoft account", Page.AbsoluteUri: "https://account.live.com/consent/Manage" }],
            "Microsoft offers both account types without an account hint");
        foreach (var account in new[] { Sample, Work with { Sample = true }, Home with { Provider = "imap" },
            Home with { Provider = "pop3" }, Home with { Provider = "https://example.com/" } })
            That(ProviderAccess.For(account).Length == 0, "Sample, app password and unknown accounts have no provider access links");
        return Task.CompletedTask;
    }

    private static Task WireFormat()
    {
        var archive = Wire.Encode(new { op = "mutate", keys = new[] { new ThreadKey("work", "quote") }, action = Mutation.Archive });
        That(archive == """{"op":"mutate","keys":[{"accountId":"work","threadId":"quote"}],"action":{"kind":"archive"}}""", "Archive");
        That(Wire.Encode(new { mode = ComposeMode.ReplyAll, view = View.NeedsReply }) ==
            """{"mode":"replyAll","view":"needsReply"}""", "Enum names");
        var key = new ThreadKey("work", "quote");
        var markers = Wire.Decode<Changes>("""{"ok":true,"data":{"version":3,"keys":[{"accountId":"work","threadId":"quote"}],"reset":false,"draftMarkersOnly":true}}""");
        That(markers.Keys.Contains(key) && !markers.AffectsMessages(key), "The first autosave updates the list without reopening a conversation");
        That((markers with { Reset = true }).AffectsMessages(key) && new Changes(3, [key], false).AffectsMessages(key),
            "A reset or an older engine refreshes the messages");
        That(Wire.Decode<Receipt>("""{"ok":true,"data":{"receipt":"opaque","changed":1}}""").ReceiptId == "opaque", "Receipt");
        var page = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[{"accountId":"w/a","threadId":"a","sender":"A","subject":"Quote","preview":"",
              "at":4102444800,"unread":true,"starred":false,"count":1,"hasAttachments":false,"category":"","reason":"","folder":"inbox"}],
              "more":false,"offline":true,"incomplete":true,"version":4}}
            """);
        That(page.Offline && page.Incomplete && page.Rows[0].At == 4102444800 && page.Rows[0].Key != new ThreadKey("w", "a/a"),
            "Partial offline page and opaque keys");
        That(!page.CanTryRelated && !page.Rows[0].Related, "Ordinary results omit the related flags");
        That(page.Rows[0].InboxArrival == null && Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[{"accountId":"w","threadId":"a","sender":"A","subject":"Quote","preview":"",
              "at":100,"unread":true,"starred":false,"count":1,"hasAttachments":false,"category":"","reason":"","folder":"inbox",
              "inboxArrival":7}],"more":false,"offline":true,"incomplete":false,"version":4}}
            """).Rows[0].InboxArrival == 7, "The arrival marker is optional");
        var emptySearch = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[],"more":false,"offline":true,"incomplete":false,"version":4,"canTryRelated":true}}
            """);
        That(emptySearch.CanTryRelated && emptySearch.ShorterQuery == null, "An older page can still offer related results");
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

    private static Task Arrivals()
    {
        var arrivals = new InboxArrivals();
        Row[] InboxRows(string? account, long? newest) => newest is long at ?
            new long[] { at, 20, 10 }.Distinct().Where(time => time <= at)
                .Select(time => ListedRow() with { AccountId = account ?? Home.Id, At = time, ThreadId = time.ToString() })
                .ToArray() : [];
        void Page(string? account, long? newest, bool pending, string reason, bool atTop = false)
        {
            arrivals.Update(account, InboxRows(account, newest), atTop);
            That(arrivals.Pending == pending, reason);
        }

        Page(null, 10, false, "The first unified inbox page sets the baseline");
        Page(null, 10, false, "F5 on the same page shows no arrival");
        Page(null, 20, true, "New mail while scrolled down is pending");
        Page(null, 20, true, "F5 keeps an unseen arrival");
        Page(null, 30, true, "Another arrival keeps the original baseline");
        Page(null, 20, true, "Removing the newest arrival leaves the first pending");
        Page(null, 10, false, "Removing all arrivals clears the notice");
        Page(null, 30, false, "Undo does not announce restored mail");
        Page(null, 40, true, "Mail newer than the restored page is pending");
        arrivals.Acknowledge();
        That(!arrivals.Pending, "Acknowledging clears the notice immediately");
        Page(null, 50, true, "Later mail can be announced again");
        arrivals.Acknowledge();
        Page(null, 50, false, "Refreshing does not repeat acknowledged mail");
        Page(null, 55, true, "The next arrival is pending until seen");
        Page(null, 55, false, "Returning to the top clears pending mail", atTop: true);
        Page(null, 60, false, "Mail visible at the top needs no notice", atTop: true);
        Page(null, 60, false, "Scrolling down does not announce visible mail");

        Page(Work.Id, 70, false, "Switching from unified to one account starts fresh");
        Page(Work.Id, 80, true, "An individual inbox tracks arrivals");
        Page(Home.Id, 90, false, "Switching accounts clears pending mail");
        Page(Home.Id, 100, true, "The new account has its own baseline");
        Page(Home.Id, null, false, "An empty or non-inbox page clears pending mail");
        Page(Home.Id, 110, false, "Repopulating the inbox starts fresh");
        Page(Home.Id, 120, true, "New mail after repopulating is pending");
        arrivals.Reset();
        That(!arrivals.Pending, "Reset clears pending mail immediately");
        Page(Home.Id, 130, false, "Reset forgets the previous page");

        var origin = arrivals.Capture();
        arrivals.Reset();
        arrivals.Update(Home.Id, InboxRows(Home.Id, 140), atTop: false, returning: origin);
        That(arrivals.Pending, "A later message remains reachable after closing search");
        var pending = arrivals.Capture();
        arrivals.Reset();
        arrivals.Update(Home.Id, InboxRows(Home.Id, 140), atTop: false, returning: pending);
        That(arrivals.Pending, "A second search keeps the pending shortcut");
        arrivals.Reset();
        arrivals.Update(Home.Id, InboxRows(Home.Id, 140), atTop: true, returning: pending);
        That(!arrivals.Pending, "Mail already in view needs no shortcut");
        arrivals.Reset();
        arrivals.Update(Work.Id, InboxRows(Work.Id, 150), atTop: false, returning: pending);
        That(!arrivals.Pending, "A search cannot transfer arrivals to another account");
        arrivals.Reset();
        arrivals.Update(Home.Id, InboxRows(Home.Id, 130), atTop: false, returning: pending);
        That(!arrivals.Pending, "Removing the new thread during search clears the shortcut");
        Page(Home.Id, 140, false, "Undo after returning from search is not another arrival");

        var top = ListedRow() with { AccountId = Work.Id, At = 120 };
        var older = top with { AccountId = Home.Id, At = 75, ThreadId = "older" };
        var home = top with { AccountId = Home.Id, At = 90 };
        var reading = top with { At = 60, ThreadId = "reading" };
        var before = new[] { top, older, reading };
        var after = new[] { top, home, older, reading };
        void Combined(Row[] rows, InboxArrivals.Position? saved = null) =>
            arrivals.Update(null, rows, atTop: false, returning: saved, firstVisible: reading.Key);
        arrivals.Reset();
        Combined(before);
        var both = arrivals.Capture();
        Combined(after);
        That(arrivals.Target(6)?.Key == home.Key, "Another mailbox can deliver mail below the newest Work row");
        arrivals.Reset();
        Combined(after, both);
        That(arrivals.Pending, "Return from search still surfaces the new Home message");
        Combined(before);
        That(!arrivals.Pending, "Removed mail loses its shortcut");
        Combined(after);
        That(!arrivals.Pending, "Undo cannot lower a mailbox's previous high point");
        arrivals.Reset();
        Combined([top, reading]);
        var workOnly = arrivals.Capture();
        Combined([top, home, reading]);
        That(arrivals.Target(6)?.Key == home.Key, "The first delivery to a mailbox may be below the top row");
        var latest = top with { At = 130, ThreadId = "reply" };
        Combined([latest, top, home, reading]);
        That(arrivals.Target(6)?.Key == latest.Key, "The shortcut goes to the newest pending row");
        arrivals.Reached(2);
        That(arrivals.Target(6)?.Key == latest.Key, "Scrolling to one arrival leaves newer mail above");
        Combined([top, home, reading]);
        That(!arrivals.Pending, "Removing the unseen row leaves no pending arrivals");
        Combined([top, home, reading], workOnly);
        That(arrivals.Target(6)?.Key == home.Key, "Search history retains the page boundary");
        arrivals.Reset();
        Combined([top, reading]);
        Combined([top, reading, older with { At = 50 }]);
        That(!arrivals.Pending, "An older page can introduce an account without announcing mail");
        Combined([top, home with { Folder = "sent", InboxMembership = true }, reading]);
        That(!arrivals.Pending, "A sent reply moves the conversation quietly");
        Combined([top, home, reading]);
        That(arrivals.Target(6)?.Key == home.Key, "A sent reply does not suppress incoming mail");
        arrivals.Update(null, [top, home, reading], atTop: false, firstVisible: top.Key);
        That(!arrivals.Pending, "A visible row below a clipped head needs no shortcut");

        arrivals.Reset();
        var middle = Enumerable.Range(0, 28).Select(i => top with { At = 119 - i, ThreadId = $"other-{i}" }).ToArray();
        Combined([top, .. middle, older, reading]);
        Combined([top, .. middle, home, older, reading]);
        Combined([latest, top, .. middle, home, older, reading]);
        That(arrivals.Target(6)?.Key == home.Key, "A jump cannot skip the arrival several screens below the newest");
        That(arrivals.Target(30)?.Key == home.Key && arrivals.Target(31)?.Key == latest.Key,
            "Both arrivals must fit to make one jump");
        arrivals.Reached(30);
        var secondStop = arrivals.Capture();
        arrivals.Reset();
        Combined([latest, top, .. middle, home, older, reading], secondStop);
        That(arrivals.Target(6)?.Key == latest.Key, "A search between jumps keeps the higher arrival");
        arrivals.Reached(0);
        That(!arrivals.Pending, "Revealing both messages clears the shortcut");

        arrivals.Reset();
        Combined([top, .. middle, older, reading]);
        var another = home with { ThreadId = "nearby", At = home.At - 1 };
        Combined([latest, top, .. middle, home, another, older, reading]);
        That(arrivals.Target(2)?.Key == another.Key && arrivals.Target(3)?.Key == home.Key,
            "An intermediate stop leaves a row for the button");
        That(arrivals.Target(32)?.Key == latest.Key, "The final jump can use the entire list");
        return Task.CompletedTask;
    }

    private static Task ArrivalsInOneSecond()
    {
        var arrivals = new InboxArrivals();
        static Row At(string thread, long at, long? marker = null, string account = "w") =>
            ListedRow() with { AccountId = account, ThreadId = thread, At = at, InboxArrival = marker };
        var reading = At("reading", 60);
        var first = At("first", 100, 5);
        var second = At("second", 100, 6);
        void Page(Row[] rows, InboxArrivals.Position? saved = null, bool atTop = false) =>
            arrivals.Update(null, rows, atTop, saved, atTop ? null : reading.Key);
        void Seen(params Row[] rows)
        {
            arrivals.Reset();
            Page(rows, atTop: true);
        }
        bool Waits(params Row[] rows) =>
            arrivals.Capture()!.Waiting.Select(item => item.Key).SequenceEqual(rows.Select(row => row.Key));

        foreach (bool above in new[] { true, false })
        {
            string order = above ? " (sorted above)" : " (sorted below)";
            Row[] both = above ? [second, first, reading] : [first, second, reading];
            Seen(reading);
            Page([first, reading]);
            That(Waits(first), "The first refresh delivers mail" + order);
            Page(both);
            That(Waits(both[..2]), "A second refresh in the same second adds its mail" + order);

            arrivals.Acknowledge();
            Page(both);
            That(!arrivals.Pending, "Acknowledged mail stays quiet" + order);

            Seen(first, reading);
            Page(both);
            That(Waits(second), "Only the second message is new after the first was read" + order);
            Page([first, reading]);
            That(!arrivals.Pending, "Removing the second message clears it" + order);
            Page(both);
            That(!arrivals.Pending, "Undo restores the second message quietly" + order);
            Page([reading]);
            Page(both);
            That(!arrivals.Pending, "Undo of both messages is quiet" + order);
            var third = At("third", 100, 7);
            Page([third, .. both]);
            That(Waits(third), "Undo does not hide a third message in that second" + order);

            Seen(first, reading);
            var beforeSearch = arrivals.Capture();
            arrivals.Reset();
            Page(both, beforeSearch);
            That(Waits(second), "Returning from search surfaces the second message" + order);
            var pending = arrivals.Capture();
            arrivals.Reset();
            Page(both, pending);
            That(Waits(second), "Another search keeps it pending" + order);
            arrivals.Acknowledge();
            var acknowledged = arrivals.Capture();
            arrivals.Reset();
            Page(both, acknowledged);
            That(!arrivals.Pending, "Search keeps the acknowledged high point" + order);

            Seen(first, reading);
            Page(both, atTop: true);
            That(!arrivals.Pending, "Mail shown at the top needs no notice" + order);
            Page(both);
            That(!arrivals.Pending, "Scrolling down afterwards stays quiet" + order);
        }

        Seen(first, reading);
        Page([first with { InboxArrival = 6, Count = 3 }, reading]);
        That(Waits(first), "The same conversation can receive another message in that second");
        arrivals.Acknowledge();
        Page([first with { InboxArrival = 6, Count = 3 }, reading]);
        That(!arrivals.Pending, "An unchanged marker does not announce the conversation again");

        var hit = second with { InboxArrival = null, InboxCandidate = 6 };
        Seen(first, reading);
        Page([first, hit, reading]);
        var stillBelow = arrivals.Capture();
        arrivals.Reached(1);
        Page([first, second, reading]);
        That(!arrivals.Pending, "Scrolling past a search hit acknowledges it before confirmation");
        Page([first, second, reading], stillBelow);
        That(Waits(second), "Scrolling preserves the earlier saved position");
        Seen(first, reading);
        Page([first, hit, reading]);
        arrivals.Acknowledge();
        Page([first, second, reading]);
        That(!arrivals.Pending, "Scrolling to the top acknowledges unconfirmed search hits");

        var other = hit with { ThreadId = "other-hit" };
        Seen(first, reading);
        Page([first, other, hit, reading]);
        arrivals.Reached(2);
        Page([first, other, hit, reading]);
        Page([first, other, second, reading]);
        That(!arrivals.Pending, "Visiting one of two ties dismisses just that one");
        Page([first, other with { InboxArrival = 6, InboxCandidate = null }, second, reading]);
        That(Waits(other), "The unvisited tie from the same batch remains eligible");

        Seen(first, reading);
        Page([first, hit, reading]);
        Page([At("recent", 102, 8), first, hit, reading]);
        Page([first, hit, reading]);
        That(!arrivals.Pending, "Filing the newer mail leaves only the unconfirmed search hit");
        Page([first, second, reading]);
        That(Waits(second), "Filing the newer mail must not dismiss a previous unvisited hit");
        arrivals.Acknowledge();
        Page([first, second, reading]);
        That(!arrivals.Pending, "The previous hit is announced just once");
        Seen(first, hit, reading);
        Page([first, second, reading]);
        That(!arrivals.Pending, "A confirmed search hit already seen at the top stays quiet");
        Seen(first, reading);
        Page([first, hit, reading]);
        That(!arrivals.Pending, "A tie still needs confirmation");
        Page([first, second, reading]);
        That(Waits(second), "A confirmed search hit above the reader breaks the tie");
        Seen(reading);
        Page([hit, reading]);
        That(Waits(hit), "A later timestamp already announced this hit");
        arrivals.Acknowledge();
        Page([second, reading]);
        That(!arrivals.Pending, "Confirmation keeps the original delivery order");

        Seen(first with { InboxThrough = 6 }, reading);
        Page([first, second, reading]);
        That(!arrivals.Pending, "A page of tied mail already present is not a new arrival");
        Page([first with { InboxThrough = 7 }, second with { InboxArrival = 7 }, reading]);
        That(Waits(second), "Only the later delivery needs a notice");

        foreach (long? unproved in new long?[] { null, 0, -1, 4, 5 })
        {
            Seen(first, reading);
            Page([second with { InboxArrival = unproved }, first, reading]);
            That(!arrivals.Pending, $"Marker {unproved?.ToString() ?? "missing"} does not prove an arrival");
        }
        Seen(At("first", 100, -1), reading);
        Page([At("second", 100, 0), At("first", 100), reading]);
        That(!arrivals.Pending, "An invalid marker cannot make unproved mail look new");
        Page([second, At("first", 100), reading]);
        That(Waits(second), "A marker is enough when the earlier mail had none");

        // The markers 8 and 9 belong to older mail, so they say nothing about this second.
        var old = At("old", 90, 9);
        Seen(first, old, reading);
        Page([second, first, old, reading]);
        That(Waits(second), "A later marker on older mail does not raise the newest second");
        Seen(first, reading);
        Page([first, At("old", 90, 8), reading]);
        That(!arrivals.Pending, "An older message stays quiet with a later marker");
        Page([second, first, reading]);
        That(Waits(second), "That older message leaves the high point alone");
        Seen(first, reading);
        Page([At("newer", 101), first, reading]);
        That(Waits(At("newer", 101)), "A later second needs no marker");
        arrivals.Acknowledge();
        Page([At("newer", 101), At("late", 100, 9), first, reading]);
        That(!arrivals.Pending, "A marker cannot announce mail before the newest second");
        Page([At("tie", 101, 2), At("newer", 101), first, reading]);
        That(Waits(At("tie", 101, 2)), "The later second starts with its own marker");

        Seen(first, reading);
        Page([second with { Folder = "sent", InboxMembership = true }, first, reading]);
        That(!arrivals.Pending, "Sent mail stays quiet");
        Page([second, first, reading]);
        That(Waits(second), "Sent mail does not use up the marker");

        var home = At("home", 100, 3, Home.Id);
        Seen(first, home, reading);
        Page([first, home, At("home-2", 100, 4, Home.Id), reading]);
        That(Waits(At("home-2", 100, 4, Home.Id)), "Each mailbox compares its own markers");
        Seen(first, reading);
        Page([first, reading, At("home", 60, 9, Home.Id)]);
        That(!arrivals.Pending, "Paging to another mailbox stays quiet");
        arrivals.Reset();
        arrivals.Update(null, [first, reading], atTop: false);
        arrivals.Update(null, [first, reading, At("home", 60, 9, Home.Id)], atTop: false);
        That(!arrivals.Pending, "An absent mailbox still has to pass the old page end");
        Seen(first, reading);
        Page([first, reading, second]);
        That(!arrivals.Pending, "Mail below the first visible row needs no shortcut");
        return Task.CompletedTask;
    }

    private static void SearchFocus(Mail store, Account[] accounts)
    {
        var session = new SearchSession();
        session.Select(store, accounts, Work.Id, "");
        session.RequestFocus(searching: false, input: 10);
        That(!session.TakeFocus(false, waitForRows: true, input: 10) && session.WaitingForRows &&
            !session.Select(store, accounts, Work.Id, "") && !session.TakeFocus(false, waitForRows: true, input: 10),
            "Repeated empty inbox pages preserve the initial focus request");
        That(session.TakeFocus(false, input: 10) && !session.WaitingForRows && !session.TakeFocus(false, input: 10) &&
            session.ShouldSelectFirst(searching: false, inbox: true, explicitRow: false, selectedCount: 0),
            "First sync gives the inbox an actionable row exactly once");
        That(!session.ShouldSelectFirst(false, false, false, 0) && !session.ShouldSelectFirst(true, true, false, 0),
            "Other folders and an empty search field do not select a conversation");
        session.SelectionChanged(cleared: true);
        That(!session.Select(store, accounts, Work.Id, "") && session.SelectionCleared &&
            !session.ShouldSelectFirst(false, true, false, 0), "Refresh and refocus cannot undo an explicit clear");

        session.Select(store, accounts, Work.Id, "quote");
        That(!session.SelectionCleared, "A new result set starts with normal selection behavior");
        That(!session.TakeFocus(true), "Typing alone does not move focus to results");
        session.RequestFocus(true, 11);
        var provider = session.Provider.Start();
        That(!session.TakeFocus(true, waitForRows: true, input: 11) && session.Provider.Active(provider) &&
            session.TakeFocus(true, input: 11) && session.ShouldSelectFirst(true, false, false, 0),
            "Enter can select the first provider match when local search was empty");
        session.Provider.Finish(provider);
        That(!session.ShouldSelectFirst(true, true, true, 0) && !session.ShouldSelectFirst(true, true, false, 1) &&
            !session.ShouldSelectFirst(true, true, false, 2),
            "Explicit row focus and existing single or Ctrl selections remain independent");

        session.RequestFocus(true, 12);
        That(!session.TakeFocus(true, waitForRows: true, input: 12) && !session.TakeFocus(true, input: 13) &&
            !session.WaitingForRows && !session.TakeFocus(true, input: 12),
            "Later input cancels deferred focus even if the person returns to the same field");
        session.RequestFocus(true, 13);
        session.SelectionChanged();
        That(!session.TakeFocus(true, input: 13), "A manual selection wins while the submitted page loads");
        session.RequestFocus(true, 14);
        That(!session.TakeFocus(true, waitForRows: true, input: 14), "Wait for the first matching conversation");
        session.Select(store, accounts, Home.Id, "quote");
        That(!session.WaitingForRows && !session.TakeFocus(true, input: 14), "Deferred focus belongs to one mailbox");
    }

    private static async Task StoreKey()
    {
        var caller = Enumerable.Range(0, 32).Select(i => (byte)i).ToArray();
        var expected = Convert.ToBase64String(caller);
        var pending = Native.WithKey(caller, bytes =>
        {
            That(bytes.Length == 45 && bytes[44] == 0, "Terminated key");
            That(System.Text.Encoding.ASCII.GetString(bytes, 0, 44) == expected, "Store key encoding");
            return bytes;
        });
        Array.Clear(caller);
        var released = await pending;
        That(released.All(b => b == 0), "Cleared after native open");
        byte[]? failed = null;
        await Fails("storage", () => Native.WithKey<int>(caller, bytes =>
        {
            failed = bytes;
            throw new MailException("storage");
        }));
        That(failed != null && failed.All(b => b == 0), "Cleared on failure");
    }

    private static Task PageLocks()
    {
        const nuint mib = 1024 * 1024;
        That(WindowsPageLocks.Request(50 * 4096, 345 * 4096, 0) == (4 * mib, 4 * mib), "Default limits");
        That(WindowsPageLocks.Request(mib, 64 * mib, 10) == (4 * mib, 64 * mib), "Keep a larger maximum");
        That(WindowsPageLocks.Request(8 * mib, 64 * mib, 0) == null, "Keep an existing allowance");
        foreach (uint flags in new uint[] { 1, 4, 5, 6, 9 })
            That(WindowsPageLocks.Request(mib, 2 * mib, flags) == null, "Leave hard limits alone");
        if (OperatingSystem.IsWindows() && Environment.GetEnvironmentVariable("GITHUB_ACTIONS") == "true")
        {
            var error = Native.PageLockError;
            That(error == 0, $"Working set request failed with Windows error {error}");
            var limits = WindowsPageLocks.Current();
            That(limits is { } actual && actual.Minimum >= 4 * mib,
                $"Expected room for SQLCipher page locks, got {limits}");
        }
        return Task.CompletedTask;
    }

    private static async Task ShorterLocalSearch()
    {
        await using var store = new Mail(new Script());
        Account[] accounts = [Work, Home];
        var session = new SearchSession();
        const string source = "is:related photo credit corrections";
        session.Select(store, accounts, Work.Id, source);
        var page = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[],"more":false,"offline":true,"incomplete":false,"version":5,"shorterQuery":"photo credit"}}
            """);
        var offer = ShorterSearch.Offer(page, source, session, local: true)!;
        That(offer.Label == "Try “photo credit”" && offer.Query == "photo credit" && offer.Current(source, session, false),
            "The button names the plain local search exactly");
        var next = ShorterSearch.Offer(page with { ShorterQuery = "credit corrections" }, source, session, local: true);
        That(next != offer && next?.Label == "Try “credit corrections”", "A refresh can change the phrase in place");
        That(!offer.Current(source, session, true) && !offer.Current(source + " now", session, false),
            "Uncommitted input and newer edits keep their text");
        That(ShorterSearch.Offer(page, source, session, local: false) == null &&
            ShorterSearch.Offer(page with { More = true }, source, session, local: true) == null &&
            ShorterSearch.Offer(page with { Rows = [new("w", "t", "A", "Quote", "", Start, false, false, 1, false, "", "", "inbox")] },
                source, session, local: true) == null, "Only an empty local search offers a shorter phrase");
        foreach (var text in new[] { "photo credit corrections", "is:related photo credit", source + " is:unread",
            source + " from:sam", "is:related \"photo credit\" corrections", "is:related photo credit 2026",
            "is:related photo credit by", "is:related photo credit corrections is:related" })
            That(ShorterSearch.Offer(page, text, session, true) == null, "Other searches retain their normal action");
        foreach (var phrase in new string?[] { null, "", "photo", "photo  credit", "photo\ncredit", "photo is:unread",
            "photo crédit", "photo credit corrections", "other words", "credit photo", "photo photo" })
            That(ShorterSearch.Offer(page with { ShorterQuery = phrase }, source, session, true) == null,
                "Missing or invalid phrases never become search commands");
        foreach (int length in new[] { 48, 49 })
        {
            const string suffix = " new day trip";
            string phrase = new string('a', length - suffix.Length) + suffix;
            var limit = ShorterSearch.Offer(page with { ShorterQuery = phrase }, phrase + " end IS:RELATED", session, true);
            That(length == 48 ? limit?.Label == $"Try “{phrase}”" : limit == null, "Show a complete phrase within the limit");
        }
        session.SelectionChanged();
        That(!offer.Current(source, session, false), "A new selection cancels the previous offer");
        var fresh = ShorterSearch.Offer(page, source, session, true)!;
        session.Select(store, accounts, Home.Id, source);
        session.Select(store, accounts, Work.Id, source);
        That(!fresh.Current(source, session, false), "Returning to the same mailbox and text needs a fresh offer");
    }

    private static async Task SearchTyping()
    {
        await using var store = new Mail(new Script());
        Account[] accounts = [Work, Home];
        SearchFocus(store, accounts);
        var search = new SearchSession();
        List<string> loaded = [];
        Task Type(string text, TimeSpan delay) => search.Select(store, accounts, Work.Id, text.Trim())
            ? search.AfterEdit(delay, () => { loaded.Add(text); return Task.CompletedTask; })
            : Task.CompletedTask;
        var pending = Timeout.InfiniteTimeSpan;
        var limit = TimeSpan.FromSeconds(3);
        var edits = new[] { Type("u", pending), Type("up", pending), Type("update", TimeSpan.Zero) };
        await Task.WhenAll(edits).WaitAsync(limit);
        await Type("update ", TimeSpan.Zero);
        That(loaded.SequenceEqual(["update"]), "Only the final changed query is loaded");

        var enter = Type("quote", pending);
        var explicitPage = search.Pages.Start();
        await enter.WaitAsync(limit);
        That(search.Pages.Active(explicitPage), "Delayed typing cannot replace the submitted page");
        search.Pages.Finish(explicitPage);

        search.RequestFocus(searching: true);
        var submittedPage = search.Pages.Start();
        var update = search.Pages.Start();
        search.Pages.Finish(submittedPage);
        That(search.Pages.Active(update) && search.TakeFocus(searching: true) && !search.TakeFocus(searching: true),
            "The replacement page can focus results once for the same search");
        That(!search.TakeInitialPosition(false) && search.TakeInitialPosition(true),
            "An empty local page leaves the first result position for incoming matches");
        var initial = search.Position(42);
        That(!search.Select(store, accounts, Work.Id, "quote") && !search.TakeInitialPosition(true) &&
             search.Position(42) == initial, "Sync keeps a pending first layout but cannot start another one");
        That(search.Position(43) != initial, "A wheel, key or touch prevents a late scroll correction");
        search.SelectionChanged();
        That(search.Position(42) != initial, "A later selection cancels first-row positioning");
        var selected = search.Position(42);
        search.CancelFocus();
        That(search.Position(42) != selected, "Moving focus cancels queued first-row layout work");
        search.Pages.Finish(update);
        search.RequestFocus(searching: false);
        That(!search.TakeFocus(searching: true), "Opening search keeps the next key in the box");
        search.RequestFocus(searching: true);
        long previousFocus = search.FocusVersion;
        search.CancelFocus();
        That(!search.TakeFocus(searching: true) && previousFocus != search.FocusVersion,
            "Returning to the field cancels both a pending page focus and a queued container focus");
        search.RequestFocus(searching: true);
        search.Select(store, accounts, Work.Id, "new quote");
        search.Select(store, accounts, Work.Id, "quote");
        That(!search.TakeFocus(searching: true), "Returning to the same text cannot resurrect the previous focus request");

        That(search.TakeInitialPosition(true) && !search.TakeInitialPosition(true),
            "Editing back to the same query resets its position once even when typing keeps focus");
        var first = search.Pages.Start();
        var refreshes = 0;
        Task<bool> Refresh() { refreshes++; return Task.FromResult(true); }
        var backfill = search.Pages.RefreshWhenIdle(() => true, Refresh);
        var submitted = search.Pages.Start();
        search.Pages.Finish(first);
        That(!backfill.IsCompleted && refreshes == 0 && search.Pages.Active(submitted),
            "A late sync cannot replace a submitted query or run when an older request finishes");
        search.Pages.Finish(submitted);
        await backfill.WaitAsync(limit);
        That(refreshes == 1, "A waiting sync refresh runs when the current page finishes");
        var abandoned = search.Pages.Start();
        var waiting = search.Pages.RefreshWhenIdle(() => true, Refresh);
        search.Pages.Cancel();
        await waiting.WaitAsync(limit);
        search.Pages.Finish(abandoned);
        That(refreshes == 2, "A cancelled page does not strand a refresh");

        var loads = 0;
        CancellationTokenSource? foreground = null;
        Task<bool> Superseded()
        {
            if (++loads > 1) return Task.FromResult(true);
            var fetch = search.Pages.Start();
            foreground = search.Pages.Start();
            search.Pages.Finish(fetch);
            return Task.FromResult(false);
        }
        var interrupted = search.Pages.RefreshWhenIdle(() => true, Superseded);
        That(!interrupted.IsCompleted && loads == 1 && search.Pages.Active(foreground!),
            "A superseded refresh waits for the foreground page");
        search.Pages.Finish(foreground!);
        That(await interrupted.WaitAsync(limit) && loads == 2, "A lost refresh is retried before acknowledging the change");

        var inStore = true;
        var hold = search.Pages.Start();
        var stale = search.Pages.RefreshWhenIdle(() => inStore, Refresh);
        inStore = false;
        search.Pages.Finish(hold);
        That(!await stale.WaitAsync(limit) && refreshes == 2, "A disconnected store receives no queued refresh");

        var escape = Type("quo", pending);
        search.Select(store, accounts, Work.Id, "", reset: true);
        await escape.WaitAsync(limit);
        var filter = Type("quo", pending);
        search.Select(store, accounts, Work.Id, "is:unread");
        await filter.WaitAsync(limit);
        var sameWords = Type("quote", pending);
        search.Select(store, accounts, Home.Id, "quote");
        await sameWords.WaitAsync(limit);
        var closed = Type("test", pending);
        search.Pages.Cancel();
        await closed.WaitAsync(limit);
        That(loaded.SequenceEqual(["update"]), "Canceled edits never issue a lookup in the new scope");
    }

    private static async Task SearchScopes()
    {
        await using var store = new Mail(new Script());
        await using var replacement = new Mail(new Script());
        var search = new SearchSession();
        Account[] accounts = [Work, Home];
        That(!SearchSession.SameMailboxes(accounts, [Home], Work.Id)
            && !SearchSession.SameMailboxes(accounts, [Home, Sample], Work.Id),
            "Removing Work must not rerun its query in the remaining inboxes");
        That(!SearchSession.SameMailboxes([Work], accounts, null)
            && !SearchSession.SameMailboxes(accounts, [Work, Home, Sample], null),
            "Adding a mailbox must not extend a search to that mailbox");
        That(SearchSession.SameMailboxes(accounts, [Work], Work.Id)
            && SearchSession.SameMailboxes(accounts, [Home with { Signature = "New" }, Work], null)
            && SearchSession.SameMailboxes(accounts, [Home, Work, Sample], Work.Id),
            "Signature edits, reordering and changes outside the searched mailbox keep the query");
        That(!SearchSession.SameMailboxes(accounts, [Work with { Email = Home.Email }, Home], Work.Id)
            && !SearchSession.SameMailboxes(accounts, [Work with { Provider = "imap" }, Home], Work.Id),
            "A reused id cannot transfer a search to another provider or address");
        That(SearchSession.Hint(accounts, null) == "Search all accounts" &&
            SearchSession.Hint(accounts, Work.Id) == "Search sam@work.example" &&
            SearchSession.Hint(accounts, Home.Id) == "Search sam@home.example",
            "The field identifies the selected mailbox even when display names match");
        Account[] shared = [Work, Home with { Email = Work.Email, Name = "Studio" }];
        That(SearchSession.Hint(shared, Home.Id) == "Search sam@work.example (Studio)",
            "A name distinguishes two accounts with the same address");
        shared[1] = shared[1] with { Name = Work.Email };
        That(SearchSession.Hint(shared, Work.Id) == "Search sam@work.example (Outlook)" &&
            SearchSession.Hint(shared, Home.Id) == "Search sam@work.example (Gmail)",
            "The hint uses the provider from the mailbox menu when names are ambiguous");
        shared[1] = shared[1] with { Provider = Work.Provider };
        That(SearchSession.Hint(shared, Work.Id) == "Search sam@work.example (1)" &&
            SearchSession.Hint(shared, Home.Id) == "Search sam@work.example (2)",
            "An email-only name does not repeat the address or make the mailboxes indistinguishable");
        That(search.Select(store, accounts, Work.Id, "quote"), "First page");
        var saved = search.Saved.Start();
        var server = search.Provider.Start();
        var first = search.Pages.Start();
        var dates = new SearchFilters(After: new(2026, 1, 1), Before: new(2027, 1, 1));
        var found = new ParsedSearch("kim", null, "quote", null, true, false, false);
        var form = dates;
        await search.SuggestFilters(form, _ => Task.FromResult(found), next => form = next);
        That(form == (dates with { From = "kim", Subject = "quote", Attachment = true }),
            "Filling filters leaves manual date bounds in place");
        var before = dates with { To = "lee", Words = "notes", Starred = true };
        var suggestion = new SuggestedFilters(before, form);
        That(suggestion.Manual(form) == before, "Editing a description restores the original filter values");
        var revised = form with { From = "sam", Subject = "", Unread = true, Before = null };
        var manual = before with { From = "sam", Subject = "", Unread = true, Before = null };
        That(suggestion.Manual(revised) == manual, "Manual edits survive removing a suggested search");
        var filledAgain = revised;
        await search.SuggestFilters(revised, _ => Task.FromResult(found), next => filledAgain = next);
        var repeated = new SuggestedFilters(suggestion.Manual(revised), filledAgain);
        That(repeated.Manual(filledAgain) == manual, "Filling the same description twice cannot restore a stale suggestion");

        var late = new TaskCompletionSource<ParsedSearch>();
        var fill = search.SuggestFilters(form, _ => late.Task, next => form = next);
        search.FilterSuggestions.Cancel();
        var typed = form with { Subject = "revised", After = new(2026, 2, 2) };
        form = typed;
        late.SetResult(found);
        await fill;
        That(form == typed, "An edit beats a suggestion even if the parser ignores cancellation");

        var dismissed = new TaskCompletionSource<ParsedSearch>();
        var closing = search.SuggestFilters(form, _ => dismissed.Task, next => form = next);
        search.FilterSuggestions.Cancel();
        var reopened = new TaskCompletionSource<ParsedSearch>();
        var reopenedFill = search.SuggestFilters(form, _ => reopened.Task, next => form = next);
        dismissed.SetResult(found);
        await closing;
        That(form == typed && !search.FilterSuggestions.IsIdle, "Closing filters cannot fill a new dialog or end its request");
        reopened.SetResult(found with { Subject = "new" });
        await reopenedFill;
        That(form == (typed with { Subject = "new" }), "The new dialog keeps its own suggestions");
        form = typed;
        var pending = new TaskCompletionSource<ParsedSearch>();
        var leaving = search.SuggestFilters(form, _ => pending.Task, next => form = next);
        That(!search.Select(store, accounts, Work.Id, "quote"), "Polling the same search preserves paging");
        var refresh = search.Pages.Start();
        That(first.IsCancellationRequested && search.Provider.Active(server), "A page refresh keeps the server request");
        search.Pages.Finish(first);

        search.Select(store, accounts, Work.Id, "quotes");
        search.Select(store, accounts, Work.Id, "quote");
        pending.SetException(new MailException("offline"));
        await leaving;
        That(form == typed && search.FilterSuggestions.IsIdle, "An abandoned query cannot show a late error after returning");
        That(refresh.IsCancellationRequested && server.IsCancellationRequested && search.Saved.Active(saved),
            "Typing and undoing an edit invalidate both responses but keep saved searches");
        search.Pages.Finish(refresh);
        search.Provider.Finish(server);

        var submitted = search.Provider.Start();
        var local = search.Pages.Start();
        That(!search.Matches(store, accounts, Home.Id, "quote"), "The same words in a different mailbox");
        search.Select(store, accounts, Home.Id, "quote");
        That(local.IsCancellationRequested && submitted.IsCancellationRequested && saved.IsCancellationRequested,
            "A mailbox switch during the local lookup cancels Enter and the old suggestions");
        That(search.Matches(store, accounts, Home.Id, "quote") && search.Provider.IsIdle,
            "Switching mailboxes keeps the query local until another submission");
        search.Pages.Finish(local);
        search.Provider.Finish(submitted);
        search.Saved.Finish(saved);

        var repeat = search.Provider.Start();
        That(search.Select(store, accounts, Home.Id, "quote", reset: true) && repeat.IsCancellationRequested,
            "Even an identical reset supersedes server results");
        search.Provider.Finish(repeat);
        search.Select(store, accounts, null, "quote");
        That(!search.Matches(store, [Work], null, "quote") && !search.Matches(replacement, accounts, null, "quote"),
            "All mailboxes, a single mailbox and a replacement store can all have null account IDs");
        var unified = search.Provider.Start();
        Account[] remaining = [Work];
        search.Select(store, remaining, null, "quote");
        That(SearchSession.Hint(remaining, null) == "Search sam@work.example" &&
            search.Matches(store, remaining, null, "quote") && unified.IsCancellationRequested && search.Provider.IsIdle,
            "Removing a mailbox names the remaining account and keeps the same query local");
        search.Provider.Finish(unified);
    }

    private static async Task ErrorMessages()
    {
        string[] codes = ["invalid", "unavailable", "conflict", "uncertain", "wrongAccount", "offline", "unauthorized", "unsent",
            "storage", "internal", "denied", "rateLimited", "chooseSender", "tooLarge", "changed", "suggestionsOff", "snippetName", "snippetText",
            "senderUnavailable", "originalGone", "originalChanged",
            "snippetHidden", "snippetLimit", "snippetTaken", "snippetChanged", "snippetGone", "address", "unregistered", "providerBridge",
            "providerClosed", "providerSignIn", "addressInUse", "certificate", "serverNames", "serverUsers", "serverPassword", "serverOffline",
            "serverRefused", "serverDenied", "serverInvalid", "serverUnsupported", "trackingAddress", "trackingBusy", "trackingUnknown", "trackingUnsaved",
            "trackingChanged", "deliveryChanged", "groupConfirmationRequired", "trackingLost", "imageService", "imageKept", "imageGone", "imageSample"];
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

    private static async Task DraftRecovery()
    {
        var asked = new ConcurrentDictionary<string, JsonElement>();
        object? Answer(JsonElement request, object? data)
        {
            asked[Field<string>(request, "op")] = request.Clone();
            return data;
        }
        await using var mail = new Mail(new Script()
            .On("deliveryIssues", r => Answer(r, new
            {
                drafts = new object[]
                {
                    new { draftId = "d1", state = "missing", retryAt = (long?)null }, new { draftId = "d2", state = "rejected", retryAt = (long?)Start },
                    new { draftId = "d3", state = "conflict", retryAt = (long?)null }
                },
                uncertain = new[] { new { draftId = "d4", internetId = "<m4@work.example>", subject = "Quote", attemptedAt = Start, replied = false } },
                earlier = new[] { new { draftId = "d1", subject = "Quote", sentAt = Start, unchanged = false } }
            }))
            .On("retryDraft", r => Answer(r, null))
            .On("keepLocal", r => Answer(r, NewDraft(revision: 4) with { Id = "d9" }))
            .On("abandon", r => Answer(r, null)));
        var issues = await mail.DeliveryIssues("w");
        That(issues.Draft("d1") == "missing" && issues.Draft("d2") == "rejected" && issues.Draft("d3") == "conflict" && issues.Draft("d4") == null,
            "Each draft has its own state");
        That(issues.Uncertain is [{ DraftId: "d4", InternetId: "<m4@work.example>" }] && issues.Earlier is [{ DraftId: "d1", SentAt: Start }],
            "Unconfirmed and earlier sends");
        await mail.RetryDraft("w", "d1");
        That(Field<string>(asked["retryDraft"], "accountId") == "w" && Field<string>(asked["retryDraft"], "draftId") == "d1", "Upload again names one draft");
        That((await mail.KeepLocal("w", "d3")).Id == "d9" && Field<string>(asked["keepLocal"], "draftId") == "d3", "Keep both");
        await mail.Abandon("w", "d4", issues.Uncertain[0].InternetId);
        That(Field<string>(asked["abandon"], "internetId") == "<m4@work.example>" && Field<bool>(asked["abandon"], "confirmed"),
            "Edit an unconfirmed message again, bound to that delivery");
        var status = Wire.Decode<MailStatus>("""
            {"ok":true,"data":{"conflicts":[{"draftId":"d3"}],"failed":1,"incomplete":false,"localAI":true,"offline":false,"pending":2,"retryAfter":null}}
            """);
        That(status is { Failed: 1, Pending: 2, LocalAI: true, RetryAfter: null }, "Counts");
    }

    private static Task LastCompletedSync()
    {
        var yesterday = new DateTime(2026, 12, 23, 17, 0, 0, DateTimeKind.Local);
        long completed = new DateTimeOffset(yesterday).ToUnixTimeSeconds();
        long now = new DateTimeOffset(yesterday.AddDays(1)).ToUnixTimeSeconds();
        var status = Wire.Decode<MailStatus>(Wire.Encode(new
        {
            ok = true, data = new { offline = true, failed = 1, pending = 2, retryAfter = now + 60, lastSyncedAt = completed }
        }));
        That(status is { Offline: true, Failed: 1, Pending: 2 } && status.RetryAfter == now + 60 && status.LastSyncedAt == completed,
            "A later failure keeps the last successful sync alongside the retry and counts");
        var archive = Wire.Decode<MailStatus>(Wire.Encode(new
        {
            ok = true, data = new { inboxCheckedAt = completed, lastSyncedAt = now }
        }));
        That(archive.InboxCheckedAt == completed && archive.LastSyncedAt == now, "Inbox and mailbox times decode separately");
        var importing = Wire.Decode<MailStatus>(Wire.Encode(new
        {
            ok = true, data = new { incomplete = true, inboxCheckedAt = completed, lastSyncedAt = (long?)null }
        }));
        foreach (var culture in new[] { CultureInfo.GetCultureInfo("en-US"), CultureInfo.GetCultureInfo("de-DE") })
        {
            var expected = "Last synced " + yesterday.ToString("g", culture);
            That(status.LastSyncNote(Work, now, culture) == expected && status.LastSyncNote(Work, completed, culture) == expected,
                "Local date and time distinguish yesterday at 17:00 from today");
            var inbox = "Inbox checked " + yesterday.ToString("g", culture);
            That(archive.LastSyncNote(Work, now, culture) == inbox, "A later Archive sync keeps the earlier Inbox check");
            That(importing is { Incomplete: true, LastSyncedAt: null } && importing.LastSyncNote(Home, completed, culture) == inbox,
                "A fresh Inbox check is visible during a partial import");
        }
        var region = CultureInfo.InvariantCulture;
        That(archive.LastSyncNote(Aliased, now, region) == null, "No sync time for sample mail");
        var fallback = "Last synced " + yesterday.ToString("g", region);
        foreach (long invalid in new[] { long.MinValue, -1L, 0L, now + 1, long.MaxValue })
        {
            That((status with { LastSyncedAt = invalid }).LastSyncNote(Work, now, region) == null, "Ignore invalid sync times");
            That((status with { InboxCheckedAt = invalid }).LastSyncNote(Work, now, region) == fallback, "Ignore invalid Inbox times");
            That((importing with { InboxCheckedAt = invalid }).LastSyncNote(Home, now, region) == null, "No usable time during import");
        }
        That((status with { LastSyncedAt = long.MaxValue }).LastSyncNote(Work, long.MaxValue, region) == null, "Outside the calendar");
        That((status with { InboxCheckedAt = long.MaxValue }).LastSyncNote(Work, long.MaxValue, region) == fallback,
            "An Inbox time outside the calendar still allows the last sync");
        foreach (var json in new[] { """{"ok":true,"data":{}}""", """{"ok":true,"data":{"lastSyncedAt":null,"inboxCheckedAt":null}}""" })
        {
            var missing = Wire.Decode<MailStatus>(json);
            That(missing is { LastSyncedAt: null, InboxCheckedAt: null } && missing.LastSyncNote(Work, now, region) == null,
                "Older or never synced");
        }
        return Task.CompletedTask;
    }

    private static Task DateHeadings()
    {
        var english = CultureInfo.GetCultureInfo("en-US");
        var german = CultureInfo.GetCultureInfo("de-DE");
        That(Timeline.Local(long.MaxValue, english) == null && Timeline.Local(long.MinValue, english) == null,
            "Out-of-range mail dates still let the inbox open");
        That(Timeline.Local(-86400, english)?.Year == 1969, "A valid date can predate the Unix epoch");
        var today = new DateTime(2026, 12, 24, 15, 0, 0);
        string Heading(DateTime at, CultureInfo? culture = null) => Timeline.Heading(at, today, culture ?? english);
        That(Timeline.MailHeading(today, today, english, false) == "Today" &&
            Timeline.MailHeading(today, today, english, true) == "Related · Today" &&
            Timeline.MailHeading(null, today, english, true) == "Related · Unknown date",
            "related results have distinct date headings");
        That(Heading(today) == "Today" && Heading(today.Date) == "Today" && Heading(today.AddHours(9.5)) == "Today", "Today, also for a clock that runs ahead");
        That(Heading(today.Date.AddMinutes(-1)) == "Yesterday", "The heading follows the calendar day and not 24 hours");
        That(Heading(today.AddDays(-2)) == "Tuesday" && Heading(today.AddDays(-6)) == "Friday", "The past week by name");
        That(Heading(today.AddDays(-7)) == "Earlier this month" && Heading(new(2026, 12, 1)) == "Earlier this month", "This month");
        That(Heading(new(2026, 11, 30)) == "November" && Heading(new(2025, 12, 24)) == "December 2025", "Earlier months, with the year when it differs");
        That(Heading(today.AddDays(-2), german) == "Dienstag" && Heading(new(2025, 3, 1), german) == "März 2025", "Regional names");
        var newYear = new DateTime(2027, 1, 2, 9, 0, 0);
        That(Timeline.Heading(new(2026, 12, 31), newYear, english) == "Thursday" && Timeline.Heading(new(2026, 12, 20), newYear, english) == "December 2026",
            "Across a new year");

        string Time(DateTime at, CultureInfo culture) => Timeline.Time(at, today, culture);
        That(Time(today.AddDays(-3), german) == "15:00" && Time(today.AddDays(-3), english).StartsWith("3:00"), "A time under a day heading");
        That(Time(new(2026, 11, 5), english) == "Nov 5" && Time(new(2026, 11, 5), german).StartsWith("5. Nov"), "A date under a month heading");
        That(Time(new(2025, 11, 5), english) == "11/5/2025" && Time(new(2025, 11, 5), german) == "05.11.2025", "The full date for another year");
        return Task.CompletedTask;
    }

    private static Task DraftLines()
    {
        var english = CultureInfo.GetCultureInfo("en-US");
        var today = new DateTime(2026, 12, 24, 15, 0, 0);
        static long At(DateTime local) => new DateTimeOffset(local).ToUnixTimeSeconds();
        var row = new DraftRow("w", "a", 1, "Re: Quote", "kim@client.example", At(today.AddHours(-1)), false);
        DraftLine Line(DraftRow draft, string note = "", CultureInfo? culture = null) => DraftLine.Of(draft, note, today, culture ?? english);
        string Detail(string preview) => Line(row with { Preview = preview }).Detail;

        That(DraftLine.Recipient(row) == "To kim@client.example" &&
            DraftLine.Recipient(row with { To = " kim@client.example,\r\nlee@client.example " }) == "To kim@client.example, lee@client.example",
            "The draft recipient is distinct from the mailbox on the same row");
        That(DraftLine.Recipient(row with { To = "" }) == "No recipient" && DraftLine.Recipient(row with { To = " \r\n " }) == "No recipient",
            "No To label for an empty recipient");
        var blind = row with { To = "", HasBcc = true, BccPreview = "lee@client.example" };
        That(DraftLine.Recipient(blind) == "Bcc only" && Line(blind).Detail == "" &&
            DraftLine.Recipient(blind with { HasCc = true }) == "Cc and Bcc only" &&
            DraftLine.Recipient(row with { To = " ", HasCc = true }) == "Cc only",
            "A draft with copies has recipients even without a To address and does not reveal the copies");

        var yes = Line(row with { Preview = "Tuesday works.", HasCc = true });
        var no = Line(row with { Id = "b", Preview = "Tuesday is full.", Updated = At(today.AddHours(-2)) });
        That(yes.Detail == "Includes Cc · Tuesday works." && no.Detail == "Tuesday is full." && yes.Time != no.Time && yes.Edited != no.Edited,
            "Two replies to one message");
        That(Line(row).Detail == "" && Line(row with { HasBcc = true }).Detail == "Includes Bcc" &&
            Line(row with { HasCc = true, HasBcc = true }).Detail == "Includes Cc and Bcc", "Copies without a preview");
        That(Line(row with { HasBcc = true, Preview = "Hi" }, "Changed in two places").Detail == "Changed in two places · Includes Bcc · Hi", "A problem comes first");

        var both = blind with { HasCc = true, CcPreview = "sam@example.org", Preview = "Hi" };
        var context = DraftLine.CcContext(both with { To = row.To, Subject = "Re:\r\nQuote" },
            "me@work.example", Line(row).Edited);
        That(context == $"From me@work.example · To kim@client.example · Re: Quote · {Line(row).Edited}",
            "The Cc button identifies the draft without reading the body or copied addresses");
        That(DraftLine.Recipient(both) == "Cc and Bcc only" && Line(both).Detail == "Hi" &&
            DraftLine.Recipient(both with { To = row.To }) == "To kim@client.example" &&
            Line(both with { To = row.To }, "Changed in two places").Detail == "Changed in two places · Includes Cc and Bcc · Hi",
            "Copy previews stay out of both list labels, including drafts without a To address");

        That(yes.Heading == "Today" && yes.Time.StartsWith("2:00") && yes.Edited.StartsWith("Edited 12/24/2026 2:00"), "Edited today");
        var old = Line(row with { Updated = At(new(2026, 11, 5, 9, 30, 0)) });
        That(old.Heading == "November" && old.Time.StartsWith("Nov 5, 9:30"), "An older draft keeps its time of day");
        That(Line(row with { Updated = At(today.AddDays(-1)) }, "Changed in two places").Time.StartsWith("12/23/2026 3:00"),
            "A row outside the day headings names its day");
        That(Line(row with { Updated = At(today.AddHours(10)) }).Heading == "Today", "A clock that runs ahead");
        var arabic = CultureInfo.GetCultureInfo("ar-SA");
        foreach (long at in new[] { long.MinValue, -1, 0, At(today.AddDays(3)), 253_402_300_799, 253_402_300_800, long.MaxValue })
            foreach (var culture in new[] { english, arabic })
                foreach (var note in new[] { "", "Changed in two places" })
                    That(Line(row with { Updated = at }, note, culture) is { Heading: "Date unknown", Time: "", Edited: "Edit time unknown" }, "No usable time: " + at);

        That(Detail(" One\r\n\ttwo\u2028three\0 ") == "One two three", "One line");
        That(Detail("a\u202Eb\u2066c\u200Bd") == "abcd" && Detail("\u200B\u202E") == "", "Nothing invisible");
        That(Detail("👩\u200D💻") == "👩\u200D💻" && Detail("می\u200Cخواهم") == "می\u200Cخواهم", "Joined characters stay whole");
        That(Detail(string.Concat(Enumerable.Repeat("😀", 200))) == string.Concat(Enumerable.Repeat("😀", 160)), "The limit splits no character");
        That(Detail(null!) == "", "No preview at all");
        return Task.CompletedTask;
    }

    private static async Task DraftCc()
    {
        var row = new DraftRow("w", "d1", 0, "Quote", "kim@example.org", Start, false, "Body",
            HasCc: true, HasBcc: true, CcPreview: "old@example.org", BccPreview: "hidden@example.org");
        var valid = new { accountId = "w", draftId = "d1", revision = 0L, ccPreview = "  Sam\r\n<sam@\u202Eexample.org> " };
        object response = valid;
        var asked = new List<string>();
        await using var mail = new Mail(new Script().On("draftCc", request =>
        {
            asked.Add(request.GetRawText());
            return response;
        }));
        foreach (var invalid in new[] { row with { HasCc = false }, row with { AccountId = "" },
            row with { Id = " " }, row with { Revision = -1 } })
            await Fails("invalid", () => mail.DraftCc(invalid));
        await Canceled(mail.DraftCc(row, new CancellationToken(true)));
        That(await mail.DraftCc(row) == "Sam <sam@example.org>" &&
            asked is ["""{"op":"draftCc","accountId":"w","draftId":"d1","expectedRevision":0}"""],
            "Only the listed identifiers and revision reach the engine, and only the requested Cc comes back");
        response = valid with { accountId = "h" };
        await Fails("wrongAccount", () => mail.DraftCc(row));
        response = valid with { draftId = "d2" };
        await Fails("wrongAccount", () => mail.DraftCc(row));
        response = valid with { revision = 1L };
        await Fails("changed", () => mail.DraftCc(row));
        var prefix = new string('a', 499) + "😀";
        response = valid with { ccPreview = prefix + "…" };
        That(await mail.DraftCc(row) == prefix + "…", "The truncation mark follows 500 complete characters");
        foreach (string value in new[] { " \u202E", prefix + "b", prefix + "b…" })
        {
            response = valid with { ccPreview = value };
            await Fails("internal", () => mail.DraftCc(row));
        }
        foreach (var malformed in new object[] {
            new { valid.accountId, valid.draftId, valid.ccPreview },
            new { valid.accountId, valid.draftId, valid.revision, valid.ccPreview, bccPreview = "hidden@example.org" }
        })
        {
            response = malformed;
            try { await mail.DraftCc(row); throw new InvalidOperationException("Unexpected Cc response accepted"); }
            catch (JsonException) { }
        }
    }

    private static async Task DraftPreviews()
    {
        const string Row = """{"ok":true,"data":{"accountId":"w","id":"a","revision":1,"subject":"Quote","to":"kim@client.example","updated":5,"hasAttachments":false""";
        That(Wire.Decode<DraftRow>(Row + "}}") is
            { Preview: "", HasCc: false, HasBcc: false, Updated: 5, CcPreview: null, BccPreview: null }, "An engine without the new fields");
        That(Wire.Decode<DraftRow>(Row + ""","preview":"Hi","hasCc":true,"hasBcc":true}}""") is
            { Preview: "Hi", HasCc: true, HasBcc: true }, "The new fields");
        var copies = Wire.Decode<DraftRow>(Row +
            ""","hasCc":true,"hasBcc":true,"ccPreview":"lee@example.org","bccPreview":"archive@example.org"}}""");
        That(copies is { CcPreview: "lee@example.org", BccPreview: "archive@example.org" } &&
            copies.ToString() == "DraftRow(<redacted>)", "Copied addresses decode but stay out of logs");
        ReplyStart Read(object? replyContext) => Wire.Decode<ReplyStart>(Wire.Encode(new
        {
            ok = true, data = new { draft = NewDraft(), resumed = true, recipientsChanged = true, replyContext }
        }));
        That(Read(null).ReplyContext == null, "An older engine can omit reply context");
        var saved = Read(new { sender = "alias@example.org", parentVerified = false, preview = "Private text" });
        That(saved.ReplyContext is { Sender: "alias@example.org", ParentVerified: false, Preview: "Private text" } context &&
            context.ToString() == "ReplyContext(<redacted>)" && saved.ToString() == "ReplyStart(<redacted>)",
            "The saved sender and excerpt decode but stay out of logs");
        try
        {
            Read(new { sender = "alias@example.org", preview = "Private text" });
            throw new InvalidOperationException("Incomplete context was accepted");
        }
        catch (JsonException) { }

        var asked = new List<string>();
        await using var mail = new Mail(new Script().On("draftRows", request =>
        {
            asked.Add(request.GetRawText());
            return new DraftPage([], false);
        }));
        await mail.Drafts("w", 20, 40);
        await mail.Drafts("w", 20, 40, includePreview: true);
        That(asked is ["""{"op":"draftRows","accountId":"w","limit":20,"offset":40}""",
            """{"op":"draftRows","accountId":"w","limit":20,"offset":40,"includePreview":true}"""], "Text is read only on request");
    }

    private static async Task ThreadDrafts()
    {
        var key = new ThreadKey("w", "t");
        var draft = NewDraft();
        var row = new DraftRow("w", draft.Id, 0, draft.Subject, draft.To, Start, false);
        var page = new DraftPage([row], false);
        var asked = new List<string>();
        var start = new ReplyStart(draft, true, false);
        await using var mail = new Mail(new Script()
            .On("threadDraftRows", r => { asked.Add(r.GetRawText()); return page; })
            .On("openThreadDraft", r => { asked.Add(r.GetRawText()); return start; }));
        var found = (await mail.ThreadDrafts(key, 2)).Rows.Single();
        That((await mail.OpenThreadDraft(key, found, requireSingle: true)).Draft.Body == draft.Body, "A stored revision zero opens as listed");
        await mail.ThreadDrafts(key, 20, 40, includePreview: true);
        await mail.OpenThreadDraft(key, found, requireSingle: false);
        That(asked is ["""{"op":"threadDraftRows","accountId":"w","threadId":"t","limit":2,"offset":0,"includePreview":false}""",
            """{"op":"openThreadDraft","accountId":"w","threadId":"t","draftId":"d1","expectedRevision":0,"requireSingle":true}""",
            """{"op":"threadDraftRows","accountId":"w","threadId":"t","limit":20,"offset":40,"includePreview":true}""",
            """{"op":"openThreadDraft","accountId":"w","threadId":"t","draftId":"d1","expectedRevision":0,"requireSingle":false}"""],
            "Only the scoped open reads the full draft, with a required single-row check unless someone chose it");
        await Fails("wrongAccount", () => mail.OpenThreadDraft(key, row with { AccountId = "h" }, true));
        foreach (var (limit, offset) in new[] { (0, 0), (201, 0), (1, -1), (1, 10001) })
            await Fails("invalid", () => mail.ThreadDrafts(key, limit, offset));
        That(asked.Count == 4, "Invalid pages and rows from a different mailbox never reach the engine");
        await mail.ThreadDrafts(key, 200, 10000);
        foreach (var other in new[] { row with { AccountId = "h" }, row with { Id = "" }, row with { Preview = "Private" },
            row with { HasCc = true, CcPreview = "lee@example.org" }, row with { HasBcc = true, BccPreview = "archive@example.org" } })
        {
            page = new([other], false);
            await Fails("wrongAccount", () => mail.ThreadDrafts(key));
        }
        page = new([row, row], false);
        await Fails("conflict", () => mail.ThreadDrafts(key));
        foreach (var other in new[] { NewDraft("other"), NewDraft(null), NewDraft() with { Id = "d2" }, NewDraft() with { AccountId = "h" } })
        {
            start = new(other, true, false);
            await Fails("wrongAccount", () => mail.OpenThreadDraft(key, row, true));
        }
        foreach (var changed in new[] { NewDraft(revision: 1), NewDraft() with { To = "" }, NewDraft() with { Bcc = "sam@work.example" } })
        {
            start = new(changed, true, false);
            await Fails("changed", () => mail.OpenThreadDraft(key, row, true));
        }
        var prefix = new string('a', 499) + "🌿";
        var complete = prefix + " <maya@paper.example>";
        start = new(draft with { To = complete }, true, true);
        var longList = await mail.OpenThreadDraft(key, row with { To = prefix }, true);
        That(longList.Draft.To == complete, "A truncated summary never shortens the saved address list");
        await Fails("changed", () => mail.OpenThreadDraft(key, row with { To = prefix[..499] }, true));
        await Fails("changed", () => mail.OpenThreadDraft(key, row with { To = prefix + " " }, true));
        var copies = row with { HasCc = true, CcPreview = prefix + "…", HasBcc = true, BccPreview = "archive@example.org" };
        start = new(draft with { Cc = complete, Bcc = "archive@example.org" }, true, true);
        That((await mail.OpenThreadDraft(key, copies, false)).Draft.Cc == complete,
            "A 500-scalar copy preview plus ellipsis opens the complete address");
        foreach (var stale in new[] { copies with { CcPreview = prefix }, copies with { CcPreview = prefix[..499] + "…" },
            copies with { BccPreview = "other@example.org" }, copies with { Subject = "Other subject" } })
            await Fails("changed", () => mail.OpenThreadDraft(key, stale, false));
        start = new(draft, true, true, ReplyContext: new(" ", true, "Hello"));
        await Fails("conflict", () => mail.OpenThreadDraft(key, row, true));
        start = new(draft, true, true, ReplyContext: new("alias@example.org", true, "Hello"));
        await Fails("changed", () => mail.OpenThreadDraft(key, row with { Preview = "Other text" }, false));
        start = new(draft, false, false);
        await Fails("conflict", () => mail.OpenThreadDraft(key, row, true));
        start = new(draft, true, false, "outbox");
        await Fails("conflict", () => mail.OpenThreadDraft(key, row, false));
    }

    private static async Task ThreadDraftChoice()
    {
        var key = new ThreadKey("w", "t");
        var draft = NewDraft(revision: 4);
        var row = new DraftRow("w", draft.Id, 4, draft.Subject, draft.To, Start, false);
        var others = Enumerable.Range(2, Composition.DraftPageSize).Select(i => row with { Id = $"d{i}", Preview = $"Text {i}" }).ToArray();
        var probe = new DraftPage([row, others[0] with { Preview = "" }], false);
        var pages = new List<int>();
        var opens = new List<(string, long, bool)>();
        await using var mail = new Mail(new Script()
            .On("threadDraftRows", r =>
            {
                That(Field<string>(r, "accountId") == key.AccountId && Field<string>(r, "threadId") == key.ThreadId, "Pages stay scoped");
                if (!Field<bool>(r, "includePreview")) return probe;
                var offset = Field<int>(r, "offset");
                pages.Add(offset);
                return offset == 0 ? new DraftPage(others, true) : new DraftPage([row with { Preview = draft.Body }], false);
            })
            .On("openThreadDraft", r =>
            {
                opens.Add((Field<string>(r, "draftId"), Field<long>(r, "expectedRevision"), Field<bool>(r, "requireSingle")));
                return new ReplyStart(draft, true, false);
            }));
        Task<Draft?> Open(Func<DraftPage, int, (DraftRow?, int)> choose, CancellationToken ct = default) =>
            Composition.ThreadDraft(mail, key, (page, offset) => Task.FromResult(choose(page, offset)),
                _ => throw new InvalidOperationException("No recipient changes"), _ => true, ct);
        That(await Open((_, _) => (null, 0)) == null && opens.Count == 0, "Cancel reads no full draft");
        await Fails("conflict", () => Open((_, _) => (row, 0)));
        await Fails("conflict", () => Open((page, _) => (page.Rows[0] with { BccPreview = "other@example.org" }, 0)));
        That(opens.Count == 0, "A row from another page cannot be chosen");
        pages.Clear();
        var chosen = await Open((page, offset) => pages.Count switch
        {
            1 or 3 => (null, 1),
            2 => (null, -1),
            _ => (page.Rows.Single(r => r.Preview == draft.Body), 0)
        });
        That(pages is [0, 20, 0, 20] && chosen?.Body == draft.Body && opens is [("d1", 4, false)],
            "Back and next retain previews and only the final choice reads the selected revision");
        using var stop = new CancellationTokenSource();
        await Canceled(Open((page, _) => { stop.Cancel(); return (page.Rows[0], 0); }, stop.Token));
        That(opens.Count == 1, "Leaving the picker cannot open a draft");
        probe = new([], false);
        await Fails("conflict", () => Open((_, _) => throw new InvalidOperationException()));
        probe = new([row], false);
        var only = await Open((_, _) => throw new InvalidOperationException());
        That(only?.Id == draft.Id && opens[^1] == ("d1", 4, true), "A lone row requires the engine to verify it is still alone");
    }

    private static async Task ThreadDraftApproval()
    {
        var key = new ThreadKey("w", "t");
        var start = new ReplyStart(NewDraft(), true, true);
        int opens = 0;
        bool current = true;
        await using var mail = new Mail(new Script()
            .On("threadDraftRows", _ => new DraftPage([new("w", start.Draft.Id, 0, start.Draft.Subject, start.Draft.To, Start, false,
                HasCc: start.Draft.Cc.Length > 0, HasBcc: start.Draft.Bcc.Length > 0)], false))
            .On("openThreadDraft", r =>
            {
                That(Field<bool>(r, "requireSingle") && Field<long>(r, "expectedRevision") == 0, "Review never relaxes the selected revision");
                opens++;
                return start;
            }));
        Task<Draft?> Open(Func<ReplyStart, bool> approve) =>
            Composition.ThreadDraft(mail, key, (_, _) => throw new InvalidOperationException(), s => Task.FromResult(approve(s)),
                _ => current, CancellationToken.None);
        That(await Open(_ => false) == null && opens == 1, "Cancel a changed To without starting another reply");
        foreach (var saved in new[] { start, new ReplyStart(NewDraft() with { Cc = "cc@example.org" }, true, false),
            new ReplyStart(NewDraft() with { Bcc = "bcc@example.org" }, true, false) })
        {
            start = saved;
            opens = 0;
            var result = await Open(s => (s.Draft.To, s.Draft.Cc, s.Draft.Bcc) == (saved.Draft.To, saved.Draft.Cc, saved.Draft.Bcc));
            That(result != null && opens == 2, "Changed recipients or copies require review and a second scoped read");
        }
        await Fails("conflict", () => Open(s => { start = s with { Draft = s.Draft with { Bcc = "other@example.org" } }; return true; }));
        await Fails("conflict", () => Open(s => { start = s with { Draft = s.Draft with { Body = "Other window" } }; return true; }));
        await Fails("changed", () => Open(s => { start = s with { Draft = s.Draft with { Revision = 1 } }; return true; }));
        var context = new ReplyContext("alias@example.org", true, "Hello");
        var reviewed = new ReplyStart(NewDraft(), true, true, ReplyContext: context);
        start = reviewed;
        opens = 0;
        That(await Open(s => s.ReplyContext == context) != null && opens == 2, "Only the reviewed sender and preview open");
        foreach (var changed in new[] { reviewed with { ReplyContext = context with { Sender = "other@example.org" } },
            reviewed with { ReplyContext = context with { ParentVerified = false } },
            reviewed with { ReplyContext = context with { Preview = "Different" } },
            reviewed with { ReplyContext = null }, reviewed with { RecipientsChanged = false } })
        {
            start = reviewed;
            await Fails("conflict", () => Open(_ => { start = changed; return true; }));
        }
        start = reviewed with { RecipientsChanged = false, ReplyContext = context with { ParentVerified = false } };
        That(await Open(_ => false) == null, "An unverified parent requires review even without a change flag");
        start = reviewed with { ReplyContext = null };
        await Fails("conflict", () => Open(_ => { start = reviewed; return true; }));
        start = new(NewDraft(), true, true);
        opens = 0;
        await Fails("changed", () => Open(_ => { current = false; return true; }));
        That(opens == 1, "Leaving the conversation during review prevents a second read");
    }

    private static async Task ThreadDraftCanceled()
    {
        var key = new ThreadKey("w", "t");
        var draft = NewDraft();
        using var entered = new SemaphoreSlim(0);
        using var release = new ManualResetEventSlim();
        await using var mail = new Mail(new Script()
            .On("threadDraftRows", _ => new DraftPage([new("w", draft.Id, 0, draft.Subject, draft.To, Start, false)], false))
            .On("openThreadDraft", _ =>
            {
                entered.Release();
                release.Wait();
                return new ReplyStart(draft, true, true);
            })
            .On("beginReply", _ => new ReplyStart(draft with { Id = "reply" }, false, false))
            .On("thread", _ => new[] { NewMessage("latest") }));
        var reads = new QuerySlot();
        var source = reads.Start();
        try
        {
            var limit = TimeSpan.FromSeconds(10);
            var pending = Composition.ThreadDraft(mail, key, (_, _) => throw new InvalidOperationException(),
                _ => throw new InvalidOperationException("A late draft stole focus for review"), _ => true, source.Token);
            await entered.WaitAsync().WaitAsync(limit);
            That((await mail.Thread(key).WaitAsync(limit)).Single().Id == "latest", "A pending open leaves refresh independent");
            reads.Cancel();
            var reply = await mail.BeginReply(key.AccountId, ComposeMode.Reply, key.ThreadId).WaitAsync(limit);
            That(reply.Draft.Id == "reply" && !pending.IsCompleted, "Reply can proceed before the canceled read returns");
            release.Set();
            await Canceled(pending);
        }
        finally
        {
            release.Set();
            reads.Finish(source);
        }
    }

    private static Task InboxWidths()
    {
        var regular = new Appearance();
        var compact = regular with { Compact = true };
        That(regular.Layout(390) == InboxLayout.Stacked && regular.Layout(730) == InboxLayout.PreviewBelow &&
            regular.Layout(940) == InboxLayout.SingleLine, "Keep the excerpt readable beside the reader and in a small window");
        That(compact.Layout(690) == InboxLayout.Stacked && compact.Layout(730) == InboxLayout.SingleLine,
            "A person choosing a dense inbox still gets one line where the columns fit");
        return Task.CompletedTask;
    }

    private static async Task Overview()
    {
        var row = new DraftRow("w", "d1", 3, "Quote", "kim@client.example", Start, true, "Hi", HasBcc: true);
        var work = new MailboxOverview(new([row], true),
            new() { ["w"] = new([new("d1", "missing")], [new("d2", "<m2@work.example>", "w")], [new("d1", Start)]) },
            [new("w", "d2", "Terms", Start, "uncertain", "ticket")], new() { ["Files"] = "has:attachment" });
        var response = work;
        var engine = new Recorder(new Script().On("mailboxOverview", _ => response));
        await using var mail = new Mail(engine);
        var scoped = await mail.Overview("w", 20, 40, includePreview: true);
        That(scoped.Drafts.More && scoped.Drafts.Rows.Single() == row && scoped.Outbox.Single() == work.Outbox[0] &&
            scoped.Searches["Files"] == "has:attachment", "The page, preview, ticket and saved search arrive together");
        That(scoped.Delivery["w"] is { Uncertain: [{ DraftId: "d2", InternetId: "<m2@work.example>" }], Earlier: [{ DraftId: "d1", SentAt: Start }] },
            "Uncertain and earlier sends keep their identifiers");

        response = work with { Searches = [], Delivery = new(work.Delivery) { ["h"] = new([new("d1", "conflict")], [], []) },
            Drafts = new([row with { Preview = "" }, row with { AccountId = "h", Preview = "" }], false) };
        var all = await mail.Overview();
        That(all.Delivery["w"].Draft("d1") == "missing" && all.Delivery["h"].Draft("d1") == "conflict",
            "Two drafts with the same ID keep their own account's warning");
        await Canceled(mail.Overview(ct: new CancellationToken(true)));
        That(engine.Calls.Select(call => call.Request.GetRawText()).ToArray() is
            ["""{"op":"mailboxOverview","accountId":"w","limit":20,"offset":40,"includePreview":true}""",
             """{"op":"mailboxOverview","limit":50,"offset":0}"""], "One request per read, with previews only on request");

        foreach (var mixed in new[]
        {
            work with { Drafts = all.Drafts },
            work with { Delivery = all.Delivery },
            work with { Delivery = [] },
            work with { Delivery = new() { ["w"] = new([], [new("d2", "<m2@work.example>", "h")], []) } },
            work with { Outbox = [work.Outbox[0] with { AccountId = "h" }] }
        })
        {
            response = mixed;
            await Fails("wrongAccount", () => mail.Overview("w", includePreview: true));
        }
        response = work;
        await Fails("wrongAccount", () => mail.Overview("w")); // Unrequested preview
        await Fails("wrongAccount", () => mail.Overview(includePreview: true)); // Unscoped saved search
        response = all with { Delivery = work.Delivery };
        await Fails("wrongAccount", () => mail.Overview()); // Draft outside the delivery map
    }

    private static Task QueuedReplies()
    {
        var old = Wire.Decode<Outgoing>("""
            {"ok":true,"data":{"accountId":"w","draftId":"d1","subject":"","due":10,"state":"queued"}}
            """);
        That(old is { ThreadId: null, DoneAfterSend: false, Ticket: "", IsQueuedReply: false }, "Older outbox rows have no filing action");
        var done = Wire.Decode<Outgoing>("""
            {"ok":true,"data":{"accountId":"w","draftId":"d2","subject":"","due":20,"state":"queued",
                "ticket":"receipt","threadId":"t","doneAfterSend":true}}
            """);
        var reply = old with { ThreadId = "t" };
        var notices = Outgoing.ReplyNotices([done, reply with { DraftId = "d3", Due = 30 }, reply,
            reply with { AccountId = "h" }, done with { ThreadId = "other" }], due => due.ToString(CultureInfo.InvariantCulture));
        That(notices.Count == 3 && notices[new("w", "t")] == "2 replies queued · Next 10\nReply queued · 20 · Done after sending" &&
            notices[new("h", "t")] == "Reply queued · 10" && notices[new("w", "other")] == "Reply queued · 20 · Done after sending",
            "The earliest time and filing note belong to their own replies, even with matching thread IDs in other accounts");
        var later = reply with { DraftId = "d3", Due = 30, ToPreview = "later@example.org" };
        notices = Outgoing.ReplyNotices([later, done with { ToPreview = "done@example.org" },
            reply with { AccountId = "h", ToPreview = "home@example.org" },
            reply with { ThreadId = "other", ToPreview = "other@example.org" },
            reply with { ToPreview = "first@example.org,\r\nsecond@example.org" }], due => due.ToString(CultureInfo.InvariantCulture));
        That(notices.Count == 3 && notices[new("w", "t")] ==
            "2 replies queued · Next 10 · To first@example.org, second@example.org\nReply queued · 20 · Done after sending · To done@example.org" &&
            notices[new("h", "t")] == "Reply queued · 10 · To home@example.org" &&
            notices[new("w", "other")] == "Reply queued · 10 · To other@example.org",
            "Each time shows only its own reply's To field, even across matching thread IDs and filing actions");
        That(Outgoing.ReplyNotices([later, reply], _ => "soon")[new("w", "t")] == "2 replies queued · Next soon",
            "A missing recipient never falls back to a later reply");
        var prefix = new string('a', 116) + "🌿";
        var longReply = reply with { ToPreview = prefix + " <kim@example.org>" };
        That(Outgoing.ReplyNotices([longReply], _ => "soon")[new("w", "t")] == $"Reply queued · soon · To {prefix}…" &&
            longReply.RowDetail == $"To {prefix} <kim@example.org>", "A short conversation preview preserves whole characters and leaves Outbox intact");
        Outgoing[] inactive = [old, done with { ThreadId = null }, done with { ThreadId = " " }, done with { AccountId = "" },
            .. new[] { "sending", "submitted", "failed", "uncertain", "unknown" }.Select(state => done with { State = state })];
        That(inactive.All(item => item.FilingNote == "") && Outgoing.ReplyNotices(inactive, _ => "").Count == 0,
            "A new snapshot without a queued reply clears the notice and never promises filing");
        return Task.CompletedTask;
    }

    private static async Task OutboxSignIn()
    {
        static Outgoing Read(string extra = "") => Wire.Decode<Outgoing>(
            """{"ok":true,"data":{"accountId":"w","draftId":"d1","subject":"Quote","due":2000000100,"state":"queued","ticket":"one","threadId":"t","toPreview":"kim@client.example" """ +
            extra + "}}");
        var ready = Read();
        var held = Read(""","needsSignIn":true""");
        That(!ready.NeedsSignIn && !ready.AwaitsSignIn && held.AwaitsSignIn && held with { NeedsSignIn = false } == ready && held != ready,
            "An older payload needs no sign-in, and the flag changes nothing but the display");

        string Waiting(Outgoing item, long now = Start) => item.WaitingText(_ => "soon", now);
        var plain = ready with { ThreadId = null };
        That(Waiting(ready) == "Reply queued · soon" && Waiting(plain) == "Scheduled for soon" && Waiting(plain, plain.Due) == "Waiting to send",
            "Without the flag the open message reads as before");
        long late = ready.Due + 15 * 60;
        That(ready.OverdueLabel(ready.Due + 59) == null && ready.OverdueLabel(ready.Due + 60) == "Reply overdue" &&
            held.OverdueLabel(late) == null && new[] { "sending", "uncertain", "failed", "submitted" }
                .All(state => (ready with { State = state }).OverdueLabel(late) == null),
            "Only queued mail waiting a minute or more without a sign-in hold is overdue");
        That(Waiting(ready, late) == "Reply overdue · soon. Spoke retries automatically while open and online." &&
            Waiting(plain, late) == "Overdue · soon. Spoke retries automatically while open and online." &&
            Waiting(held, late) == "Sign in again to send · Reply queued for soon",
            "Overdue mail keeps the chosen time and explains whether sign-in is needed");
        That(Waiting(held) == "Sign in again to send · Reply queued for soon" &&
            Waiting(held with { ThreadId = null }, held.Due) == "Sign in again to send · Queued for soon", "The chosen time stays next to what holds it up");

        string Queued(Outgoing item, bool scheduled, bool done) => item.QueuedNotice(scheduled, done, _ => "soon");
        That(Queued(ready, false, false) == "Queued." && Queued(ready, false, true) == "Queued · Done after sending." &&
            Queued(ready, true, false) == "Sends soon." && Queued(ready, true, true) == "Sends soon · Done after sending.", "Undo distinguishes queued, scheduled and filed-after-send mail");
        That(Queued(held, false, false) == "Queued. Sign in again to send." && Queued(held, false, true) == "Queued. Sign in again to send · Done after sending." &&
            Queued(held, true, false) == "Queued for soon. Sign in again to send.", "Nothing claims to be sending while the sign-in is missing");
        That(ready.MovedNotice(_ => "soon") == "Sends soon." && (ready with { DoneAfterSend = true }).MovedNotice(_ => "soon") == "Sends soon · Done after sending." &&
            held.MovedNotice(_ => "soon") == "Queued for soon. Sign in again to send.", "A new time makes no promise either");

        var key = new ThreadKey("w", "t");
        var second = held with { DraftId = "d2", Ticket = "two", Due = held.Due + 60 };
        That(Outgoing.ReplyNotices([held], _ => "soon")[key] == "Sign in again to send · Reply queued for soon · To kim@client.example" &&
            Outgoing.ReplyNotices([second, held], _ => "soon")[key] == "Sign in again to send · 2 replies queued, first for soon · To kim@client.example",
            "The open conversation says so too");
        That(Outgoing.ReaderReplies([held], _ => "soon", Start)[key].Item is { } target && target == ready &&
            Outgoing.ReaderReplies([ready], _ => "soon", Start)[key].Item == target, "Losing or regaining the sign-in keeps the same ticket and its actions");

        foreach (var state in new[] { "sending", "uncertain", "failed", "submitted" })
        {
            var item = held with { State = state };
            That(!item.AwaitsSignIn && Outgoing.ReplyNotices([item], _ => "soon").Count == 0, state + " is never replaced by a sign-in message");
        }

        var engine = new Recorder(new Script()
            .On("cancelSend", _ => NewDraft())
            .On("rescheduleSend", r => held with { Due = r.GetProperty("until").GetInt64(), Ticket = "two" }));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, held, NewDraft(), () => Start);
        That(undo.Offered && undo.Matches(ready), "Undo still recognizes its ticket");
        That(await mail.RescheduleSend(held, Start + 900) is { AwaitsSignIn: true, Ticket: "two" }, "A held message can still be moved");
        await mail.CancelSend(held);
        That(engine.Calls.Length == 2 && engine.Calls.All(call => !call.Request.GetRawText().Contains("needsSignIn")), "No request carries the flag");
    }

    private static async Task OutboxRecipients()
    {
        static Outgoing Read(string extra = "") => Wire.Decode<Outgoing>(
            """{"ok":true,"data":{"accountId":"w","draftId":"d1","subject":"Quote","due":2000000100,"state":"queued","ticket":"one","threadId":"t" """ +
            extra + "}}");
        var old = Read();
        var oldDone = old with { DoneAfterSend = true };
        That(old is { ToPreview: null, ToLine: "", RowDetail: "" } && oldDone.RowDetail == "Done after sending",
            "An older engine gives the same row as before");
        foreach (var blank in new[] { "null", "\"\"", "\" \"", "\"\\r\\n\"" })
        {
            var read = Read(",\"toPreview\":" + blank);
            That(read is { ToLine: "", RowDetail: "" } && (read with { DoneAfterSend = true }).RowDetail == oldDone.RowDetail,
                "A blank recipient adds nothing: " + blank);
        }

        var kim = Read(""","toPreview":"kim@client.example" """);
        var lee = kim with { DraftId = "d2", Ticket = "two", ToPreview = "lee@client.example,\r\nana@client.example" };
        That(kim.RowDetail == "To kim@client.example" && lee.RowDetail == "To lee@client.example, ana@client.example" &&
            kim.Subject == lee.Subject && kim.Due == lee.Due, "Two messages with one subject and time are told apart, each on one line");
        That((kim with { DoneAfterSend = true }).RowDetail == "Done after sending · To kim@client.example", "The filing note stays ahead of the address");
        That(new[] { "sending", "uncertain", "failed", "submitted" }.All(state =>
            (kim with { State = state, DoneAfterSend = true }).RowDetail == kim.ToLine), "Other states show the recipient without promising filing");
        That(!kim.ToString().Contains("kim@") && Outgoing.ReplyNotices([kim, lee], _ => "soon")[new("w", "t")] ==
            "2 replies queued · Next soon · To kim@client.example", "Tied times keep the first recipient and logs stay redacted");

        // Each request names its own account, draft and ticket. The displayed address neither goes out nor picks the message.
        var engine = new Recorder(new Script()
            .On("cancelSend", r => NewDraft() with { Id = r.GetProperty("draftId").GetString()! })
            .On("sendState", _ => "queued")
            .On("rescheduleSend", r => kim with { Due = r.GetProperty("until").GetInt64(), Ticket = "three", ToPreview = null }));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, kim, NewDraft(), () => Start);
        That(undo.Matches(kim with { ToPreview = null }) && undo.Matches(kim with { ToPreview = lee.ToPreview }) &&
            !undo.Matches(lee with { ToPreview = kim.ToPreview }), "Undo recognizes its message by ticket, whatever address is shown");
        await mail.CancelSend(lee);
        await mail.SendState(kim);
        That((await mail.RescheduleSend(kim, Start + 900)).Ticket == "three", "A new time does not depend on the displayed address");
        That(engine.Calls.Select(call => call.Request.GetRawText()).ToArray() is
            ["""{"op":"cancelSend","accountId":"w","draftId":"d2","ticket":"two"}""",
             """{"op":"sendState","accountId":"w","draftId":"d1","ticket":"one"}""",
             """{"op":"rescheduleSend","accountId":"w","draftId":"d1","ticket":"one","until":2000000900}"""], "No request carries the address");
    }

    private static async Task OutboxSenders()
    {
        static Outgoing Read(string extra = "") => Wire.Decode<Outgoing>(
            """{"ok":true,"data":{"accountId":"w","draftId":"d1","subject":"Quote","due":2000000100,"state":"queued","ticket":"one","threadId":"t","toPreview":"kim@client.example" """ +
            extra + "}}");
        var old = Read();
        That(old is { FromPreview: null, FromLine: "", RowDetail: "To kim@client.example" }, "An unknown sender leaves the row as before");
        foreach (var blank in new[] { "null", "\"\"", "\" \"", "\"\\r\\n\"" })
            That(Read(",\"fromPreview\":" + blank) is { FromLine: "", RowDetail: "To kim@client.example" }, "A blank sender adds nothing: " + blank);

        var sales = Read(""","fromPreview":"sales@work.example" """);
        var help = sales with { FromPreview = " help@work.example\r\n" };
        That(sales.RowDetail == "To kim@client.example · From sales@work.example" &&
            help.RowDetail == "To kim@client.example · From help@work.example" && sales != help,
            "Two aliases with one recipient, subject and time are told apart, and a changed alias updates the row");
        That(old with { FromPreview = sales.FromPreview } == sales, "The address changes no other field, including account and due time");
        That((sales with { DoneAfterSend = true }).RowDetail == "Done after sending · To kim@client.example · From sales@work.example" &&
            (sales with { ToPreview = null }).RowDetail == "From sales@work.example", "The note and recipient come first, and either address can be missing");
        That(new[] { "sending", "uncertain", "failed", "submitted" }.All(state => (sales with { State = state }).RowDetail == sales.RowDetail),
            "Every delivery state shows the sender");

        // The conversation shows the sender of the reply it describes, and only that one.
        var key = new ThreadKey("w", "t");
        string Notice(params Outgoing[] items) => Outgoing.ReaderReplies(items, _ => "soon", Start)[key].Text;
        That(!sales.ToString().Contains("sales@") && Notice(sales) == "Reply queued · soon · To kim@client.example · From sales@work.example" &&
            Notice(help) == "Reply queued · soon · To kim@client.example · From help@work.example",
            "The conversation names the exact alias on one line, and logs stay redacted");
        That(Notice(old) == "Reply queued · soon · To kim@client.example" && Notice(sales with { Ticket = " " }) == Notice(old),
            "A missing sender, or one without a ticket, is left out");
        var next = help with { DraftId = "d2", Ticket = "two", Due = sales.Due + 60, ToPreview = "lee@client.example" };
        That(Notice(next, sales) == "2 replies queued · Next soon · To kim@client.example · From sales@work.example" &&
            Notice(next, old) == "2 replies queued · Next soon · To kim@client.example",
            "The first reply never borrows the sender of a later one");
        That(Notice(next with { DoneAfterSend = true }, sales) == "Reply queued · soon · To kim@client.example · From sales@work.example\n" +
            "Reply queued · soon · Done after sending · To lee@client.example · From help@work.example",
            "Replies on separate lines keep their own recipient and sender");
        That(Notice(sales, help with { AccountId = "h" }, next with { ThreadId = "other" }) == Notice(sales),
            "Another mailbox or conversation never supplies the sender");
        That(Notice(sales with { ToPreview = new string('a', 200) }) == $"Reply queued · soon · To {new string('a', 117)}… · From sales@work.example",
            "A long recipient list is cut before the sender, which stays whole");
        Outgoing? Target(Outgoing item) => Outgoing.ReaderReplies([item], _ => "soon", Start).GetValueOrDefault(key).Item;
        That(Target(sales) == old && Target(help) == old && Target(sales with { ToPreview = null }) == null,
            "A sender's address neither changes, enables nor disables a conversation's actions");

        var saved = NewDraft() with { ThreadId = "t" };
        var engine = new Recorder(new Script()
            .On("cancelSend", _ => saved)
            .On("rescheduleSend", r => help with { Due = r.GetProperty("until").GetInt64(), Ticket = "two" })
            .On("openDraft", _ => saved)
            .On("identity", _ => "actual@work.example"));
        await using var mail = new Mail(engine);
        That(new SendUndo(mail, sales, saved, () => Start) is var undo && undo.Matches(help) && undo.Matches(old),
            "Undo recognizes its message by ticket, whatever sender is shown");
        await mail.CancelSend(sales);
        await mail.RescheduleSend(sales, Start + 900);
        That(await sales.RestoredSender(mail, saved, () => true) == "actual@work.example", "A reopened reply uses the saved identity, not the address shown");
        That(engine.Calls.Length == 4 && engine.Calls.All(call => !call.Request.GetRawText().Contains("sales@")), "No request carries the displayed sender");
    }

    private static Task GroupedPages()
    {
        var groups = new ResultGroups<(string Heading, int Version)>();
        var events = new List<(NotifyCollectionChangedAction Action, int Count)>();
        groups.CollectionChanged += (_, e) => events.Add((e.Action, groups.Count));
        void Update(params (string Heading, int Version)[] page) => groups.Update(page, g => g.Heading);
        Update();
        Update(("Today", 1), ("Yesterday", 1), ("October", 1));
        That(events is [(NotifyCollectionChangedAction.Reset, 3)] && groups.Select(g => g.Heading).SequenceEqual(["Today", "Yesterday", "October"]),
            "The initial page publishes every group together, in order");
        events.Clear();
        Update(("Today", 2), ("Yesterday", 2), ("October", 2));
        That(events.Count == 0 && groups.All(g => g.Version == 1), "A refresh keeps existing groups for row updates");
        Update(("Today", 2), ("October", 2), ("September", 2));
        That(events is [(NotifyCollectionChangedAction.Remove, 2), (NotifyCollectionChangedAction.Add, 3)] &&
            groups[1] == ("October", 1), "Only the removed and appended groups change");
        events.Clear();
        groups.Clear();
        That(groups.Count == 0 && events is [(NotifyCollectionChangedAction.Reset, 0)], "Editing immediately empties the bound view");
        Update(("Today", 3));
        That(groups is [("Today", 3)] && events.Count == 2, "A new query can reuse a heading without its old rows");
        return Task.CompletedTask;
    }

    // A late scroll after Done or Undo must not carry the row away.
    private static Task RowPlace()
    {
        That(Listing.VisibleTop(218, 60, 500) == 218, "Opening Undo leaves a visible row in place");
        That(Listing.VisibleTop(450, 60, 500) == 440, "A clipped row moves up just enough to fit");
        That(Listing.VisibleTop(450, 60, 42) == 0 && Listing.VisibleTop(-12, 60, 500) == 0,
            "The top stays visible even when the entire row cannot fit");
        That(!Listing.NearViewport(-16806.9, 590) && !Listing.NearViewport(15000, 590) &&
            !Listing.NearViewport(0, 0) && Listing.NearViewport(-16, 590) && Listing.NearViewport(601, 590),
            "Only measure a grouped row after the list has brought its container close to the viewport");
        That(Listing.Offset(326, 2000, 12, 218) == 120, "A row that went up by 206 comes back down");
        That(Listing.Offset(0, 2000, 218, 12) == 206, "A row that went down comes back up");
        That(Listing.Offset(120, 2000, 218, 218) == null && Listing.Offset(120, 2000, 218.3, 218) == null,
            "A row in its place does not scroll the list");
        That(Listing.Offset(50, 2000, 12, 218) == 0 && Listing.Offset(0, 2000, 12, 218) == null,
            "The start of the list is the limit");
        That(Listing.Offset(1950, 2000, 218, 12) == 2000 && Listing.Offset(2000, 2000, 218, 12) == null &&
            Listing.Offset(0, 0, 218, 12) == null, "The end of the list is the limit");
        return Task.CompletedTask;
    }

    // The list keeps focus and scroll position only on rows that are not replaced.
    private static Task InPlace()
    {
        var shown = new ObservableCollection<(string Id, int Version)> { ("a", 1), ("b", 1), ("c", 1), ("d", 1) };
        var changes = new List<NotifyCollectionChangedAction>();
        shown.CollectionChanged += (_, e) => changes.Add(e.Action);
        void Update(params (string Id, int Version)[] next)
        {
            changes.Clear();
            Listing.Update(shown, next, r => r.Id, (a, b) => a == b);
            That(shown.SequenceEqual(next), "The list ends as " + string.Join(' ', next));
        }
        Update(("a", 1), ("b", 1), ("c", 1), ("d", 1));
        That(changes.Count == 0, "Nothing changed, nothing happens");
        Update(("a", 1), ("b", 2), ("c", 1), ("d", 1));
        That(changes is [NotifyCollectionChangedAction.Replace], "One row changed");
        Update(("a", 1), ("c", 1), ("d", 1));
        That(changes is [NotifyCollectionChangedAction.Remove], "One row left");
        Update(("new", 1), ("a", 1), ("c", 1), ("d", 1));
        That(changes is [NotifyCollectionChangedAction.Add], "One row arrived");
        Update(("d", 2), ("new", 1), ("a", 1), ("c", 1));
        That(!changes.Contains(NotifyCollectionChangedAction.Reset) && changes.Count <= 3, "A new reply moves its conversation to the top");
        Update(("x", 1), ("c", 1), ("y", 1));
        Update();
        var page = Enumerable.Range(0, 200).Select(i => (Id: i.ToString(), Version: 1)).ToArray();
        Update(page);
        foreach (int at in new[] { 0, 1, 98, 198, 199 })
        {
            var shorter = page.Where((_, i) => i != at).ToArray();
            Update(shorter);
            That(changes is [NotifyCollectionChangedAction.Remove], "Archive changes only the requested row");
            Update(page);
            That(changes is [NotifyCollectionChangedAction.Add], "Undo inserts only the requested row");
            shorter[^1].Version++;
            Update(shorter);
            That(changes is [NotifyCollectionChangedAction.Remove, NotifyCollectionChangedAction.Replace],
                "Removing a row also refreshes changed neighbours");
            Update(page);
            That(changes.Count == 2 && changes.Contains(NotifyCollectionChangedAction.Replace),
                "Restoring an earlier version refreshes changed neighbours");
        }
        Update();
        return Task.CompletedTask;
    }

    private static Task Labels()
    {
        Account At(string id, string email) => Work with { Id = id, Email = email };
        That(Mailboxes.PickerProvider(Work) == "Outlook" && Mailboxes.PickerProvider(Home) == "Gmail",
            "Custom domains show the connected provider in the account picker");
        That(Mailboxes.PickerProvider(Work with { Email = "sam@Outlook.com" }) == null &&
            Mailboxes.PickerProvider(Work with { Email = "sam@outlook.jp" }) == null &&
            Mailboxes.PickerProvider(Home with { Email = "sam@GMAIL.COM" }) == null &&
            Mailboxes.PickerProvider(Work with { Sample = true }) == null &&
            Mailboxes.PickerProvider(Home with { Provider = "imap" }) == null,
            "The picker skips obvious providers, samples and unrelated connections");
        That(Mailboxes.Labels([Work, Home]) is var plain && plain["w"] == "work" && plain["h"] == "home", "The shortest part that differs");
        var same = Mailboxes.Labels([At("a", "alex@gmail.com"), At("b", "studio@gmail.com")]);
        That(same["a"] == "alex" && same["b"] == "studio", "Two mailboxes at one provider");
        var mixed = Mailboxes.Labels([At("a", "alex@gmail.com"), At("b", "alex@gmail.example"), At("c", "alex@work.example")]);
        That(mixed["a"] == "gmail.com" && mixed["b"] == "gmail.example", "Domains that start the same");
        var hard = Mailboxes.Labels([At("a", "alex@gmail.com"), At("b", "studio@gmail.com"), At("c", "alex@work.example")]);
        That(hard["a"] == "alex@gmail.com" && hard.Values.Distinct().Count() == 3, "The whole address when no part is enough");
        That(Mailboxes.Labels([]).Count == 0, "No mailboxes");
        var sample = Mailboxes.Labels([Work with { Sample = true, Id = "work" }, Home with { Sample = true, Id = "personal" }]);
        That(sample["work"] == "Work" && sample["personal"] == "Personal", "Sample mailboxes have the same labels on each device");
        var compact = Mailboxes.CompactLabels(new Dictionary<string, string>
        {
            ["a"] = "brightwater-accounts-team", ["b"] = "brightwater-billing-team",
            ["c"] = "Work", ["d"] = "a1234e\u0301abcdefghi"
        });
        That(compact["a"] == "…accounts…" && compact["b"] == "…billing…",
            "A long common prefix and suffix keep the part that distinguishes the two accounts");
        var prefix = Mailboxes.CompactLabels(new Dictionary<string, string>
        {
            ["a"] = "accounts-central-studio", ["b"] = "accounts-central-studio-studio"
        });
        That(prefix["a"] != prefix["b"], "One mailbox name may contain the entire other name");
        That(compact["c"] == "Work" && compact["d"].StartsWith("a1234e\u0301…", StringComparison.Ordinal),
            "Short labels and combining characters stay intact");
        var teams = Mailboxes.Labels([
            At("a", "brightwater-accounts-team@example.org"), At("b", "brightwater-billing-team@example.org"),
            At("c", "northwind-ACCOUNTS-team@example.org"), At("d", "northwind-BILLING-team@example.org")
        ]);
        var distinct = Mailboxes.CompactLabels(teams);
        That(teams.All(pair => distinct[pair.Key] == pair.Value),
            "Keep the full labels when two teams would both shorten to accounts and billing, even with different casing");

        static string Fit(string address, int width, params string[] others) => Mailboxes.FitAddress(address, [address, .. others],
            text => new System.Globalization.StringInfo(text).LengthInTextElements <= width);
        That(Fit("sam@work.example", 16, "sam@home.example") == "sam@work.example", "Show the whole address when it fits");
        That(Fit("sam@work.example", 12, "sam@home.example") == "sam@wo…ample", "A narrow sidebar keeps both ends of the address");
        const string bills = "brightwater-billing-team@example.org", books = "brightwater-accounts-team@example.org";
        That(Fit(books, 17, bills) == "brightwater-a…org" && Fit(bills, 17, books) == "brightwater-b…org",
            "The cut moves to keep two similar addresses apart");
        That(Fit(books, 14, bills) == "brightwater-a…", "Telling two mailboxes apart matters more than the end of the address");
        That(Fit(books, 6, bills) == "bri…rg" && Fit("sam@work.example", 12, "SAM@work.example") == "sam@wo…ample",
            "Keep both ends when no cut can tell the mailboxes apart");
        That(Fit("a1234e\u0301abcdefghi@x.example", 13) == "a1234e\u0301…xample", "An accent stays with its letter");
        That(Fit("sam@work.example", 0) == "sam@work.example", "With no room at all the control trims the address");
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

        // Opening the form and changing one box must not change the rest of the search.
        void Reads(string typed, SearchFilters expected, string rewritten)
        {
            var parsed = SearchFilters.Parse(typed);
            That(parsed == expected, $"Form for {typed}: {parsed}");
            That(parsed.ToQuery() == rewritten, $"Query for {typed}: {parsed.ToQuery()}");
            That(SearchFilters.Parse(rewritten) == expected, $"Reopened {rewritten}");
        }
        DateOnly june = new(2026, 6, 1), july = new(2026, 7, 1);
        foreach (var dates in new[]
        {
            "after:2026-06-01 after:2026-01-01 before:2026-07-01 before:2026-12-01",
            "before:2026-12-01 after:2026-01-01 before:2026-07-01 since:2026-06-01"
        }) Reads(dates, new(After: june, Before: july), "after:2026-06-01 before:2026-07-01");
        Reads("date:2026-06-01", new(After: june, Before: june.AddDays(1)), "after:2026-06-01 before:2026-06-02");
        Reads("date:2026-06-01 date:2026-07-01", new(After: july, Before: june.AddDays(1)), "after:2026-07-01 before:2026-06-02");
        Reads("date:9999-12-31 after:2026-6-1", new(Words: "date:9999-12-31 after:2026-6-1"), "date:9999-12-31 after:2026-6-1");
        Reads("Sender:kim recipient:sam HAS:attachments", new(From: "kim", To: "sam", Attachment: true),
            "from:\"kim\" to:\"sam\" has:attachment");
        Reads("sender:kim from:lee has:Attachment", new(From: "kim", Words: "from:lee has:Attachment"),
            "from:\"kim\" from:lee has:Attachment");
        foreach (var kept in new[]
        {
            "in:archive folder:sent label:\"Big  Clients\" label:b file:plan project:x", "\"two  spaces\" re:\"a  b\"",
            "from: from:\"\" from:\" kim\" subject:\"  \"", "\"\"", "a\"b from:c", "\"never closed is:unread"
        }) Reads(kept, new(Words: kept), kept);
        Reads("subject:\"re:  plan\" from:Kim\" Lee\"", new(From: "Kim Lee", Subject: "re:  plan"), "from:\"Kim Lee\" subject:\"re:  plan\"");
        Reads("\"is:unread\" \"from:kim lee\"", new(From: "kim lee", Unread: true), "from:\"kim lee\" is:unread");
        That((SearchFilters.Parse("label:\"Big  Clients\" after:2026-06-01 after:2026-01-01 \"never closed") with { Unread = true }).ToQuery() ==
            "after:2026-06-01 is:unread label:\"Big  Clients\" \"never closed", "Unread is added to the whole search");

        const string literal = "from:maya  \"is:related\" flight receipts is:unread";
        That(!SearchFilters.Parse(literal).Related && SearchFilters.Parse("IS:RELATED " + literal).Related, "Only bare related is a flag");
        That(SearchFilters.ToggleRelated(literal) == "is:related " + literal, "Related keeps typed spacing");
        That(SearchFilters.ToggleRelated("IS:related is:related " + literal) == literal, "Remove repeated flags without clearing other filters");
        Reads("is:related flight receipts", new(Words: "flight receipts", Related: true), "is:related flight receipts");
        That(SearchFilters.WithoutFlags("is:related \"is:related\"") == "\"is:related\"", "Keep quoted related");
        That(SearchFilters.WithoutFlags("has:attachments IS:starred is:unread is:unread") == "", "Only flags");
        That(SearchFilters.WithoutFlags("subject:\"is:unread\" is:STARRED") == null, "No matching flags");
        That(SearchFilters.WithoutFlags("is:unread from:Kim  subject:\"two  words\" has:attachment before:") ==
            "from:Kim  subject:\"two  words\" before:", "Clearing flags keeps other terms");
        That(SearchFilters.WithoutFlags("has:attachments \"unfinished is:unread") ==
            "\"unfinished is:unread", "Open quote keeps apparent flag");
        var distant = SearchFilters.Parse("after:1800-01-01 before:2026-07-01 \"never closed").WithDatesIn(june, july);
        That(distant == new SearchFilters(Before: july, Words: "after:1800-01-01 \"never closed"), "A date outside the calendar stays as text");
        That(new SearchFilters(After: june, Before: july).WithDatesIn(june, july) == new SearchFilters(After: june, Before: july),
            "Both ends of the calendar are available");
        That(new SearchFilters(Before: june.AddDays(-1)).WithDatesIn(june, july).ToQuery() == "before:2026-05-31", "An early end is not moved later");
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
        private readonly List<string> synced = [];
        public readonly List<Outgoing> Outbox = [];
        public int Schedules;
        public int Refreshes;
        public bool ScheduleUnavailable;
        public readonly Dictionary<string, long> DeliveryHolds = [];
        public Func<string, SyncPage> Sync = _ => new(false, 0);
        public long? RetryAfter;
        public long? InboxCheckedAt;
        public readonly Mail Mail;
        public readonly SyncPump Pump;

        public Provider(Func<Account, CancellationToken, Task<string>>? token = null)
        {
            Mail = new(new Script()
                .On("sync", r =>
                {
                    var id = Field<string>(r, "accountId");
                    That(Field<string>(r, "token") == "token " + id, "Each account syncs with its own token");
                    // A scripted page can move the shared clock and queue deliveries.
                    lock (synced)
                    {
                        synced.Add(id);
                        var page = Sync(id);
                        Outbox.RemoveAll(o => o.AccountId == id && o.Due <= Clock.Now);
                        return page;
                    }
                })
                .On("deliverySchedule", _ =>
                {
                    lock (synced)
                    {
                        Schedules++;
                        if (ScheduleUnavailable) throw new MailException("unavailable");
                        return Outbox.Where(o => o.State == "queued").GroupBy(o => o.AccountId)
                            .ToDictionary(g => g.Key, g => Math.Max(g.Min(o => o.Due), DeliveryHolds.GetValueOrDefault(g.Key)));
                    }
                })
                .On("status", _ => new { conflicts = Array.Empty<object>(), failed = 0, incomplete = false, localAI = false,
                    offline = false, pending = 0, retryAfter = RetryAfter, inboxCheckedAt = InboxCheckedAt }));
            Pump = new(Mail, token ?? ((account, _) => Task.FromResult("token " + account.Id)), Clock);
        }

        public async Task<string> Tick(long seconds, Account[]? accounts = null)
        {
            Clock.Now += seconds;
            synced.Clear();
            await Pump.Run(accounts ?? [Work, Home, Sample], () => { Refreshes++; return Task.CompletedTask; }, default);
            return string.Join(' ', synced);
        }
    }

    // Independent mailboxes can start in either order. Keep exact order checks for delivery handoffs.
    private static bool SamePulls(string actual, string expected) =>
        actual.Split(' ').Order(StringComparer.Ordinal).SequenceEqual(expected.Split(' ').Order(StringComparer.Ordinal));

    // The window stays in front the whole time and no mailbox is selected. Only the timer calls.
    private static async Task SyncProgress()
    {
        var provider = new Provider();
        That(!provider.Pump.ReplySnapshot()("w"), "Wait for the initial inbox check");
        That(SamePulls(await provider.Tick(0), "w h"), "Connected accounts sync, sample mail never does");
        That(provider.Pump.ReplySnapshot()("w"), "A completed inbox check is recent");
        var background = new Provider();
        background.Pump.Interval = TimeSpan.FromMinutes(5);
        await background.Tick(0);
        That(await background.Tick(61) == "" && !background.Pump.ReplySnapshot()("w"), "Wait for the next background refresh");
        background.Sync = _ => throw new MailException("unavailable");
        await background.Tick(240);
        That(background.Pump.ReplySnapshot()("w"), "A failed attempt still allows local offline reminders");
        That(await provider.Tick(5) == "", "Quiet until the next interval");
        provider.Outbox.Add(new("h", "d1", "Quote", Start + 15, "queued"));
        That(await provider.Tick(5) == "", "Not due yet");
        var prior = provider.Pump.ReplySnapshot();
        That(await provider.Tick(5) == "h" && provider.Outbox.Count == 0, "Due mail leaves on the next tick");
        That(!prior("h") && prior("w") && provider.Pump.ReplySnapshot()("h"), "A new check invalidates only that mailbox");
        That(await provider.Tick(30) == "", "Still inside the interval");
        That(await provider.Tick(20) == "w", "The other mailbox keeps its own schedule");
        That(await provider.Tick(20) == "h", "Each mailbox refreshes every minute");
        provider.Sync = _ => new(true, 1);
        That(SamePulls(await provider.Tick(60), "w w w h h h"), "Three pages per mailbox");
        That(SamePulls(await provider.Tick(5), "w w w h h h"), "A long first sync continues soon");
        provider.Sync = _ => new(false, 0);
        await provider.Tick(5);
        provider.Pump.Request();
        That(SamePulls(await provider.Tick(1), "w h"), "Refresh does not wait for the interval");
        That(await provider.Tick(60, [Home]) == "h", "A removed account is not used");
    }

    private static async Task SyncReadBudget()
    {
        var page = Wire.Decode<SyncPage>("""{"ok":true,"data":{"more":false,"changed":0,"incomplete":true,"resumeAt":2000000015}}""");
        That(!page.More && page.Incomplete && page.ResumeAt == Start + 15, "The wire keeps the unfinished page and its deadline");
        var provider = new Provider { Sync = id => id == "h" ? page : new(false, 0) };
        That(SamePulls(await provider.Tick(0), "w h") && provider.Refreshes == 1, "Show incomplete coverage even without new rows");
        That(provider.Pump.Problem("h") == null && provider.Pump.PausedUntil("h") == null, "Local pacing is not a provider error");
        That(await provider.Tick(14) == "", "No read before the budget resets");
        provider.Sync = _ => new(false, 0);
        That(await provider.Tick(1) == "h" && provider.Refreshes == 2, "Only Gmail resumes and clears unfinished coverage");
        That(await provider.Tick(45) == "w" && await provider.Tick(15) == "h", "Both accounts keep their regular intervals");

        provider = new Provider { Sync = id => id == "h" ? page with { ResumeAt = Start + 90 } : new(false, 0) };
        await provider.Tick(0);
        provider.Outbox.Add(new("h", "d1", "Quote", Start + 5, "queued"));
        That(await provider.Tick(5) == "h" && provider.Outbox.Count == 0, "Due mail can leave during read pacing");
        That(await provider.Tick(55) == "w" && await provider.Tick(5) == "", "Only Gmail waits beyond the usual interval");
        provider.Pump.Request();
        That(SamePulls(await provider.Tick(1), "w h"), "An explicit refresh can still run");
    }

    private static async Task SyncBackOff()
    {
        var provider = new Provider();
        provider.Sync = id => id == "w" ? throw new MailException("offline") : new(false, 0);
        That(SamePulls(await provider.Tick(0), "w h"), "One failing mailbox does not stop the other");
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

    private static async Task MailboxNotes()
    {
        var outlook = new MailStatus(0, false, false, false, 0, null, LastSyncedAt: Start, InboxCheckedAt: Start - 3600);
        var gmail = outlook with { Offline = true, InboxCheckedAt = null };
        bool refused = true, readable = true;
        var engine = new Recorder(new Script()
            .On("sync", _ => new SyncPage(false, 0))
            .On("status", r => !readable ? throw new MailException("unavailable")
                : Field<string>(r, "accountId") == Work.Id ? outlook : gmail));
        await using var mail = new Mail(engine);
        var clock = new Clock(Start);
        var pump = new SyncPump(mail, (a, _) => refused && a == Work
            ? throw new MailException("unauthorized") : Task.FromResult("token"), clock);
        Task Tick(Account work) => pump.Run([work, Home, Sample], () => Task.CompletedTask, default);
        await Tick(Work);
        engine.Clear();
        var replacement = Work with { };
        That(pump.MailboxNote(Work) == "Sign in again\n" + outlook.LastSyncNote(Work, Start, CultureInfo.CurrentCulture) &&
            pump.MailboxNote(Home) == "Offline\n" + gmail.LastSyncNote(Home, Start, CultureInfo.CurrentCulture),
            "Outlook keeps its earlier Inbox check after a refusal. Offline Gmail shows only its own last sync");
        That(pump.MailboxNote(replacement) == null && pump.MailboxNote(Aliased) == null &&
            new Provider().Pump.MailboxNote(Work) == null && engine.Calls.Length == 0,
            "Opening the menu makes no calls and cannot reuse another mailbox or store's status");

        refused = false;
        clock.Now += 60;
        outlook = outlook with { InboxCheckedAt = clock.Now };
        await Tick(Work);
        That(pump.MailboxNote(Work) == outlook.LastSyncNote(Work, clock.Now, CultureInfo.CurrentCulture),
            "A successful check with no new messages clears the sign-in warning");
        readable = false;
        clock.Now += 60;
        await Tick(replacement);
        That(pump.MailboxNote(replacement) == null, "A failed status read cannot recover the previous mailbox's check");
    }

    private static async Task MailboxSignIn()
    {
        var imap = new Account("i", "imap", "sam@archive.example", "Sam", [], "", false);
        Account[] accounts = [Home, Work, imap, Sample];
        var status = new MailStatus(0, false, false, false, 0, null);
        string? problem = "unauthorized";
        var engine = new Recorder(new Script()
            .On("sync", r => Field<string>(r, "accountId") == Home.Id ? throw new MailException("offline")
                : problem != null ? throw new MailException(problem) : new SyncPage(false, 0))
            .On("syncStandard", _ => new SyncPage(false, 0, OutgoingError: "smtpLogin"))
            .On("status", _ => status));
        await using var mail = new Mail(engine);
        var pump = new SyncPump(mail, (_, _) => Task.FromResult("fixture"), new Clock(Start));
        Task Tick() => pump.Run(accounts, () => Task.CompletedTask, default);
        var targets = new List<Account>();
        Task SignIn(Account target)
        {
            targets.Add(target);
            return Task.CompletedTask;
        }

        await Tick();
        engine.Clear();
        var outlook = pump.MailboxSignIn(Work, SignIn) ?? throw new InvalidOperationException("Missing Outlook sign-in");
        var outgoing = pump.MailboxSignIn(imap, SignIn) ?? throw new InvalidOperationException("Missing SMTP sign-in");
        That(pump.MailboxSignIn(Home, SignIn) == null && pump.MailboxSignIn(Sample, SignIn) == null &&
            pump.MailboxSignIn(Work with { }, SignIn) == null && targets.Count == 0 && engine.Calls.Length == 0,
            "Opening the picker does nothing. Offline, sample and replacement rows have no sign-in action");

        await outlook(pump, [Home, imap]);
        await outlook(pump, [Home, Work with { }]);
        await outlook(pump, [Work with { Email = "other@work.example" }]);
        await outlook(pump, [Work with { Provider = "gmail" }]);
        await outlook(new Provider().Pump, accounts);
        That(targets.Count == 0, "A removed account, reused ID, new account instance or another store invalidates the command");
        await outlook(pump, accounts);
        await outgoing(pump, accounts);
        That(targets.Count == 2 && ReferenceEquals(targets[0], Work) && ReferenceEquals(targets[1], imap),
            "Each explicit command passes only its original account to sign-in");

        problem = "addressChanged";
        status = status with { AddressChange = new(Work.Id, Work.Email, "new@work.example", "review", Start + 60) };
        pump.Request();
        await Tick();
        await outlook(pump, accounts);
        That(targets.Count == 2 && pump.Problem(Work.Id) == "addressChanged" && pump.MailboxSignIn(Work, SignIn) == null &&
            pump.MailboxNote(Work) == "Review address in Settings", "An address review takes priority over signing in again");

        problem = null;
        status = status with { AddressChange = null };
        pump.Request();
        await Tick();
        await outlook(pump, accounts);
        That(targets.Count == 2 && pump.Problem(Work.Id) == null && pump.MailboxSignIn(Work, SignIn) == null,
            "A successful background check retires the command even in an open menu");
    }

    private static async Task SettingsReconnect()
    {
        Account[] accounts = [Home, Work];
        bool refused = true;
        var provider = new Provider((account, _) => account == Work && refused
            ? throw new MailException("unauthorized") : Task.FromResult("token " + account.Id));
        var pump = provider.Pump;
        await provider.Tick(0, accounts);
        var initial = new MailStatus(1, true, false, true, 2, null, InboxCheckedAt: Start - 3_600);
        var home = initial with { Offline = false };
        var outlook = new SyncPump.MailboxConnection(pump, Work, initial, reviewingAddress: false);
        var gmail = new SyncPump.MailboxConnection(pump, Home, home, reviewingAddress: false);
        That(outlook.Read(pump, accounts) == (new MailException("unauthorized").Message, true, initial) &&
            gmail.Read(pump, accounts) == ("Connected", false, home), "Only the refused Outlook mailbox needs sign-in");

        pump.Request();
        That(outlook.Read(pump, accounts)?.NeedsSignIn == true, "A request alone does not clear the failure");
        await provider.Tick(1, accounts);
        That(outlook.Read(pump, accounts)?.NeedsSignIn == true, "A refused retry still needs sign-in");

        refused = false;
        provider.InboxCheckedAt = Start + 2;
        provider.Sync = id => id == Home.Id ? throw new MailException("denied") : new(false, 0);
        pump.Request();
        await provider.Tick(1, accounts);
        var recovered = new MailStatus(0, false, false, false, 0, null, InboxCheckedAt: Start + 2);
        That(provider.Refreshes == 0 && outlook.Read(pump, accounts) == ("Connected", false, recovered) &&
            gmail.Read(pump, accounts) is { NeedsSignIn: true } failed && failed.Note == new MailException("denied").Message,
            "With no changed mail, the same Settings rows show recovery and the other mailbox's new failure");
        That(outlook.Read(pump, [Home, Work with { }]) == null && outlook.Read(new Provider().Pump, accounts) == null,
            "A replacement mailbox or store cannot update an old Settings row");
        var review = new SyncPump.MailboxConnection(pump, Work, recovered, reviewingAddress: true);
        provider.InboxCheckedAt = Start + 62;
        pump.Request();
        await provider.Tick(60, accounts);
        var latest = recovered with { InboxCheckedAt = Start + 62 };
        That(outlook.Read(pump, accounts) == ("Connected", false, latest),
            "The time advances even when the connection and message count stay the same");
        That(review.Read(pump, accounts) == ("New address to review", false, latest), "Sync cannot dismiss an address review");

        // A hanging Gmail prompt must not keep a recovered Outlook timestamp stale.
        var gmailKey = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        var checkedOutlook = new TaskCompletionSource<long?>(TaskCreationOptions.RunContinuationsAsynchronously);
        var blocked = new Provider((a, _) => a == Home ? gmailKey.Task : Task.FromResult("token " + a.Id));
        var open = new SyncPump.MailboxConnection(blocked.Pump, Work, initial, reviewingAddress: false);
        blocked.InboxCheckedAt = Start;
        blocked.Pump.MailboxChecked += id =>
        {
            if (id == Work.Id) checkedOutlook.TrySetResult(open.Read(blocked.Pump, accounts)?.State.InboxCheckedAt);
        };
        blocked.Pump.Request(Work.Id);
        var refresh = blocked.Tick(0, accounts);
        try
        {
            That(await checkedOutlook.Task.WaitAsync(TimeSpan.FromSeconds(5)) == Start && !refresh.IsCompleted,
                "Outlook reports its own check while another sign-in waits");
        }
        finally { gmailKey.TrySetResult("token " + Home.Id); }
        await refresh;
    }

    private static async Task RateLimit()
    {
        var brief = new Provider { Sync = _ => throw new MailException("rateLimited"), RetryAfter = Start + 10 };
        await brief.Tick(0, [Home]);
        brief.RetryAfter = null;
        brief.Sync = _ => new(false, 0);
        That(await brief.Tick(9) == "w" && await brief.Tick(1) == "h", "The provider deadline overrides failure backoff without a manual refresh");
        That(brief.Pump.Problem("h") == null && brief.Pump.PausedUntil("h") == null && await brief.Tick(5) == "",
            "The successful retry clears the pause and restores the regular interval");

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

    private static async Task SyncDeliverySchedule()
    {
        var provider = new Provider();
        await provider.Tick(0);
        That(provider.Schedules == 0, "A full refresh already attempts delivery");
        provider.Outbox.Add(new("w", "d1", "Proof", Start, "queued"));
        provider.Outbox.Add(new("h", "d2", "Quote", Start, "queued"));
        provider.DeliveryHolds["w"] = Start + 10;
        That(await provider.Tick(5) == "h" && provider.Schedules == 1,
            "One schedule serves both mailboxes and respects an SMTP pause");
        That(await provider.Tick(5) == "w" && provider.Schedules == 2,
            "The first eligible tick sends the held message");
        That(provider.Outbox.Count == 0, "No waiting mail remains");

        provider = new Provider { ScheduleUnavailable = true };
        await provider.Tick(0, [Work]);
        That(await provider.Tick(10, [Work, Home]) == "h" && provider.Schedules == 1,
            "A missing schedule leaves the next account's regular refresh intact");
    }

    // One mailbox imports over slow pages. The clock moves inside each of its requests, as it would on a slow line.
    private static async Task SyncDueDuringImport()
    {
        var cold = new Provider();
        cold.Outbox.Add(new("h", "scheduled", "Proof", Start + 3, "queued"));
        cold.Sync = id =>
        {
            if (id != "w") return new(false, 0);
            cold.Clock.Now += 4;
            return new(true, 1);
        };
        That(await cold.Tick(0) == "w h" && cold.Outbox.Count == 0 && cold.Schedules == 1,
            "After a restart a saved send in the last mailbox gets the next turn as soon as it is due");

        var overlapping = new Provider();
        var third = Home with { Id = "t", Email = "sam@other.example" };
        overlapping.Outbox.Add(new("h", "d1", "Proof", Start + 3, "queued"));
        overlapping.Outbox.Add(new("t", "d2", "Photos", Start + 3, "queued"));
        overlapping.Sync = id =>
        {
            overlapping.Clock.Now += 6;
            return new(id != "t", 1);
        };
        That(await overlapping.Tick(0, [Work, Home, third]) == "w h t" && overlapping.Outbox.Count == 0,
            "Each mailbox with mail due gets a turn before either import takes a second page");
        overlapping.Sync = _ => new(false, 0);
        That(SamePulls(await overlapping.Tick(5, [Work, Home, third]), "w h"), "Both interrupted imports resume");

        var provider = new Provider();
        provider.Pump.Interval = TimeSpan.FromMinutes(5);
        long page = 20;
        Action sending = () => { };
        provider.Sync = id =>
        {
            if (id != "w") return new(false, 0);
            provider.Clock.Now += page;
            sending();
            return new(true, 1);
        };
        That(SamePulls(await provider.Tick(0), "w w w h"), "With nothing due the import keeps its three pages");
        provider.Outbox.Add(new("h", "d1", "Quote", provider.Clock.Now + 30, "queued"));
        That(await provider.Tick(5) == "w w h" && provider.Outbox.Count == 0,
            "The request in flight finishes, then due mail leaves ahead of the older pages");
        That(await provider.Tick(5) == "w w w", "The import continues soon and the sent mailbox is not pulled again");

        // The mailbox that is up to date comes first, so its empty answer is already known when the import starts.
        sending = () =>
        {
            sending = () => { };
            provider.Outbox.Add(new("h", "d2", "Proof", provider.Clock.Now, "queued"));
        };
        int asked = provider.Schedules;
        That(await provider.Tick(5, [Home, Work]) == "w h" && provider.Outbox.Count == 0 && provider.Schedules == asked + 2,
            "An earlier empty answer is not trusted across a slow page, even after that mailbox had its turn");

        page = 0;
        provider.Outbox.Add(new("h", "d3", "Later", provider.Clock.Now + 600, "queued"));
        asked = provider.Schedules;
        That(await provider.Tick(5) == "w w w" && provider.Outbox.Count == 1 && provider.Schedules == asked + 1,
            "Quick pages ask nothing in between");

        var paused = new Provider { Sync = _ => throw new MailException("rateLimited"), RetryAfter = Start + 300 };
        await paused.Tick(0, [Home]);
        paused.RetryAfter = null;
        paused.Outbox.Add(new("h", "d1", "Quote", Start, "queued"));
        paused.Sync = _ => { paused.Clock.Now += 20; return new(true, 1); };
        That(await paused.Tick(10) == "w w w" && paused.Outbox.Count == 1 && paused.Schedules == 0,
            "A provider pause is no reason to interrupt the import, or to ask");

        var failing = new Provider { Sync = _ => throw new MailException("offline") };
        await failing.Tick(0, [Home]);
        failing.Outbox.Add(new("h", "d1", "Quote", Start, "queued"));
        failing.Sync = id =>
        {
            if (id != "w") return new(false, 0);
            failing.Clock.Now += 6;
            return new(true, 1);
        };
        That(await failing.Tick(10) == "w w w" && failing.Outbox.Count == 1 && failing.Schedules == 0,
            "Nor is the wait after a failure");
        That(await failing.Tick(5) == "w h" && failing.Outbox.Count == 0, "The retry comes on time, one page into the import");

        // Both import, and each has mail that falls due while the other reads.
        var both = new Provider();
        both.Outbox.Add(new("h", "d1", "Quote", Start, "queued"));
        bool queued = false;
        both.Sync = id =>
        {
            both.Clock.Now += 6;
            if (id == "h" && !queued)
            {
                queued = true;
                both.Outbox.Add(new("w", "d2", "Proof", both.Clock.Now, "queued"));
            }
            return new(true, 1);
        };
        That(await both.Tick(0) == "w h w w w" && both.Outbox.Count == 0,
            "Two imports hand over once each, so the run ends and neither message waits for a whole import");
    }

    private static async Task SyncReconnect()
    {
        var credential = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        var provider = new Provider((_, _) => credential.Task);
        provider.Outbox.Add(new("w", "d", "Quote", Start, "queued"));

        var first = provider.Tick(0, [Work]);
        That(provider.Pump.Syncing && !first.IsCompleted, "The mailbox is still refreshing");
        provider.Pump.Request();
        credential.SetException(new MailException("offline"));
        That(await first == "" && provider.Outbox.Count == 1, "The old attempt did not send mail");
        credential = new();
        credential.SetResult("token w");
        That(await provider.Tick(5, [Work]) == "w" && provider.Outbox.Count == 0,
            "Reconnecting during a failed refresh leaves the next tick free to send");
        That(await provider.Tick(5, [Work]) == "", "A single request does not start a refresh loop");

        credential = new(TaskCreationOptions.RunContinuationsAsynchronously);
        provider.Pump.Request();
        var limited = provider.Tick(0, [Work]);
        provider.Pump.Request();
        provider.RetryAfter = 30;
        credential.SetException(new MailException("rateLimited"));
        await limited;
        credential = new();
        credential.SetResult("token w");
        provider.RetryAfter = null;
        That(await provider.Tick(29, [Work]) == "" && await provider.Tick(1, [Work]) == "w",
            "A pending refresh still observes the provider pause");
    }

    private static async Task SyncAccountCancellation()
    {
        var provider = new Provider((account, _) => account.Id == "w"
            ? Task.FromCanceled<string>(new CancellationToken(true))
            : Task.FromResult("token h"));
        provider.Outbox.Add(new("h", "d1", "Quote", Start, "queued"));
        That(await provider.Tick(0) == "h" && provider.Outbox.Count == 0,
            "An interrupted sign-in to one account does not strand another account's mail");
        That(provider.Pump.Problem("w") == "unavailable" && provider.Pump.Problem("h") == null,
            "Only the interrupted account shows the problem");
        That(!provider.Pump.Running && !provider.Pump.Syncing, "The next tick can start");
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

    private static async Task PullLimits()
    {
        var limit = TimeSpan.FromSeconds(10);
        using var entered = new SemaphoreSlim(0);
        using var work = new ManualResetEventSlim();
        using var home = new ManualResetEventSlim();
        using var search = new ManualResetEventSlim();
        using var stopWork = new CancellationTokenSource();
        using var stopQueued = new CancellationTokenSource();
        var calls = new ConcurrentQueue<string>();
        using var canceled = new SemaphoreSlim(0);
        SyncPage Page(string name, ManualResetEventSlim release)
        {
            calls.Enqueue(name);
            entered.Release();
            release.Wait();
            calls.Enqueue(name + " finished");
            return new(false, 0);
        }
        var script = new Script()
            .On("accounts", _ => new[] { Work, Home })
            .On("sync", r =>
            {
                if (Field<string>(r, "accountId") == "w") return Page("work", work);
                calls.Enqueue("third");
                return new SyncPage(false, 0);
            })
            .On("syncStandard", r => Field<string>(r, "accountId") == "h" ? Page("home", home) : Page("duplicate", work))
            .On("remoteSearch", _ => Page("search", search));
        script.Canceled = _ => canceled.Release();
        await using var mail = new Mail(script);
        try
        {
            var first = mail.Sync("w", "token", stopWork.Token);
            await entered.WaitAsync().WaitAsync(limit);
            var duplicate = mail.SyncStandard("w", "fixture", ct: stopQueued.Token);
            var second = mail.SyncStandard("h", "fixture");
            await entered.WaitAsync().WaitAsync(limit);
            That(calls.SequenceEqual(["work", "home"]), "A duplicate waits without blocking a different mailbox");

            var overflow = mail.Sync("t", "token", stopQueued.Token);
            var abandoned = mail.RemoteSearch("t", "token", "quote", stopQueued.Token);
            await mail.Accounts().WaitAsync(limit);
            stopQueued.Cancel();
            foreach (var queued in new Task[] { duplicate, overflow, abandoned })
                await Canceled(queued.WaitAsync(limit));
            That(calls.Count == 2 && canceled.CurrentCount == 0, "Queued cancellations never reach the engine");

            var third = mail.Sync("t", "token");
            stopWork.Cancel();
            await canceled.WaitAsync().WaitAsync(limit);
            That(!third.IsCompleted && calls.Count == 2, "A canceled pull still owns its slot until the engine returns");
            work.Set();
            await Canceled(first.WaitAsync(limit));
            await third.WaitAsync(limit);
            That(!second.IsCompleted && calls.SequenceEqual(["work", "home", "work finished", "third"]),
                "Canceling one pull frees its slot and leaves the other running");

            calls.Clear();
            var exclusive = mail.RemoteSearch("t", "token", "quote", default);
            var again = mail.Sync("w", "token");
            await mail.Accounts().WaitAsync(limit);
            That(calls.IsEmpty, "A waiting search blocks new pulls while the last mailbox finishes");
            home.Set();
            await second.WaitAsync(limit);
            await entered.WaitAsync().WaitAsync(limit);
            That(!again.IsCompleted && calls.SequenceEqual(["home finished", "search"]),
                "Search waits for active pulls and holds back the next one");
            search.Set();
            await Task.WhenAll(exclusive, again).WaitAsync(limit);
            That(calls.SequenceEqual(["home finished", "search", "search finished", "work", "work finished"]),
                "The canceled account can sync again after search");
        }
        finally
        {
            work.Set();
            home.Set();
            search.Set();
        }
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

    private static async Task GoogleSession()
    {
        var calls = new ConcurrentQueue<string>();
        var opened = new List<Uri>();
        string url = "https://accounts.google.com/auth?state=1", refreshToken = "refresh";
        bool wait = false, declined = false;
        Action duringStart = () => { };
        using var waiting = new SemaphoreSlim(0);
        using var ended = new ManualResetEventSlim();
        var script = new Script()
            .On("googleStart", r =>
            {
                calls.Enqueue("start " + (r.TryGetProperty("loginHint", out var hint) ? hint.GetString() : "any"));
                duringStart();
                return new { url, session = "s" };
            })
            .On("googleFinish", _ =>
            {
                calls.Enqueue("finish");
                if (declined) throw new MailException("denied");
                if (!wait) return new { accessToken = "access", refreshToken, expiresAt = Start };
                waiting.Release();
                ended.Wait();
                throw new OperationCanceledException();
            })
            .On("googleCancel", r => { calls.Enqueue("cancel " + Field<string>(r, "session")); return null; });
        script.Canceled = _ => ended.Set();
        await using var mail = new Mail(script);
        Task<GoogleTokens> SignIn(string? email, CancellationToken ct = default) => Connection.Google(mail, "id", email, opened.Add, ct);
        string Calls()
        {
            var all = string.Join(", ", calls);
            calls.Clear();
            return all;
        }

        That((await SignIn("sam@home.example")).RefreshToken == "refresh" && opened.Count == 1 &&
            Calls() == "start sam@home.example, finish", "Signing in again names the account");
        await SignIn(null);
        That(Calls() == "start any, finish", "A new account is chosen in the browser");
        await Fails("signInBrowser", () => Connection.Google(mail, "id", null,
            _ => throw new System.ComponentModel.Win32Exception(1155), default));
        That(Calls() == "start any, cancel s", "A missing browser closes the listener immediately");
        foreach (var code in new[] { "offline", "rateLimited", "unauthorized" })
        {
            var error = new MailException(code);
            That(error.SignInMessage != error.Message && error.SignInMessage.Contains("sign", StringComparison.OrdinalIgnoreCase),
                "Account setup explains how to sign in without assuming a connected mailbox");
        }
        refreshToken = "";
        await Fails("unauthorized", () => SignIn(null));
        That(Calls() == "start any, finish, cancel s", "Without a lasting sign-in nothing is connected");
        declined = true;
        await Fails("denied", () => SignIn(null));
        That(Calls() == "start any, finish, cancel s", "Declining on Google's page ends the session");
        That(new MailException("denied").Message is var said && said.Contains("Sign in again") && !said.Contains("suggestion", StringComparison.OrdinalIgnoreCase),
            "Declined mail access has nothing to do with local suggestions");
        declined = false;

        opened.Clear();
        url = "https://accounts.google.com.example/auth";
        await Fails("unauthorized", () => SignIn(null));
        That(opened.Count == 0 && Calls() == "start any, cancel s", "Only Google's own page opens");
        url = "https://accounts.google.com/auth";
        using var early = new CancellationTokenSource();
        duringStart = early.Cancel;
        await Canceled(SignIn(null, early.Token));
        That(opened.Count == 0 && Calls() == "start any, cancel s", "Cancel before the browser opens");

        duringStart = () => { };
        wait = true;
        ended.Reset();
        using var late = new CancellationTokenSource();
        var attempt = SignIn(null, late.Token);
        await waiting.WaitAsync();
        late.Cancel();
        await Canceled(attempt);
        That(opened.Count == 1 && Calls() == "start any, finish, cancel s", "Cancel while the browser is open");
    }

    // Removing a mailbox may first withdraw a sign-in at the provider. Local edits must not wait for that.
    private static async Task SlowRemoval()
    {
        using var entered = new SemaphoreSlim(0);
        using var release = new ManualResetEventSlim();
        var finished = new ConcurrentQueue<string>();
        var mail = new Mail(new Script()
            .On("remove", _ =>
            {
                entered.Release();
                release.Wait();
                finished.Enqueue("remove");
                return null;
            })
            .On("save", r => { finished.Enqueue("save"); return Field<Draft>(r, "draft"); })
            .On("mutate", _ => { finished.Enqueue("mutate"); return new { receipt = "r", changed = 1 }; })
            .On("sync", _ => { finished.Enqueue("sync"); return new SyncPage(false, 0); }));
        try
        {
            var limit = TimeSpan.FromSeconds(10);
            var removal = mail.Remove("w");
            await entered.WaitAsync();
            var sync = mail.Sync("h", "token");
            await mail.Save(NewDraft(revision: 1)).WaitAsync(limit);
            await mail.Mutate([new("h", "t")], Mutation.Archive).WaitAsync(limit);
            That(!removal.IsCompleted && !sync.IsCompleted, "Edits pass the removal, and sync waits for it");
            release.Set();
            await Task.WhenAll(removal, sync).WaitAsync(limit);
            That(finished.SequenceEqual(["save", "mutate", "remove", "sync"]), "One provider call at a time");

            release.Reset();
            var last = mail.Remove("h");
            await entered.WaitAsync();
            var closing = mail.DisposeAsync().AsTask();
            release.Set();
            // The caller deletes the stored sign-in next, so it must learn that the mailbox is gone.
            await last.WaitAsync(limit);
            await closing;
        }
        finally
        {
            release.Set();
            await mail.DisposeAsync();
        }
    }

    private static Task InterruptedRemoval() => StandIn.WithVault(async (root, vault) =>
    {
        vault.Save(Work.Id, [1], default);
        vault.Save(Home.Id, [2], default);
        var trackingOnly = Work with { Id = "tracking-only" };
        foreach (var account in new[] { Work, Home, trackingOnly }) vault.RememberTracking(account, true);
        vault.SaveAppearance(new(Compact: true));
        vault.StoreEndpoint(Work.Id, "model", [3]);
        vault.BeginEndpointChange(Work.Id);
        // A sample mailbox has model keys but no sign-in.
        vault.StoreEndpoint("fictional", "model", [3]);
        vault.BeginEndpointChange("fictional");
        string[] keep = ["sample.dpapi", "mail.dpapi", new string('Z', 64) + ".dpapi",
            new string('A', 64) + ".dpapi.backup", new string('B', 63) + ".dpapi.inbox"];
        foreach (var name in keep) File.WriteAllBytes(Path.Combine(root, name), [9]);

        var script = new Script().On("sample", _ => new[] { Sample })
            .On("accounts", _ => throw new MailException("storage"));
        await using (var sample = (await Session.Open(vault, true, new Mail(script))).Mail)
            That(vault.Load(Work.Id) is [1], "Sample mode leaves connected credentials alone");
        await Fails("storage", () => Session.Open(vault, false, new Mail(script)));
        foreach (var bad in new[] { new[] { Sample }, new[] { Home with { Id = "" } }, new[] { Home, Home } })
        {
            script.On("accounts", _ => bad);
            await Fails("wrongAccount", () => Session.Open(vault, false, new Mail(script)));
        }
        That(vault.Load(Work.Id) is [1] && vault.TracksInbox(Work), "No cleanup without a trusted list");

        script.On("accounts", _ => new[] { Home });
        await using (var connected = (await Session.Open(vault, false, new Mail(script))).Mail)
        {
            await Fails("unauthorized", () => Task.FromResult(vault.Load(Work.Id)));
            That(!vault.TracksInbox(Work) && !vault.TracksInbox(trackingOnly), "Also recover after only the token was deleted");
            That(vault.Load(Home.Id) is [2] && vault.TracksInbox(Home), "Keep the other mailbox");
            That(!vault.EndpointChangePending(Work.Id) && vault.EndpointKey(Work.Id, "model") == null, "Model keys go with the removed mailbox");
            That(vault.EndpointChangePending("fictional"), "Keep the pending model change of a sample");
            vault.EndEndpointChange("fictional");
            That(vault.EndpointKey("fictional", "model") is [3] && vault.LoadAppearance().Compact &&
                keep.All(name => File.ReadAllBytes(Path.Combine(root, name)) is [9]), "Only exact mailbox credential names");
        }
        script.On("accounts", _ => Array.Empty<Account>());
        await using var empty = (await Session.Open(vault, false, new Mail(script))).Mail;
        await Fails("unauthorized", () => Task.FromResult(vault.Load(Home.Id)));
        That(!vault.TracksInbox(Home), "Recover after removing the last mailbox");
    });

    private static Task RemoveAndSignIn() => StandIn.WithVault(async (_, vault) =>
    {
        vault.Save(Work.Id, [1], default);
        vault.Save(Home.Id, [2], default);
        vault.RememberTracking(Work, true);
        vault.RememberTracking(Home, true);
        vault.StoreEndpoint(Work.Id, "model", [3]);
        vault.StoreEndpoint(Home.Id, "model", [6]);
        int stopped = 0, reloaded = 0;
        var script = new Script().On("remove", _ => throw new MailException("unsent"));
        await using var mail = new Mail(script);
        Task Remove(bool discard = false) => mail.RemoveConnected(Work, vault, () => stopped++, () =>
        {
            reloaded++;
            return Task.FromException(new MailException("offline"));
        }, discard);
        await Fails("unsent", () => Remove());
        script.On("remove", _ => throw new MailException("storage"))
            .On("accounts", _ => throw new MailException("offline"));
        await Fails("storage", () => Remove());
        script.On("accounts", _ => new[] { Home, Work });
        await Fails("storage", () => Remove());
        script.On("accounts", _ => new[] { Sample });
        await Fails("storage", () => Remove());
        That(stopped == 0 && reloaded == 0 && vault.Load(Work.Id) is [1] && vault.TracksInbox(Work) && vault.EndpointKey(Work.Id, "model") is [3],
            "A refusal, failed list or still-connected mailbox keeps its sign-in");
        script.On("remove", r => throw new MailException(Field<bool>(r, "discardUnsent") ? "storage" : "unsent"))
            .On("accounts", _ => new[] { Home });
        await Fails("storage", () => Remove(true));
        await Fails("unauthorized", () => Task.FromResult(vault.Load(Work.Id)));
        That(stopped == 1 && reloaded == 1 && !vault.TracksInbox(Work) && vault.EndpointKey(Work.Id, "model") == null && vault.EndpointKey(Home.Id, "model") is [6] &&
            vault.Load(Home.Id) is [2] && vault.TracksInbox(Home), "Reload after committed removal and report the original failure");

        vault.Save(Work.Id, [4], default);
        script.On("remove", _ => null).On("connect", _ => Work);
        Task<Account>? signIn = null;
        await mail.RemoveConnected(Work, vault, () =>
        {
            signIn = Connection.Commit(mail, Spoke.Provider.Graph, "token", null, id => vault.Save(id, [5], default), default);
        }, async () =>
        {
            That(signIn is { IsCompleted: false }, "Re-enrollment waits for credential deletion");
            await Fails("unauthorized", () => Task.FromResult(vault.Load(Work.Id)));
        });
        await signIn!.WaitAsync(TimeSpan.FromSeconds(10));
        That(vault.Load(Work.Id) is [5], "The new sign-in survives cleanup of the old mailbox");

        // Shutdown can release the store to a second process before the continuation runs.
        Task? closed = null;
        await mail.RemoveConnected(Work, vault, () => closed = mail.DisposeAsync().AsTask(), () => Task.CompletedTask);
        await closed!.WaitAsync(TimeSpan.FromSeconds(10));
        That(vault.Load(Work.Id) is [5], "A closing store defers cleanup to the next exclusive open");
    });

    // A token refresh reads the old credential and can finish after the user has signed in again.
    private static Task ReconnectDuringRefresh() => StandIn.WithVault(async (_, vault) =>
    {
        foreach (var account in new[] { Work, Home })
        {
            var other = account == Work ? Home : Work;
            var chosen = account;
            await using var mail = new Mail(new Script().On("accounts", _ => new[] { Work, Home })
                .On("connect", _ => chosen == account ? account : throw new MailException("wrongAccount")));
            Task<Account> SignIn(byte value) => Connection.Commit(mail, account.Kind!.Value, "token", account.Id,
                id => vault.Save(id, [value], default), default);
            vault.Save(account.Id, [1], default);
            vault.Save(other.Id, [9], default);

            chosen = other;
            await Fails("wrongAccount", () => SignIn(2));
            That(vault.Load(account.Id) is [1] && vault.Load(other.Id) is [9], "Choosing another identity changes no sign-in");

            var refreshing = vault.Load(account.Id);
            chosen = account;
            await SignIn(2);
            byte[] stale = [3];
            var renewed = vault.Renew(account.Id, refreshing, stale, default);
            That(vault.Load(account.Id) is [2] && !renewed && stale is [0], "A late refresh does not replace the new sign-in");
            That(vault.Renew(account.Id, [2], [4], default) && vault.Renew(account.Id, [4], [5], default) &&
                vault.Load(account.Id) is [5] && vault.Load(other.Id) is [9], "Later refreshes renew only their own sign-in");
            That(!vault.Renew(account.Id, [2], [7], default) && vault.Load(account.Id) is [5],
                "Overlapping refreshes cannot roll back a rotated credential");

            using var stop = new CancellationTokenSource();
            stop.Cancel();
            byte[] canceled = [6];
            await Canceled(Task.Run(() => vault.Renew(account.Id, [5], canceled, stop.Token)));
            That(vault.Load(account.Id) is [5] && canceled is [0], "A canceled refresh stores nothing");
            vault.Forget(account.Id);
            That(!vault.Renew(account.Id, [5], [6], default), "A late refresh does not restore a removed sign-in");
            await Fails("unauthorized", () => Task.FromResult(vault.Load(account.Id)));
        }
    });

    private static async Task RenderedSource()
    {
        var key = new ThreadKey("w", "t");
        var first = NewMessage("a") with { ComposeVersion = "v1", CanReplyAll = true };
        var other = NewMessage("b") with { ComposeVersion = "v2" };
        var draft = NewMessage("draft") with { Folder = "drafts" };
        Message[] thread = [first, draft];
        var target = ComposeTarget.Rendered(key, thread, ReaderMessages.NewestIndex(thread))!;
        That(target.Source == new ComposeSource("a", "v1") && target.CanReplyAll &&
            ComposeTarget.Rendered(key, [draft], 0) == null && ComposeTarget.Rendered(key, [first with { AccountId = "h" }], 0) == null,
            "Only the rendered non-draft in this mailbox can be a source");
        That(target == ComposeTarget.Rendered(key, [first with { Revision = "read", Unread = false }], 0) &&
            target != ComposeTarget.Rendered(key, [first with { ComposeVersion = "changed" }], 0) &&
            target != ComposeTarget.Rendered(key, [first, other], 1), "Flag changes keep the target, replacements invalidate it");

        var row = ListedRow();
        That(ComposeTarget.Select(row, true, target, false, 41) == target &&
            ComposeTarget.Select(row, true, target, true, 41) == null &&
            ComposeTarget.Select(row, true, null, false, 41) == null &&
            ComposeTarget.Select(row with { AccountId = "h" }, true, target, false, 41) == null,
            "Unseen, loading and foreign readers cannot fall back to a list snapshot");
        That(ComposeTarget.Select(row, false, target, true, 41) is { ListVersion: 41, Source: null } &&
            ComposeTarget.Select(row, false, target, false, null) == null,
            "Returning to the list ignores the hidden reader, even for the same thread");
        var latest = first;
        bool choose = false;
        var calls = new List<string>();
        object Dispatch(JsonElement r)
        {
            var op = Field<string>(r, "op");
            var mode = Field<ComposeMode>(r, "mode");
            calls.Add(op);
            if (mode == ComposeMode.New)
            {
                That(!r.TryGetProperty("expectedSource", out _), "New mail has no source");
                return NewDraft(null);
            }
            var source = Field<ComposeSource>(r, "expectedSource");
            That(source == target.Source, "Every attempt keeps the displayed ID and version");
            if (source != new ComposeSource(latest.Id, latest.ComposeVersion)) throw new MailException("replyTargetChanged");
            if (choose && !r.TryGetProperty("sender", out _)) throw new MailException("chooseSender");
            return op == "beginReply" ? new ReplyStart(NewDraft(), false, false) : NewDraft(null);
        }
        await using var mail = new Mail(new Script().On("beginReply", Dispatch).On("compose", Dispatch));
        Task<ReplyStart?> Reply(ComposeMode mode) =>
            Composition.Reply(mail, Aliased, mode, "t", null, NoSender, NoQuestion, NoWarning, target.Source);
        Task<Draft?> Forward(Func<string[], Task<string?>> sender) =>
            Composition.Start(mail, Aliased, ComposeMode.Forward, "t", null, sender, target.Source);

        That(await target.Resolve(mail, default) == target && await Reply(ComposeMode.Reply) != null &&
            await Reply(ComposeMode.ReplyAll) != null && await Forward(NoSender) is { ThreadId: null } &&
            await Composition.Start(mail, Work, ComposeMode.New, null, null, NoSender) != null,
            "An unchanged reader dispatches directly without reloading");
        latest = other;
        await Fails("replyTargetChanged", () => Reply(ComposeMode.Reply));
        await Fails("replyTargetChanged", () => Forward(NoSender));
        latest = first with { ComposeVersion = "v3" };
        await Fails("replyTargetChanged", () => Reply(ComposeMode.ReplyAll));
        choose = true;
        latest = first;
        calls.Clear();
        await Fails("replyTargetChanged", () => Forward(addresses =>
        {
            latest = other;
            return Task.FromResult<string?>(addresses[1]);
        }));
        That(calls is ["compose", "compose"], "A sender retry cannot forward a later arrival");
        That(new MailException("replyTargetChanged").Message == "This conversation changed. Check the latest message.",
            "A stale request asks for review");
    }

    private static Row ListedRow() =>
        new("w", "t", "Jamie", "Meeting", "Tuesday", 12, true, false, 2, false, "", "", "inbox");

    private static async Task ListedSource()
    {
        var row = ListedRow();
        var key = row.Key;
        static ComposeTarget FromPage(Row row, long cursor) => ComposeTarget.Select(row, false, null, false, cursor)!;
        var listed = FromPage(row, 41);
        var refreshed = FromPage(ListedRow(), 42);
        That(listed.StillSelected(refreshed) && listed.ListVersion == 41,
            "An unrelated mailbox refresh keeps the original reply cursor");
        var marked = FromPage(row with { InboxArrival = 40, InboxThrough = 41, InboxCandidate = 42 }, 41);
        That(marked.StillSelected(refreshed) && listed.StillSelected(FromPage(row with { InboxArrival = 40 }, 42)),
            "An arrival mark aging out or appearing on an unchanged row keeps the reply cursor");
        That(!refreshed.StillSelected(listed) && !listed.StillSelected(null) &&
            !listed.StillSelected(FromPage(row with { Count = 3 }, 42)) &&
            !listed.StillSelected(FromPage(row with { Sender = "Another sender" }, 42)) &&
            !listed.StillSelected(FromPage(row with { AccountId = "h" }, 42)) &&
            !listed.StillSelected(FromPage(row with { ThreadId = "elsewhere" }, 42)),
            "An older page, changed row or different selection cannot inherit the command");
        var rendered = new ComposeTarget(key, new("a", "v1"), false);
        That(!listed.StillSelected(rendered) && !rendered.StillSelected(listed) &&
            !rendered.StillSelected(rendered with { Source = new("a", "v2") }),
            "Reader and list commands are tied to different snapshots");
        var change = new Changes(42, [key], false);
        var calls = new List<string>();
        await using var mail = new Mail(new Script().On("thread", _ =>
        {
            calls.Add("thread");
            return new[] { NewMessage("b") with { ComposeVersion = "v2", CanReplyAll = true } };
        }).On("changes", r =>
        {
            calls.Add("changes");
            That(Field<long>(r, "since") == 41, "Check the cursor of the page that supplied this row");
            return change;
        }));
        await Fails("replyTargetChanged", () => listed.Resolve(mail, default));
        That(calls is ["thread", "changes"], "A store ahead of the list cannot silently replace its target");
        change = new(42, [], true);
        await Fails("replyTargetChanged", () => listed.Resolve(mail, default));
        change = new(42, [new("h", "t")], false);
        That(await listed.Resolve(mail, default) is { Source: { Id: "b", Version: "v2" }, CanReplyAll: true },
            "Changes in a different mailbox leave the list target intact");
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
        var reply = await Composition.Start(mail, Aliased, ComposeMode.Reply, "t", null, choices =>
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

    private static Task<string?> NoSender(string[] _) => throw new InvalidOperationException("Asked for a sender");
    private static Task<SavedReply> NoQuestion() => throw new InvalidOperationException("Asked about a saved reply");
    private static Task<bool> NoWarning(ReplyWarning _) => throw new InvalidOperationException("Warned about another reply");

    private static async Task SavedReplies()
    {
        var stored = NewDraft(revision: 3) with { Body = "Saved text" };
        var start = new ReplyStart(stored, true, false);
        var calls = new List<string>();
        JsonElement asked = default;
        await using var mail = new Mail(new Script()
            .On("beginReply", r => { calls.Add("beginReply"); asked = r.Clone(); return start; })
            .On("compose", r =>
            {
                calls.Add("compose");
                That(Field<ComposeMode>(r, "mode") == ComposeMode.ReplyAll && Field<string>(r, "threadId") == "t", "A new reply keeps the mode");
                return NewDraft() with { Id = "d2" };
            })
            .On("identity", _ => "sam@work.example"));
        bool? saved = null;
        async Task<Draft?> Reply(Func<Task<SavedReply>> ask, ComposeMode mode = ComposeMode.ReplyAll)
        {
            calls.Clear();
            var opened = await Composition.Reply(mail, Work, mode, "t", null, NoSender, ask, NoWarning);
            saved = opened?.Resumed;
            return opened?.Draft;
        }

        var resumed = await Reply(NoQuestion, ComposeMode.Reply);
        That(resumed is { Id: "d1", Body: "Saved text", Revision: 3 } && saved == true && calls is ["beginReply"], "The same recipients open without a question");
        That(asked.GetProperty("mode").GetString() == "reply" && Field<string>(asked, "accountId") == "w" && Field<string>(asked, "threadId") == "t" &&
            !asked.TryGetProperty("sender", out _), "The request names the mailbox, thread and mode, and no sender");
        var form = await Form.Open(mail, resumed!);
        await Dispatcher.Settle();
        That(form.Body.Text == "Saved text" && !form.Session.Dirty && form.Session.Saved == 3, "A resumed reply is already saved");

        start = new(NewDraft(), false, false);
        That(await Reply(NoQuestion) is { Revision: 0 } && saved == false && calls is ["beginReply"] && asked.GetProperty("mode").GetString() == "replyAll",
            "Without a saved reply a new one starts");

        start = new(stored, false, true);
        await Fails("conflict", () => Reply(NoQuestion));
        start = new(stored, true, true);
        That(await Reply(() => Task.FromResult(SavedReply.Cancel)) == null && calls is ["beginReply"], "Cancel opens nothing");
        That(await Reply(() => Task.FromResult(SavedReply.New)) is { Id: "d2", Revision: 0 } && saved == false && calls is ["beginReply", "compose"],
            "New reply composes once");
        That(await Reply(() => Task.FromResult(SavedReply.Continue)) is { Id: "d1", Body: "Saved text", Revision: 3 } &&
            saved == true && calls is ["beginReply", "beginReply"], "Continue checks the saved reply again and opens it");
        start = new(NewDraft(), true, false);
        That(await Reply(NoQuestion) is { Id: "d1", Revision: 0 } && saved == true && calls is ["beginReply"], "A saved reply can have revision 0");
        start = new(stored, false, false);
        await Fails("conflict", () => Reply(NoQuestion));
    }

    private static async Task SavedReplySender()
    {
        var source = new ComposeSource("a", "v1");
        var senders = new List<string?>();
        object? Sent(JsonElement r, Func<object> reply)
        {
            That(Field<ComposeSource>(r, "expectedSource") == source, "Sender and saved reply choices preserve the source");
            var sender = r.TryGetProperty("sender", out var value) ? value.GetString() : null;
            senders.Add(sender);
            return sender == null ? throw new MailException("chooseSender") : reply();
        }
        await using var mail = new Mail(new Script()
            .On("beginReply", r => Sent(r, () => new ReplyStart(NewDraft(revision: 1), true, true)))
            .On("compose", r => Sent(r, () => NewDraft() with { Id = "d2" })));
        int choices = 0;
        Task<string?> Studio(string[] offered) { choices++; return Task.FromResult<string?>(offered[1]); }
        const string studio = "studio@work.example";
        var fresh = await Composition.Reply(mail, Aliased, ComposeMode.Reply, "t", null, Studio, () => Task.FromResult(SavedReply.New), NoWarning, source);
        That(fresh?.Draft.Id == "d2" && choices == 1 && senders is [null, studio, studio], "A new reply keeps the chosen address");
        choices = 0;
        senders.Clear();
        var kept = await Composition.Reply(mail, Aliased, ComposeMode.Reply, "t", null, Studio, () => Task.FromResult(SavedReply.Continue), NoWarning, source);
        That(kept?.Draft.Id == "d1" && choices == 1 && senders is [null, studio, studio], "The second check uses it too");
        senders.Clear();
        fresh = await Composition.Reply(mail, Work, ComposeMode.Reply, "t", studio, NoSender, () => Task.FromResult(SavedReply.New), NoWarning, source);
        That(fresh?.Draft.Id == "d2" && senders is [studio, studio], "So does one that was given");
        senders.Clear();
        That(await Composition.Reply(mail, Work, ComposeMode.Reply, "t", null, _ => Task.FromResult<string?>(null), NoQuestion, NoWarning, source) == null &&
            senders is [null], "Without an address nothing opens");
    }

    private static async Task SavedReplyRefused()
    {
        var begun = NewDraft(revision: 1);
        Func<ReplyStart>? later = null;
        bool answered = false;
        await using var mail = new Mail(new Script().On("beginReply", _ => answered ? later!() : new ReplyStart(begun, true, true)));
        Task<ReplyStart?> Reply(Account account, Func<Task<SavedReply>> ask) =>
            Composition.Reply(mail, account, ComposeMode.Reply, "t", null, NoSender, ask, NoWarning);
        async Task Refused(string code, Func<ReplyStart> then)
        {
            (later, answered) = (then, false);
            await Fails(code, () => Reply(Work, () => { answered = true; return Task.FromResult(SavedReply.Continue); }));
            answered = false;
        }
        await Fails("wrongAccount", () => Reply(Home, NoQuestion));
        await Refused("conflict", () => new(begun, false, false));
        await Refused("conflict", () => new(begun, false, false, "drafts"));
        await Refused("conflict", () => new(begun, true, true, "outbox"));
        await Refused("conflict", () => new(begun with { Id = "d9" }, true, true));
        await Refused("conflict", () => new(begun with { Revision = 2 }, true, true));
        await Refused("conflict", () => new(begun with { AccountId = "h" }, true, true));
        await Refused("conflict", () => new(begun with { Bcc = "proof@print.example" }, true, true));
        await Refused("conflict", () => new(begun with { ThreadId = "other" }, true, true));
        await Refused("conflict", () => throw new MailException("chooseSender"));
        await Refused("storage", () => throw new MailException("storage"));
        begun = NewDraft("other", 1);
        await Fails("wrongAccount", () => Reply(Work, NoQuestion));
        await using var offline = new Mail(new Script().On("beginReply", _ => throw new MailException("storage")));
        await Fails("storage", () => Composition.Reply(offline, Work, ComposeMode.Reply, "t", null, NoSender, NoQuestion, NoWarning));
    }

    private static async Task OtherReplies()
    {
        ReplyStart Decoded(object data) => Wire.Decode<ReplyStart>(Wire.Encode(new { ok = true, data }));
        That(Decoded(new { draft = NewDraft(), resumed = false, recipientsChanged = false }).OtherReply == null &&
            Decoded(new { draft = NewDraft(), resumed = false, recipientsChanged = false, otherReply = "outbox" }).OtherReply == "outbox",
            "The other reply is optional");

        const string studio = "studio@work.example";
        string state = "";
        var calls = new List<string>();
        object? Sent(JsonElement r, Func<object> reply)
        {
            calls.Add(Field<string>(r, "op"));
            var source = r.GetProperty("expectedSource");
            That(Field<string>(source, "id") == "a" && !source.TryGetProperty("version", out _),
                "The warning keeps the source even when the message has no version");
            That(Field<ComposeMode>(r, "mode") == ComposeMode.ReplyAll && Field<string>(r, "accountId") == "w" && Field<string>(r, "threadId") == "t",
                "Every request names the mailbox, thread and mode");
            if (!r.TryGetProperty("sender", out var sender)) throw new MailException("chooseSender");
            That(sender.GetString() == studio, "The chosen address stays");
            return reply();
        }
        await using var mail = new Mail(new Script()
            .On("beginReply", r => Sent(r, () => new ReplyStart(NewDraft(), false, false, state)))
            .On("compose", r => Sent(r, () => NewDraft() with { Id = "d2" })));
        int choices = 0;
        ReplyWarning? shown = null;
        async Task<Draft?> Reply(bool another)
        {
            (choices, shown) = (0, null);
            calls.Clear();
            return (await Composition.Reply(mail, Aliased, ComposeMode.ReplyAll, "t", null, offered =>
            {
                choices++;
                return Task.FromResult<string?>(offered[1]);
            }, NoQuestion, warning =>
            {
                That(shown == null, "One question");
                shown = warning;
                return Task.FromResult(another);
            }, new ComposeSource("a")))?.Draft;
        }

        foreach (var (name, outbox, places) in new (string, bool, string[])[]
        {
            ("drafts", false, ["Drafts"]), ("outbox", true, ["Outbox"]), ("uncertain", true, ["Outbox"]), ("withdrawn", false, ["Drafts", "Sent"])
        })
        {
            state = name;
            That(await Reply(false) == null && calls is ["beginReply", "beginReply"] && choices == 1, $"Nothing opens without a yes ({name})");
            That(shown is { } warning && warning.Outbox == outbox && places.All(warning.Text.Contains), $"The warning leads to the other reply ({name})");
            That(await Reply(true) is { Id: "d2", Revision: 0 } && shown != null && calls is ["beginReply", "beginReply", "compose"] && choices == 1,
                $"New reply composes once from the same address ({name})");
        }
    }

    private static async Task OtherReplyRefused()
    {
        var start = new ReplyStart(NewDraft(), false, false);
        int composed = 0;
        var fresh = NewDraft() with { Id = "d2" };
        await using var mail = new Mail(new Script().On("beginReply", _ => start).On("compose", _ => { composed++; return fresh; }));
        Task<ReplyStart?> Reply(Account account, Func<ReplyWarning, Task<bool>> another) =>
            Composition.Reply(mail, account, ComposeMode.Reply, "t", null, NoSender, NoQuestion, another);
        foreach (var unknown in new[] { "", "Drafts", "sent", "0", "drafts, outbox" })
        {
            start = start with { OtherReply = unknown };
            await Fails("native", () => Reply(Work, NoWarning));
        }
        foreach (var state in new[] { "drafts", "outbox", "uncertain", "withdrawn" })
        {
            start = new(NewDraft(), true, false, state);
            await Fails("conflict", () => Reply(Work, NoWarning));
            start = new(NewDraft(), false, true, state);
            await Fails("conflict", () => Reply(Work, NoWarning));
            start = new(NewDraft(), false, false, state);
            await Fails("wrongAccount", () => Reply(Home, NoWarning));
            start = new(NewDraft("other"), false, false, state);
            await Fails("wrongAccount", () => Reply(Work, NoWarning));
        }
        start = new(NewDraft(revision: 3), false, false, "outbox");
        await Fails("conflict", () => Reply(Work, NoWarning));
        That(composed == 0, "A refused start composes nothing");
        start = new(NewDraft(), false, false, "drafts");
        fresh = NewDraft(revision: 2);
        await Fails("conflict", () => Reply(Work, _ => Task.FromResult(true)));
        fresh = NewDraft() with { Id = "d2" };
        foreach (var foreign in new[] { fresh with { AccountId = "h" }, fresh with { ThreadId = "other" } })
        {
            fresh = foreign;
            await Fails("wrongAccount", () => Reply(Work, _ => Task.FromResult(true)));
        }
    }

    private static async Task ReplyOriginal()
    {
        const string text = "<img src=\"https://images.example/a.png\"> Can you confirm?";
        var asked = new List<string>();
        Func<object> answer = () => new { message = NewMessage("m1", text), newer = 1 };
        await using var mail = new Mail(new Script().On("replySource", r => { asked.Add(r.GetRawText()); return answer(); }));
        Task<ReplySource> Read() => mail.ReplySource(new("w", "t"), "d1");

        var original = await Read();
        That(asked is ["""{"op":"replySource","accountId":"w","threadId":"t","draftId":"d1"}"""], "One request names the mailbox, thread and draft");
        That(original.Message is { Id: "m1", From: "kim@client.example", SenderName: "Kim", Subject: "Quote", At: Start } message &&
            message.Body == text, "The message arrives whole, and markup stays text");
        That(original.NewerNotice == "1 newer message in this conversation", "One newer message");
        That((original with { Newer = 0 }).NewerNotice == "" && (original with { Newer = 3 }).NewerNotice == "3 newer messages in this conversation",
            "None and several");
        That(original.Earlier == 0 && original.ConversationLabel == "Show 1 newer message" &&
            original.ConversationHelp == "1 newer message. Opens the conversation, newest first.", "Older replies without an earlier count");
        answer = () => new { message = NewMessage("m1", text), newer = 0, earlier = 1 };
        var corrected = await Read();
        That(corrected.Earlier == 1 && corrected.NewerNotice == "" && corrected.ConversationLabel == "Show 1 earlier message" &&
            corrected.ConversationHelp == "1 earlier message. Opens the conversation, newest first.", "The earlier quote is reachable without a newer warning");
        var both = corrected with { Earlier = 2, Newer = 3 };
        That((both with { Earlier = 0 }).ConversationLabel == "Show 3 newer messages" &&
            (both with { Newer = 0 }).ConversationLabel == "Show 2 earlier messages", "Plural conversation actions");
        That(both.ConversationLabel == "Show conversation" &&
            both.ConversationHelp == "2 earlier messages and 3 newer messages. Opens the conversation, newest first.",
            "Each direction counts only its own messages");
        var alone = corrected with { Earlier = 0 };
        That(alone.ConversationLabel == "Show conversation" && alone.ConversationHelp == "Opens the conversation, newest first.",
            "No counts when the original stands alone");

        foreach (var foreign in new[] { NewMessage("m1") with { AccountId = "h" }, NewMessage("m1") with { ThreadId = "other" }, NewMessage("") })
        {
            answer = () => new ReplySource(foreign, 0);
            await Fails("wrongAccount", Read);
        }
        answer = () => new ReplySource(NewMessage("m1") with { Folder = "drafts" }, 0);
        await Fails("originalChanged", Read);
        answer = () => new ReplySource(NewMessage("m1") with { Bcc = ["hidden@example.com"] }, 0);
        await Fails("originalChanged", Read);
        answer = () => new ReplySource(NewMessage("m1") with { Attachments = [new("note.txt", "text/plain", "YQ==")] }, 0);
        await Fails("originalChanged", Read);
        answer = () => new ReplySource(NewMessage("m1"), -1);
        await Fails("originalChanged", Read);
        answer = () => new ReplySource(NewMessage("m1"), 0, -1);
        await Fails("originalChanged", Read);
        answer = () => throw new MailException("unavailable");
        await Fails("originalGone", Read);
        answer = () => throw new MailException("conflict");
        await Fails("originalChanged", Read);
        answer = () => throw new MailException("storage");
        await Fails("storage", Read);
        foreach (var invalid in new object[]
        {
            new { message = NewMessage("m1"), earlier = 1 },
            new { message = NewMessage("m1"), newer = 0, earlier = 1.5 },
            new { message = NewMessage("m1"), newer = 0, earlier = (long)int.MaxValue + 1 }
        })
        {
            answer = () => invalid;
            bool refused = false;
            try { await Read(); }
            catch (JsonException) { refused = true; }
            That(refused, "A missing newer count or malformed earlier count is refused");
        }
    }

    // Stores drafts by revision and binds one proposal, as applySuggestion is specified. Both follow only the revision that is stored.
    private sealed class Assistant
    {
        public Draft Stored = NewDraft(revision: 1);
        public Message[] Thread = [NewMessage("m1")];
        public string? ProposalId = "p1";
        public string[] Sources = ["m1"];
        public long? ExpiresAt;
        public string? Refusal;
        public Func<string, string> Combine = text => text;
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
                    if (!same && (Field<long>(r, "expectedRevision") != Stored.Revision || draft.Revision <= Stored.Revision))
                        throw new MailException("conflict");
                    return Stored = draft;
                })
                .On("thread", _ => Thread)
                .On("suggest", r => new Suggestion("Confirmed.", Sources, Field<Draft>(r, "draft").Revision, ProposalId, ExpiresAt))
                .On("applySuggestion", r =>
                {
                    Applied.Add(r.Clone());
                    if (Refusal != null) throw new MailException(Refusal);
                    if (Field<long>(r, "expectedRevision") != Stored.Revision) throw new MailException("conflict");
                    var draft = Field<Draft>(r, "draft");
                    var body = Combine(r.TryGetProperty("editedBody", out var edited) ? edited.GetString()! : "Confirmed.");
                    var next = Stored = draft with { Body = body, Revision = draft.Revision + 1 };
                    DuringApply();
                    return next;
                })
                .On("cancelSuggestion", r => { Canceled.Add(Field<string>(r, "proposalId")); return null; }));
            Form = new(new DraftSession(mail, Stored, "sam@work.example"));
        }
    }

    private static async Task ProposalApplied()
    {
        var assistant = new Assistant();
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
        // The engine may put a signature or quote around an edited message. What was reviewed is what counts.
        var combined = new Assistant { Combine = text => text + "\n\n-- \nSam" };
        That(await combined.Form.Session.Apply(await combined.Form.Session.Suggest("", default), "As reviewed", default) &&
            combined.Text == "As reviewed" && combined.Stored.Body == "As reviewed" && combined.Stored.Revision == 3 && !combined.Form.Session.Dirty,
            "The reviewed text wins over another combination");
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

    private static async Task ExpectedRevisions()
    {
        var asked = new List<JsonElement>();
        object? Note(JsonElement r, object? data) { asked.Add(r.Clone()); return data; }
        long? Expected(int back = 1) => asked[^back].TryGetProperty("expectedRevision", out var value) ? value.GetInt64() : null;
        await using var mail = new Mail(new Script()
            .On("save", r => Note(r, Field<Draft>(r, "draft"))).On("discard", r => Note(r, null))
            .On("queue", r => Note(r, new Outgoing("w", "d1", "Quote", Start, "queued")))
            .On("applySuggestion", r => Note(r, Field<Draft>(r, "draft") with { Revision = 5 }))
            .On("tracking", _ => throw new MailException("unavailable")));

        // Left out completely, not sent as null.
        var four = NewDraft(revision: 4);
        await mail.Save(four);
        await mail.Discard("w", "d1");
        await mail.Queue(four);
        await mail.ApplySuggestion(four, "p1", null);
        That(asked.Count == 4 && asked.All(r => !r.TryGetProperty("expectedRevision", out _)), "Requests without a check stay as they were");
        await mail.Save(four, 3);
        await mail.Discard("w", "d1", 0);
        await mail.Queue(four, null, 4);
        await mail.ApplySuggestion(four, "p1", null, Mail.NotStored);
        That((Expected(4), Expected(3), Expected(2), Expected(1)) == (3, 0, 4, -1), "Each request carries the revision as given, also 0 and -1");

        asked.Clear();
        var form = new Form(new DraftSession(mail, NewDraft(), "sam@work.example"));
        await form.Session.Discard();
        That(asked.Count == 0, "A draft that was never stored needs no request");
        form = new(new DraftSession(mail, NewDraft(), "sam@work.example"));
        // Several edits before one save. The gap in the revisions is no conflict.
        form.Session.Edit(d => d with { Subject = "One" });
        form.Session.Edit(d => d with { Subject = "Two" });
        form.Session.Edit(d => d with { Subject = "Three" });
        await form.Session.Flush();
        That(Expected(asked.Count) == -1 && asked.Zip(asked.Skip(1)).All(p =>
            Field<long>(p.Second, "expectedRevision") == Field<Draft>(p.First, "draft").Revision), "The first save expects nothing and each later one its predecessor");
        That(Field<Draft>(asked[^1], "draft") is { Subject: "Three", Revision: 3 } && !form.Session.Dirty, "All edits are stored");
        await form.Session.Queue(form.Session.Current);
        That(Field<string>(asked[^1], "op") == "queue" && Expected() == 3, "Sending names the version that was stored for it");
        form = new(new DraftSession(mail, four, "sam@work.example"));
        await form.Session.Discard();
        That(Field<string>(asked[^1], "op") == "discard" && Expected() == 4, "Discarding names the version that was shown");
    }

    // One stored draft with the rules of the engine. Copies get an ID of their own.
    private sealed class Shelf
    {
        public readonly ConcurrentDictionary<string, Draft> Drafts = [];
        public int Queued;
        private int copies;
        public readonly Mail Mail;

        private void Check(string id, long expected)
        {
            if ((Drafts.TryGetValue(id, out var stored) ? stored.Revision : -1) != expected) throw new MailException("conflict");
        }

        public Shelf(Draft? stored = null)
        {
            if (stored != null) Drafts[stored.Id] = stored;
            Mail = new(new Script()
                .On("recoverDraft", r =>
                {
                    That(Field<string>(r, "sender") == "sam@work.example", "The displayed sender");
                    var next = Field<Draft>(r, "draft") with { Id = "copy" + Interlocked.Increment(ref copies),
                        SendAt = null, RemindAt = null, Revision = 1 };
                    return Drafts[next.Id] = next;
                })
                .On("tracking", _ => throw new MailException("unavailable"))
                .On("openDraft", r => Drafts.TryGetValue(Field<string>(r, "draftId"), out var draft) ? draft : throw new MailException("unavailable"))
                .On("save", r =>
                {
                    var draft = Field<Draft>(r, "draft");
                    Check(draft.Id, Field<long>(r, "expectedRevision"));
                    return Drafts[draft.Id] = draft;
                })
                .On("discard", r =>
                {
                    Check(Field<string>(r, "draftId"), Field<long>(r, "expectedRevision"));
                    Drafts.TryRemove(Field<string>(r, "draftId"), out var _);
                    return null;
                })
                .On("queue", r =>
                {
                    var draft = Field<Draft>(r, "draft");
                    Check(draft.Id, Field<long>(r, "expectedRevision"));
                    Queued++;
                    return new Outgoing("w", draft.Id, draft.Subject, Start, "queued");
                }));
        }

        public Form Open(bool stored = false) => new(new DraftSession(Mail, Drafts["d1"], "sam@work.example", stored));
    }

    private static async Task UnseenVersions()
    {
        var shelf = new Shelf(NewDraft(revision: 1));
        await using var mail = shelf.Mail;
        // Without autosave, so that several edits put this editor ahead of the version that was stored meanwhile.
        var session = new DraftSession(mail, shelf.Drafts["d1"], "sam@work.example");
        int copied = 0;
        session.Copied += () => copied++;
        var theirs = shelf.Drafts["d1"] = NewDraft(revision: 2) with { Body = "Theirs" };
        session.Edit(d => d with { Body = "Mine" });
        session.Edit(d => d with { Subject = "Mine too" });
        session.Edit(d => d with { To = "lee@client.example" });
        That(session.Current.Revision == 4, "Three edits");
        await session.Flush();
        That(shelf.Drafts["d1"] is { Body: "Theirs", Revision: 2 }, "Many edits do not outrun a version that was never shown");
        That(copied == 1 && shelf.Drafts["copy1"] is { Body: "Mine", Subject: "Mine too", To: "lee@client.example" } &&
            session is { Dirty: false, Current.Id: "copy1" }, "They go on as a copy");

        var form = shelf.Open();
        shelf.Drafts["d1"] = theirs with { Revision = 3, Body = "Newer" };
        await Fails("conflict", () => form.Session.Queue(form.Session.Current));
        That(shelf.Queued == 0, "An unseen version is not sent");
        await Fails("conflict", form.Session.Discard);
        That(shelf.Drafts["d1"].Body == "Newer", "Nor discarded");
        await form.Type(form.Body, "Still editable");
        That(form.Copies == 1 && shelf.Drafts["copy2"].Body == "Still editable" && shelf.Drafts["d1"].Body == "Newer", "The editor stays open for its own text");
    }

    private static async Task CopyWhileTyping()
    {
        var original = NewDraft("thread", revision: 1) with { SendAt = Start, RemindAt = Start + 600 };
        using var entered = new SemaphoreSlim(0);
        using var release = new ManualResetEventSlim();
        Draft? saved = null;
        await using var mail = new Mail(new Script()
            .On("save", r =>
            {
                var next = Field<Draft>(r, "draft");
                if (next.Id == original.Id) throw new MailException("conflict");
                That(Field<long>(r, "expectedRevision") == 1, "Next edit names the saved copy");
                return saved = next;
            })
            .On("recoverDraft", r =>
            {
                var mine = Field<Draft>(r, "draft");
                entered.Release();
                That(release.Wait(TimeSpan.FromSeconds(10)), "Copy released");
                return mine with { Id = "copy", ThreadId = null, SendAt = null, RemindAt = null, Revision = 1 };
            })
            .On("tracking", _ => throw new MailException("unavailable")));
        var writing = new DraftSession(mail, original, "sam@work.example");
        writing.Edit(d => d with { Body = "First" });
        var saving = writing.Flush();
        That(await entered.WaitAsync(TimeSpan.FromSeconds(10)), "Copy started");
        writing.Edit(d => d with { Body = "Last" });
        writing.Edit(d => d with { Subject = "Final" });
        release.Set();
        await saving;
        That(writing is { Dirty: false, Stored: true, Saved: 2 } &&
            saved is { Id: "copy", ThreadId: null, Body: "Last", Subject: "Final", SendAt: null, RemindAt: null },
            "Later edits belong to the copy and the removed thread stays detached");
    }

    private static async Task CheckRecovered()
    {
        var mine = NewDraft("thread", revision: 3) with { Attachments = [new("file", "text/plain", "YQ==")], Body = "My draft" };
        var good = mine with { Id = "copy", Revision = 1, SendAt = null, RemindAt = null };
        var answer = good;
        await using var mail = new Mail(new Script().On("recoverDraft", _ => answer));
        Task<Draft> Recover() => DraftSession.Recreate(mail, mine, "sam@work.example");
        foreach (var invalid in new[] { mine, good with { ThreadId = "another" }, good with { AccountId = "other" }, good with { Id = "" } })
        {
            answer = invalid;
            await Fails("wrongAccount", Recover);
        }
        foreach (var invalid in new[] { good with { Attachments = [] }, good with { Revision = 2 },
            good with { Body = "" }, good with { Bcc = "eve@work.example" }, good with { SendAt = Start } })
        {
            answer = invalid;
            await Fails("conflict", Recover);
        }
    }

    private static async Task SavedZero()
    {
        var shelf = new Shelf(NewDraft());
        await using var mail = shelf.Mail;
        var form = shelf.Open(stored: true);
        That(form.Session is { Stored: true, Saved: 0, Dirty: false }, "Opened as stored");
        await form.Session.Save();
        That(shelf.Drafts["d1"].Revision == 0, "Nothing to store");
        await form.Type(form.Body, "Edited");
        That(form.Copies == 0 && shelf.Drafts["d1"] is { Body: "Edited", Revision: 1 }, "An edit follows revision 0");

        shelf.Drafts["d1"] = NewDraft();
        form = shelf.Open(stored: true);
        await form.Session.Queue(form.Session.Current);
        That(shelf.Queued == 1, "Sent as it is stored");
        form = shelf.Open(stored: true);
        await form.Session.Discard();
        That(!shelf.Drafts.ContainsKey("d1"), "Discarded in the store too");

        // The same revision without a stored draft behind it.
        form = new(new DraftSession(mail, NewDraft(), "sam@work.example"));
        That(form.Session is { Stored: false, Saved: 0, Dirty: false }, "A new draft");
        await form.Type(form.Body, "First words");
        That(form.Copies == 0 && form.Session.Stored && shelf.Drafts["d1"] is { Body: "First words", Revision: 1 }, "Its first save expects none");
        shelf.Drafts.Clear();
        await form.Session.Discard();
        That(form.Copies == 0, "Discarding a draft that is already gone is done");
    }

    private static async Task SavedDraftReturn()
    {
        var shelf = new Shelf(NewDraft(revision: 2));
        await using var mail = shelf.Mail;
        var results = new SearchSession();
        Account[] accounts = [Work, Home];
        results.Select(mail, accounts, null, "");
        var original = new DraftRow("w", "d1", 2, "Quote", "kim@client.example", Start, false);
        var session = new DraftSession(mail, await mail.OpenDraft(original.AccountId, original.Id, original.Revision), Work.Email);
        session.Edit(draft => draft with { Body = "Updated" });
        That(await session.FlushForClose(() => true) && session.SavedInStore, "Close after saving the edit");
        DraftReturn Capture() => new(session.Current, results, 7, 3);
        var saved = Capture();
        var updated = original with { Revision = session.Saved, Updated = Start + 1 };
        DraftRow[] page = [original with { AccountId = "h" }, original with { Id = "d2" }, updated, original with { Id = "d3" }];
        results.Select(mail, accounts, null, "");
        int focus = Array.FindIndex(page, row => saved.Matches(row));
        That(saved.Current(7, 3) && focus == 2 && !page.Take(2).Any(row => saved.Matches(row)),
            "A same-list refresh follows the draft across groups without falling back to a lookalike or a different account");
        That(MailShortcuts.NextIndex(page.Length, -1, focus, 1) == 3 &&
            MailShortcuts.Enter(true, false, false, true) == MailShortcut.Open, "Navigate or reopen from focus without selecting in split view");
        var target = page[focus];
        That((await mail.OpenDraft(target.AccountId, target.Id, target.Revision)).Body == "Updated", "Enter reopens the saved revision");
        That(!saved.Current(8, 3) && !saved.Current(7, 4), "Later input wins over a pending return");
        results.SelectionChanged();
        That(!saved.Current(7, 3), "A newer selection wins");
        saved = Capture();
        results.Select(mail, accounts, Work.Id, "");
        results.Select(mail, accounts, null, "");
        That(!saved.Current(7, 3), "Leaving and returning to All accounts cancels the old focus request");
    }

    private static async Task ListedVersion()
    {
        var shelf = new Shelf(NewDraft(revision: 2));
        await using var mail = shelf.Mail;
        That((await mail.OpenDraft("w", "d1", 2)).Revision == 2, "The version in the list");
        await Fails("changed", () => mail.OpenDraft("w", "d1", 1));
        await Fails("changed", () => mail.OpenDraft("w", "d1", 3));
        await Fails("unavailable", () => mail.OpenDraft("w", "other", 2));
        shelf.Drafts["d1"] = NewDraft(revision: 2) with { AccountId = "h" };
        await Fails("wrongAccount", () => mail.OpenDraft("w", "d1", 2));
        shelf.Drafts["d1"] = NewDraft();
        That((await mail.OpenDraft("w", "d1", 0)).Revision == 0, "Revision 0 is a version like any other");
    }

    private static async Task SuggestionAccess()
    {
        var unknown = new Assistant { Sources = ["m1", "elsewhere"] };
        await Fails("conflict", () => unknown.Form.Session.Suggest("", default));
        var repeated = new Assistant { Sources = ["m1", "m1"] };
        var proposal = await repeated.Form.Session.Suggest("", default);
        That(Review.Sources(proposal.Result, proposal.Thread) is [{ Id: "m1" }], "Repeated sources are shown once");
        var source = proposal.Thread.Single();
        foreach (var other in new[] { source with { AccountId = "h" }, source with { ThreadId = "another" } })
            That(!await repeated.Form.Session.IsCurrent(proposal with { Thread = [other] }, default),
                "A matching message ID, revision and body cannot substitute for the cited mailbox and conversation");
        await repeated.Form.Session.Reject(proposal);
        That(repeated.Canceled is ["p1"] && repeated.Text == "Hello", "Keeping the draft withdraws the proposal");
        var older = new Assistant { ProposalId = null };
        await older.Form.Session.Reject(await older.Form.Session.Suggest("", default));
        That(older.Canceled.Count == 0, "Nothing to withdraw without an ID");
        var off = new Script().On("thread", _ => Array.Empty<Message>());
        foreach (var op in new[] { "suggest", "applySuggestion", "summary", "searchFilters", "sync" }) off.On(op, _ => throw new MailException("denied"));
        await using var refused = new Mail(off);
        await Fails("suggestionsOff", () => new DraftSession(refused, NewDraft(null), "sam@work.example").Suggest("", default));
        await Fails("suggestionsOff", () => refused.ApplySuggestion(NewDraft(), "p1", null));
        await Fails("suggestionsOff", () => refused.Summary(new("w", "t"), default));
        await Fails("suggestionsOff", () => refused.DescribeSearch("w", "unread"));
        await Fails("denied", () => refused.Sync("w", "token"));
    }

    private static readonly Snippet Price = new("s1", "w", 3, "Price", "650, valid until Friday"), Thanks = new("s2", "w", 1, "Thanks", "Thank you,\nSam");

    private static async Task SnippetRequests()
    {
        var asked = new List<string>();
        Snippet[] answer = [Price, Thanks];
        await using var mail = new Mail(new Script().On("snippets", r => { asked.Add(r.GetRawText()); return answer; }));
        var list = new SnippetList(mail, "w");
        await list.Load();
        await mail.AddSnippet("w", "Office", "Floor 2");
        await mail.SaveSnippet(Price, "Quote", "640");
        await mail.DeleteSnippet(Price);
        That(asked.SequenceEqual([
            """{"op":"snippets","accountId":"w","action":"list"}""",
            """{"op":"snippets","accountId":"w","action":"save","name":"Office","text":"Floor 2"}""",
            """{"op":"snippets","accountId":"w","action":"save","id":"s1","revision":3,"name":"Quote","text":"640"}""",
            """{"op":"snippets","accountId":"w","action":"delete","id":"s1","revision":3}"""]), "Requests as documented");
        That(list.Find("") is [{ Id: "s1" }, { Id: "s2" }] && list.Find("FRIDAY") is [{ Id: "s1" }] && list.Find("nothing").Length == 0, "Find in name and text");
        answer = [Price with { Text = "Thanks for asking" }, Thanks];
        await list.Load();
        That(list.Find("thanks") is [{ Id: "s2" }, { Id: "s1" }], "A match in the name comes first");

        asked.Clear();
        var foreign = Price with { AccountId = "h" };
        await Fails("wrongAccount", () => list.Delete(foreign));
        await Fails("wrongAccount", () => list.Save(new(foreign) { Text = "Mine" }));
        That(asked.Count == 0, "A snippet of another mailbox is refused before the engine is asked");
        answer = [Price, foreign];
        await Fails("wrongAccount", list.Load);
        await Fails("wrongAccount", () => list.Save(new() { Name = "Office", Text = "Floor 2" }));
        That(list.Items is [{ Id: "s1", AccountId: "w" }, { Id: "s2" }] && list.Deleted == 0, "An answer about another mailbox changes nothing");
    }

    // Whatever goes wrong, the text stays with the person who wrote it, and the next save cannot replace what nobody has seen.
    private static async Task SnippetProblems()
    {
        string? refusal = null;
        Snippet[] stored = [];
        await using var mail = new Mail(new Script().On("snippets", r =>
            refusal != null && Field<string>(r, "action") != "list" ? throw new MailException(refusal) : stored));
        async Task Refused(string engine, string shown, SnippetEdit edit, Snippet[]? meanwhile = null, int known = 2)
        {
            stored = [Price, Thanks, .. Enumerable.Range(3, known - 2).Select(i => Thanks with { Id = "s" + i, Name = "Thanks " + i })];
            var list = new SnippetList(mail, "w");
            await list.Load();
            (refusal, stored) = (engine, meanwhile ?? stored);
            var (name, text, original) = (edit.Name, edit.Text, edit.Original);
            await Fails(shown, () => list.Save(edit));
            refusal = null;
            That(edit.Name == name && edit.Text == text && edit.Changed, shown + " keeps the text");
            That(edit.Original == (shown is "snippetChanged" or "snippetGone" ? null : original), shown + " replaces only what was seen");
        }
        SnippetEdit New(string name, string text = "Text") => new() { Name = name, Text = text };

        await Refused("conflict", "snippetTaken", New("price"));
        await Refused("conflict", "snippetTaken", new(Price) { Name = "thanks" });
        await Refused("conflict", "snippetChanged", new(Price) { Text = "Mine" }, [Price with { Revision = 4, Text = "Newer" }, Thanks]);
        await Refused("unavailable", "snippetGone", new(Price) { Text = "Mine" }, [Thanks]);
        await Refused("storage", "storage", New("Office"));
        await Refused("internal", "internal", new(Price) { Text = "Mine" });

        // Lengths count characters as the engine does. An emoji is one, although Windows stores it as two.
        string emoji = string.Concat(Enumerable.Repeat("🙂", 80)), hidden = "\u202A";
        await Refused("invalid", "snippetName", New(" \n "));
        await Refused("invalid", "snippetName", New(emoji + "!"));
        await Refused("invalid", "snippetText", New("Office", " \r\n\t"));
        await Refused("invalid", "snippetText", New("Office", new string('x', 10_001)));
        await Refused("invalid", "snippetHidden", New(emoji, "Call +49 30 1234" + hidden));
        await Refused("invalid", "snippetHidden", New(hidden + "Office", new string('x', 9_999) + "\r\n"));
        await Refused("invalid", "snippetHidden", new(Price) { Text = hidden }, known: 100);
        await Refused("invalid", "snippetLimit", New("Office"), known: 100);

        var pasted = New("\u202AOffice\u202C 🙂", "\u2066+49 30\u2069\r\n\tFloor 2\u0007\r👍\U000E0067\U000E007F café");
        pasted.RemoveHidden();
        That(pasted is { Name: "Office 🙂", Text: "+49 30\n\tFloor 2\n👍 café" }, "Only what the engine refuses is taken out");
        That(!new SnippetEdit(Thanks) { Text = "Thank you,\rSam" }.Changed && new SnippetEdit(Thanks) { Text = "Thank you, Sam" }.Changed &&
            !new SnippetEdit().Changed, "The line breaks of a text box are not a change");
    }

    private static async Task SnippetUndo()
    {
        var stored = new List<Snippet> { Price, Thanks };
        string? refusal = null;
        int added = 0;
        await using var mail = new Mail(new Script().On("snippets", r =>
        {
            var action = Field<string>(r, "action");
            if (action == "delete")
            {
                if (stored.RemoveAll(s => s.Id == Field<string>(r, "id") && s.Revision == Field<long>(r, "revision")) == 0)
                    throw new MailException(stored.Any(s => s.Id == Field<string>(r, "id")) ? "conflict" : "unavailable");
            }
            else if (action == "save")
            {
                if (refusal != null) throw new MailException(refusal);
                stored.Add(new("new" + ++added, "w", 1, Field<string>(r, "name"), Field<string>(r, "text")));
            }
            return stored.OrderBy(s => s.Name).ToArray();
        }));
        var list = new SnippetList(mail, "w");
        await list.Load();
        await list.Delete(Price);
        await list.Delete(Thanks);
        That(list.Items.Length == 0 && list.Deleted == 2, "Both are gone");
        refusal = "storage";
        await Fails("storage", list.Undo);
        That(list.Deleted == 2, "A failed undo can be repeated");
        refusal = null;
        var back = await list.Undo();
        That(back.Id == "new1" && back with { Id = "s2" } == Thanks && list.Deleted == 1, "The latest one comes back first");
        await list.Undo();
        That(list.Items.Select(s => (s.Name, s.Text)).SequenceEqual([(Price.Name, Price.Text), (Thanks.Name, Thanks.Text)]) && list.Deleted == 0, "Then the other one");

        var seen = list.Items[0];
        stored[stored.IndexOf(seen)] = seen with { Revision = 2, Text = "Newer" };
        await Fails("conflict", () => list.Delete(seen));
        That(list.Items[0].Text == "Newer" && list.Deleted == 0, "A newer version is shown and not deleted");
        stored.RemoveAll(s => s.Id == seen.Id);
        await list.Delete(list.Items[0]);
        That(list.Items is [{ Name: "Thanks" }] && (await list.Undo()).Text == "Newer", "One that was deleted elsewhere can come back as well");
    }

    private static async Task SnippetInserted()
    {
        var saves = new List<Draft>();
        await using var mail = new Mail(new Script().On("save", r => { saves.Add(Field<Draft>(r, "draft")); return saves[^1]; }));
        var draft = NewDraft(revision: 1) with { Body = "Hello Kim,\n\nBest" };
        var form = new Form(new DraftSession(mail, draft, "studio@work.example"));
        await Dispatcher.Settle();
        form.Body.Select(11, 0);
        await form.Insert(Thanks);
        That(form.Body.Text == "Hello Kim,\rThank you,\rSam\rBest" && form.Body.SelectionStart == 25 && form.Body.SelectionLength == 0, "At the cursor, which moves behind it");
        That(saves is [var once] && once with { Attachments = draft.Attachments } == draft with { Body = "Hello Kim,\nThank you,\nSam\nBest", Revision = 2 } &&
            !form.Session.Dirty, "One edit of the message text and nothing else");
        form.Body.Select(0, 10);
        await form.Insert(Price with { Text = "<b>{name}</b>" });
        That(saves.Count == 2 && saves[^1].Body == "<b>{name}</b>\nThank you,\nSam\nBest", "Over the selection, as plain text");

        await Fails("wrongAccount", () => form.Insert(Thanks with { AccountId = "h" }));
        That(saves.Count == 2 && form.Body.Text.StartsWith("<b>") && form.Session.Current.Revision == 3, "A snippet of another mailbox never gets into the message");
    }
}
