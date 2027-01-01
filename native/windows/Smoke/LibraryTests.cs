using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using static Spoke.Smoke.Expect;
using static Spoke.Smoke.StandIn;

namespace Spoke.Smoke;

// The binding and client rules against the real Rust library, with sample mail in temporary folders.
internal static class LibraryTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("separate delivery with a scheduled draft", SeparateSendTests.Native),
        ("separate delivery of a reopened new draft", SeparateSendTests.NativeReopened),
        ("one message to everyone after a separate send", SeparateSendTests.NativeGroup),
        ("paired device settings", PairingSessionTests.Native),
        ("paired device settings in connected mail", PairingSessionTests.NativeConnected),
        ("inbox, search and undo", Inbox), ("draft recovery", Recovery), ("forward", Forward),
        ("opening is not editing", OpeningIsNotEditing), ("draft conflict keeps both versions", Conflict),
        ("draft rows and discard undo", DraftRows),
        ("queue and discard races", Races), ("store switching", Switching), ("vault key safety", VaultKeys),
        ("outbox across restarts", OutboxRestart), ("reminders", Reminders), ("searches and filters", Searches),
        ("search match ranges and labels", MatchDetails),
        ("suggestion review", Suggestions), ("attachments", Files), ("mailbox state", State),
        ("snippets of one mailbox", Snippets), ("snippet limits", SnippetLimits),
        ("unread inbox membership", UnreadInbox),
        ("opened mail in the sample inbox", ReaderVisitTests.Native),
        ("model setup and preview in sample mail", EndpointTests.Native),
        ("mail providers by address", Providers),
        ("search matches in sample mail", Matches),
        ("saved reply in sample mail", SavedReply),
        ("reschedule, complete and restore a follow-up", FollowUps),
        ("open a draft in one conversation", ThreadDrafts),
        ("undo discard and resume a reply in sample mail", UndoReply),
        ("draft previews in sample mail", DraftPreviews),
        ("mailbox overview in sample mail", Overview),
        ("unseen draft versions in sample mail", UnseenVersions),
        ("original of a reply in sample mail", Original),
        ("reply and forward match the displayed message", DisplayedMessage),
        ("conversation of a reply in sample mail", ReplyConversationTests.Native),
        ("empty reply refused in sample mail", EmptyReply),
        ("local rules in a sample mailbox", LocalRules),
        ("sample inbox achievements", InboxDays),
        ("tracking choices in sample mail", TrackingTests.Native),
        ("sample mail sent without an image", TrackingTests.NativeSend),
        ("writing style in sample mail", WritingTests.Native),
        ("prepared replies in sample mail", WritingTests.NativeReplies),
        ("handoff preview in sample mail", HandoffTests.Native),
        ("device model with sample mail", DeviceModelTests.Native),
        ("alert opt-in in sample mail", ReminderAlertTests.Native),
        ("reader image settings in sample mail", PictureTests.Native),
        ("send undo across two accounts in sample mail", SendUndoTests.TwoAccounts),
        ("a new send time in sample mail", SendUndoTests.RescheduledSample)
    ];

    private static readonly ThreadKey Quote = new("work", "quote");
    private static long Now => DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    private static async Task<Draft> Reply(Store store, string thread = "quote") =>
        await Composition.Start(store.Mail, store.Work, ComposeMode.Reply, thread, null, _ => Task.FromResult<string?>(null))
            ?? throw new InvalidOperationException("No draft");

    // The list has only rows. Each draft opens on its own, as in the app.
    private static async Task<Draft[]> Drafts(Mail mail) =>
        await Task.WhenAll((await mail.Drafts()).Rows.Select(r => mail.OpenDraft(r.AccountId, r.Id)));

    private static async Task<ThreadKey[]> Find(Mail mail, string? account = null, View view = View.Inbox, string? query = null) =>
        (await mail.List(account, view, query, 200)).Rows.Select(r => r.Key).ToArray();

    private static async Task Inbox()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        That(store.Accounts.Length == 2 && store.Accounts.All(a => a.Sample), "Two sample mailboxes");
        var first = await mail.List(limit: 2);
        That(first.Rows.Length is > 0 and <= 2 && first.Rows[0].Key == Quote, "First page order");
        var one = await mail.List(view: View.All, limit: 1);
        var two = await mail.List(view: View.All, limit: 1, offset: 1);
        That(one.More && one.Rows.Length == 1 && two.Rows.Length == 1 && two.Rows[0].Key != one.Rows[0].Key, "Paging");
        var messages = await mail.Thread(Quote);
        That(messages.Any(m => m.Body.Contains("650")) && messages.All(m => m.AccountId == "work"), "Corrected price");
        var receipt = await mail.Mutate([Quote], Mutation.Archive);
        That(receipt.Changed == 1 && !(await Find(mail)).Contains(Quote), "Archive");
        await mail.Undo(receipt.ReceiptId);
        That((await mail.List(limit: 2)).Rows[0].Key == Quote, "Undo");
        await Fails("unavailable", () => mail.Undo(receipt.ReceiptId));
        That((await Find(mail, query: "renewal")).Contains(new("personal", "renewal")), "Search covers every mailbox");
        That((await Find(mail, "personal", View.Newsletters)).Contains(new("personal", "renewal")), "Newsletter");
        using var canceled = new CancellationTokenSource();
        canceled.Cancel();
        await Canceled(mail.List(ct: canceled.Token));
        var snooze = await mail.Snooze([Quote], Now + 3600);
        That((await Find(mail, view: View.Snoozed)).Contains(Quote) && !(await Find(mail)).Contains(Quote), "Snooze");
        await mail.Undo(snooze.ReceiptId);
        That((await Find(mail)).Contains(Quote), "Undo snooze");
    }

    private static async Task UnreadInbox()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        async Task<bool> Visible(string? account = "work") =>
            (await Find(mail, account, View.UnreadInbox, "")).Contains(Quote);

        await mail.Mutate([Quote], Mutation.Read(true));
        That(!await Visible() && (await Find(mail, "work")).Contains(Quote), "Read mail stays in the full inbox");
        await mail.Mutate([Quote], Mutation.Read(false));
        That(await Visible() && await Visible(null) && !await Visible("personal"), "Unread mail respects the selected account");
        var archived = await mail.Mutate([Quote], Mutation.Archive);
        That(!await Visible() && (await Find(mail, "work", View.All, "is:unread")).Contains(Quote),
            "Archived unread mail stays searchable outside the inbox");
        await mail.Undo(archived.ReceiptId);
        That(await Visible(), "Undo restores the unread conversation");
        await mail.Snooze([Quote], Now + 3600);
        That(!await Visible() && (await Find(mail, "work", View.Snoozed)).Contains(Quote), "Snoozed mail leaves the unread inbox");
    }

    private static async Task LocalRules()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var message = (await mail.Thread(Quote)).Last();
        var saved = await mail.SaveRule(Quote.AccountId, new("Test label", Sender: message.From));
        That(!saved.Enabled && saved.Id != null, "Rule starts off");
        var rules = await mail.Rules(Quote.AccountId);
        That(rules.Suggestions.Length > 0 && rules.Rules.Contains(saved), "Rule and suggestions listed");
        var page = await mail.PreviewRule(Quote.AccountId, saved);
        int index = page.Matches.ToList().FindIndex(m => m.MessageId == message.Id);
        That(index >= 0, "Disabled rule can preview");
        var applied = await mail.ApplyRule(page, [index]);
        That(applied.Count == 1 && (await mail.Rules(Quote.AccountId)).Undo.Any(item => item.Receipt == applied.Receipt), "Undo history");
        async Task<MessageLabels> Current() => (await mail.Labels(Quote)).Single(m => m.MessageId == message.Id);
        That((await Current()).Labels.Contains(saved.Label), "Only selected message labeled");
        That(await mail.CorrectLabel(Quote.AccountId, message.Id, saved.Label, false) && (await Current()).Exceptions.Contains(saved.Label),
            "Removal creates an exception");
        That(await mail.CorrectLabel(Quote.AccountId, message.Id, saved.Label, true), "Restore a local label");
        That(await mail.UndoLabels(Quote.AccountId, applied.Receipt) == 0 && (await Current()).Labels.Contains(saved.Label),
            "Manual restoration survives bulk undo");
        await mail.DeleteRule(Quote.AccountId, saved.Id!);
        That((await Current()).Labels.Contains(saved.Label), "Deleting a rule keeps earlier labels");
        var cleanup = await mail.PreviewCleanup(Quote.AccountId, message.From);
        That(cleanup.Matches.Count <= 100, "Bounded sender preview");
    }

    private static async Task InboxDays()
    {
        await using var store = await Store.Sample();
        Task<InboxAchievements> Check(AchievementAction action) => store.Mail.Achievements("work", action, DateTimeOffset.Now);
        var first = await Check(AchievementAction.Status);
        That(first.Enabled && first.InboxCount > 0, "Sample begins enabled");
        await store.Mail.List("work", query: "unmatchedsearchstring1234");
        That((await Check(AchievementAction.Status)).InboxCount == first.InboxCount, "A search cannot empty the inbox");
        That(!(await Check(AchievementAction.Disable)).Enabled, "Turn off tracking");
        That((await Check(AchievementAction.Enable)).Enabled, "Turn tracking back on");
        That(await Check(AchievementAction.Reset) is { Enabled: false, Streak: 0, Best: 0, Days: 0, Today: false }, "Reset clears and disables");
        That(!(await Check(AchievementAction.Status)).Enabled, "Sample stays off after reset");
    }

    private static async Task Recovery()
    {
        const string body = "Check the updated price — café ✓\nThanks";
        await using var store = await Store.Sample();
        var form = await Form.Open(store.Mail, await Reply(store));
        await form.Type(form.Body, body);
        That(!form.Session.Dirty && form.Session.Saved == 1, "Typing is saved");
        await store.Restart();
        var restored = (await Drafts(store.Mail)).Single();
        That(restored.Body == body && restored.AccountId == "work" && restored.ThreadId == "quote", "Draft survives a restart");
        try { Review.CheckIdentity(restored, store.Accounts.Single(a => a.Id == "personal"), "quote"); throw new Exception("Wrong account accepted"); }
        catch (MailException e) when (e.Code == "wrongAccount") { }
    }

    private static async Task Forward()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var row = (await mail.List(view: View.All, query: "has:attachment", limit: 200)).Rows[0];
        var account = store.Accounts.Single(a => a.Id == row.AccountId);
        var draft = await Composition.Start(mail, account, ComposeMode.Forward, row.ThreadId, null, _ => Task.FromResult<string?>(null));
        That(draft is { ThreadId: null, Attachments.Length: > 0 } && draft.AccountId == row.AccountId,
            "A forward has no thread and keeps the attachments");
        var form = await Form.Open(mail, draft!);
        await form.Type(form.To, "kim@client.example");
        var sent = await form.Session.Queue(form.Session.Current);
        That(sent.State == "queued" && (await Drafts(mail)).Length == 0, "A forward can be sent");
    }

    private static async Task SavedReply()
    {
        await using var store = await Store.Sample();
        int asked = 0;
        // One entry per warning about another reply. True leads to Outbox, false to Drafts.
        var warned = new List<bool>();
        async Task<Draft?> Begin(Spoke.SavedReply answer = Spoke.SavedReply.Cancel, ComposeMode mode = ComposeMode.Reply, bool another = false) =>
            (await Composition.Reply(store.Mail, store.Work, mode, "quote", null, _ => Task.FromResult<string?>(null),
                () => { asked++; return Task.FromResult(answer); }, warning => { warned.Add(warning.Outbox); return Task.FromResult(another); }))?.Draft;
        async Task<bool> Marked() => (await store.Mail.List("work")).Rows.Single(row => row.ThreadId == "quote").HasDraft;
        var form = await Form.Open(store.Mail, (await Begin())!);
        That(!await Marked(), "Opening a reply doesn't put a draft mark in the inbox");
        That(form.Session.Saved == 0 && (await Drafts(store.Mail)).Length == 0, "Starting a reply stores nothing");
        await form.Type(form.Body, "Saved text");
        var saved = form.Session.Current;
        await store.Restart();
        That(await Marked(), "The saved reply is visible from the inbox");
        var queued = await store.Mail.Queue(saved, await store.Mail.Identity(saved));
        That(!await Marked(), "A queued reply is no longer marked Draft");
        That(await Begin() == null && warned is [true], "Reply leads to the queued one in Outbox first");
        That(await Begin(another: true) is { Revision: 0 } second && second.Id != saved.Id && warned is [true, true], "New reply starts beside it");
        That((await store.Mail.Outbox("work")).Single().DraftId == queued.DraftId && (await Drafts(store.Mail)).Length == 0, "The queued reply stays as it is");
        warned.Clear();
        await store.Mail.CancelSend(queued);
        That(await Marked(), "Cancel puts the reply back in Drafts");
        That(await Begin() is { Body: "Saved text" } same && (same.Id, same.Revision) == (saved.Id, saved.Revision) && asked == 0, "Reply continues it after a restart");
        That(warned.Count == 0, "Without a warning");
        That(await Begin(mode: ComposeMode.ReplyAll) == null && warned is [false] && asked == 0, "Reply all leads to it in Drafts first");
        That(await Begin(mode: ComposeMode.ReplyAll, another: true) is { Revision: 0 } all && all.Id != saved.Id && warned is [false, false],
            "New reply starts beside the saved one");
        That((await Drafts(store.Mail)).Single() is { Body: "Saved text" } beside && (beside.Id, beside.Revision) == (saved.Id, saved.Revision),
            "The saved reply is not replaced");
        warned.Clear();

        var alternate = saved with { To = "kim@client.example", Revision = saved.Revision + 1 };
        await Fails("conflict", () => store.Mail.Save(alternate));
        saved = await store.Mail.Save(alternate, saved.Revision);
        That(await Begin() == null && asked == 1, "Other recipients are a question first");
        That(await Begin(Spoke.SavedReply.Continue) is { To: "kim@client.example", Body: "Saved text" } kept && kept.Id == saved.Id, "Continue keeps them");
        That(await Begin(Spoke.SavedReply.New) is { Revision: 0 } fresh && fresh.Id != saved.Id && fresh.To != saved.To, "New reply starts over");
        await Fails("conflict", () => Composition.Reply(store.Mail, store.Work, ComposeMode.Reply, "quote", null, _ => Task.FromResult<string?>(null), async () =>
        {
            saved = await store.Mail.Save(saved with { Revision = saved.Revision + 1 }, saved.Revision);
            return Spoke.SavedReply.Continue;
        }, _ => throw new InvalidOperationException("Warned about another reply")));
        That((await Drafts(store.Mail)).Single() is { Body: "Saved text", To: "kim@client.example" } left && left.Id == saved.Id, "The saved reply stays");

        await Fails("conflict", () => store.Mail.Discard("work", saved.Id));
        await store.Mail.Discard("work", saved.Id, saved.Revision);
        That(!await Marked(), "The discarded draft lost its mark");
        That(await Begin() is { Revision: 0 } next && next.Id != saved.Id && asked == 3 && warned.Count == 0, "A discarded reply does not come back");
    }

    private static async Task ThreadDrafts()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var launch = new ThreadKey("work", "launch");
        async Task Refused(ThreadKey key, DraftRow listed)
        {
            try { await mail.OpenThreadDraft(key, listed, requireSingle: false); }
            catch (MailException e) when (e.Code is "unavailable" or "conflict") { return; }
            throw new InvalidOperationException("The engine opened a draft outside the conversation or after queueing");
        }
        await mail.Save((await Reply(store, launch.ThreadId)) with { Body = "Elsewhere", Revision = 1 });
        That(await mail.ThreadDrafts(Quote) is { Rows.Length: 0, More: false }, "Another conversation has no bearing on this one");

        var file = new Attachment("terms.txt", "text/plain", Convert.ToBase64String("Terms"u8));
        var saved = await mail.Save((await Reply(store)) with { Body = "Saved reply", Revision = 1, To = "kim@client.example",
            Cc = "lee@client.example", Bcc = "archive@northwind.example", Attachments = [file] });
        var sender = await mail.Identity(saved);
        store.Engine.Clear();
        var page = await mail.ThreadDrafts(Quote, 2);
        var row = page.Rows.Single();
        That(!page.More && row.Id == saved.Id && row is
            { Preview: "", CcPreview: null, BccPreview: null, HasCc: true, HasBcc: true, HasAttachments: true },
            "Only metadata for the saved reply");
        var start = await mail.OpenThreadDraft(Quote, row, requireSingle: true);
        That(start is { Resumed: true, RecipientsChanged: true, OtherReply: null }, "Review the recipients of the saved version");
        That(start.ReplyContext == new ReplyContext(sender, true, "Saved reply"),
            "Review shows the saved sender, comparison with the current message and saved text");
        var opened = start.Draft;
        That(store.Engine.Calls is [{ Op: "threadDraftRows" }, { Op: "openThreadDraft" }], "Opening reads only the listed draft");
        var session = await DraftSession.Open(mail, opened, stored: true);
        That(session.SavedInStore && session.Sender == sender && opened with { Attachments = saved.Attachments } == saved &&
            opened.Attachments.SequenceEqual(saved.Attachments), "The editor keeps sender, recipients, files and revision");
        await Refused(launch, row);

        var listed = (await mail.Drafts("work", includePreview: true)).Rows.Single(r => r.Id == saved.Id);
        That(listed is { CcPreview: null, BccPreview: null } && await mail.DraftCc(listed) == saved.Cc,
            "Only the requested Cc is shown without opening the draft");

        saved = await mail.Save(saved with { Revision = 2, Body = "Revised" }, saved.Revision);
        await Fails("conflict", () => mail.DraftCc(listed));
        await Fails("conflict", () => mail.OpenThreadDraft(Quote, row, requireSingle: true));
        var other = await mail.Save((await Reply(store)) with { Body = "Second reply", Revision = 1 });
        var first = await mail.ThreadDrafts(Quote, 1, includePreview: true);
        var second = await mail.ThreadDrafts(Quote, 1, 1, includePreview: true);
        That(first.More && !second.More && new[] { first.Rows.Single().Id, second.Rows.Single().Id }.ToHashSet().SetEquals([saved.Id, other.Id]) &&
            first.Rows.Single().Preview.Length > 0, "Both drafts are visible across scoped pages");
        var choice = new[] { first.Rows.Single(), second.Rows.Single() }.Single(r => r.Id == saved.Id);
        That(choice.CcPreview == saved.Cc && choice.BccPreview == saved.Bcc && choice.Preview == "Revised",
            "The chosen row identifies both copied addresses and the revised text");
        await Fails("conflict", () => mail.OpenThreadDraft(Quote, choice, requireSingle: true));
        var chosen = await mail.OpenThreadDraft(Quote, choice, requireSingle: false);
        That(chosen.Draft.Body == "Revised" && chosen.ReplyContext == new ReplyContext(sender, true, choice.Preview),
            "Only a picker selection opens one of multiple versions in a conversation");
        await mail.Discard("work", other.Id, other.Revision);
        var latest = (await mail.ThreadDrafts(Quote, 2)).Rows.Single();
        var queued = await mail.Queue(saved, sender, saved.Revision);
        await Refused(Quote, latest);
        await Fails("conflict", () => mail.DraftCc(latest));
        That((await mail.ThreadDrafts(Quote)).Rows.Length == 0 && (await mail.Outbox("work")).Single().DraftId == queued.DraftId,
            "A pending send leaves the draft list");
    }

    private static async Task DisplayedMessage()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var thread = await mail.Thread(Quote);
        var latest = thread.Last(m => m.Folder != "drafts");
        var source = new ComposeSource(latest.Id, latest.ComposeVersion);
        That(!string.IsNullOrEmpty(source.Version), "The current message has a reply version");
        var earlier = source with { Id = thread[0].Id };
        var changed = source with { Version = "outdated" };
        await Fails("replyTargetChanged", () => mail.BeginReply("work", ComposeMode.Reply, "quote", expectedSource: earlier));
        await Fails("replyTargetChanged", () => mail.BeginReply("work", ComposeMode.ReplyAll, "quote", expectedSource: changed));
        await Fails("replyTargetChanged", () => mail.Compose("work", ComposeMode.Forward, "quote", expectedSource: changed));
        var reply = await mail.BeginReply("work", ComposeMode.Reply, "quote", expectedSource: source);
        var original = await mail.ReplySource(Quote, reply.Draft.Id);
        That(original.Message.Id == latest.Id && !reply.Resumed, "The matching reply keeps its original");
        var forward = await mail.Compose("work", ComposeMode.Forward, "quote", expectedSource: source);
        That(forward.Attachments.Length > 0 && forward.Attachments.Length == latest.Attachments.Length,
            "The matching forward includes the displayed files");
    }

    private static async Task Original()
    {
        await using var store = await Store.Sample();
        var draft = await Reply(store);
        var latest = (await store.Mail.Thread(Quote)).Last(m => m.Folder != "drafts");
        var original = await store.Mail.ReplySource(Quote, draft.Id);
        That(original.Newer == 0 && original.Message.Id == latest.Id && original.Message.Body == latest.Body, "A reply that isn't saved yet has its original");
        That(original.Earlier == 1 && original.Message.Body.Contains("650") && original.ConversationLabel == "Show 1 earlier message",
            "The corrected quote points back to the earlier estimate");
        var part = original.Message.FileAt(0);
        That(part is { Bytes: > 0 } && part == latest.FileAt(0) && original.Message.Attachments[0].Data == "",
            "The original has file references but no file contents");
        var file = await store.Mail.Attachment(original.Message, 0);
        That(Convert.FromBase64String(file.Data).Length == part!.Bytes && draft.Attachments.Length == 0,
            "Opening the original file keeps it out of the reply");
        That((await Drafts(store.Mail)).Length == 0, "Looking at it stores nothing");
        await Fails("originalGone", () => store.Mail.ReplySource(Quote, "missing"));
    }

    // The app and the engine have to agree on what the engine itself put into the reply.
    private static async Task EmptyReply()
    {
        await using var store = await Store.Sample();
        var signature = store.Work.Signature;
        var form = await Form.Open(store.Mail, await Reply(store));
        var prefilled = form.Session.Current.Body;
        That(signature.Length > 0 && prefilled.Contains(signature) && form.Session.Current.IsEmptyReply(signature), "Only the signature");
        await Fails("emptyReply", () => form.Session.Queue(form.Session.Current));
        That(!form.Session.SendUncertain && (await store.Mail.Outbox()).Length == 0 && (await Drafts(store.Mail)).Length == 1, "Refused and kept as a draft");
        await form.Type(form.Body, " \n");
        That(form.Session.Current.IsEmptyReply(signature), "Only spaces");
        await Fails("emptyReply", () => form.Session.Queue(form.Session.Current));
        await form.Type(form.Body, prefilled + "\nPS: Tuesday works.");
        That(!form.Session.Current.IsEmptyReply(signature) &&
            (await form.Session.Queue(form.Session.Current)).State == "queued", "A postscript below the signature can be sent");
    }

    private static async Task OpeningIsNotEditing()
    {
        await using var store = await Store.Sample();
        var stored = await store.Mail.Save((await Reply(store)) with { Revision = 1, Body = "First line\nSecond line\n", To = "kim@client.example" });
        store.Engine.Clear();
        var form = await Form.Open(store.Mail, stored);
        await Dispatcher.Settle();
        await form.Session.Flush();
        That(form.Body.Text == "First line\rSecond line\r", "The control changed the line breaks");
        That(store.Engine.Count("save") == 0 && form.Session.Current == stored, "Opening a draft writes nothing");
        var untouched = await Form.Open(store.Mail, await Reply(store, "launch"));
        await Dispatcher.Settle();
        await untouched.Session.Flush();
        That(store.Engine.Count("save") == 0 && (await Drafts(store.Mail)).Length == 1, "An untouched reply is not stored");
        await form.Type(form.Body, form.Body.Text + "Third line");
        That(store.Engine.Count("save") == 1 && (await Drafts(store.Mail)).Single() is
            { Body: "First line\nSecond line\nThird line", Revision: 2 }, "One edit, one save, with the original line breaks");
        form.Session.Edit(d => d with { Body = "Inserted" });
        await Dispatcher.Settle();
        await form.Session.Flush();
        That(form.Body.Text == "Inserted" && store.Engine.Count("save") == 2 && form.Session.Current.Revision == 3,
            "A command counts as one edit");
        await untouched.Session.Save();
        That((await Drafts(store.Mail)).Length == 2, "Save stores an untouched draft on request");
    }

    // Nothing in the folder of the store shows these words.
    private static async Task Unreadable(Store store, params string[] words)
    {
        var files = Directory.GetFiles(store.Folder, "*", SearchOption.AllDirectories);
        // The engine keeps the empty mail.lock locked, so that one cannot be opened.
        var filled = files.Where(f => new FileInfo(f).Length > 0).ToArray();
        That(filled.Length > 0, "The store is on disk");
        foreach (var path in filled)
        {
            // Keep the engine open so the live WAL and shared memory are checked too.
            // File.ReadAllBytesAsync denies the write access SQLite already holds on Windows.
            await using var file = new FileStream(path, FileMode.Open, FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete, 4096, FileOptions.Asynchronous | FileOptions.SequentialScan);
            var bytes = new byte[checked((int)file.Length)];
            await file.ReadExactlyAsync(bytes);
            foreach (var word in words)
                That(bytes.AsSpan().IndexOf(Encoding.UTF8.GetBytes(word)) < 0 && bytes.AsSpan().IndexOf(Encoding.Unicode.GetBytes(word)) < 0,
                    $"{word} is encrypted in {Path.GetFileName(path)}");
        }
    }

    private static async Task Conflict()
    {
        const string mine = "My version ✓ aubergine", theirs = "Their version ✓ periwinkle";
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var file = new Attachment("terms.txt", "text/plain", Convert.ToBase64String(Encoding.UTF8.GetBytes("Terms")));
        var stored = await mail.Save((await Reply(store)) with { Revision = 1, Body = "Start", Attachments = [file] });
        var form = await Form.Open(mail, stored);
        await mail.Save(stored with { Revision = 2, Body = theirs });
        await form.Type(form.Body, mine);
        That(form.Copies == 1 && form.Session.Current.Id != stored.Id && !form.Session.Dirty, "The edits continue as a second draft");
        await form.Type(form.Body, mine + "!");
        That(form.Copies == 1, "One copy for one conflict");
        await store.Restart();
        var drafts = await Drafts(store.Mail);
        That(drafts.Length == 2 && drafts.Single(d => d.Id == stored.Id).Body == theirs, "The other version is unchanged");
        That(drafts.Single(d => d.Id != stored.Id) is { ThreadId: "quote", AccountId: "work", Attachments: [{ Name: "terms.txt" }] } copy &&
            copy.Body == mine + "!" && copy.Attachments[0].Data == file.Data, "The copy keeps its thread, account and file");
        await Unreadable(store, "aubergine", "periwinkle", "terms.txt");

        var alias = await store.Mail.Compose("work", ComposeMode.New, sender: "studio@northwind.example");
        var removed = await Form.Open(store.Mail, await store.Mail.Save(alias with { Revision = 1, Subject = "Studio" }));
        await store.Mail.Discard("work", alias.Id);
        await removed.Type(removed.Subject, "Studio visit");
        That(removed.Copies == 1 && (await Drafts(store.Mail)).Any(d => d.Subject == "Studio visit") &&
            await store.Mail.Identity(removed.Session.Current) == "studio@northwind.example", "A draft removed elsewhere keeps its new edits and sender");
    }

    private static async Task UnseenVersions()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var first = await mail.Save((await Reply(store)) with { Revision = 1, To = "kim@client.example", Body = "Start" }, Mail.NotStored);
        That((await mail.Save(first, Mail.NotStored)).Revision == 1, "Saving the same again is allowed");
        await Fails("conflict", () => mail.Save(first with { Revision = 5, Body = "Other" }, Mail.NotStored));

        // Several edits before the first save put this editor ahead of the other version.
        var session = await DraftSession.Open(mail, first);
        var theirs = await mail.Save(first with { Revision = 2, Body = "Theirs" }, 1);
        foreach (var text in new[] { "M", "Mi", "Mine" }) session.Edit(d => d with { Body = text });
        await session.Flush();
        That(session.Current.Id != first.Id && !session.Dirty && (await mail.OpenDraft("work", first.Id, 2)).Body == "Theirs" &&
            (await mail.OpenDraft("work", session.Current.Id)).Body == "Mine", "Both versions are kept");

        session = await DraftSession.Open(mail, theirs);
        await mail.Save(theirs with { Revision = 3, Body = "Newer" }, 2);
        await Fails("conflict", () => session.Queue(session.Current));
        await Fails("conflict", session.Discard);
        await Fails("changed", () => mail.OpenDraft("work", first.Id, 2));
        That((await mail.Outbox()).Length == 0 && (await mail.OpenDraft("work", first.Id, 3)).Body == "Newer", "A version nobody saw is neither sent nor discarded");
        session = await DraftSession.Open(mail, await mail.OpenDraft("work", first.Id, 3));
        await session.Discard();
        await Fails("unavailable", () => mail.OpenDraft("work", first.Id));

        // Revision 0 can be stored too.
        var zero = await mail.Save(await Reply(store, "launch"), Mail.NotStored);
        session = await DraftSession.Open(mail, zero, stored: true);
        session.Edit(d => d with { Body = "After zero" });
        await session.Flush();
        That(session.Current.Id == zero.Id && (await mail.OpenDraft("work", zero.Id, 1)).Body == "After zero", "An edit follows a stored revision 0");
    }

    private static async Task UndoReply()
    {
        await using var store = await Store.Sample();
        var draft = (await store.Mail.BeginReply("work", ComposeMode.Reply, "quote")).Draft;
        var original = await store.Mail.ReplySource(Quote, draft.Id);
        var saved = await store.Mail.Save(draft with { Body = "Hold this quote through Friday.", Revision = 1,
            SendAt = Now + 3600, RemindAt = Now + 7200 });
        var sender = await store.Mail.Identity(saved);
        var settings = await DraftTracking.Read(store.Mail, saved);
        await store.Mail.Discard("work", saved.Id, saved.Revision);
        await store.Restart();
        var undo = new DiscardUndo(store.Mail);
        undo.Remember(saved, sender, settings);
        var copy = await undo.Restore() ?? throw new InvalidOperationException("Undo lost the reply");
        That(copy.Id != saved.Id && copy.ThreadId == "quote" && copy.Body == saved.Body && !undo.Detached &&
            undo.HadTimes && undo.KeptTracking && copy.SendAt == null && copy.RemindAt == null, "Undo clears times and keeps the reply");
        await store.Restart();
        var resumed = await store.Mail.BeginReply("work", ComposeMode.Reply, "quote");
        That(resumed.Resumed && resumed.Draft.Matches(copy) && await store.Mail.Identity(copy) == sender &&
            (await store.Mail.ReplySource(Quote, copy.Id)).Message.Id == original.Message.Id, "Reply opens the recovered draft and original");
        That(!(await store.Mail.BeginReply("personal", ComposeMode.Reply, "weekend")).Resumed &&
            !(await store.Mail.BeginReply("work", ComposeMode.ReplyAll, "quote")).Resumed, "Other mailboxes and reply modes stay separate");
        That((await store.Mail.Outbox()).Length == 0 && (await Drafts(store.Mail)).Single().Id == copy.Id,
            "The restored reply stays in Drafts");
    }

    private static async Task DraftRows()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var file = new Attachment("terms.txt", "text/plain", Convert.ToBase64String("Terms"u8));
        var alias = await mail.Compose("work", ComposeMode.New, sender: "studio@northwind.example");
        var studio = await mail.Save(alias with { Revision = 1, To = "kim@client.example", Subject = "Studio", Body = "Text", Attachments = [file] });
        await mail.Save((await Reply(store)) with { Revision = 1, Body = "Reply" });
        var page = await mail.Drafts(limit: 1);
        That(page is { More: true, Rows.Length: 1 } && (await mail.Drafts(limit: 1, offset: 1)) is { More: false, Rows.Length: 1 }, "Paging");
        var row = (await mail.Drafts("work")).Rows.Single(r => r.Id == studio.Id);
        That(row is { To: "kim@client.example", Subject: "Studio", HasAttachments: true, Revision: 1 } && Math.Abs(row.Updated - Now) < 60, "Row");
        That((await mail.Drafts("personal")).Rows.Length == 0, "Rows belong to their account");
        That(await mail.OpenDraft("work", studio.Id) is { Body: "Text", Attachments: [{ Name: "terms.txt" }] } full && full.Attachments[0].Data == file.Data,
            "Opening loads text and files");
        await Fails("unavailable", () => mail.OpenDraft("work", "nope"));

        var issues = await mail.DeliveryIssues("work");
        That(issues is { Drafts.Length: 0, Uncertain.Length: 0, Earlier.Length: 0 } && issues.Draft(studio.Id) == null, "Nothing to resolve");
        await mail.RetryDraft("work", studio.Id);
        That((await mail.KeepLocal("work", studio.Id)).Body == "Text", "Keeping a draft returns it");
        await Fails("conflict", () => mail.Abandon("work", studio.Id, "<nothing@northwind.example>"));

        await mail.Discard("work", studio.Id);
        var request = Guid.NewGuid().ToString("N");
        Task<Draft> Restore() => DraftSession.Recreate(mail, studio, "studio@northwind.example", request);
        var again = await Restore();
        That((await Restore()).Matches(again), "Repeating Undo restores one draft");
        That(again.Id != studio.Id && again with { Id = studio.Id, Revision = 1, Attachments = studio.Attachments } == studio &&
            again.Attachments.SequenceEqual(studio.Attachments) && await mail.Identity(again) == "studio@northwind.example" &&
            (await mail.Drafts()).Rows.Length == 2, "Undoing a discard restores text, files and sender");
        await mail.Save(again with { Body = "Newer", Revision = 2 }, 1);
        await Fails("conflict", Restore);
        await mail.Discard("work", again.Id, 2);
        await Fails("conflict", Restore);
        That((await mail.Drafts()).Rows.Length == 1, "A stale undo cannot revive the removed copy");
    }

    private static async Task DraftPreviews()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var yes = await mail.Compose("work", ComposeMode.Reply, "quote");
        var no = await mail.Compose("work", ComposeMode.Reply, "quote");
        await mail.Save(yes with { Revision = 1, Body = "Tuesday works.\nSee you then.", Cc = "lee@client.example", Bcc = "" });
        await mail.Save(no with { Revision = 1, Body = "Tuesday is full.", Cc = "", Bcc = "archive@northwind.example" });
        var plain = (await mail.Drafts("work")).Rows;
        That(plain.Length == 2 && plain.All(r => r.Preview == ""), "A plain read has no text");
        That(plain.Single(r => r.Id == yes.Id) is { HasCc: true, HasBcc: false } && plain.Single(r => r.Id == no.Id) is { HasCc: false, HasBcc: true },
            "Copies are known without a preview");
        var rows = (await mail.Drafts("work", includePreview: true)).Rows;
        DraftRow first = rows.Single(r => r.Id == yes.Id), second = rows.Single(r => r.Id == no.Id);
        That(first.Subject == second.Subject && first.To == second.To && first.Preview.StartsWith("Tuesday works.") && !first.Preview.Contains('\n') &&
            second.Preview == "Tuesday is full.", "The preview tells two replies apart");
    }

    private static async Task Overview()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var draft = await mail.Save((await Reply(store)) with { Revision = 1, Body = "Tuesday works.", Bcc = "archive@northwind.example" });
        await mail.Save((await mail.Compose("personal")) with { Revision = 1, Body = "At home" });
        var queued = await mail.Queue((await Reply(store, "launch")) with { Revision = 1, Body = "Later", SendAt = Now + 3600 });
        await mail.SaveSearch("work", "Files", "has:attachment");
        var rows = (await mail.Drafts()).Rows;
        store.Engine.Clear();
        var all = await mail.Overview(limit: 1);
        That(store.Engine.Calls is [{ Op: "mailboxOverview" }] && all.Delivery.Keys.ToHashSet().SetEquals(["work", "personal"]) &&
            all.Searches.Count == 0 && all.Outbox.Single() == queued, "Both accounts in one read, without combining searches");
        var next = await mail.Overview(limit: 1, offset: 1);
        That(all.Drafts.More && !next.Drafts.More && all.Drafts.Rows.Concat(next.Drafts.Rows).SequenceEqual(rows) &&
            rows.All(row => row.Preview == ""), "Each page follows the draft list order without text by default");
        var work = await mail.Overview("work", includePreview: true);
        That(work.Drafts.Rows is [{ Preview: "Tuesday works.", HasBcc: true } row] && row.Id == draft.Id && !work.Drafts.More &&
            work.Delivery.Keys.Single() == "work" && work.Searches["Files"] == "has:attachment" && work.Outbox.Single() == queued,
            "A mailbox includes its own preview, delivery state, searches and outbox");
        var home = await mail.Overview("personal");
        That(home.Drafts.Rows is [{ AccountId: "personal", Preview: "" }] && home.Delivery.Keys.Single() == "personal" &&
            home.Searches.Count == 0 && home.Outbox.Length == 0, "The other mailbox contains no work data");
    }

    private static async Task Races()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        using var entered = new SemaphoreSlim(0);
        using var release = new SemaphoreSlim(0);
        void Hold(string op)
        {
            if (op != "save") return;
            store.Engine.Before = null;
            entered.Release();
            release.Wait();
        }

        var form = await Form.Open(mail, await Reply(store));
        store.Engine.Before = Hold;
        form.Body.Text = "Half a thought";
        await entered.WaitAsync();
        var discarding = form.Session.Discard();
        form.Body.Text = "Typed after Discard";
        var late = form.Session.Flush();
        release.Release();
        await Task.WhenAll(discarding, late);
        await Dispatcher.Settle();
        await form.Session.Flush();
        That((await Drafts(mail)).Length == 0 && form.Copies == 0, "Discard wins over a save in progress");

        form = await Form.Open(mail, await Reply(store));
        await form.Type(form.To, "kim@client.example");
        store.Engine.Before = Hold;
        form.Body.Text = "The final text";
        await entered.WaitAsync();
        var queueing = form.Session.Queue(form.Session.Current);
        release.Release();
        var sent = await queueing;
        await Dispatcher.Settle();
        await form.Session.Flush();
        That((await Drafts(mail)).Length == 0 && (await mail.Outbox()).Single().DraftId == sent.DraftId, "Queue waits for the save");
        var undone = await mail.CancelSend(sent);
        That(undone.Body == "The final text", "Queue sends the confirmed text");
        var next = await mail.Queue(undone);
        That(next.Ticket != sent.Ticket, "Same content, new send");
        await Fails("conflict", () => mail.CancelSend(sent));
        That((await mail.CancelSend(next)).Body == undone.Body, "Only the current send can be undone");

        form = await Form.Open(mail, (await Drafts(mail)).Single());
        var confirmed = form.Session.Current;
        form.Body.Text = "Changed after confirming";
        await Fails("changed", () => form.Session.Queue(confirmed));
        That((await mail.Outbox()).Length == 0, "Unconfirmed text is never queued");
        await form.Type(form.Body, "Still editable");
        That((await Drafts(mail)).Single().Body == "Still editable", "A refused send leaves the composer working");
        await Fails("invalid", async () =>
        {
            await form.Type(form.To, "not an address");
            await form.Session.Queue(form.Session.Current);
        });
        await form.Type(form.To, "kim@client.example");
        That((await form.Session.Queue(form.Session.Current)).State == "queued", "Send again after correcting the address");
        await Fails("conflict", () => mail.Discard("work", form.Session.Current.Id));
    }

    private static Task Switching() => WithVault(async (root, vault) =>
    {
        var sample = await Session.Open(vault, true);
        That(sample.Accounts.Length == 2 && sample.Sample, "Sample opens");

        // Mail left on the disk whose key is gone, then a damaged key, then a key for other data.
        var folder = Directory.CreateDirectory(Path.Combine(root, "mail")).FullName;
        var leftover = Path.Combine(folder, "leftover");
        File.WriteAllText(leftover, "mail");
        async Task Refused(string scenario, Type error)
        {
            try { await (await Session.Open(vault, false)).Mail.DisposeAsync(); }
            catch (Exception e) when (e.GetType() == error)
            {
                That((await sample.Mail.List()).Rows.Length > 0, scenario + " leaves the open mailbox working");
                return;
            }
            throw new InvalidOperationException(scenario + " was accepted");
        }
        await Refused("Missing key", typeof(MailException));
        That(File.ReadAllText(leftover) == "mail" && !File.Exists(folder + ".dpapi"), "No new key over existing mail");
        File.WriteAllBytes(folder + ".dpapi", new byte[64]);
        await Refused("Damaged key", typeof(CryptographicException));
        File.Delete(folder + ".dpapi");
        Directory.Delete(folder, true);

        var real = await Session.Open(vault, false);
        That(real.Accounts.Length == 0 && !real.Sample, "Connected mail starts at sign-in beside the sample store");
        That((await sample.Mail.List()).Rows.Length > 0, "The caller decides when the previous store closes");
        await sample.Mail.DisposeAsync();
        await real.Mail.DisposeAsync();
        await using var again = (await Session.Open(vault, true)).Mail;
        That((await again.Accounts()).Length == 2, "Sample opens again");
    });

    private static Task VaultKeys() => WithVault(async (root, vault) =>
    {
        await using (var mail = await vault.Open(true))
        {
            await mail.Sample();
            await mail.Save((await mail.Compose("work")) with { Revision = 1, Body = "Kept" });
        }
        await using (var mail = await vault.Open(true))
        {
            That((await Drafts(mail)).Single().Body == "Kept", "The same key opens the store again");
            try
            {
                await using var second = await vault.Open(true);
                That(false, "A second writer cannot take the profile");
            }
            catch (MailException ex)
            {
                That(ex is { Code: "profileInUse", OpenFailure: OpenStep.InUse, SqliteCode: 0 },
                    "A busy profile is distinct from a broken database");
            }
        }
        var keyFile = Path.Combine(root, "sample.dpapi");
        var key = File.ReadAllBytes(keyFile);
        File.WriteAllBytes(keyFile, Mask(RandomNumberGenerator.GetBytes(32), Encoding.UTF8.GetBytes("sample.dpapi")));
        try
        {
            await using var wrong = await vault.Open(true);
            That(false, "A mismatched key cannot open the profile");
        }
        catch (MailException ex)
        {
            That(ex is { Code: "storage", OpenFailure: OpenStep.Catalog, SqliteCode: not 0 }
                && !ex.Message.Contains(root, StringComparison.Ordinal), "A failed read names the stage without a path");
        }
        File.WriteAllBytes(keyFile, key);
        await using (var mail = await vault.Open(true)) That((await Drafts(mail)).Length == 1, "A wrong key damages nothing");

        vault.Save("../a", [1, 2], default);
        That(vault.Load("../a") is [1, 2] && Directory.GetFiles(root, "*", SearchOption.AllDirectories).All(f => f.StartsWith(root)) &&
            !Directory.EnumerateFiles(root, "*.dpapi").Any(f => f.Contains("..")), "Account IDs never form paths");
        using var canceled = new CancellationTokenSource();
        canceled.Cancel();
        vault.Forget("../a");
        try { vault.Save("../a", [3], canceled.Token); throw new InvalidOperationException("Saved after removal"); }
        catch (OperationCanceledException) { }
        await Fails("unauthorized", () => { vault.Load("../a"); return Task.CompletedTask; });
        That(vault.LoadAppearance() == new Appearance(), "One list is the default");
        That(!vault.LoadAppearance().ShowShortcuts, "The shortcut guide is opt-in");
        vault.SaveAppearance(new(ReadingPane: true, ListShare: 0.4, Compact: true, ShowShortcuts: false));
        That(vault.LoadAppearance() == new Appearance(true, 0.4, true, false), "Density, layout and shortcut preference survive reopening");
        That(!Directory.EnumerateFiles(root).Any(f => Path.GetFileName(f).Count(c => c == '.') > 1), "No temporary files are left");
        File.WriteAllBytes(Path.Combine(root, "appearance.dpapi"), new byte[64]);
        That(vault.LoadAppearance() == new Appearance(), "A damaged look file does not keep mail from opening");
    });

    private static async Task Wait(long until)
    {
        while (Now < until) await Task.Delay(100);
    }

    private static async Task OutboxRestart()
    {
        await using var store = await Store.Sample();
        var form = await Form.Open(store.Mail, await Reply(store));
        await form.Type(form.Body, "Sent exactly once: tangerine");
        var sent = await form.Session.Queue(form.Session.Current);
        var later = await store.Mail.Queue((await Reply(store, "launch")) with { Revision = 1, Body = "Later", SendAt = Now + 3600 });
        That(sent.State == "queued" && sent.Due > Now && later.Due > Now + 3000, "Both wait on this device");
        await store.Restart();
        await store.Mail.Tick();
        That((await store.Mail.Outbox("work")).Select(o => o.DraftId).ToHashSet().SetEquals([sent.DraftId, later.DraftId]) &&
            (await store.Mail.Outbox("personal")).Length == 0, "The outbox survives a restart and belongs to its account");
        await Wait(sent.Due);
        await store.Restart();
        for (int i = 0; i < 50 && (await store.Mail.Outbox()).Length > 1; i++)
        {
            await store.Mail.Tick();
            await Task.Delay(100);
        }
        That((await store.Mail.Outbox()).Single().DraftId == later.DraftId, "Only the due message left");
        await Fails("uncertain", () => store.Mail.CancelSend(sent));
        await store.Restart();
        await store.Mail.Tick();
        int copies = 0;
        foreach (var key in await Find(store.Mail, "work", View.Sent))
            copies += (await store.Mail.Thread(key)).Count(m => m.Body.Contains("tangerine"));
        That(copies == 1, "Delivered once across three starts");
        var restored = await store.Mail.CancelSend(later);
        That(restored.Id == later.DraftId && (await store.Mail.Outbox()).Length == 0 && (await Drafts(store.Mail)).Length == 1,
            "A scheduled message becomes a draft again");
    }

    private static async Task Reminders()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var reply = (await Reply(store)) with { Revision = 1, Body = "Any news?" };
        // A reminder must follow the ten-second undo window. Compose before starting that clock.
        await Fails("invalid", () => mail.Queue(reply with { RemindAt = Now + 10 }));
        // Leave a scheduling margin even when the test runner is busy.
        long due = Now + 25;
        var sent = await mail.Queue(reply with { RemindAt = due });
        That(sent.Due < due, "The reminder follows the send");
        await Wait(sent.Due);
        for (int i = 0; i < 50 && (await mail.Outbox()).Length > 0; i++)
        {
            await mail.Tick();
            await Task.Delay(100);
        }
        var reminder = (await mail.Reminders("work")).Single(item => item.ThreadId == "quote");
        That(reminder is { ThreadId: "quote", State: "active" } && reminder.Due == due && (await mail.Reminders("personal")).All(item => item.DraftId != reminder.DraftId),
            "A sent message carries its reminder");
        await Wait(due + 1);
        await mail.Tick();
        That((await Find(mail, "work", View.Reminders)).Contains(Quote), "It is listed when due");
        await store.Restart();
        await store.Mail.Dismiss("work", reminder.DraftId);
        That(!(await Find(store.Mail, "work", View.Reminders)).Contains(Quote) &&
            (await store.Mail.Reminders("work")).All(r => r.DraftId != reminder.DraftId || r.State != "active"), "Dismiss removes it");
    }

    private static async Task FollowUps()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var reply = (await Reply(store)) with { Revision = 1, Body = "Any news?", RemindAt = Now + 3600 };
        var sent = await mail.Queue(reply);
        await Wait(sent.Due);
        for (int i = 0; i < 50 && (await mail.Outbox()).Length > 0; i++)
        {
            await mail.Tick();
            await Task.Delay(100);
        }
        async Task<Row> Current() => (await mail.List(view: View.FollowUps)).Rows.Single(r => r.Key == Quote);
        store.Engine.Clear();
        var before = await Current();
        That(store.Engine.Calls.Single().Op == "list" && before.FollowUp is { Count: 1 } first &&
            first.Due == reply.RemindAt && first.DraftId == sent.DraftId, "An upcoming follow-up needs only the list");
        long due = Now + 7200;
        var later = await mail.EditFollowUp(before, due);
        That(later.State == "active" && (await Current()).FollowUp?.Due == due, "New deadline");
        await mail.UndoFollowUp(Quote, later.Receipt!);
        var restored = await Current();
        That(restored.FollowUp?.Due == reply.RemindAt, "Original deadline");
        var done = await mail.EditFollowUp(restored);
        That(done.State == "dismissed" && !(await Find(mail, "work", View.FollowUps)).Contains(Quote), "No longer listed");
        await mail.UndoFollowUp(Quote, done.Receipt!);
        That((await Current()).FollowUp?.Due == reply.RemindAt, "Undo restores the same follow-up");
    }

    private static async Task Searches()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var rows = (await mail.List(view: View.All, limit: 200)).Rows;
        async Task Same(SearchFilters filters, Func<Row, bool> match)
        {
            var expected = rows.Where(match).Select(r => r.Key).ToHashSet();
            That(expected.Count > 0 && expected.SetEquals(await Find(mail, query: filters.ToQuery())), filters.ToQuery());
        }
        await Same(new(Attachment: true), r => r.HasAttachments);
        await Same(new(Unread: true), r => r.Unread);
        await Same(new(Starred: true), r => r.Starred);
        await Same(new(From: rows[0].Sender), r => r.Sender == rows[0].Sender);
        var day = DateOnly.FromDateTime(DateTimeOffset.FromUnixTimeSeconds(rows[0].At).UtcDateTime);
        await Same(new(After: day, Before: day.AddDays(1)),
            r => DateOnly.FromDateTime(DateTimeOffset.FromUnixTimeSeconds(r.At).UtcDateTime) == day);
        await Fails("invalid", () => mail.List(query: "after:soon"));
        static string Date(DateOnly value) => value.ToString("yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture);
        foreach (var typed in new[]
        {
            $"after:{Date(day)} after:{Date(day.AddDays(-30))}", $"before:{Date(day.AddDays(1))} before:{Date(day.AddDays(30))}",
            $"since:{Date(day.AddDays(-30))} date:{Date(day)}", $"sender:\"{rows[0].Sender}\"", "in:inbox has:attachments"
        })
        {
            var filters = SearchFilters.Parse(typed);
            var found = await Find(mail, query: typed);
            That(found.Length > 0 && found.ToHashSet().SetEquals(await Find(mail, query: filters.ToQuery())), $"Filter form keeps {typed}");
            That((await Find(mail, query: typed + " is:unread")).ToHashSet().SetEquals(
                await Find(mail, query: (filters with { Unread = true }).ToQuery())), $"Filter form adds Unread to {typed}");
        }
        await Fails("invalid", () => mail.List(query: SearchFilters.Parse("from:\"\"").ToQuery()));

        await mail.SaveSearch("work", "Files", new SearchFilters(Attachment: true).ToQuery());
        await mail.SaveSearch("work", "Unread", "is:unread");
        await store.Restart();
        var saved = await store.Mail.Searches("work");
        That(saved.Count == 2 && saved["Files"] == "has:attachment" && (await store.Mail.Searches("personal")).Count == 0,
            "Saved searches survive a restart and belong to their account");
        await store.Mail.SaveSearch("work", "Files", null);
        That((await store.Mail.Searches("work")).Keys.Single() == "Unread", "Remove a saved search");

        // The same label may mean different things in two mailboxes.
        mail = store.Mail;
        var accounts = await mail.Accounts();
        await mail.SaveSearch("personal", "Unread", "is:starred");
        var picks = await mail.SavedSearches(accounts, null);
        var home = picks.Single(item => item.AccountId == "personal");
        var work = picks.Single(item => item.AccountId == "work");
        That(home.Title == "Unread · Personal" && home.Query == "is:starred" &&
             work.Title == "Unread · Work" && work.Query == "is:unread",
             "A shared name cannot replace another mailbox's query");
        That(home.Current(accounts, null) && !home.Current([.. accounts], null) && !home.Current(accounts, "work"),
            "A selection captured before reconnecting or switching cannot change another mailbox");
        // The mailbox list can narrow while the engine still has two
        // different copies, for example while returning from Settings.
        var remaining = accounts.Where(a => a.Id == "work").ToArray();
        That((await mail.SavedSearches([], null)).Length == 0, "Without a mailbox there are no saved searches");
        await Fails("wrongAccount", () => mail.SavedSearches(remaining, "personal"));
        var single = (await mail.SavedSearches(remaining, null)).Single();
        That(single.Title == "Unread" && single.Query == "is:unread" && single.Current(remaining, null) &&
            single.AccountId == null && single.AccountIds.SequenceEqual(["work"]),
            "One visible mailbox reads only its own saved searches");
        await Fails("conflict", () => mail.EditSavedSearch(["personal", "work"], "Unread", "is:unread", remove: false));
        await mail.EditSavedSearch(home.AccountIds, home.Name, home.Query, remove: true);
        That((await mail.Searches("personal")).Count == 0 && (await mail.Searches("work"))["Unread"] == "is:unread",
             "Remove only the selected copy");
        await mail.EditSavedSearch(["personal", "work"], "Unread", "is:unread", remove: false);
        var all = (await mail.SavedSearches(accounts, null)).Single();
        That(all.AccountId == null && all.Title == "Unread · All accounts" && all.AccountIds.Length == 2,
             "Full coverage gives one combined choice");
        var narrowed = (await mail.SavedSearches(remaining, null)).Single();
        That(narrowed.AccountIds.SequenceEqual(["work"]) && narrowed.Current(remaining, null) &&
            !narrowed.Current(accounts, null), "A single mailbox cannot remove a combined saved search");
        var onlyWork = (await mail.SavedSearches(accounts, "work")).Single();
        That(onlyWork.AccountId == "work" && onlyWork.AccountIds.SequenceEqual(["work"]),
             "An account menu never widens a saved search");
        var three = accounts.Append(accounts[0] with { Id = "extra", Email = "spare@example.test" }).ToArray();
        var invalid = false;
        try { _ = await mail.SavedSearches(three, null); }
        catch (MailException e) when (e.Code == "wrongAccount") { invalid = true; }
        That(invalid, "A stale snapshot containing only two copies cannot silently include a third mailbox");
        await mail.SaveSearch("personal", "Unread", "has:attachment");
        await Fails("conflict", () => mail.EditSavedSearch(all.AccountIds, all.Name, all.Query, remove: true));
        That((await mail.Searches("work"))["Unread"] == "is:unread" &&
             (await mail.Searches("personal"))["Unread"] == "has:attachment", "A stale Remove must preserve both copies");

        await Fails("suggestionsOff", () => store.Mail.DescribeSearch("work", "unread mail"));
        await store.Mail.SetLocalAI("work", true);
        That((await store.Mail.DescribeSearch("work", "unread mail with attachments")) is { Unread: true, HasAttachment: true },
            "Describe a search on this device");
    }

    private static async Task Matches()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        async Task<Row> Hit(string query) => (await mail.List("work", View.All, query)).Rows.Single(r => r.Key == Quote);
        var inbox = (await mail.List("work")).Rows;
        That(inbox.All(r => r.SearchMatch == null), "Only a search has matches");
        var row = inbox.Single(r => r.Key == Quote);
        var messages = await mail.Thread(Quote);
        var latest = messages.Last(m => m.Folder != "drafts");

        var estimate = await Hit("800");
        That(estimate with { SearchMatch = null } == row && estimate.At == latest.At, "The row stays about the latest message");
        var old = estimate.SearchMatch!;
        var source = old.Source(Quote, messages);
        That(old is { MessageId: "q1", Earlier: true, Field: MatchField.Body, Informative: true } && source?.Id == "q1" && source.At == old.At,
            "The first estimate is the earlier message");
        That(old.Pieces(4)[1] == "800" && string.Concat(old.Pieces(4)) == old.Text && !old.Text.Contains("650"), "Its passage shows only its own price");
        That(old.ShowsLatest(row) && row.Preview.Contains("650"), "Keep the current quote visible above the estimate");
        That((old with { Folder = "drafts", Earlier = false }).ShowsLatest(row) &&
            !old.ShowsLatest(row with { Folder = "drafts" }), "Only a delivered message can be shown above a matching draft");
        var first = messages.Single(m => m.Id == "q1");
        That(old.InBody(Quote, first) is MatchRange hit && first.Body.Substring(hit.Start, hit.Length) == "800" &&
            old.InBody(Quote, first with { Body = first.Body.Replace("800", "650") }) == null &&
            old.InBody(Quote, first with { At = first.At + 1 }) == null &&
            old.InBody(Quote, first with { AccountId = "personal" }) == null &&
            (old with { BodyRange = new(int.MaxValue, 3) }).InBody(Quote, first) == null, "Highlight only the unchanged earlier amount");
        That(old.Context(DateTime.Today, CultureInfo.InvariantCulture).StartsWith("Earlier match · "), "It says that it is earlier");
        That(old.Source(new("personal", "quote"), messages) == null && old.Source(new("work", "visit"), messages) == null &&
            old.Source(Quote, messages.Select(m => m with { Folder = "drafts" })) == null, "Never another account, conversation or a draft");
        That(await Hit("800") == estimate, "A refresh of the same search changes no row");

        var corrected = (await Hit("650")).SearchMatch!;
        var quoted = corrected with { Quoted = true };
        That(quoted != corrected && !corrected.ShowsLatest(row) && quoted.ShowsLatest(row) &&
            quoted.Context(DateTime.Today, CultureInfo.InvariantCulture) == "Quoted text" &&
            quoted.Spoken(CultureInfo.InvariantCulture).Contains(", quoted text"), "Identify history quoted inside the newest message");
        That(!(old with { Field = MatchField.Provider, Text = row.Preview }).ShowsLatest(row), "Never repeat the provider status as a preview");
        That(corrected is { Earlier: false, Field: MatchField.Body } && corrected.MessageId == latest.Id && corrected.Pieces(4)[1] == "650" &&
            !corrected.Text.Contains("800") && corrected.Context(DateTime.Today, CultureInfo.InvariantCulture) == "", "The correction is the latest message");
        var file = (await Hit("file:print")).SearchMatch!;
        That(file is { Earlier: false, Field: MatchField.Filename } && file.MessageId == latest.Id && file.Text.Contains("print-quote.txt") &&
            file.Pieces(4)[1] == "print" && file.Context(DateTime.Today, CultureInfo.InvariantCulture) == "File", "A file is found by its name");

        await Hit("800");
        var draft = await Reply(store);
        That((await mail.ReplySource(Quote, draft.Id)).Message.Id == latest.Id, "A reply still answers the latest message");
    }

    private static Task MatchDetails()
    {
        var culture = CultureInfo.InvariantCulture;
        var today = new DateTime(2026, 9, 24);
        static long At(DateTime local) => new DateTimeOffset(local).ToUnixTimeSeconds();
        static SearchMatch? Read(object? searchMatch) =>
            Wire.Decode<Row>(Wire.Encode(new { ok = true, data = new { threadId = "quote", searchMatch } })).SearchMatch;
        static SearchMatch Match(string text, params MatchRange[] ranges) => new("q1", 0, "inbox", true, MatchField.Body, text, ranges);

        var read = Read(new
        {
            messageId = "q1", at = 1790000000, folder = "inbox", earlier = true, field = "body", text = "Estimate USD 800",
            highlights = new[] { new { start = 13, length = 3 } }
        });
        That(read != null && read.Pieces(2).SequenceEqual(["Estimate USD ", "800", "", "", ""]), "Read the passage and its hit");
        That(read!.Equals(read with { Highlights = [new(13, 3)] }) && !read.Equals(read with { Highlights = [] }), "Compare hits by value");
        That(!read.ToString().Contains("800"), "No mail in a description");
        foreach (var bad in new object?[]
        {
            null, "q1", new { messageId = "q1" },
            new { messageId = "q1", at = 1, folder = "inbox", earlier = true, field = "header", text = "x", highlights = Array.Empty<object>() },
            new { messageId = "", at = 1, folder = "inbox", earlier = true, field = "body", text = "x", highlights = Array.Empty<object>() },
            new { messageId = "q1", at = 1, folder = "inbox", earlier = true, field = "body", text = "x", highlights = new[] { new { start = 0 } } }
        }) That(Read(bad) == null, "An unreadable match leaves the row without one");

        const string text = "A📬BC";
        That(Match(text, new MatchRange(1, 2), new(3, 1), new(4, 1)).Pieces(2).SequenceEqual(["A", "📬", "", "B", "C"]), "Offsets are UTF-16, later hits literal");
        MatchRange[][] invalid = [[new(-1, 1)], [new(1, 0)], [new(4, 2)], [new(4, int.MaxValue)], [new(1, 1)], [new(2, 1)], [new(0, 1), new(0, 1)], [new(4, 1), new(0, 1)]];
        foreach (var ranges in invalid) That(Match(text, ranges).Pieces(2).SequenceEqual([text, "", "", "", ""]), "A bad range leaves plain text");
        That(string.Concat(Match("One\r\ntwo", new MatchRange(5, 3)).Pieces(1)) == "One two", "A passage stays on one line");

        var match = Match("Text", new MatchRange(0, 4));
        string Label(SearchMatch m) => m.Context(today, culture);
        That(Label(match with { At = At(today.AddHours(9)) }) == "Earlier match · 09:00", "Today needs only the time");
        That(Label(match with { At = At(today.AddDays(-3).AddHours(9)), Folder = "sent" }) == "Earlier match · Mon 09:00 · Sent", "This week names the day");
        That(Label(match with { At = At(today.AddDays(-30)), Field = MatchField.Sender }) == "Earlier match · Aug 25 · From", "Older mail has a date");
        That(Label(match with { Earlier = false, Folder = "archive", Field = MatchField.Filename }) == "Done · File", "The latest message has its time in the row");
        That(Label(match with { At = At(today.AddHours(9)), Folder = "drafts" }) == "Draft · 09:00", "A draft is not earlier mail");
        That(match.Spoken(culture).StartsWith("Found in an earlier message from ") && match.Spoken(culture).EndsWith(": Text"), "Say where it was found first");
        That(!(match with { Earlier = false, Highlights = [] }).Informative, "A filter alone adds nothing to the latest message");
        return Task.CompletedTask;
    }

    private static async Task Suggestions()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var form = await Form.Open(mail, await Reply(store));
        await form.Type(form.Body, "My own start");
        await Fails("suggestionsOff", () => form.Session.Suggest("Short reply", default));
        await mail.SetLocalAI("work", true);
        That((await mail.Status("work")).LocalAI && !(await mail.Status("personal")).LocalAI, "Permission belongs to one mailbox");

        var proposal = await form.Session.Suggest("Short reply", default);
        That(proposal.Result.Text.Length > 0 && Review.Sources(proposal.Result, proposal.Thread).Length > 0, "Sources are in the thread");
        That(form.Body.Text == "My own start" && (await Drafts(mail)).Single().Body == "My own start", "Nothing is applied before review");
        await form.Type(form.Body, "I kept writing");
        That(!await form.Session.Apply(proposal, null, default) && form.Body.Text == "I kept writing" &&
            (await Drafts(mail)).Single().Body == "I kept writing", "A stale suggestion cannot replace newer text");
        await form.Session.Reject(proposal);

        proposal = await form.Session.Suggest("Short reply", default);
        That(await form.Session.Apply(proposal, null, default), "Apply after review");
        await Dispatcher.Settle();
        await form.Autosave;
        var draft = (await Drafts(mail)).Single();
        That(draft.Body == form.Session.Current.Body && draft.Body == proposal.Result.Text.Replace("\r\n", "\n") && form.Copies == 0,
            "The reviewed text is stored");
        That(!await form.Session.Apply(proposal, null, default), "It applies once");

        proposal = await form.Session.Suggest("Short reply", default);
        That(await form.Session.Apply(proposal, "Reworded in the review", default) &&
            (await Drafts(mail)).Single().Body == "Reworded in the review", "Edits made in the review are kept");
        var shown = await mail.Thread(Quote);
        var summary = await Review.Summarize(mail, Quote, () => Task.FromResult(true), () => true, () => shown, default);
        That(summary is var (words, cited) && words.Length > 0 && cited.Length > 0, "Summary sources are the versions in the thread");
        var missing = shown.Select(m => m with { Labels = [..m.Labels, "spoke:body-unavailable"] }).ToArray();
        await Fails("conflict", () => mail.Summary(Quote, default, missing));
        var changed = shown.Select(m => m with { ContentVersion = "stale" }).ToArray();
        await Fails("conflict", () => mail.Summary(Quote, default, changed));

        proposal = await form.Session.Suggest("Short reply", default);
        await mail.SetLocalAI("work", false);
        await Fails("suggestionsOff", () => form.Session.Suggest("Short reply", default));
        if (proposal.Result.ProposalId != null)
            That(!await form.Session.Apply(proposal, null, default) && (await Drafts(mail)).Single().Body == "Reworded in the review",
                "Turning suggestions off withdraws open proposals");
    }

    private static async Task Files()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var bytes = RandomNumberGenerator.GetBytes(40_001);
        var form = await Form.Open(mail, await Reply(store));
        form.Session.Attach(new("photo ✓.bin", "application/octet-stream", Convert.ToBase64String(bytes)));
        await form.Session.Flush();
        await store.Restart();
        var draft = (await Drafts(store.Mail)).Single();
        That(draft.Attachments is [{ Name: "photo ✓.bin" } file] && Convert.FromBase64String(file.Data).SequenceEqual(bytes) &&
            Attachments.Size(draft) == bytes.Length, "File contents survive a restart");
        var row = (await store.Mail.List(view: View.All, query: "has:attachment")).Rows[0];
        var message = (await store.Mail.Thread(row.Key)).First(m => m.Attachments.Length > 0);
        var saved = await store.Mail.Attachment(message, 0);
        var part = message.FileAt(0);
        var preview = await store.Mail.PreviewAttachment(message, 0);
        That(preview.Text == "400 copies — USD 650\n" && !preview.ToString().Contains("650"),
            "The reviewed text file previews in memory");
        await Fails("conflict", () => store.Mail.PreviewAttachment(message with { AttachmentInfo = null }, 0));
        That(message.Attachments[0].Data == "" && part is { Bytes: > 0 } && part.Bytes == Convert.FromBase64String(saved.Data).Length
            && saved.Name == message.Attachments[0].Name, "Received file sizes are available before their contents");
        var stale = message.AttachmentInfo!.Select(info => info is null ? null : info with { Version = "stale" }).ToArray();
        await Fails("conflict", () => store.Mail.Attachment(message with { AttachmentInfo = stale }, 0));
        await Fails("conflict", () => store.Mail.PreviewAttachment(message with { AttachmentInfo = stale }, 0));
        await Fails("conflict", () => store.Mail.Attachment(message with { AttachmentInfo = [null] }, 0));
        await Fails("conflict", () => store.Mail.Attachment(message with { AttachmentInfo = null }, 0));
        await Fails("conflict", () => store.Mail.Attachment(message, -1));
    }

    private static async Task State()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        That(await mail.Status("work") is { Failed: 0, Pending: 0, RetryAfter: null }, "Clean state");
        That(await mail.SetSignature("work", "Regards,\nAlex") is { Id: "work", Signature: "Regards,\nAlex" } &&
            (await mail.Compose("work")).Body.Contains("Regards,\nAlex") && !(await mail.Compose("personal")).Body.Contains("Regards,\nAlex"),
            "A signature belongs to one mailbox");
        await mail.Retry("work");
        await mail.Classify(Quote, "waiting");
        That((await Find(mail, "work", View.Waiting)).Contains(Quote), "Set a category");
        await mail.Classify(Quote, null);
        await mail.Save((await Reply(store)) with { Revision = 1, Body = "Unsent" });
        await Fails("unsent", () => mail.Remove("work"));
        That((await mail.Accounts()).Length == 2, "A mailbox with unsent mail stays until confirmed");
        await Fails("wrongAccount", () => mail.Sync("work", "token"));
        await mail.Remove("work", discardUnsent: true);
        That((await mail.Accounts()).Single().Id == "personal", "Remove after confirming");
        await mail.DisposeAsync();
        try { await mail.Accounts(); throw new InvalidOperationException("Used after closing"); }
        catch (ObjectDisposedException) { }
        That(store.Engine.Closed, "Closed once");
    }

    private static IEnumerable<string> Names(SnippetList list) => list.Items.Select(s => s.Name);

    private static async Task Snippets()
    {
        await using var store = await Store.Sample();
        var (work, personal) = (new SnippetList(store.Mail, "work"), new SnippetList(store.Mail, "personal"));
        await work.Load();
        await personal.Load();
        That(Names(work).SequenceEqual(["Find a time", "Follow up", "Thank you"]) && Names(personal).SequenceEqual(Names(work)) &&
            !work.Items.Select(s => s.Id).Intersect(personal.Items.Select(s => s.Id)).Any(), "Each mailbox starts with snippets of its own");
        That(!(await store.Mail.Status("work")).LocalAI, "Snippets need no suggestions");
        var untouched = personal.Items;

        var edit = new SnippetEdit { Name = "  the\toffice\r\naddress ", Text = "Marzipan Street 5\r\n\tFloor 2 \r" };
        await work.Save(edit);
        That(edit is { Name: "the office address", Text: "Marzipan Street 5\n\tFloor 2 \n", Changed: false, Original: { Revision: 1, AccountId: "work" } } &&
            Names(work).SequenceEqual(["Find a time", "Follow up", "Thank you", "the office address"]), "Added, tidied and sorted ignoring case");
        var first = edit.Original!;
        edit.Name = "Directions";
        await work.Save(edit);
        var latest = edit.Original!;
        That(latest == first with { Name = "Directions", Revision = 2 } && Names(work).First() == "Directions", "Renamed in place");
        await Fails("snippetTaken", () => work.Save(new() { Name = "THANK YOU", Text = "Mine" }));

        // Someone still has the first version open.
        var late = new SnippetList(store.Mail, "work");
        await late.Load();
        var stale = new SnippetEdit(first) { Text = "My version" };
        await Fails("snippetChanged", () => late.Save(stale));
        That(late.Items.Single(s => s.Id == first.Id) == latest && stale is { Text: "My version", Original: null }, "The newer version stays, and so does the text");
        stale.Name = "My directions";
        await late.Save(stale);
        That(late.Items.Length == 5 && late.Items.Contains(latest) && stale.Original!.Id != first.Id, "Saving again adds it beside the newer one");
        await Fails("conflict", () => late.Delete(first));
        await late.Delete(stale.Original!);
        await Fails("snippetGone", () => late.Save(new(stale.Original) { Text = "Too late" }));

        // An ID from one mailbox reaches nothing in another.
        var forged = latest with { AccountId = "personal" };
        await Fails("unavailable", () => store.Mail.SaveSnippet(forged, "Directions", "Changed"));
        await Fails("unavailable", () => store.Mail.DeleteSnippet(forged));
        That((await store.Mail.Snippets("personal")).SequenceEqual(untouched) && (await store.Mail.Snippets("work")).Contains(latest), "Neither mailbox changed");

        var alias = await store.Mail.Compose("work", ComposeMode.New, sender: "studio@northwind.example");
        var form = await Form.Open(store.Mail, alias);
        await Dispatcher.Settle();
        await form.Insert(latest);
        await Fails("wrongAccount", () => form.Insert(untouched[0]));
        await store.Restart();
        var draft = (await Drafts(store.Mail)).Single();
        That(draft.Id == alias.Id && draft.AccountId == "work" && draft.Body == latest.Text + alias.Body && draft is { To: "", Subject: "", ThreadId: null } &&
            await store.Mail.Identity(draft) == "studio@northwind.example", "The message keeps its mailbox and sender");

        work = new(store.Mail, "work");
        await work.Load();
        That(work.Items.Contains(latest) && work.Items.Length == 4, "Snippets survive a restart");
        await Unreadable(store, "Marzipan", "Directions");
        await store.Mail.Remove("work", discardUnsent: true);
        await Fails("wrongAccount", work.Load);
        await Fails("wrongAccount", () => work.Save(new() { Name = "Lost", Text = "Text" }));
        That((await store.Mail.Snippets("personal")).SequenceEqual(untouched), "Removing a mailbox takes only its own snippets");
    }

    private static async Task SnippetLimits()
    {
        await using var store = await Store.Sample();
        var list = new SnippetList(store.Mail, "work");
        await list.Load();
        var starters = list.Items;
        foreach (var snippet in starters) await list.Delete(snippet);
        That(list is { Items.Length: 0, Deleted: 3 }, "All of them can go");
        await store.Restart();
        That((await store.Mail.Snippets("work")).Length == 0, "An empty list stays empty");

        list = new(store.Mail, "work");
        await list.Load();
        string emoji = string.Concat(Enumerable.Repeat("🙂", 80)), full = new('x', 10_000);
        await list.Save(new() { Name = emoji, Text = full });
        That(list.Items is [{ Text.Length: 10_000 } most] && most.Name == emoji, "The longest name and text");
        async Task Refused(string code, string name, string text)
        {
            var edit = new SnippetEdit { Name = name, Text = text };
            await Fails(code, () => list.Save(edit));
            That(edit.Name == name && edit.Text == text && list.Items.Length == 1, "Refused text is kept");
        }
        await Refused("snippetName", "\u00A0\n", "Text");
        await Refused("snippetName", emoji + "!", "Text");
        await Refused("snippetText", "Office", "\r\n\t");
        await Refused("snippetText", "Office", full + "x");
        // The reasons given and the characters taken out have to match what the engine refuses.
        foreach (var hidden in new[] { "\0", "\u0007", "\u007F", "\u009F", "\u202A", "\u202E", "\u2066", "\u2069", "\U000E0000", "\U000E007F" })
        {
            await Refused("snippetHidden", "Office" + hidden, "Text");
            await Refused("snippetHidden", "Office", "Text" + hidden);
        }
        foreach (var visible in new[] { "\u200D", "\u202F", "\u2065", "\uFE0F", "\U000E0080" })
        {
            await list.Save(new() { Name = "Kept", Text = visible + "x" });
            var kept = list.Items.Single(s => s.Name == "Kept");
            var same = new SnippetEdit { Name = kept.Name, Text = kept.Text };
            same.RemoveHidden();
            That(kept.Text == visible + "x" && same.Text == kept.Text, "Other characters stay");
            await list.Delete(kept);
        }
        var pasted = new SnippetEdit { Name = "\u202AOffice\u202C", Text = "\u2066+49 30\u2069\u0007" };
        await Fails("snippetHidden", () => list.Save(pasted));
        pasted.RemoveHidden();
        await list.Save(pasted);
        That(pasted.Original is { Name: "Office", Text: "+49 30" }, "Saved after taking them out");

        for (int i = list.Items.Length; i < 100; i++) await list.Save(new() { Name = $"Number {i}", Text = "Text" });
        await Fails("snippetLimit", () => list.Save(new() { Name = "One too many", Text = "Text" }));
        await list.Save(new(pasted.Original) { Text = "Floor 2" });
        That(list.Items.Length == 100 && list.Items.Any(s => s is { Name: "Office", Text: "Floor 2" }), "A full list can still be edited");
        await Fails("snippetLimit", list.Undo);
        await list.Delete(list.Items.Single(s => s.Name == "Number 50"));
        That((await list.Undo()).Name == "Number 50" && list.Items.Length == 100, "Undo needs room");
    }

    // Looks up addresses in the engine's own list. Nothing connects.
    private static async Task Providers()
    {
        await using var store = await Store.Sample();
        That(await MailSettings.Find(store.Mail, "sam@gmail.com") is { Browser: true, Provider: Provider.Gmail }, "Google signs in in the browser");
        foreach (var address in new[] { "sam@outlook.com", "sam@Outlook.JP" })
            That(await MailSettings.Find(store.Mail, address) is { Browser: true, Provider: Provider.Graph }, "Microsoft addresses use browser sign-in");
        var web = await MailSettings.Find(store.Mail, "ada@web.de");
        That(web.Settings is { Provider: Provider.Imap, IncomingHost: "imap.web.de", IncomingStartTls: false, StartTls: true },
            "The packaged library knows the IMAP host and separate SMTP upgrade");
        var form = new ServerForm(web.Settings!, web.Pop3Settings) { Provider = Provider.Pop3 };
        That(form.Settings is { IncomingHost: "pop3.web.de", IncomingPort: 995, SmtpHost: "smtp.web.de", SmtpPort: 587, Problem: null },
            "Changing protocol uses the documented POP3 host and keeps SMTP");
        form.Provider = Provider.Imap;
        That(form.Settings == web.Settings, "The IMAP settings are retained");
        That((await MailSettings.Find(store.Mail, "ada@other.web.de")).Pop3Settings == null &&
            (await MailSettings.Find(store.Mail, "ada@icloud.com")).Pop3Settings == null, "No guessing POP3");
        var unknown = await MailSettings.Find(store.Mail, "sam@mail.example");
        var servers = unknown.Settings ?? MailServerSettings.Blank("sam@mail.example");
        That(!unknown.Browser && servers is { Email: "sam@mail.example", IncomingHost: "", SmtpHost: "", Problem: "serverNames" },
            "Nobody guesses the servers of an unknown provider");
    }
}
