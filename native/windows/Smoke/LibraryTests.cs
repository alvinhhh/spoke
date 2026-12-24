using System.Security.Cryptography;
using System.Text;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// The binding and client rules against the real Rust library, with sample mail in temporary folders.
internal static class LibraryTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("inbox, search and undo", Inbox), ("draft recovery", Recovery), ("forward", Forward),
        ("opening is not editing", OpeningIsNotEditing), ("draft conflict keeps both versions", Conflict),
        ("queue and discard races", Races), ("store switching", Switching), ("vault key safety", VaultKeys),
        ("outbox across restarts", OutboxRestart), ("reminders", Reminders), ("searches and filters", Searches),
        ("suggestion review", Suggestions), ("attachments", Files), ("mailbox state", State)
    ];

    private static readonly ThreadKey Quote = new("work", "quote");
    private static long Now => DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    private static async Task<Draft> Reply(Store store, string thread = "quote") =>
        await Composition.Start(store.Mail, store.Work, ComposeMode.Reply, thread, null, _ => Task.FromResult<string?>(null))
            ?? throw new InvalidOperationException("No draft");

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

    private static async Task Recovery()
    {
        const string body = "Check the updated price — café ✓\nThanks";
        await using var store = await Store.Sample();
        var form = await Form.Open(store.Mail, await Reply(store));
        await form.Type(form.Body, body);
        That(!form.Session.Dirty && form.Session.Saved == 1, "Typing is saved");
        await store.Restart();
        var restored = (await store.Mail.Drafts()).Single();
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
        That(sent.State == "queued" && (await mail.Drafts()).Length == 0, "A forward can be sent");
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
        That(store.Engine.Count("save") == 0 && (await store.Mail.Drafts()).Length == 1, "An untouched reply is not stored");
        await form.Type(form.Body, form.Body.Text + "Third line");
        That(store.Engine.Count("save") == 1 && (await store.Mail.Drafts()).Single() is
            { Body: "First line\nSecond line\nThird line", Revision: 2 }, "One edit, one save, with the original line breaks");
        form.Session.Edit(d => d with { Body = "Inserted" });
        await Dispatcher.Settle();
        await form.Session.Flush();
        That(form.Body.Text == "Inserted" && store.Engine.Count("save") == 2 && form.Session.Current.Revision == 3,
            "A command counts as one edit");
        await untouched.Session.Save();
        That((await store.Mail.Drafts()).Length == 2, "Save stores an untouched draft on request");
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
        var drafts = await store.Mail.Drafts();
        That(drafts.Length == 2 && drafts.Single(d => d.Id == stored.Id).Body == theirs, "The other version is unchanged");
        That(drafts.Single(d => d.Id != stored.Id) is { ThreadId: "quote", AccountId: "work", Attachments: [{ Name: "terms.txt" }] } copy &&
            copy.Body == mine + "!" && copy.Attachments[0].Data == file.Data, "The copy keeps its thread, account and file");
        foreach (var path in Directory.EnumerateFiles(store.Folder, "*", SearchOption.AllDirectories))
        {
            var bytes = await File.ReadAllBytesAsync(path);
            foreach (var word in new[] { "aubergine", "periwinkle", "terms.txt" })
                That(bytes.AsSpan().IndexOf(Encoding.UTF8.GetBytes(word)) < 0 && bytes.AsSpan().IndexOf(Encoding.Unicode.GetBytes(word)) < 0,
                    "Both versions are encrypted on disk");
        }

        var alias = await store.Mail.Compose("work", ComposeMode.New, sender: "studio@northwind.example");
        var removed = await Form.Open(store.Mail, await store.Mail.Save(alias with { Revision = 1, Subject = "Studio" }));
        await store.Mail.Discard("work", alias.Id);
        await removed.Type(removed.Subject, "Studio visit");
        That(removed.Copies == 1 && (await store.Mail.Drafts()).Any(d => d.Subject == "Studio visit") &&
            await store.Mail.Identity(removed.Session.Current) == "studio@northwind.example", "A draft removed elsewhere keeps its new edits and sender");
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
        That((await mail.Drafts()).Length == 0 && form.Copies == 0, "Discard wins over a save in progress");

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
        That((await mail.Drafts()).Length == 0 && (await mail.Outbox()).Single().DraftId == sent.DraftId, "Queue waits for the save");
        That((await mail.CancelSend("work", sent.DraftId)).Body == "The final text", "Queue sends the confirmed text");

        form = await Form.Open(mail, (await mail.Drafts()).Single());
        var confirmed = form.Session.Current;
        form.Body.Text = "Changed after confirming";
        await Fails("changed", () => form.Session.Queue(confirmed));
        That((await mail.Outbox()).Length == 0, "Unconfirmed text is never queued");
        await form.Type(form.Body, "Still editable");
        That((await mail.Drafts()).Single().Body == "Still editable", "A refused send leaves the composer working");
        await Fails("invalid", async () =>
        {
            await form.Type(form.To, "not an address");
            await form.Session.Queue(form.Session.Current);
        });
        await form.Type(form.To, "kim@client.example");
        That((await form.Session.Queue(form.Session.Current)).State == "queued", "Send again after correcting the address");
        await Fails("conflict", () => mail.Discard("work", form.Session.Current.Id));
    }

    private static byte[] Mask(byte[] data, byte[] purpose)
    {
        var tag = SHA256.HashData(purpose);
        return [.. tag, .. data.Select((b, i) => (byte)(b ^ tag[i % 32]))];
    }
    private static byte[] Unmask(byte[] data, byte[] purpose)
    {
        var tag = SHA256.HashData(purpose);
        if (data.Length < 32 || !data.AsSpan(0, 32).SequenceEqual(tag)) throw new CryptographicException("Not protected for this purpose");
        return data[32..].Select((b, i) => (byte)(b ^ tag[i % 32])).ToArray();
    }

    // The stand-in cipher only separates purposes. Windows DPAPI is not available to these tests.
    private static async Task WithVault(Func<string, Vault, Task> test)
    {
        var root = Directory.CreateTempSubdirectory("spoke-vault-").FullName;
        try { await test(root, new Vault(root, Mask, Unmask)); }
        finally { Directory.Delete(root, true); }
    }

    private static Task Switching() => WithVault(async (root, vault) =>
    {
        var sample = await Session.Open(vault, true);
        That(sample.Accounts.Length == 2 && vault.UsingSample, "Sample opens");

        // Mail left on the disk whose key is gone, then a damaged key, then a key for other data.
        var folder = Directory.CreateDirectory(Path.Combine(root, "mail")).FullName;
        var leftover = Path.Combine(folder, "leftover");
        File.WriteAllText(leftover, "mail");
        async Task Refused(string scenario, Type error)
        {
            try { await (await Session.Open(vault, false)).Mail.DisposeAsync(); }
            catch (Exception e) when (e.GetType() == error)
            {
                That((await sample.Mail.List()).Rows.Length > 0 && vault.UsingSample, scenario + " leaves the open mailbox working");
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
        That(real.Accounts.Length == 0 && !vault.UsingSample, "Leaving the sample shows sign-in");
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
        await using (var mail = await vault.Open(true)) That((await mail.Drafts()).Single().Body == "Kept", "The same key opens the store again");
        var keyFile = Path.Combine(root, "sample.dpapi");
        var key = File.ReadAllBytes(keyFile);
        File.WriteAllBytes(keyFile, Mask(RandomNumberGenerator.GetBytes(32), Encoding.UTF8.GetBytes("sample.dpapi")));
        await Fails("storage", () => vault.Open(true));
        File.WriteAllBytes(keyFile, key);
        await using (var mail = await vault.Open(true)) That((await mail.Drafts()).Length == 1, "A wrong key damages nothing");

        vault.Save("../a", [1, 2], default);
        That(vault.Load("../a") is [1, 2] && Directory.GetFiles(root, "*", SearchOption.AllDirectories).All(f => f.StartsWith(root)) &&
            !Directory.EnumerateFiles(root, "*.dpapi").Any(f => f.Contains("..")), "Account IDs never form paths");
        using var canceled = new CancellationTokenSource();
        canceled.Cancel();
        vault.Forget("../a");
        try { vault.Save("../a", [3], canceled.Token); throw new InvalidOperationException("Saved after removal"); }
        catch (OperationCanceledException) { }
        await Fails("unauthorized", () => { vault.Load("../a"); return Task.CompletedTask; });
        vault.SaveSnippets("work", true, ["Best,\nAlex"]);
        That(vault.Snippets("work", true) is ["Best,\nAlex"] && vault.Snippets("work", false).Length == 0, "Sample snippets stay separate");
        That(!Directory.EnumerateFiles(root).Any(f => Path.GetFileName(f).Count(c => c == '.') > 2), "No temporary files are left");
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
        var later = await store.Mail.Queue((await Reply(store, "launch")) with { Revision = 1, SendAt = Now + 3600 });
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
        await Fails("uncertain", () => store.Mail.CancelSend("work", sent.DraftId));
        await store.Restart();
        await store.Mail.Tick();
        int copies = 0;
        foreach (var key in await Find(store.Mail, "work", View.Sent))
            copies += (await store.Mail.Thread(key)).Count(m => m.Body.Contains("tangerine"));
        That(copies == 1, "Delivered once across three starts");
        var restored = await store.Mail.CancelSend("work", later.DraftId);
        That(restored.Id == later.DraftId && (await store.Mail.Outbox()).Length == 0 && (await store.Mail.Drafts()).Length == 1,
            "A scheduled message becomes a draft again");
    }

    private static async Task Reminders()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        long due = Now + 13;
        var sent = await mail.Queue((await Reply(store)) with { Revision = 1, Body = "Any news?", RemindAt = due });
        await Wait(sent.Due);
        for (int i = 0; i < 50 && (await mail.Outbox()).Length > 0; i++)
        {
            await mail.Tick();
            await Task.Delay(100);
        }
        var reminder = (await mail.Reminders("work")).Single();
        That(reminder is { ThreadId: "quote", State: "active" } && reminder.Due == due && (await mail.Reminders("personal")).Length == 0,
            "A sent message carries its reminder");
        await Wait(due + 1);
        await mail.Tick();
        That((await Find(mail, "work", View.Reminders)).Contains(Quote), "It is listed when due");
        await store.Restart();
        await store.Mail.Dismiss("work", reminder.DraftId);
        That(!(await Find(store.Mail, "work", View.Reminders)).Contains(Quote) &&
            (await store.Mail.Reminders("work")).All(r => r.State != "active"), "Dismiss removes it");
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

        await mail.SaveSearch("work", "Files", new SearchFilters(Attachment: true).ToQuery());
        await mail.SaveSearch("work", "Unread", "is:unread");
        await store.Restart();
        var saved = await store.Mail.Searches("work");
        That(saved.Count == 2 && saved["Files"] == "has:attachment" && (await store.Mail.Searches("personal")).Count == 0,
            "Saved searches survive a restart and belong to their account");
        await store.Mail.SaveSearch("work", "Files", null);
        That((await store.Mail.Searches("work")).Keys.Single() == "Unread", "Remove a saved search");

        await Fails("denied", () => store.Mail.DescribeSearch("work", "unread mail"));
        await store.Mail.SetLocalAI("work", true);
        That((await store.Mail.DescribeSearch("work", "unread mail with attachments")) is { Unread: true, HasAttachment: true },
            "Describe a search on this device");
    }

    private static async Task Suggestions()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var form = await Form.Open(mail, await Reply(store));
        await form.Type(form.Body, "My own start");
        await Fails("denied", () => form.Session.Suggest("Short reply", default));
        await mail.SetLocalAI("work", true);
        That((await mail.Status("work")).LocalAI && !(await mail.Status("personal")).LocalAI, "Permission belongs to one mailbox");

        var proposal = await form.Session.Suggest("Short reply", default);
        That(proposal.Result.Text.Length > 0 && Review.Sources(proposal.Result, proposal.Thread).Length > 0, "Sources are in the thread");
        That(form.Body.Text == "My own start" && (await mail.Drafts()).Single().Body == "My own start", "Nothing is applied before review");
        await form.Type(form.Body, "I kept writing");
        That(!await form.Session.Apply(proposal, null, default) && form.Body.Text == "I kept writing" &&
            (await mail.Drafts()).Single().Body == "I kept writing", "A stale suggestion cannot replace newer text");
        await form.Session.Reject(proposal);

        proposal = await form.Session.Suggest("Short reply", default);
        That(await form.Session.Apply(proposal, null, default), "Apply after review");
        await Dispatcher.Settle();
        await form.Autosave;
        var draft = (await mail.Drafts()).Single();
        That(draft.Body == form.Session.Current.Body && draft.Body == proposal.Result.Text.Replace("\r\n", "\n") && form.Copies == 0,
            "The reviewed text is stored");
        That(!await form.Session.Apply(proposal, null, default), "It applies once");

        proposal = await form.Session.Suggest("Short reply", default);
        That(await form.Session.Apply(proposal, "Reworded in the review", default) &&
            (await mail.Drafts()).Single().Body == "Reworded in the review", "Edits made in the review are kept");
        var summary = await mail.Summary(Quote, default);
        That(Review.Sources(summary, await mail.Thread(Quote)).Length > 0, "Summary sources are in the thread");

        proposal = await form.Session.Suggest("Short reply", default);
        await mail.SetLocalAI("work", false);
        await Fails("denied", () => form.Session.Suggest("Short reply", default));
        if (proposal.Result.ProposalId != null)
            That(!await form.Session.Apply(proposal, null, default) && (await mail.Drafts()).Single().Body == "Reworded in the review",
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
        var draft = (await store.Mail.Drafts()).Single();
        That(draft.Attachments is [{ Name: "photo ✓.bin" } file] && Convert.FromBase64String(file.Data).SequenceEqual(bytes) &&
            Attachments.Size(draft) == bytes.Length, "File contents survive a restart");
        var row = (await store.Mail.List(view: View.All, query: "has:attachment")).Rows[0];
        var message = (await store.Mail.Thread(row.Key)).First(m => m.Attachments.Length > 0);
        var saved = await store.Mail.Attachment(message.AccountId, message.Id, 0);
        That(message.Attachments[0].Data == "" && Convert.FromBase64String(saved.Data).Length > 0 && saved.Name == message.Attachments[0].Name,
            "Received files load on request");
    }

    private static async Task State()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        That(await mail.Status("work") is { Failed: 0, Pending: 0, RetryAfter: null, ConflictingDrafts.Length: 0 }, "Clean state");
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
}
