using System.Text.Json;
using System.Text.Json.Nodes;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// One message per person. Every address and answer here is made up.
internal static class SeparateSendTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("separate messages need 2 to 25 different people in To alone", Recipients),
        ("separate messages are offered only for a known new message", Eligibility),
        ("a separate send names the count and the confirmed delivery choices", Request),
        ("a separate send never falls back to one message", Refused),
        ("changed delivery choices stop a separate send", ChangedChoices),
        ("a missing draft keeps separate messages through its review", MissingReview),
        ("a lost or inconsistent separate answer is never sent again", LostAnswer),
        ("one ticket takes back or moves all separate messages", Ticket),
        ("separate messages are counted and described as such", Display),
        ("a reopened new draft can still be sent separately", Reopened),
        ("where a draft came from never changes its content or goes out", Provenance),
        ("held separate messages go back to one draft and never retry", Held),
        ("the confirmation names every delivery choice once", DeliveryLine),
        ("only a group that was queued separately before is asked about", GroupReview),
        ("one message to everyone names the approved version", GroupApproval),
        ("an editor that missed a separate send still asks", GroupStale),
        ("an edit during the group question stops the send", GroupEdits),
        ("separate sending stays offered and says what to correct", Guidance),
        ("typing while both versions are being kept is never replaced", KeepBoth),
        ("copies remember a separate send without offering another", CopiedMark)
    ];

    private const long Start = 2_000_000_000;
    private const string Sender = "sam@work.example";
    private static readonly Draft Letter = new("d1", "work", null, "kim@client.example, lee@client.example, ana@client.example", "", "",
        "Quote", "First\nline", [new("quote.txt", "text/plain", "cXVvdGU=")], null, null, 3);
    private static readonly TrackingSettings Choices = new("work", false, "https://images.example.org", true, false, false);
    private static readonly Outgoing Queued = new("work", "d1", "Quote", Start + 10, "queued", "group-1", ToPreview: Letter.To,
        FromPreview: Sender, SeparateCount: 3);

    private static async Task<DraftSession> Open(Mail mail, Draft draft, bool isNew = true)
    {
        var session = new DraftSession(mail, draft, Sender, isNew: isNew);
        await session.Tracking.Load();
        return session;
    }

    private static Task<Outgoing?> Send(DraftSession session, TrackingSettings? asks, int? undoSeconds = null) =>
        session.QueueWithMissingReview(session.Current, asks, false, _ => Task.FromResult(false), undoSeconds: undoSeconds, separately: true);

    public static async Task Native()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var account = store.Work;
        var settings = await mail.Tracking(account).Status();
        var empty = await mail.Compose(account.Id, ComposeMode.New);
        var draft = empty with
        {
            To = Letter.To, Subject = Letter.Subject, Body = Letter.Body, Revision = empty.Revision + 1,
            SendAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 3600
        };
        await Fails("deliveryChanged", () => mail.QueueSeparately(draft, account.Email, 3,
            settings with { SpokeFooter = !settings.SpokeFooter }));
        await Fails("invalid", () => mail.QueueSeparately(draft, account.Email, 2, settings));
        That(!(await mail.Outbox(account.Id)).Any(o => o.DraftId == draft.Id), "Stale choices never queue mail");
        var queued = await mail.QueueSeparately(draft, account.Email, 3, settings);
        var row = (await mail.Outbox(account.Id)).Single(o => o.DraftId == draft.Id);
        That(row.SeparateCount == 3 && row.Ticket == queued.Ticket && row.Due == draft.SendAt, "One scheduled ticket for three copies");
        var moved = await mail.RescheduleSend(row, row.Due + 600);
        That(moved.SeparateCount == 3 && moved.Ticket != row.Ticket, "Rescheduling moves the whole set");
        await Fails("conflict", () => mail.CancelSend(row));
        var restored = await mail.CancelSend(moved);
        That(restored.To == draft.To && restored.Body == draft.Body &&
            !(await mail.Outbox(account.Id)).Any(o => o.DraftId == draft.Id), "One cancellation restores the original draft");
    }

    // Closed, restarted, queued and taken back. Everything stays in a temporary sample store, and nothing comes due.
    public static async Task NativeReopened()
    {
        await using var store = await Store.Sample();
        var composed = await store.Mail.Compose("work", ComposeMode.New);
        var saved = await store.Mail.Save(composed with
        {
            To = Letter.To, Subject = Letter.Subject, Body = Letter.Body, Revision = composed.Revision + 1
        });
        That(composed.NewComposition && saved.NewComposition, "Composing and saving say that it is new");

        await store.Restart();
        var opened = await store.Mail.OpenDraft("work", saved.Id);
        That(opened.NewComposition && opened.Matches(saved), "So does the same draft after a restart");
        var session = await DraftSession.Open(store.Mail, opened, stored: true);
        session.Edit(d => d with { SendAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 3600 });
        await session.Flush();
        var asks = await session.Tracking.Settle();
        That(session.CanSendSeparately && asks is { Pixel: false, Receipt: false }, "Offered without knowing how the editor was opened");
        var queued = await Send(session, asks);
        That(queued is { SeparateCount: 3, State: "queued" } && queued.DraftId == saved.Id, "The reopened draft is queued for three people");

        await store.Restart();
        var row = (await store.Mail.Outbox("work")).Single();
        var restored = await store.Mail.CancelSend(row);
        That(row.Ticket == queued!.Ticket && restored.NewComposition && restored.Matches(session.Current), "Undo after a restart returns the same new draft");
        That((await DraftSession.Open(store.Mail, restored, stored: true)).CanSendSeparately && (await store.Mail.Outbox()).Length == 0,
            "It can be sent separately again, and only by choice");

        // None of these started as a new message, although two of them have no conversation either.
        var mail = store.Mail;
        var forward = await mail.Compose("work", ComposeMode.Forward, "quote");
        var reply = await mail.Compose("work", ComposeMode.Reply, "quote");
        var copy = await mail.RecoverDraft(restored, await mail.Identity(restored));
        foreach (var draft in new[] { forward, reply })
        {
            var stored = await mail.Save(draft with { To = Letter.To, Body = Letter.Body, Revision = draft.Revision + 1 });
            That(!draft.NewComposition && !stored.NewComposition && !(await mail.OpenDraft("work", draft.Id)).NewComposition, "A forward or reply stays one");
        }
        var copied = await mail.OpenDraft("work", copy.Id);
        That(!copy.NewComposition && !copied.NewComposition && !(await DraftSession.Open(mail, copied, stored: true)).CanSendSeparately,
            "A recovered copy is not offered as a new message");
    }

    // Queued an hour ahead and taken back each time, in a temporary sample store.
    public static async Task NativeGroup()
    {
        await using var store = await Store.Sample();
        var composed = await store.Mail.Compose("work", ComposeMode.New);
        var draft = await store.Mail.Save(composed with
        {
            To = Letter.To, Subject = Letter.Subject, Body = Letter.Body, Revision = composed.Revision + 1,
            SendAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 3600
        });
        var stale = await DraftSession.Open(store.Mail, draft, stored: true);
        await stale.Tracking.Load();
        That(!composed.WasSeparate && !draft.WasSeparate && !stale.NeedsGroupReview, "Nothing was sent separately yet");
        var restored = await store.Mail.CancelSend((await Send(stale, stale.Tracking.Current))!);
        That(restored.WasSeparate && restored.NewComposition, "Undo says what the draft was queued as");

        await store.Restart();
        var opened = await store.Mail.OpenDraft("work", draft.Id);
        That(opened.WasSeparate && opened.Matches(draft), "So does the draft after a restart");
        await Fails("groupConfirmationRequired", () => store.Mail.Queue(opened, expectedRevision: opened.Revision));
        That((await store.Mail.Outbox("work")).Length == 0, "The engine queues no group without an answer");
        // This editor was opened from an answer that came before the separate send.
        var session = await DraftSession.Open(store.Mail, draft, stored: true);
        int asked = 0;
        var queued = await session.QueueWithMissingReview(draft, null, false, _ => Task.FromResult(false),
            confirmGroup: _ => Task.FromResult(++asked == 1));
        That(asked == 1 && queued is { State: "queued", IsSeparate: false }, "One answer queues one message");
        await store.Mail.CancelSend(queued!);
    }

    // Drafts go out without the marks, so an engine that sets them has to be written out.
    private static JsonObject Marked(Draft draft, bool separate = false)
    {
        var data = JsonNode.Parse(Wire.Encode(draft))!.AsObject();
        data["newComposition"] = true;
        if (separate) data["wasSeparate"] = true;
        return data;
    }

    // With the same files, so that it also equals the draft it was made from.
    private static Draft Before(Draft draft) =>
        Wire.Read<Draft>(JsonSerializer.SerializeToElement(Marked(draft, separate: true))) with { Attachments = draft.Attachments };

    private static async Task GroupReview()
    {
        await using var mail = new Mail(new Script());
        bool Asks(Draft draft) => new DraftSession(mail, draft, Sender).NeedsGroupReview;
        var before = Before(Letter);
        That(before is { WasSeparate: true, NewComposition: true } && before.Matches(Letter) && Letter.Matches(before), "The mark is no content");
        That(!Wire.Encode(new { op = "save", draft = before }).Contains("wasSeparate"), "It is never sent back");
        That(Asks(before) && !Asks(Letter), "Only after a separate send");
        foreach (var to in new[] { "", "kim@client.example", " kim@client.example, ", "\"Kim, A; B\" <kim@client.example>" })
            That(!Asks(before with { To = to }), "One person sees no other address: " + to);
        foreach (var to in new[] { "kim@client.example, lee@client.example", "kim@client.example; KIM@client.example", "\"Kim, A\" <kim@client.example>,lee",
            "\"Kim <kim@client.example>, lee@client.example" })
            That(Asks(before with { To = to }), "More than one, or unclear: " + to);
        That(Asks(before with { To = "kim@client.example", Cc = "lee@client.example" }) &&
            Asks(before with { To = "kim@client.example", Bcc = "lee@client.example" }), "Cc and Bcc count");

        var note = SeparateSend.GroupNote(new DraftSession(mail, before, Sender));
        That(note.Contains("To and Cc are visible") && !note.Contains("Bcc") && note.EndsWith("choose Send separately."), "It names the other way to send");
        var scheduled = new DraftSession(mail, before with { SendAt = Start }, Sender);
        That(SeparateSend.GroupLabel(new DraftSession(mail, before, Sender)) == "Send to everyone" && SeparateSend.GroupLabel(scheduled) == "Schedule to everyone" &&
            SeparateSend.GroupLabel(new DraftSession(mail, before, Sender), andDone: true) == "Send to everyone & Done", "The button says who gets it");
        That(!SeparateSend.GroupNote(new DraftSession(mail, before with { Cc = "ana@other.example" }, Sender)).Contains("choose"),
            "Only while that is possible");

        var settings = new TrackingSettings("work", false, null, false, false);
        var reply = Letter with { ThreadId = "t" };
        bool Direct(Draft draft) => new DraftSession(mail, draft, Sender).CanSendReplyDirectly(draft, settings, new([], [], []));
        That(Direct(reply) && !Direct(Before(reply)), "Sending without a confirmation is over for such a draft");
    }

    private static async Task GroupApproval()
    {
        foreach (bool done in new[] { false, true })
        {
            var op = done ? "queueAndDone" : "queue";
            var draft = Before(done ? Letter with { ThreadId = "t" } : Letter);
            var engine = new Recorder(new Script().On(op, _ => Queued with { SeparateCount = null }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, draft, Sender);
            Task<bool> Never(Draft _) => throw new InvalidOperationException("Asked");
            await Fails("groupConfirmationRequired", () => done ? session.QueueAndDone(draft) : session.Queue(draft));
            That(await session.QueueWithMissingReview(draft, null, false, Never, done, confirmGroup: _ => Task.FromResult(false)) == null &&
                engine.Calls.Length == 0 && session.Current == draft && !session.Tracking.Locked && !session.SendUncertain,
                "Without an approval nothing is queued and the draft stays editable");

            await session.QueueWithMissingReview(draft, null, false, Never, done, groupConfirmed: true, confirmGroup: Never);
            That(engine.Calls.Single().Request.GetRawText() == Wire.Encode(new
            {
                op, draft, sender = Sender, expectedRevision = draft.Revision, acknowledgeMissing = false, acknowledgeGroup = true
            }), "The approval goes beside the reviewed draft and its revision");
        }

        // A missing provider draft is a question of its own.
        var lost = new Recorder(new Script().On("queue", r =>
            r.GetProperty("acknowledgeMissing").GetBoolean() ? Queued with { SeparateCount = null } : throw new MailException("draftMissing")));
        await using var other = new Mail(lost);
        foreach (bool known in new[] { true, false })
        {
            lost.Clear();
            var asked = new List<string>();
            Func<Draft, Task<bool>> Ask(string name) => _ => { asked.Add(name); return Task.FromResult(true); };
            await new DraftSession(other, Before(Letter), Sender).QueueWithMissingReview(Letter, null, known, Ask("missing"), confirmGroup: Ask("group"));
            var last = lost.Calls.Last().Request;
            That(asked.SequenceEqual(known ? new[] { "missing", "group" } : new[] { "group", "missing" }) && lost.Calls.Length == (known ? 1 : 2) &&
                last.GetProperty("acknowledgeMissing").GetBoolean() && last.GetProperty("acknowledgeGroup").GetBoolean(), "Neither answer stands in for the other");
        }

        var separate = new Recorder(new Script().On("tracking", _ => Choices).On("queueSeparately", _ => Queued));
        await using var apart = new Mail(separate);
        var again = await Open(apart, Before(Letter));
        That(await Send(again, Choices) == Queued && !separate.Calls.Last().Request.TryGetProperty("acknowledgeGroup", out _),
            "Separate messages need no such approval");
    }

    private static async Task GroupStale()
    {
        // The engine alone knows. The first try has no approval, and a second refusal ends it.
        bool accept = true;
        var engine = new Recorder(new Script().On("queue", r => accept && r.TryGetProperty("acknowledgeGroup", out var answer) && answer.GetBoolean()
            ? Queued with { SeparateCount = null } : throw new MailException("groupConfirmationRequired")));
        await using var mail = new Mail(engine);
        int asked = 0;
        Task<bool> Yes(Draft draft)
        {
            That(draft == Letter, "The question is about the version that was refused");
            asked++;
            return Task.FromResult(true);
        }
        Task<Outgoing?> Try(DraftSession session) =>
            session.QueueWithMissingReview(Letter, null, false, _ => throw new InvalidOperationException("Asked"), confirmGroup: Yes);
        That((await Try(new DraftSession(mail, Letter, Sender)))?.DraftId == "d1" && asked == 1 && engine.Calls.Length == 2 &&
            !engine.Calls[0].Request.TryGetProperty("acknowledgeGroup", out _), "One question and one more request");
        accept = false;
        engine.Clear();
        var refused = new DraftSession(mail, Letter, Sender);
        await Fails("groupConfirmationRequired", () => Try(refused));
        That(asked == 2 && engine.Calls.Length == 2 && refused.NeedsGroupReview && !refused.SendUncertain && !refused.Tracking.Locked,
            "No loop, and the next confirmation asks at once");

        // A save can be the first to say so, and then no request goes out before the question.
        var saving = new Recorder(new Script().On("save", r => Marked(Wire.Read<Draft>(r.GetProperty("draft")), separate: true)));
        await using var store = new Mail(saving);
        var stale = new DraftSession(store, Letter, Sender);
        stale.Edit(d => d with { Body = "Edited here" });
        var edited = stale.Current;
        That(!stale.NeedsGroupReview && await stale.QueueWithMissingReview(edited, null, false, _ => Task.FromResult(true),
            confirmGroup: draft => Task.FromResult(draft != edited)) == null, "Declined for the saved version");
        That(stale.NeedsGroupReview && stale.Current == edited && !stale.Dirty && saving.Calls.Select(c => c.Op).SequenceEqual(["save"]),
            "The edit is saved and nothing is queued");
    }

    private static async Task GroupEdits()
    {
        var engine = new Recorder(new Script().On("queue", _ => Queued with { SeparateCount = null })
            .On("save", r => Wire.Read<Draft>(r.GetProperty("draft"))));
        await using var mail = new Mail(engine);
        var draft = Before(Letter);
        var session = new DraftSession(mail, draft, Sender);
        await Fails("changed", () => session.QueueWithMissingReview(draft, null, false, _ => Task.FromResult(true), confirmGroup: _ =>
        {
            session.Edit(d => d with { To = d.To + ", new@client.example" });
            return Task.FromResult(true);
        }));
        That(engine.Count("queue") == 0 && session.Dirty && session.Current.To.EndsWith("new@client.example"), "An approval never covers later edits");
        await session.Flush();
        That(session.NeedsGroupReview && !session.Dirty, "They are kept, and the next send asks again");
        session.Edit(d => d with { To = "kim@client.example" });
        await session.Queue(session.Current);
        That(engine.Count("queue") == 1 && !engine.Calls.Last().Request.TryGetProperty("acknowledgeGroup", out _), "One person needs no question");
    }

    private static async Task Guidance()
    {
        var engine = new Recorder(new Script().On("tracking", _ => Choices).On("queueSeparately", _ => Queued));
        await using var mail = new Mail(engine);
        const string two = "kim@client.example, lee@client.example";
        var many = string.Join(", ", Enumerable.Range(1, 26).Select(i => $"p{i}@client.example"));
        foreach (var (draft, hint) in new[]
        {
            (Letter with { To = two + "," }, "extra comma"), (Letter with { To = two + " ; " }, "extra comma"),
            (Letter with { To = "kim@client.example,, lee@client.example" }, "extra comma"), (Letter with { To = "," + two }, "extra comma"),
            (Letter with { To = two + ", KIM@client.example" }, "repeated"), (Letter with { To = "kim@client.example, Kim <kim@client.example>" }, "repeated"),
            (Letter with { To = two, Cc = "ana@client.example" }, "clear Cc and Bcc"), (Letter with { To = two, Bcc = "ana@client.example" }, "clear Cc and Bcc"),
            (Letter with { To = many }, "2 to 25"), (Letter with { To = two + ", ana" }, "correct each address"),
            (Letter with { To = two + ", \"Ana <ana@client.example>" }, "correct each address"), (Letter with { To = two + "\n" }, "correct each address")
        })
        {
            var session = await Open(mail, draft);
            That(session.OffersSeparateSend && !session.CanSendSeparately && session.SeparateSendIssue?.Contains(hint) == true,
                $"{draft.To} / {draft.Cc}{draft.Bcc}: {session.SeparateSendIssue}");
            await Fails("invalid", () => Send(session, Choices));
            That(session.Current == draft && !session.Tracking.Locked, "Nobody is dropped and the draft stays editable");
        }
        That(engine.Calls.All(c => c.Op == "tracking"), "Nothing is queued in any way");

        foreach (var to in new[] { "", "kim@client.example", "kim@client.example,", "kim, lee", "\"Kim, A; B\" <kim@client.example>" })
            That(!(await Open(mail, Letter with { To = to })).OffersSeparateSend, "Fewer than two addresses: " + to);
        var reply = await Open(mail, Letter with { ThreadId = "t" });
        That(!reply.OffersSeparateSend && reply.SeparateSendIssue!.Contains("Only a new message"), "Never for a reply");

        var corrected = await Open(mail, Letter with { To = Letter.To + "," });
        corrected.Edit(_ => Letter);
        That(corrected.OffersSeparateSend && corrected.SeparateSendIssue == null && corrected.CanSendSeparately, "A correction is enough");
    }

    private static async Task KeepBoth()
    {
        var engine = new Recorder(new Script().On("identity", _ => Sender).On("save", r => Wire.Read<Draft>(r.GetProperty("draft")))
            .On("keepLocal", _ => Marked(Letter with { Body = "Saved here", Revision = 4 }, separate: true)));
        await using var mail = new Mail(engine);
        var form = await Form.Open(mail, Letter, stored: true);
        await Dispatcher.Settle();
        // Typed, and not noticed by a control event yet.
        form.Body.Text = "Saved here";
        var kept = await form.Session.KeepBoth();
        That(engine.Calls.Select(c => c.Op).Where(op => op != "identity").SequenceEqual(["save", "keepLocal"]), "Saves first");
        That(kept is { Id: "d1", Body: "Saved here", NewComposition: true, WasSeparate: true } && !form.Session.Dirty, "The kept draft can take its place");

        engine.Clear();
        // The engine runs on another thread. This is typed in the window before its answer gets there.
        var window = SynchronizationContext.Current!;
        engine.Before = op => { if (op == "keepLocal") window.Post(_ => form.Body.Text = "Typed meanwhile", null); };
        That(await form.Session.KeepBoth() == null && form.Session.Current.Body == "Typed meanwhile" && form.Body.Text == "Typed meanwhile",
            "Newer text is not replaced by the answer");
        await form.Session.Flush();
        var last = engine.Calls.Last();
        That(!form.Session.Dirty && last.Op == "save" && last.Request.GetProperty("draft").GetProperty("body").GetString() == "Typed meanwhile",
            "It is saved to the same draft afterwards");
    }

    private static async Task CopiedMark()
    {
        // The engine marks a copy of a draft that was sent separately, and never calls it a new message.
        static JsonObject Copy(Draft draft, string id)
        {
            var data = Marked(draft with { Id = id, Revision = 1, SendAt = null, RemindAt = null }, separate: true);
            data.Remove("newComposition");
            return data;
        }
        var account = new Account("work", "gmail", Sender, "Sam", [], "", false);
        var engine = new Recorder(new Script().On("identity", _ => Sender).On("copyFromPrimary", _ => Copy(Letter, "d2"))
            .On("save", _ => throw new MailException("conflict"))
            .On("recoverDraft", r => Copy(Wire.Read<Draft>(r.GetProperty("draft")), "d3")));
        await using var mail = new Mail(engine);
        var source = new DraftSession(mail, Before(Letter), Sender, stored: true);
        var copy = await DraftSession.Open(mail, await source.CopyFromPrimary(account), stored: true);
        That(copy is { Current.Id: "d2", NeedsGroupReview: true, OffersSeparateSend: false, CanSendSeparately: false },
            "A copy from the primary address asks before one message to everyone");
        That(!SeparateSend.GroupNote(copy).Contains("choose"), "It doesn’t name a command that isn’t there");

        // The next save of that copy conflicts, so the editor goes on with a recovered one.
        copy.Edit(d => d with { Body = "Mine" });
        await copy.Flush();
        That(copy is { Current.Id: "d3", NeedsGroupReview: true, OffersSeparateSend: false, Dirty: false }, "So does a recovered copy of it");

        // This editor was opened before the separate send and hears of it only from the recovery.
        var stale = new DraftSession(mail, Letter, Sender, stored: true, isNew: true);
        stale.Edit(d => d with { Body = "Mine" });
        That(!stale.NeedsGroupReview, "Unknown so far");
        await stale.Flush();
        That(stale is { Current.Id: "d3", NeedsGroupReview: true, OffersSeparateSend: false, Dirty: false }, "The recovery answer counts");
    }

    private static async Task Reopened()
    {
        bool known = true;
        object Answer(Draft draft) => known ? Marked(draft) : draft;
        var engine = new Recorder(new Script().On("tracking", _ => Choices).On("identity", _ => Sender)
            .On("openDraft", _ => Answer(Letter)).On("cancelSend", _ => Answer(Letter)).On("keepLocal", _ => Answer(Letter with { Id = "d2" }))
            .On("save", r => Answer(Wire.Read<Draft>(r.GetProperty("draft"))))
            .On("queueSeparately", _ => Queued)
            .On("recoverDraft", r => Wire.Read<Draft>(r.GetProperty("draft")) with { Id = "copy", Revision = 1, SendAt = null, RemindAt = null }));
        await using var mail = new Mail(engine);
        foreach (var draft in new[] { await mail.OpenDraft("work", "d1"), await mail.CancelSend(Queued), await mail.KeepLocal("work", "d1") })
        {
            var session = await DraftSession.Open(mail, draft, stored: true);
            session.Edit(d => d with { Body = "Edited after reopening" });
            await session.Flush();
            That(draft.NewComposition && session.CanSendSeparately && session.Current.Id == draft.Id && !session.Dirty,
                "Offered for the original draft, also after another save");
        }

        var again = await DraftSession.Open(mail, await mail.OpenDraft("work", "d1"), stored: true);
        await again.Tracking.Load();
        That(await Send(again, Choices) == Queued && engine.Calls.Last().Request.GetProperty("draft").GetProperty("id").GetString() == "d1",
            "The request names the draft that is open");

        known = false;
        var unknown = await DraftSession.Open(mail, await mail.OpenDraft("work", "d1"), stored: true);
        That(!unknown.CanSendSeparately, "Without the mark a stored draft is not taken for a new one");

        // Another window changed the draft, so this editor goes on with a copy under another ID.
        known = true;
        var opened = await mail.OpenDraft("work", "d1");
        var conflicted = new Recorder(new Script().On("save", _ => throw new MailException("conflict"))
            .On("recoverDraft", r => Wire.Read<Draft>(r.GetProperty("draft")) with { Id = "copy", Revision = 1, SendAt = null, RemindAt = null }));
        await using var busy = new Mail(conflicted);
        var moved = new DraftSession(busy, opened, Sender, stored: true, isNew: true);
        moved.Edit(d => d with { Body = "Mine" });
        await moved.Flush();
        That(moved.Current is { Id: "copy", NewComposition: false } && !moved.CanSendSeparately, "The offer doesn’t follow the text to a copy");
    }

    private static Task Provenance()
    {
        var marked = Wire.Read<Draft>(JsonSerializer.SerializeToElement(Marked(Letter)));
        var plain = Wire.Read<Draft>(JsonSerializer.SerializeToElement(JsonNode.Parse(Wire.Encode(Letter))));
        That(marked.NewComposition && !plain.NewComposition, "A missing mark means unknown");
        That(marked.Matches(Letter) && Letter.Matches(marked) && marked with { Attachments = Letter.Attachments } == Letter &&
            (marked with { Attachments = Letter.Attachments }).GetHashCode() == Letter.GetHashCode(), "Two answers with the same content are the same version");
        That(!marked.Matches(Letter with { Body = "Other" }) && (marked with { Body = "Other" }).NewComposition, "Content still counts, and an edit keeps the mark");
        That(!Wire.Encode(new { op = "save", draft = marked }).Contains("newComposition"), "Only the engine says where a draft came from");
        return Task.CompletedTask;
    }

    private static async Task Held()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Marked(Letter)).On("abandon", _ => Marked(Letter)).On("openDraft", _ => Marked(Letter)));
        await using var mail = new Mail(engine);
        var edits = new OutboxEdits();
        foreach (var state in new[] { "failed", "uncertain" })
        {
            var held = Queued with { State = state };
            That(held.HeldNote is { } note && note.Contains("hasn’t sent any of these 3 messages") && note.Contains("Check Drafts and Sent at your mail provider"),
                state + " says what was not sent and where to look");
            That((held with { SeparateCount = null }).HeldNote == null, "One message keeps its own explanation");
        }
        foreach (var state in new[] { "queued", "sending" }) That((Queued with { State = state }).HeldNote == null, state + " is not held");

        var failed = Queued with { State = "failed" };
        Draft? reopened = null;
        await edits.Cancel(mail, failed, reopen: draft => { reopened = draft; return Task.CompletedTask; });
        That(reopened is { NewComposition: true } && reopened.Matches(Letter) && engine.Calls.Single().Request.GetRawText() ==
            """{"op":"cancelSend","accountId":"work","draftId":"d1","ticket":"group-1"}""", "A rejected group goes back to its one draft");

        engine.Clear();
        var uncertain = Queued with { State = "uncertain" };
        That(!await edits.Abandon(mail, uncertain, "group@spoke.invalid", () => Task.FromResult(false)) && engine.Calls.Length == 0,
            "Nothing is given up without an answer");
        int opened = 0;
        That(await edits.Abandon(mail, uncertain, "group@spoke.invalid", () => Task.FromResult(true), () => { opened++; return Task.CompletedTask; }) &&
            opened == 1 && engine.Calls.Single().Request.GetRawText() ==
            """{"op":"abandon","accountId":"work","draftId":"d1","internetId":"group@spoke.invalid","confirmed":true}""",
            "A confirmed answer names the one unconfirmed group");
        await using var exit = new Mail(new Recorder(new Script().On("outbox", _ => new[] { failed, uncertain })));
        That(await OutboxEdits.ConfirmExit(exit, (_, _) => throw new InvalidOperationException("Asked")), "A held group doesn’t wait to be sent");
    }

    private static Task DeliveryLine()
    {
        string Line(bool pixel, bool receipt, bool footer, bool sample = false) =>
            SeparateSend.Delivery(Choices with { Pixel = pixel, Receipt = receipt, SpokeFooter = footer, Sample = sample });
        That(Line(true, true, true) == "Every message: tracked image from images.example.org · asks for a read receipt · “Sent with Spoke” at the end.",
            "Everything that is on, with the image host");
        That(Line(false, false, false) == "Every message: no “Sent with Spoke” link.", "Images and receipts that are off stay out");
        That(Line(true, false, false, sample: true) == "Every message: shows sample opens · no “Sent with Spoke” link.", "Sample mail has no image host");
        return Task.CompletedTask;
    }

    private static Task Recipients()
    {
        static int? Count(string to) => SeparateSend.Recipients(Letter with { To = to })?.Length;
        static string People(int count) => string.Join(", ", Enumerable.Range(1, count).Select(i => $"p{i}@client.example"));
        That(Count(Letter.To) == 3 && Count(People(2)) == 2 && Count(People(25)) == 25, "2 to 25 people");
        That(Count("") == null && Count(People(1)) == null && Count(People(26)) == null, "Nobody, one person and 26 people");
        That(Count("kim@client.example, KIM@Client.Example") == null &&
            Count(People(25) + ", P1@client.example") == null &&
            Count("a@client.example, b@client.example, A <A@client.example>") == null, "Repeated addresses prevent separate sends");
        That(SeparateSend.Recipients(Letter with { To = "\"Kim, A; B\" <kim@client.example>; lee@client.example" })
            is ["\"Kim, A; B\" <kim@client.example>", "lee@client.example"], "A quoted name keeps its separators");
        foreach (var bad in new[] { "lee", "lee@", "@client.example", "lee@@client.example", "lee@client..example", ".lee@client.example", "lee@-client.example",
            "Lee lee@client.example", "Lee <lee@client.example", "lee@other.example <lee@client.example>", "\"Lee <lee@client.example>", "l\u00e9e@client.example",
            "Lee\n<lee@client.example>", "" })
            That(Count("kim@client.example, ana@client.example, " + bad) == null, "One unreadable entry prevents separate sends: " + bad);
        That(SeparateSend.Recipients(Letter with { Cc = "copy@client.example" }) == null &&
            SeparateSend.Recipients(Letter with { Bcc = "copy@client.example" }) == null &&
            SeparateSend.Recipients(Letter with { ThreadId = "t" }) == null, "Cc, Bcc and replies");
        return Task.CompletedTask;
    }

    private static async Task Eligibility()
    {
        var engine = new Recorder(new Script().On("tracking", _ => Choices));
        await using var mail = new Mail(engine);
        var fresh = await Open(mail, Letter);
        That(fresh.CanSendSeparately && !fresh.CanSendAndDone && fresh.SendSeparatelyLabel == "Send separately", "A known new message");
        fresh.Edit(d => d with { Cc = "copy@client.example" });
        That(!fresh.CanSendSeparately && fresh.OffersSeparateSend, "Adding Cc prevents it, but the command stays");
        fresh.Edit(d => d with { Cc = "", SendAt = Start });
        That(fresh.CanSendSeparately && fresh.SendSeparatelyLabel == "Schedule separately", "A schedule keeps it");
        fresh.Edit(d => d with { Subject = "Re: Quote", Body = "---------- Forwarded message ----------" });
        That(fresh.CanSendSeparately, "Neither the subject nor the text decides");

        // A forward has no thread either, and a draft from the list doesn't say how it was started.
        var unknown = await Open(mail, Letter, isNew: false);
        var reply = await Open(mail, Letter with { ThreadId = "t" });
        var copied = await Open(mail, Letter with { Cc = "copy@client.example" });
        foreach (var session in new[] { unknown, reply, copied })
        {
            That(!session.CanSendSeparately && session.OffersSeparateSend == (session == copied), "Offered only for the new message with Cc");
            await Fails("invalid", () => Send(session, Choices));
        }
        var eligible = await Open(mail, Letter);
        await Fails("invalid", () => Send(eligible, null));
        await Fails("invalid", () => eligible.QueueWithMissingReview(Letter, Choices, true, _ => throw new InvalidOperationException("Asked"),
            sendAndDone: true, separately: true));
        That(engine.Calls.All(c => c.Op == "tracking") && !eligible.SendUncertain && !eligible.Tracking.Locked,
            "A refusal neither asks, reaches the queue nor freezes the draft");
    }

    private static async Task Request()
    {
        foreach (bool scheduled in new[] { false, true })
        foreach (var origin in new[] { Choices.Origin, null })
        {
            long? at = scheduled ? DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 86_400 : null;
            var draft = Letter with { SendAt = at, RemindAt = at + 86_400 };
            var asks = Choices with { Origin = origin, Pixel = origin != null, Receipt = true };
            var engine = new Recorder(new Script().On("tracking", _ => asks).On("queueSeparately", _ => Queued));
            await using var mail = new Mail(engine);
            var session = await Open(mail, draft);
            That(await Send(session, asks, 20) == Queued, "The answer keeps its count");
            var expected = Wire.Encode(new
            {
                op = "queueSeparately", draft, sender = Sender, expectedRevision = draft.Revision, acknowledgeMissing = false,
                undoSeconds = scheduled ? (int?)null : 20, recipientCount = 3
            })[..^1] + $$$""","delivery":{"origin":{{{JsonSerializer.Serialize(origin)}}},"pixel":{{{(origin != null ? "true" : "false")}}},"receipt":true,"spokeFooter":false}}""";
            That(engine.Calls.Last().Request.GetRawText() == expected && engine.Calls.Select(c => c.Op).SequenceEqual(["tracking", "queueSeparately"]),
                "One request with the draft, its times, the count and every delivery choice, also without an image service");
        }

        // The ordinary request is still the same for the same draft.
        var plain = new Recorder(new Script().On("queue", _ => Queued with { SeparateCount = null }));
        await using var ordinary = new Mail(plain);
        await new DraftSession(ordinary, Letter, Sender, isNew: true).Queue(Letter);
        That(plain.Calls.Single().Request.GetRawText() == Wire.Encode(new
        {
            op = "queue", draft = Letter, sender = Sender, expectedRevision = Letter.Revision, acknowledgeMissing = false
        }), "Send stays one message to everybody");
    }

    private static async Task Refused()
    {
        foreach (var code in new[] { "deliveryChanged", "invalid", "tooLarge", "conflict", "senderUnavailable" })
        {
            var engine = new Recorder(new Script().On("tracking", _ => Choices).On("queueSeparately", _ => throw new MailException(code)));
            await using var mail = new Mail(engine);
            var session = await Open(mail, Letter);
            await Fails(code, () => Send(session, Choices));
            That(engine.Count("queueSeparately") == 1 && engine.Calls.All(c => c.Op is "tracking" or "queueSeparately") &&
                !session.SendUncertain && !session.Tracking.Locked && session.Current == Letter && session.CanSendSeparately,
                code + " leaves the draft editable and queues nothing else");
        }
        var wrong = new Recorder(new Script());
        await using var other = new Mail(wrong);
        await Fails("wrongAccount", () => other.QueueSeparately(Letter, Sender, 3, Choices with { AccountId = "home" }));
        That(wrong.Calls.Length == 0, "Another mailbox’s choices are never sent along");
    }

    private static async Task ChangedChoices()
    {
        var stored = Choices;
        var engine = new Recorder(new Script().On("tracking", r =>
        {
            if (r.GetProperty("action").GetString() == "choose") stored = stored with { Pixel = r.GetProperty("pixel").GetBoolean() };
            return stored;
        }).On("queueSeparately", r => r.GetProperty("delivery").GetProperty("origin").GetString() == stored.Origin
            ? Queued : throw new MailException("deliveryChanged")));
        await using var mail = new Mail(engine);
        var session = await Open(mail, Letter);
        await session.Tracking.Choose(pixel: false);
        await Fails("changed", () => Send(session, Choices));
        That(engine.Count("queueSeparately") == 0, "A choice made after the confirmation stops here");

        // Settings changed elsewhere, which only the engine knows.
        stored = stored with { Origin = "https://other.example.org" };
        var confirmed = session.Tracking.Current;
        await Fails("deliveryChanged", () => Send(session, confirmed));
        await session.Tracking.Reload();
        That(session.Tracking.Current == stored && await Send(session, stored) == Queued && engine.Count("queueSeparately") == 2,
            "Only a new confirmation of the current choices is sent");
    }

    private static async Task MissingReview()
    {
        var engine = new Recorder(new Script().On("tracking", _ => Choices).On("queueSeparately", r =>
            r.GetProperty("acknowledgeMissing").GetBoolean() ? Queued : throw new MailException("draftMissing")));
        await using var mail = new Mail(engine);
        var session = await Open(mail, Letter);
        That(await Send(session, Choices) == null && engine.Count("queueSeparately") == 1 && !session.Tracking.Locked, "Cancel keeps the draft");
        int asked = 0;
        var sent = await session.QueueWithMissingReview(Letter, Choices, false, _ => Task.FromResult(++asked == 1), undoSeconds: 20, separately: true);
        var last = engine.Calls.Last().Request;
        That(sent == Queued && asked == 1 && last.GetProperty("recipientCount").GetInt32() == 3 && last.GetProperty("undoSeconds").GetInt32() == 20 &&
            engine.Calls.All(c => c.Op is "tracking" or "queueSeparately"), "The reviewed attempt stays separate");
    }

    private static async Task LostAnswer()
    {
        foreach (var answer in new Func<object?>[] { () => throw new MailException("storage"), () => Queued with { SeparateCount = null },
            () => Queued with { SeparateCount = 2 }, () => Queued with { DraftId = "d2" } })
        {
            var engine = new Recorder(new Script().On("tracking", _ => Choices).On("queueSeparately", _ => answer())
                .On("openDraft", _ => throw new MailException("conflict")));
            await using var mail = new Mail(engine);
            var session = await Open(mail, Letter);
            await Fails("uncertain", () => Send(session, Choices));
            await Fails("changed", () => Send(session, Choices));
            That(session.SendUncertain && engine.Count("queueSeparately") == 1 && engine.Count("queue") == 0, "No retry and no other way to send");
        }
    }

    private static async Task Ticket()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter)
            .On("rescheduleSend", r => Queued with { Due = r.GetProperty("until").GetInt64(), Ticket = "group-2" }));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, Queued, Letter, () => Start);
        That(undo.ActionLabel == "Undo send" && undo.Notice(_ => "soon") ==
            "Queued as 3 separate messages. To kim@client.example +2 more · Quote · From sam@work.example", "Undo says what it takes back");
        That((await undo.Withdraw()).Matches(Letter) && engine.Calls.Single().Request.GetRawText() ==
            """{"op":"cancelSend","accountId":"work","draftId":"d1","ticket":"group-1"}""", "One request restores one draft and queues nothing");

        var moved = await mail.RescheduleSend(Queued, Start + 900);
        That(moved == Queued with { Due = Start + 900, Ticket = "group-2" } && !undo.Matches(moved), "A new time keeps them together under a new ticket");
        await using var partial = new Mail(new Recorder(new Script().On("rescheduleSend", r =>
            Queued with { Due = r.GetProperty("until").GetInt64(), Ticket = "group-2", SeparateCount = null })));
        await Fails("internal", () => partial.RescheduleSend(Queued, Start + 900));

        // The first copy has started, so the group no longer exists.
        var late = new Recorder(new Script().On("cancelSend", _ => throw new MailException("conflict")));
        await using var started = new Mail(late);
        undo = new SendUndo(started, Queued, Letter, () => Start);
        await Fails("conflict", undo.Withdraw);
        await Fails("changed", undo.Withdraw);
        That(undo.Late && !undo.CanRetry && late.Calls.Length == 1, "A refused Undo is final for the whole group");
    }

    private static async Task Display()
    {
        var read = Wire.Decode<Outgoing>("""{"ok":true,"data":{"accountId":"work","draftId":"d1","subject":"Quote","due":2000000010,"state":"queued","ticket":"t"}}""");
        That(read is { SeparateCount: null, IsSeparate: false, Messages: 1, SeparateNote: "" } &&
            read.QueuedNotice(false, false, _ => "soon") == "Queued.", "An ordinary message reads as before");
        That(Queued.RowDetail == "3 separate messages · To " + Letter.To + " · From " + Sender, "The row says so before the addresses");
        var held = Queued with { NeedsSignIn = true };
        That(Queued.MovedNotice(_ => "soon") == "Sends soon as 3 separate messages." &&
            held.QueuedNotice(false, false, _ => "soon") == "Queued as 3 separate messages. Sign in again to send." &&
            held.MovedNotice(_ => "soon") == "Queued for soon as 3 separate messages. Sign in again to send.", "Times and sign-in notes");

        var copies = new[] { "c1", "c2" }.Select(id => read with { DraftId = id, Ticket = id, Due = Start + 60 });
        await using var mail = new Mail(new Recorder(new Script().On("outbox", _ => new[] { Queued }.Concat(copies).ToArray())));
        int waiting = 0;
        That(await OutboxEdits.ConfirmExit(mail, (count, next) =>
        {
            waiting = count;
            return Task.FromResult(next == Queued.Due);
        }) && waiting == 5, "Closing counts every message that would wait");
    }
}
