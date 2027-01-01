using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class DraftSessionTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("undo during autosave and close", () => UndoDuringSave(discard: false)),
        ("discard waits for an earlier autosave", () => UndoDuringSave(discard: true)),
        ("retry after a lost draft save response", LostResponse),
        ("a lost recovery reply never forks later typing", RetryRecovery),
        ("a recovery changed before retry needs a decision", ChangedRecovery),
        ("another editor saved the same draft revision", DifferentVersion),
        ("another editor queued an unconfirmed save", QueuedElsewhere),
        ("discard after a lost first save response", DiscardAfterSave),
        ("discard refuses a queued or changed first save", ChangedFirstSave),
        ("discard undo follows the recovered reply's thread", UndoReply),
        ("discard undo retries only an unconfirmed copy", RetryUndo),
        ("discard undo keeps unrelated drafts after one refusal", MixedUndo),
        ("discard undo checks an unknown deletion before restoring", UnknownDeletion),
        ("discard of a stored draft can follow a refused edit", RefusedEdit),
        ("a lost suggestion answer adopts only the reviewed body", LostReview),
        ("a late suggestion answer needs a new send confirmation", LateReview),
        ("discard while reviewing a proposal", DiscardDuringReview),
        ("discard or send behind a committed suggestion", FinishDuringApply),
        ("discard never follows a recovery copy", DiscardDuringCopy),
        ("lost discard response cannot resurrect edits", LostDiscard),
        ("discard retry never adopts another revision", RetryDiscard),
        ("a refused discard verifies the saved indicator", VerifyAfterDiscard),
        ("only an unchanged, ordinary reply skips the send dialog", ReplyReview),
        ("Send & Done preserves the exact queue request and normal Undo", SendAndDoneRequest),
        ("Send & Done requires a bound reply", SendAndDoneEligibility),
        ("ordinary Send and scheduling keep the queue operation", OrdinarySendRequest),
        ("canceling or refusing Send & Done leaves no intent on ordinary Send", SendAndDoneCanceled),
        ("failed send releases pending edits", () => FailedSend(false)),
        ("failed Send & Done releases pending edits", () => FailedSend(true)),
        ("a missing draft needs fresh approval for the reviewed revision", MissingDraft),
        ("a stale report or subjectless send needs a separate missing draft decision", () => MissingReview(false)),
        ("Send & Done keeps its operation through missing draft review", () => MissingReview(true)),
        ("edits during refusal or review cancel the missing draft send", () => MissingReviewEdits(false)),
        ("edits during refusal or review cancel Send & Done", () => MissingReviewEdits(true)),
        ("missing draft approval stays with one account and tracking choice", () => MissingReviewScope(false)),
        ("Send & Done approval stays with one account and tracking choice", () => MissingReviewScope(true)),
        ("lost send response prevents a second send", () => LostSend(false)),
        ("lost Send & Done response prevents a second send", () => LostSend(true)),
        ("closing a reply names what happens to the draft", CloseAction),
        ("an empty reply is told from a written one", EmptyReply),
        ("a refused empty reply stays editable", RefusedEmptyReply),
        ("discarded draft stays closed", Closed),
        ("a draft waits for the files being added", AttachingHoldsDraft),
        ("files chosen during the closing save keep the draft open", AttachingDuringClose),
        ("canceled files never arrive late", CanceledFiles),
        ("late cleanup and cancel actions leave the next file batch alone", ChooseAgain),
        ("a failed file keeps the others and the text", FailedFile),
        ("the size limit counts what was read", FileLimit)
    ];

    private const string Sender = "sam@work.example";
    private static readonly Draft Letter = new("d1", "work", null, "kim@client.example", "", "", "Quote", "First\nline",
        [], null, null, 3);
    private static Draft Sent(JsonElement request) => Wire.Read<Draft>(request.GetProperty("draft"));
    private static long Expected(JsonElement request) => request.GetProperty("expectedRevision").GetInt64();

    // Pause only the one engine call under test. The dispatcher can start a competing command.
    private sealed class Pause : IDisposable
    {
        private readonly TaskCompletionSource entered = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly ManualResetEventSlim release = new();
        public Task Entered => entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
        public void Hold()
        {
            entered.TrySetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Released the engine call");
        }
        public void Release() => release.Set();
        public void Dispose() => release.Dispose();
    }

    private static async Task UndoDuringSave(bool discard)
    {
        using var release = new ManualResetEventSlim();
        var engine = new Recorder(new Script().On("save", r =>
        {
            That(release.Wait(TimeSpan.FromSeconds(10)), "Released the save");
            return Sent(r);
        }).On("discard", _ => null));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        string body = "";
        session.Bind(() => body, text => body = text, d => d.Body, (d, text) => d with { Body = text }, lines: true);
        Task autosave = Task.CompletedTask;
        session.Changed += () => autosave = session.Flush();
        session.Edit(d => d with { Body = "Replacement" });
        var first = autosave;
        // Undo updated the control but its TextChanged has not run. Discard
        // captures it when pressed. A normal flush also catches later edits.
        if (discard) body = "First\rline";
        var close = discard ? session.Discard() : session.Flush();
        body = discard ? "Stale event after Discard" : "First\rline";
        release.Set();
        await close;
        await first;
        That(session.Current.Body == Letter.Body && session.Saved == 5 && !session.Dirty, "Undo survives leaving the editor");
        session.Capture();
        await autosave;
        await session.Flush();
        if (discard)
            That(engine.Calls.Last().Op == "discard" && Expected(engine.Calls.Last().Request) == 5,
                "Discard names the last captured edit and no save follows it");
        var saves = engine.Calls.Where(c => c.Op == "save").Select(c => c.Request).ToArray();
        That(saves.Length == 2 && Expected(saves[0]) == 3 && Sent(saves[0]).Body == "Replacement" &&
            Expected(saves[1]) == 4 && Sent(saves[1]).Matches(Letter with { Revision = 5 }), "Each version saved once");
    }

    private static async Task LostResponse()
    {
        foreach (bool undo in new[] { false, true })
        {
            Draft? stored = null;
            var engine = new Recorder(new Script().On("openDraft", _ => stored).On("save", r =>
            {
                if (stored == null)
                {
                    stored = Sent(r);
                    throw new MailException("storage");
                }
                if (Expected(r) != stored.Revision) throw new MailException("conflict");
                return stored = Sent(r);
            }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            session.Edit(d => d with { Body = "Replacement" });
            await Fails("storage", session.Flush);
            That(session.Dirty && session.Saved == 3, "No acknowledgement yet");
            if (undo) session.Edit(d => d with { Body = Letter.Body });
            await session.Flush();
            That(!session.Dirty && stored != null && stored.Matches(session.Current) && session.Saved == (undo ? 5 : 4) &&
                engine.Count("save") == (undo ? 2 : 1) && engine.Count("recoverDraft") == 0, "Retry keeps one draft");
        }
    }

    private static async Task RetryRecovery()
    {
        foreach (var action in new[] { "save", "discard", "send" })
        {
            string? key = null;
            var engine = new Recorder(new Script().On("save", r =>
            {
                if (Sent(r).Id == Letter.Id) throw new MailException("conflict");
                That(Expected(r) == 1 && Sent(r) is { Id: "copy", Body: "Later", Revision: 2 }, "Follow the confirmed copy only");
                return Sent(r);
            }).On("recoverDraft", r =>
            {
                var id = r.GetProperty("recoveryId").GetString();
                That(!r.TryGetProperty("undoDiscard", out _) && !r.TryGetProperty("restoreDelivery", out _),
                    "A conflict copy omits discard Undo options");
                That(Guid.TryParseExact(id, "N", out var parsed) && parsed.ToString("N") == id &&
                    Sent(r).Matches(Letter with { Body = "Mine", Revision = 4 }), "Retry the original payload and a valid ID");
                if (key == null)
                {
                    key = id;
                    throw new MailException("storage");
                }
                That(key == id, "Recovery ID is stable through later edits");
                return Sent(r) with { Id = "copy", Revision = 1 };
            }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            session.Edit(d => d with { Body = "Mine" });
            await Fails("storage", session.Flush);
            session.Edit(d => d with { Body = "Later" });
            if (action == "save") await session.Flush();
            if (action == "discard")
            {
                await Fails("changed", session.Discard);
                var old = session.Current;
                session.Edit(d => d with { Body = "Most recent" });
                await Fails("changed", () => session.DropLocalEdits(old));
                await session.DropLocalEdits(session.Current);
                await session.Flush();
                That(engine.Calls.Select(c => c.Op).SequenceEqual(["save", "recoverDraft"]),
                    "Dropping local edits never writes to the original or a possible copy");
                continue;
            }
            if (action == "send") await Fails("changed", () => session.Queue(session.Current));
            That(session.Current is { Id: "copy", Body: "Later", Revision: 2 } && !session.Dirty &&
                engine.Calls.Select(c => c.Op).SequenceEqual(["save", "recoverDraft", "recoverDraft", "save"]),
                "One copy survives and commands for the old draft stop at recovery");
        }
    }

    private static async Task ChangedRecovery()
    {
        int attempts = 0;
        var engine = new Recorder(new Script().On("save", _ => throw new MailException("conflict"))
            .On("recoverDraft", r => ++attempts switch
            {
                1 => throw new MailException("storage"),
                2 => throw new MailException("conflict"),
                _ => Sent(r) with { Id = "separate", Revision = 1 }
            }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Mine" });
        await Fails("storage", session.Flush);
        await Fails("conflict", session.Flush);
        session.Edit(d => d with { Body = "Newer" });
        await Fails("conflict", session.Flush);
        await Fails("conflict", session.Discard);
        await Fails("conflict", () => session.Queue(session.Current));
        That(session.RecoveryChanged && session.Dirty && attempts == 2, "No timer, send or discard forks a second copy");
        await session.SaveSeparateCopy();
        var keys = engine.Calls.Where(c => c.Op == "recoverDraft").Select(c => c.Request.GetProperty("recoveryId").GetString()).ToArray();
        That(keys.Length == 3 && keys[0] == keys[1] && keys[1] != keys[2] && !session.RecoveryChanged &&
            !session.Dirty && session.Current is { Id: "separate", Body: "Newer" }, "An explicit copy gets its own ID and the latest edits");
    }

    private static async Task DifferentVersion()
    {
        var other = Letter with { Body = "Replacement", Revision = 4, Attachments = [new("file.txt", "text/plain", "YQ==")] };
        int attempts = 0;
        var engine = new Recorder(new Script().On("save", r =>
        {
            That(Expected(r) == 3, "Never adopt an unseen attachment");
            throw new MailException(++attempts == 1 ? "storage" : "conflict");
        }).On("openDraft", _ => other).On("recoverDraft", r => Sent(r) with { Id = "copy", Revision = 1 }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Replacement" });
        await Fails("storage", session.Flush);
        session.Edit(d => d with { Body = "Later" });
        await session.Flush();
        That(session.Current is { Id: "copy", Body: "Later", Attachments.Length: 0 } && !session.Dirty &&
            engine.Count("recoverDraft") == 1, "Only local edits go into the copy");
    }

    private static async Task QueuedElsewhere()
    {
        int saves = 0;
        var engine = new Recorder(new Script().On("save", r =>
        {
            That(Expected(r) == Letter.Revision, "A queued draft proves no new revision");
            throw new MailException(++saves == 1 ? "storage" : "conflict");
        }).On("openDraft", _ => throw new MailException("conflict"))
          .On("recoverDraft", r => Sent(r) with { Id = "copy", Revision = 1 }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Earlier" });
        await Fails("storage", session.Flush);
        session.Edit(d => d with { Body = "Later" });
        await session.Flush();
        That(session.Current is { Id: "copy", Body: "Later" } && !session.Dirty &&
            engine.Calls.Select(c => c.Op).SequenceEqual(["save", "openDraft", "save", "recoverDraft"]),
            "Only a guarded save conflict forks the later edits");
    }

    private static async Task DiscardAfterSave()
    {
        var original = Letter with { Revision = 0 };
        var engine = new Recorder(new Script().On("save", _ => throw new MailException("storage"))
            .On("openDraft", _ => original with { Revision = 1 }).On("discard", _ => null));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, original, Sender);
        await Fails("storage", session.Save);
        await session.Discard();
        That(Expected(engine.Calls.Single(c => c.Op == "discard").Request) == 1, "Discard names the actual first save");
    }

    private static async Task ChangedFirstSave()
    {
        foreach (var issue in new[] { "queued", "changed", "account" })
        {
            var engine = new Recorder(new Script().On("save", _ => throw new MailException("storage"))
                .On("openDraft", _ => issue switch
                {
                    "queued" => throw new MailException("conflict"),
                    "changed" => Letter with { Body = "New", Revision = 1 },
                    _ => Letter with { AccountId = "home", Revision = 1 }
                }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter with { Revision = 0 }, Sender);
            await Fails("storage", session.Save);
            for (int i = 0; i < 2; ++i)
                await Fails(issue == "account" ? "wrongAccount" : "conflict", session.Discard);
            That(!session.Stored && session.Dirty && engine.Count("discard") == 0 &&
                engine.Count("openDraft") == 2, "An unknown first save cannot be silently abandoned");
        }
    }

    private static async Task UndoReply()
    {
        var reply = Letter with { ThreadId = "original", SendAt = 123, RemindAt = 456 };
        foreach (bool detached in new[] { false, true })
        {
            var expected = reply with { Id = "copy", ThreadId = detached ? null : reply.ThreadId,
                Revision = 1, SendAt = null, RemindAt = null };
            var engine = new Recorder(new Script().On("recoverDraft", _ => expected));
            await using var mail = new Mail(engine);
            var undo = new DiscardUndo(mail);
            undo.Remember(reply, Sender, null);
            var copy = await undo.Restore();
            That(copy != null && copy.Matches(expected) && undo.Detached == detached && undo.HadTimes,
                "Undo reports whether the engine kept the reply attached and clears both times");
            var call = engine.Calls.Single();
            That(call.Op == "recoverDraft" && call.Request.GetProperty("undoDiscard").GetBoolean() &&
                Guid.TryParseExact(call.Request.GetProperty("recoveryId").GetString(), "N", out _) &&
                !call.Request.TryGetProperty("restoreDelivery", out _) &&
                call.Request.GetProperty("sender").GetString() == Sender && Sent(call.Request).Matches(reply),
                "Undo without delivery choices recovers the original reply once without queuing it");
        }
    }

    private static async Task RetryUndo()
    {
        var first = Letter with { ThreadId = "original", RemindAt = 123 };
        var second = Letter with { Id = "d2", Body = "Second" };
        int count = 0;
        var engine = new Recorder(new Script().On("recoverDraft", r =>
        {
            if (++count == 2) throw new MailException("storage");
            return Sent(r) with { Id = "copy-" + Sent(r).Id, Revision = 1, RemindAt = null, ThreadId = null };
        }));
        await using var mail = new Mail(engine);
        var lost = new DiscardUndo(mail);
        lost.Remember(first, Sender, null);
        lost.Remember(second, Sender, null);
        await Fails("storage", () => lost.Restore());
        That(lost.CanRetry && lost.Detached && lost.HadTimes, "Keep the first result and the unfinished work");
        var copy = await lost.Restore();
        That(copy?.Id == "copy-d2" && !lost.CanRetry && !lost.KeptTracking && lost.Count == 2, "Only the second item remained");
        await Fails("changed", () => lost.Restore());
        var calls = engine.Calls.Where(c => c.Op == "recoverDraft").Select(c => c.Request).ToArray();
        That(calls.Length == 3 && calls.All(r => !r.TryGetProperty("restoreDelivery", out _)) &&
            Sent(calls[0]).Matches(first) && Sent(calls[1]).Matches(second) &&
            calls[0].GetProperty("recoveryId").GetString() != calls[1].GetProperty("recoveryId").GetString() &&
            calls[1].GetRawText() == calls[2].GetRawText(), "Restore each item once, retry exactly the unconfirmed request");
    }

    private static async Task MixedUndo()
    {
        int calls = 0;
        var engine = new Recorder(new Script().On("recoverDraft", r =>
        {
            if (++calls == 1) throw new MailException("storage");
            if (calls == 2) throw new MailException("conflict");
            if (calls == 3) throw new MailException("senderUnavailable");
            return Sent(r) with { Id = "back", Revision = 1 };
        }));
        await using var mail = new Mail(engine);
        var lost = new DiscardUndo(mail);
        foreach (var id in new[] { "earlier", "refused", "later" })
            lost.Remember(Letter with { Id = id, Body = id }, Sender, null);
        await Fails("storage", () => lost.Restore());
        That(lost.CanRetry && lost.Restored == 0, "Do not skip an unresolved write");
        var last = await lost.Restore();
        That(last is { Id: "back", Body: "later" } && !lost.CanRetry && lost.Refused == 2 && lost.Restored == 1 &&
            calls == 4, "A changed recovery or disabled sender doesn't prevent restoring the rest");
    }

    private static async Task UnknownDeletion()
    {
        foreach (bool stillThere in new[] { false, true })
        {
            int reads = 0;
            var engine = new Recorder(new Script().On("openDraft", _ =>
            {
                if (++reads == 1) throw new MailException("storage");
                if (!stillThere) throw new MailException("unavailable");
                return Letter with { Revision = 4, Body = "Newer" };
            }).On("recoverDraft", r => Sent(r) with { Id = "back", Revision = 1 }));
            await using var mail = new Mail(engine);
            var lost = new DiscardUndo(mail);
            lost.Remember(Letter, Sender, null, unconfirmed: true);
            await Fails("storage", () => lost.Restore());
            That(lost.CanRetry && engine.Count("recoverDraft") == 0, "A failed read is not proof of deletion");
            var restored = await lost.Restore();
            That((stillThere ? lost.Unchanged == 1 && restored == null : restored?.Id == "back" && lost.Restored == 1) &&
                engine.Count("discard") == 0 && engine.Count("recoverDraft") == (stillThere ? 0 : 1),
                "Undo never repeats a delete and never forks a surviving draft");
        }
    }

    private static async Task RefusedEdit()
    {
        var engine = new Recorder(new Script().On("save", _ => throw new MailException("tooLarge"))
            .On("openDraft", _ => Letter).On("discard", _ => null));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Unstored text" });
        await Fails("tooLarge", session.Flush);
        await session.Discard();
        That(Expected(engine.Calls.Single(c => c.Op == "discard").Request) == Letter.Revision,
            "A refused edit doesn't block discard of the acknowledged revision");
    }

    private static Proposal Reviewed => new(Letter, new("Reviewed\n— Sam", [], Letter.Revision, "p", Message: "Reviewed"), []);

    private static async Task LostReview()
    {
        foreach (var result in new[] { "same", "edited", "typing", "changed" })
        {
            var expected = Letter with { Body = (result == "edited" ? "Amended" : "Reviewed") + "\n— Sam", Revision = 4 };
            int reads = 0;
            var engine = new Recorder(new Script().On("applySuggestion", _ => throw new MailException("storage"))
                .On("openDraft", _ =>
                {
                    if (result == "typing" && ++reads == 1) throw new MailException("storage");
                    return result == "changed" ? expected with { To = "someone@else.example" } : expected;
                }).On("save", r =>
                {
                    That(Expected(r) == 4 && Sent(r) is { Revision: 5, Body: "Next edit" }, "Typing follows the exact committed edit");
                    return Sent(r);
                }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            Task<bool> Apply() => session.Apply(Reviewed, result == "edited" ? "Amended" : null, default);
            if (result is "same" or "edited")
            {
                That(await Apply() && session.Current.Matches(expected) && !session.Dirty, "Adopt the exact reviewed edit with its signature");
            }
            else
            {
                await Fails("storage", () => Apply());
                That(session.Current == Letter && session.Saved == 3, "No unseen change is adopted");
                if (result == "typing")
                {
                    That(session.Dirty, "An unresolved edit must be checked again");
                    session.Edit(d => d with { Body = "Next edit" });
                    await session.Flush();
                    That(session.Current is { Body: "Next edit", Revision: 5 } && !session.Dirty, "Keep later typing");
                }
            }
            That(engine.Count("applySuggestion") == 1 && engine.Count("recoverDraft") == 0, "Never resubmit the review or fork a draft");
        }
    }

    private static async Task LateReview()
    {
        int reads = 0;
        var expected = Letter with { Body = Reviewed.Result.Text, Revision = 4 };
        var engine = new Recorder(new Script().On("applySuggestion", _ => throw new MailException("storage"))
            .On("openDraft", _ => ++reads == 1 ? throw new MailException("storage") : expected));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        await Fails("storage", () => session.Apply(Reviewed, null, default));
        await Fails("changed", () => session.Queue(Letter));
        That(session.Current.Matches(expected) && !session.Dirty && engine.Count("queue") == 0 &&
            engine.Count("save") == 0, "Reconciled body must be shown before it can be sent");
    }

    private static async Task DiscardDuringReview()
    {
        foreach (string stage in new[] { "save", "thread", "deviceModel" })
        {
            using var pause = new Pause();
            var letter = Letter with { ThreadId = "t" };
            Message[] thread = [new("work", "m", "t", "", "", [], Sender, "", [], [], "", "Quote", "Hi",
                1, false, false, "inbox", [], [], "r")];
            var engine = new Recorder(new Script().On("save", r => Sent(r)).On("thread", _ => thread)
                .On("deviceModel", _ =>
                {
                    pause.Hold();
                    return letter with { Body = "Reviewed", Revision = 4 };
                }).On("discard", _ => null));
            // Model calls use the private byte path and skip the recorder.
            engine.Before = op => { if (op == stage) pause.Hold(); };
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, letter, Sender);
            if (stage == "save") session.Edit(d => d with { Body = "Mine" });
            var original = session.Current;
            var proposal = new Proposal(original, new("Reviewed", [], original.Revision, "p"), thread);
            var model = new DeviceModelProposal("p", "Reviewed", "Reviewed", [], original.Revision, long.MaxValue, [])
                { AccountId = original.AccountId, DraftId = original.Id, ThreadId = original.ThreadId };
            var applying = stage == "deviceModel"
                ? session.ApplyDeviceModel(mail.DeviceModel(original.AccountId), original, model, null, default)
                : session.Apply(proposal, null, default);
            await pause.Entered;
            var discard = session.Discard();
            pause.Release();
            That(!await applying, "Discard stops the review during " + stage);
            await discard;
            That(session.Current == original && engine.Count("applySuggestion") == 0 &&
                engine.Count("thread") == (stage == "thread" ? 1 : 0) &&
                Expected(engine.Calls.Single(c => c.Op == "discard").Request) == original.Revision,
                "No new review step or replacement after Discard during " + stage);
        }
    }

    private static async Task FinishDuringApply()
    {
        foreach (bool discard in new[] { false, true })
        {
            using var pause = new Pause();
            var applied = Letter with { Body = "Reviewed", Revision = 4 };
            var engine = new Recorder(new Script().On("applySuggestion", _ =>
            {
                pause.Hold();
                return applied;
            }).On("discard", _ => null));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            var proposal = new Proposal(Letter, new("Reviewed", [], Letter.Revision, "p", Message: "Reviewed"), []);
            var applying = session.Apply(proposal, null, default);
            await pause.Entered;
            Task finish = discard ? session.Discard() : session.Queue(Letter);
            pause.Release();
            That(!await applying && session.Current.Matches(applied) && !session.Dirty,
                "Keep the committed edit for undo or a new confirmation");
            if (discard)
            {
                await finish;
                That(Expected(engine.Calls.Single(c => c.Op == "discard").Request) == applied.Revision,
                    "Discard names our committed revision");
            }
            else
            {
                await Fails("changed", () => finish);
                session.Edit(d => d with { Body = "Changed" });
                That(session.Dirty, "A refused send leaves editing available");
            }
            That(engine.Count("queue") == 0 && engine.Count("save") == 0, "No stale send or extra save");
        }
    }

    private static async Task DiscardDuringCopy()
    {
        using var pause = new Pause();
        var engine = new Recorder(new Script().On("save", _ => throw new MailException("conflict"))
            .On("recoverDraft", r =>
            {
                pause.Hold();
                return Sent(r) with { Id = "copy", Revision = 1 };
            }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Mine" });
        var saving = session.Flush();
        await pause.Entered;
        var discard = session.Discard();
        pause.Release();
        await saving;
        await Fails("changed", () => discard);
        That(session.Current.Id == "copy" && engine.Count("discard") == 0, "A separate draft needs its own confirmation");
    }

    private static async Task LostDiscard()
    {
        foreach (bool retry in new[] { false, true })
        {
            using var pause = new Pause();
            int reads = 0;
            var engine = new Recorder(new Script().On("discard", r =>
            {
                That(Expected(r) == Letter.Revision, "Discard keeps the stored revision on retry");
                pause.Hold();
                throw new MailException("storage");
            }).On("openDraft", _ => throw new MailException(retry && ++reads == 1 ? "storage" : "unavailable")));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            session.Edit(d => d with { Body = "Unsaved" });
            var original = session.Current;
            var discard = session.Discard();
            await pause.Entered;
            var late = session.Flush();
            pause.Release();
            if (retry)
            {
                await Fails("storage", () => discard);
                await Fails("storage", () => late);
                That(session.DiscardPending && session.Tracking.Locked, "Unconfirmed deletion blocks edits");
                session.Edit(d => d with { Body = "Late" });
                await Fails("storage", session.Save);
                await Fails("changed", () => session.Queue(original));
                await session.Discard();
            }
            else await Task.WhenAll(discard, late);
            await session.Flush();
            That(!session.DiscardPending && session.Current == original && engine.Count("discard") == (retry ? 2 : 1) &&
                engine.Count("save") == 0 && engine.Count("recoverDraft") == 0 && engine.Count("queue") == 0,
                "A missing draft stays gone and its unsaved text is available for undo");
        }
    }

    private static async Task RetryDiscard()
    {
        int attempts = 0;
        var engine = new Recorder(new Script().On("discard", r =>
        {
            That(Expected(r) == Letter.Revision, "Never discard another editor's revision");
            throw new MailException(++attempts == 1 ? "storage" : "conflict");
        }).On("openDraft", _ => attempts == 1 ? throw new MailException("storage") :
            Letter with { Body = "Theirs", Revision = 4 }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Mine" });
        await Fails("storage", session.Discard);
        await Fails("conflict", session.Discard);
        That(!session.DiscardPending && session.Dirty && session.Current.Body == "Mine", "Autosave can resume without another keystroke");
        session.Edit(d => d with { Body = "Still mine" });
        That(!session.DiscardPending && session.Current.Body == "Still mine" && session.Saved == Letter.Revision,
            "A confirmed conflict restores editing without adopting the unseen draft");
    }

    private static async Task VerifyAfterDiscard()
    {
        foreach (var found in new[] { Letter, Letter with { Body = "Changed" }, Letter with { Revision = 4 } })
        {
            var engine = new Recorder(new Script()
                .On("discard", _ => throw new MailException("conflict"))
                .On("openDraft", _ => found)
                .On("save", r => Sent(r)));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, Letter, Sender);
            That(session.SavedInStore, "An opened draft starts saved");
            await Fails("conflict", session.Discard);
            That(session.SavedInStore == found.Matches(Letter) && !session.Dirty && session.Current == Letter,
                "Only an identical readback confirms the saved indicator");
            await session.Flush();
            That(session.SavedInStore == found.Matches(Letter) && engine.Count("save") == 0,
                "An idle autosave cannot clear a conflict");
            session.Edit(d => d with { Body = "Updated" });
            That(!session.SavedInStore, "Typing hides the saved indicator");
            await session.Flush();
            That(session.SavedInStore && engine.Count("save") == 1, "An acknowledged save restores the indicator");
        }
    }

    private static async Task ReplyReview()
    {
        var draft = Letter with { ThreadId = "quote" };
        var settings = new TrackingSettings("work", false, null, false, false);
        var clear = new DeliveryIssues([], [], []);
        var engine = new Recorder(new Script().On("save", _ => throw new MailException("conflict"))
            .On("recoverDraft", r => Sent(r) with { Id = "other", Revision = 1 }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, draft, Sender);
        That(session.SendLabel() == "Send" && session.SendLabel(true) == "Send & Done"
            && session.CanSendReplyDirectly(draft, settings, clear), "Ordinary replies go to the undo queue");
        That(!session.CanSendReplyDirectly(draft, null, clear)
            && !session.CanSendReplyDirectly(draft, settings with { Pixel = true }, clear)
            && !session.CanSendReplyDirectly(draft, settings with { Receipt = true }, clear)
            && !session.CanSendReplyDirectly(draft, settings with { AccountId = "home" }, clear),
            "Review tracking or an unverified mailbox");
        That(session.CanSendReplyDirectly(draft, settings with { SpokeFooter = false }, clear), "The footer alone needs no review either way");
        That(!session.CanSendReplyDirectly(draft, settings, clear with { Drafts = [new(draft.Id, "missing")] })
            && !session.CanSendReplyDirectly(draft, settings, clear with { Uncertain = [new(draft.Id, "test-id")] })
            && !session.CanSendReplyDirectly(draft, settings, clear with { Earlier = [new(draft.Id)] })
            && session.CanSendReplyDirectly(draft, settings, clear with { Earlier = [new("unrelated")] }),
            "Only this draft's delivery problems require review");
        foreach (var item in new[] { Letter, draft with { SendAt = 2_000_000_000 }, draft with { To = " " },
            draft with { Bcc = "copy@example.test" }, draft with { Subject = "" } })
        {
            var other = new DraftSession(mail, item, Sender);
            That(!other.CanSendReplyDirectly(item, settings, clear), "Review messages with extra delivery choices");
            if (item.SendAt != null)
                That(other.SendLabel() == "Schedule" && other.SendLabel(true) == "Schedule & Done",
                    "Show the deferred action before confirmation");
        }
        var replyAll = new DraftSession(mail, draft with { Cc = "other@example.test" }, Sender);
        That(replyAll.CanSendReplyDirectly(replyAll.Current, settings, clear), "Reply all keeps the original audience");
        replyAll.Edit(d => d with { Cc = "new@example.test" });
        That(!replyAll.CanSendReplyDirectly(replyAll.Current, settings, clear), "Review a changed copy list before sending");
        replyAll.Edit(d => d with { Cc = "other@example.test", To = "added@example.test" });
        That(!replyAll.CanSendReplyDirectly(replyAll.Current, settings, clear), "Review a changed reply address before sending");
        replyAll.Edit(d => d with { To = draft.To });
        That(replyAll.CanSendReplyDirectly(replyAll.Current, settings, clear), "Restoring the original audience clears the warning");
        session.Edit(d => d with { Body = "Later edit" });
        That(session.CanSendReplyDirectly(session.Current, settings, clear), "Editing just the body does not require review");
        That(!session.CanSendReplyDirectly(draft, settings, clear), "Edits during the checks need review");
        await session.Flush();
        That(session.Current.Id == "other" && !session.CanSendReplyDirectly(session.Current, settings, clear),
            "A recovered copy still needs review with a clean delivery history");
    }

    private static async Task SendAndDoneRequest()
    {
        var draft = Letter with { ThreadId = "thread", SendAt = 2_000_000_000 };
        var settings = new TrackingSettings("work", false, null, false, true);
        var outgoing = new Outgoing(draft.AccountId, draft.Id, draft.Subject, draft.SendAt.Value, "queued", "ticket");
        var engine = new Recorder(new Script().On("identity", _ => Sender).On("tracking", _ => settings)
            .On("queueAndDone", _ => outgoing).On("cancelSend", _ => draft));
        await using var mail = new Mail(engine);
        var session = await DraftSession.Open(mail, draft, stored: true, chosen: Sender);
        await session.Tracking.Load();
        var queued = await session.QueueAndDone(draft, settings);
        That(queued == outgoing && engine.Calls.Select(c => c.Op).SequenceEqual(["identity", "tracking", "queueAndDone"]) &&
            engine.Calls.Last().Request.GetRawText() == Wire.Encode(new
            {
                op = "queueAndDone", draft, sender = Sender, expectedRevision = draft.Revision, acknowledgeMissing = false
            }), "The explicit action preserves the sender, revision, timing and exact queue payload");
        await Fails("changed", () => session.QueueAndDone(draft, settings));
        await Fails("changed", () => session.Queue(draft, settings));
        That((await mail.CancelSend(queued)).Matches(draft) && engine.Calls.Last().Request.GetRawText() ==
            """{"op":"cancelSend","accountId":"work","draftId":"d1","ticket":"ticket"}""" &&
            engine.Count("queueAndDone") == 1, "Normal Undo cancels the same ticket without a local archive operation");
    }

    private static async Task SendAndDoneEligibility()
    {
        var engine = new Recorder(new Script());
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        int reviews = 0;
        That(!session.CanSendAndDone, "New messages and forwards have no bound reply thread");
        await Fails("invalid", () => session.QueueAndDone(Letter));
        await Fails("invalid", () => session.QueueWithMissingReview(Letter, null, true, _ =>
        {
            reviews++;
            return Task.FromResult(true);
        }, sendAndDone: true));
        That(reviews == 0 && engine.Calls.Length == 0 && !session.Tracking.Locked && !session.SendUncertain,
            "An ineligible action neither prompts nor reaches the engine nor freezes the draft");
    }

    private static async Task OrdinarySendRequest()
    {
        foreach (var scheduled in new[] { false, true })
        {
            var draft = Letter with { ThreadId = "thread", SendAt = scheduled ? 2_000_000_000 : null };
            var engine = new Recorder(new Script().On("queue", _ => new Outgoing("work", "d1", "Quote", 2_000_000_000, "queued")));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, draft, Sender);
            await session.Queue(draft);
            That(engine.Calls.Single().Request.GetRawText() == Wire.Encode(new
            {
                op = "queue", draft, sender = Sender, expectedRevision = draft.Revision, acknowledgeMissing = false
            }), "Ordinary Send retains its exact request with or without a scheduled time");
        }
    }

    private static async Task SendAndDoneCanceled()
    {
        foreach (var refused in new[] { false, true })
        {
            var draft = Letter with { ThreadId = "thread" };
            var engine = new Recorder(new Script().On("queueAndDone", _ => throw new MailException("senderUnavailable"))
                .On("queue", _ => new Outgoing("work", "d1", "Quote", 2_000_000_000, "queued")));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, draft, Sender);
            if (refused) await Fails("senderUnavailable", () => session.QueueAndDone(draft));
            else That(await session.QueueWithMissingReview(draft, null, true, _ => Task.FromResult(false), sendAndDone: true) == null,
                "Cancel leaves the reviewed reply open");
            await session.Queue(draft);
            That(engine.Calls.Last().Op == "queue" && engine.Count("queueAndDone") == (refused ? 1 : 0) &&
                !engine.Calls.Last().Request.GetProperty("acknowledgeMissing").GetBoolean(),
                "A later ordinary Send inherits neither Done nor missing-draft approval");
        }
    }

    private static async Task FailedSend(bool sendAndDone)
    {
        var draft = Letter with { ThreadId = sendAndDone ? "thread" : null };
        var op = sendAndDone ? "queueAndDone" : "queue";
        using var release = new ManualResetEventSlim();
        var engine = new Recorder(new Script().On(op, _ =>
        {
            That(release.Wait(TimeSpan.FromSeconds(10)), "Released the send");
            throw new MailException("storage");
        }).On("openDraft", _ => draft).On("save", r => Sent(r)));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, draft, Sender);
        string subject = "";
        session.Bind(() => subject, text => subject = text, d => d.Subject, (d, text) => d with { Subject = text });
        var sending = sendAndDone ? session.QueueAndDone(session.Current) : session.Queue(session.Current);
        subject = "Updated";
        session.Capture();
        var close = session.Flush();
        release.Set();
        await Fails("storage", () => sending);
        await close;
        That(Sent(engine.Calls.Single(c => c.Op == "save").Request).Subject == subject && !session.Dirty,
            "A failed send leaves later edits available to close");
    }

    private static async Task MissingDraft()
    {
        bool senderGone = true;
        var engine = new Recorder(new Script().On("save", r => Sent(r)).On("queue", r =>
        {
            if (!r.GetProperty("acknowledgeMissing").GetBoolean()) throw new MailException("draftMissing");
            if (senderGone) throw new MailException("senderUnavailable");
            return new Outgoing("work", "d1", "Quote", 2_000_000_000, "queued");
        }));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        await Fails("draftMissing", () => session.Queue(Letter));
        That(!session.SendUncertain && !session.Tracking.Locked && engine.Count("openDraft") == 0,
            "A missing synced copy is a definite refusal and leaves the editor open");
        session.Edit(d => d with { Body = "Updated" });
        await Fails("changed", () => session.Queue(Letter, acknowledgeMissing: true));
        That(engine.Count("queue") == 1, "The old approval never reaches the engine");
        var current = session.Current;
        await Fails("senderUnavailable", () => session.Queue(current, acknowledgeMissing: true));
        senderGone = false;
        await Fails("draftMissing", () => session.Queue(current));
        await session.Queue(current, acknowledgeMissing: true);
        var request = engine.Calls.Last().Request;
        That(Sent(request).Matches(current) && Expected(request) == current.Revision && request.GetProperty("sender").GetString() == Sender,
            "Only the newly confirmed message goes out with its sender and revision");
    }

    private static async Task MissingReview(bool sendAndDone)
    {
        var op = sendAndDone ? "queueAndDone" : "queue";
        foreach (var known in new[] { false, true })
        {
            var draft = Letter with { ThreadId = sendAndDone ? "thread" : null, Subject = "", Revision = known ? 3 : 0 };
            var engine = new Recorder(new Script().On("save", Sent).On(op, r =>
            {
                if (!r.GetProperty("acknowledgeMissing").GetBoolean()) throw new MailException("draftMissing");
                return new Outgoing("work", "d1", "", 2_000_000_000, "queued");
            }));
            await using var mail = new Mail(engine);
            var session = new DraftSession(mail, draft, Sender);
            int reviews = 0;
            Task<bool> Decide(Draft refused)
            {
                That(refused == session.Current && refused == (draft with { Revision = known ? 3 : 1 }),
                    "The dialog names the exact stored revision, including a first save");
                That(engine.Count(op) == (known ? 0 : reviews + 1) &&
                    engine.Calls.Where(c => c.Op == op).All(c => !c.Request.GetProperty("acknowledgeMissing").GetBoolean()),
                    "An ordinary confirmation cannot acknowledge a missing copy");
                return Task.FromResult(++reviews == 2);
            }
            var canceled = await session.QueueWithMissingReview(draft, null, known, Decide, sendAndDone);
            That(canceled == null && reviews == 1 && !session.Tracking.Locked && !session.SendUncertain &&
                engine.Count(op) == (known ? 0 : 1), "Cancel or Check Sent leaves the saved draft editable");
            var sent = await session.QueueWithMissingReview(session.Current, null, known, Decide, sendAndDone);
            var request = engine.Calls.Last().Request;
            That(reviews == 2 && sent?.DraftId == draft.Id && engine.Count(op) == (known ? 1 : 3) &&
                request.GetProperty("acknowledgeMissing").GetBoolean() && Sent(request).Matches(session.Current) &&
                Expected(request) == session.Current.Revision, "Only an explicit second decision queues the reviewed draft");
        }
    }

    private static async Task MissingReviewEdits(bool sendAndDone)
    {
        var op = sendAndDone ? "queueAndDone" : "queue";
        foreach (var duringReview in new[] { false, true })
        {
            using var pause = new Pause();
            var engine = new Recorder(new Script().On(op, _ =>
            {
                pause.Hold();
                throw new MailException("draftMissing");
            }).On("save", Sent));
            await using var mail = new Mail(engine);
            var draft = Letter with { ThreadId = "thread" };
            var session = new DraftSession(mail, draft, Sender);
            string body = "";
            session.Bind(() => body, value => body = value, d => d.Body, (d, value) => d with { Body = value }, lines: true);
            int reviews = 0;
            var send = session.QueueWithMissingReview(draft, null, false, _ =>
            {
                reviews++;
                body = "Typed during review";
                return Task.FromResult(true);
            }, sendAndDone);
            await pause.Entered;
            if (!duringReview) body = "Typed during refusal";
            pause.Release();
            await Fails("changed", () => send);
            That(reviews == (duringReview ? 1 : 0) && engine.Count(op) == 1 && session.Dirty &&
                session.Current.Body == body, "Pending text prevents a stale review or approval");
            await session.Flush();
            That(Sent(engine.Calls.Last().Request).Body == body, "The editor can still save the new text");
        }
    }

    private static async Task MissingReviewScope(bool sendAndDone)
    {
        var op = sendAndDone ? "queueAndDone" : "queue";
        var settings = new TrackingSettings("work", false, null, false, true);
        var engine = new Recorder(new Script().On("tracking", _ => settings)
            .On(op, _ => throw new MailException("draftMissing")));
        await using var mail = new Mail(engine);
        var draft = Letter with { ThreadId = "thread" };
        var session = new DraftSession(mail, draft, Sender);
        var other = new DraftSession(mail, draft with { AccountId = "other" }, "sam@other.example");
        int reviews = 0;
        Task<bool> Approve(Draft _) { reviews++; return Task.FromResult(true); }
        await Fails("changed", () => other.QueueWithMissingReview(draft, null, true, Approve, sendAndDone));
        That(reviews == 0 && engine.Count(op) == 0, "The same draft ID in another mailbox cannot inherit the decision");
        await Fails("changed", () => session.QueueWithMissingReview(draft, null, true, async _ =>
        {
            await session.Tracking.Load();
            return true;
        }, sendAndDone));
        That(engine.Count(op) == 0, "New tracking information requires another review");
        await Fails("draftMissing", () => session.QueueWithMissingReview(draft, settings, false, Approve, sendAndDone));
        That(reviews == 1 && engine.Count(op) == 2 && !session.Tracking.Locked && !session.SendUncertain,
            "A second refusal ends the attempt without another prompt or automatic retry");
    }

    private static async Task LostSend(bool sendAndDone)
    {
        var op = sendAndDone ? "queueAndDone" : "queue";
        foreach (var result in new[] { "conflict", "unavailable", "storage", "different" })
        {
            using var pause = new Pause();
            var engine = new Recorder(new Script().On(op, _ =>
            {
                pause.Hold();
                throw new MailException("storage");
            }).On("openDraft", _ => result == "different" ? Letter with { ThreadId = "thread", Body = "Another version" } :
                throw new MailException(result)));
            await using var mail = new Mail(engine);
            var draft = Letter with { ThreadId = "thread" };
            var session = new DraftSession(mail, draft, Sender);
            string subject = "";
            session.Bind(() => subject, text => subject = text, d => d.Subject, (d, text) => d with { Subject = text });
            var send = sendAndDone ? session.QueueAndDone(draft) : session.Queue(draft);
            await pause.Entered;
            subject = "Late event";
            var late = session.Flush();
            pause.Release();
            await Fails("uncertain", () => send);
            await late;
            await Fails("changed", () => session.Queue(session.Current));
            await Fails("changed", () => session.QueueAndDone(session.Current));
            await Fails("changed", session.Discard);
            await session.Save();
            That(session.SendUncertain && session.Tracking.Locked && session.Current == draft &&
                engine.Calls.Select(c => c.Op).SequenceEqual([op, "openDraft"]),
                "No retry or recovery copy after an ambiguous send and " + result);
        }
    }

    private static async Task CloseAction()
    {
        var engine = new Recorder(new Script().On("save", r => Sent(r)));
        await using var mail = new Mail(engine);
        var reply = Letter with { Revision = 0, ThreadId = "quote", Body = "" };
        var editor = new DraftSession(mail, reply, Sender);
        That(editor.CloseLabel == "Close" && !editor.Stored && !editor.Dirty, "A new reply closes without saving");
        editor.Edit(d => d with { Body = "Tuesday" });
        That(editor.CloseLabel == "Save and close" && editor.Dirty, "Save the edit on close");
        await editor.Flush();
        That(editor.CloseLabel == "Save and close" && editor.SavedInStore, "Autosave keeps the same close action");
        editor.Edit(d => d with { Body = "" });
        That(editor.CloseLabel == "Save and close", "Clearing the body is still an edit");
        var stored = new DraftSession(mail, reply, Sender, stored: true);
        That(stored.CloseLabel == "Save and close", "An opened draft can have revision zero");
        var preview = new DraftSession(mail, reply with { Id = "second" }, Sender);
        await preview.Save();
        That(preview.CloseLabel == "Save and close" && preview.SavedInStore, "Preview can save an unedited reply");
    }

    private static Task EmptyReply()
    {
        const string signature = "Best,\nAlex Chen\n\nNorthwind";
        const string prefilled = "\n\n-- \n" + signature;
        var reply = Letter with { ThreadId = "t" };
        void Check(bool empty, string body, string signed = signature) =>
            That((reply with { Body = body }).IsEmptyReply(signed) == empty, $"Expected empty reply: {empty}");

        foreach (var body in new[] { "", " \r\n\t\u00a0", prefilled, prefilled.Replace("\n", "\r"), prefilled.Replace("\n", "\r\n"),
            "--\n" + signature, "  -- \n\n" + signature + "\n \n" }) Check(true, body);
        Check(true, prefilled, "\r\n" + signature.Replace("\n", "\r\n") + " \r\n");
        Check(true, "", "");
        Check(true, "\n\n-- \r\n ", " \n");
        Check(true, "--\n", "");
        foreach (var body in new[] { "Yes" + prefilled, prefilled + "\nPS: Call me", prefilled + "\n\n> Can you come?", "> Can you come?" + prefilled,
            "-- revised", "-- " + signature, "---\n" + signature, signature, "-- \nBest,\nAlex" }) Check(false, body);
        // Without a signature there is no prefilled text to recognize.
        foreach (var signed in new[] { "", " \n" }) { Check(true, "--", signed); Check(false, "-- \nBest", signed); }

        var untouched = reply with { Body = prefilled };
        That(!(untouched with { Attachments = [new("terms.txt", "text/plain", "YQ==")] }).IsEmptyReply(signature), "A file alone can be sent");
        That(!(untouched with { ThreadId = null }).IsEmptyReply(signature) && !(Letter with { Body = "" }).IsEmptyReply(""),
            "New and forwarded messages stay as they were");
        return Task.CompletedTask;
    }

    private static async Task RefusedEmptyReply()
    {
        bool refuse = true;
        var engine = new Recorder(new Script().On("save", r => Sent(r)).On("queue", _ => refuse ? throw new MailException("emptyReply")
            : new Outgoing("work", "d1", "Quote", 2_000_000_000, "queued")));
        await using var mail = new Mail(engine);
        var form = new Form(new DraftSession(mail, Letter with { ThreadId = "t", Body = "" }, Sender));
        await Fails("emptyReply", () => form.Session.Queue(form.Session.Current));
        That(form.Session is { SendUncertain: false, Tracking.Locked: false, Dirty: false } && engine.Count("queue") == 1 &&
            engine.Count("openDraft") == 0, "A definite refusal is neither checked nor sent again");
        await form.Type(form.Body, "Tuesday works.");
        That(form.Session.Current.Body == "Tuesday works." && !form.Session.Dirty && form.Copies == 0, "The same draft goes on");
        refuse = false;
        That((await form.Session.Queue(form.Session.Current)).DraftId == "d1", "And can be sent once something is written");
    }

    private static async Task Closed()
    {
        var engine = new Recorder(new Script().On("discard", _ => null).On("save", r => Sent(r)));
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Unsaved" });
        var discarded = session.Current;
        await session.Discard();
        var proposal = new Proposal(discarded, new("Review", [], discarded.Revision), []);
        That(!await session.Apply(proposal, null, default), "The pending suggestion is stale");
        await Fails("changed", () => session.Queue(discarded));
        session.Edit(d => d with { Subject = "Late edit" });
        await session.Save();
        That(session.Current == discarded && engine.Calls.Select(c => c.Op).SequenceEqual(["discard"]),
            "Late actions never reopen the draft");
    }

    private static IncomingFile Incoming(string name, Func<CancellationToken, Task<Stream>> open, long size = 1) =>
        new(name, "text/plain", _ => Task.FromResult(size), open);
    private static IncomingFile Ready(string name, int bytes = 1, long? size = null) =>
        Incoming(name, _ => Task.FromResult<Stream>(new MemoryStream(new byte[bytes])), size ?? bytes);
    private static Func<Task<IncomingFile[]>> Chosen(params IncomingFile[] files) => () => Task.FromResult(files);
    private static string[] Names(DraftSession session) => session.Current.Attachments.Select(f => f.Name).ToArray();

    // Ignores the token, like a network drive that no longer answers.
    private sealed class Stalled(string name)
    {
        private readonly TaskCompletionSource entered = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly TaskCompletionSource<Stream> data = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public Task Entered => entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
        public IncomingFile File => Incoming(name, _ => { entered.TrySetResult(); return data.Task; });
        public void Arrive() => data.TrySetResult(new MemoryStream([1]));
    }

    private static Recorder Storing() => new(new Script().On("save", r => Sent(r)).On("discard", _ => null)
        .On("queue", _ => new Outgoing("work", "d1", "Quote", 2_000_000_000, "queued")));

    private static async Task AttachingHoldsDraft()
    {
        var engine = Storing();
        await using var mail = new Mail(engine);
        var form = new Form(new DraftSession(mail, Letter, Sender));
        var session = form.Session;
        var picker = new TaskCompletionSource<IncomingFile[]>();
        var slow = new Stalled("slow.txt");
        var steps = new List<int>();
        var adding = session.AddFiles(() => picker.Task, (_, left) => steps.Add(left.Length));
        async Task Refused()
        {
            That(session.Attaching, "Still adding");
            await Fails("attaching", () => session.Queue(session.Current));
            await Fails("attaching", session.Discard);
            await Fails("attaching", () => session.AddFiles(Chosen()));
            That(!await session.FlushForClose(() => true) && !session.Tracking.Locked, "It stays open and editable");
        }
        await Refused();
        picker.SetResult([Ready("first.txt"), slow.File]);
        await slow.Entered;
        await Refused();
        await form.Type(form.Body, "Typed meanwhile");
        That(session.Current.Body == "Typed meanwhile" && !session.Dirty && Names(session) is ["first.txt"], "Writing and saving go on");
        That(engine.Count("queue") + engine.Count("discard") == 0, "Nothing left the editor");
        slow.Arrive();
        That((await adding).Missing.Length == 0 && !session.Attaching && steps is [2, 1], "Every file arrived");
        That(Names(session) is ["first.txt", "slow.txt"] && session.Current.Body == "Typed meanwhile", "Files and text are together");
        That(await session.FlushForClose(() => true) && !session.Dirty, "It can close now");
        await session.Queue(session.Current);
        That(Sent(engine.Calls.Last(c => c.Op == "save").Request).Attachments.Length == 2 && engine.Count("queue") == 1, "Sent with both files");
        await Fails("changed", () => session.AddFiles(Chosen(Ready("late.txt"))));
    }

    private static async Task AttachingDuringClose()
    {
        using var pause = new Pause();
        var engine = Storing();
        engine.Before = op => { if (op == "save") pause.Hold(); };
        await using var mail = new Mail(engine);
        var session = new DraftSession(mail, Letter, Sender);
        session.Edit(d => d with { Body = "Closing" });
        var closing = session.FlushForClose(() => true);
        await pause.Entered;
        var slow = new Stalled("slow.txt");
        var adding = session.AddFiles(Chosen(slow.File));
        pause.Release();
        That(!await closing && session.Attaching, "The close gives way");
        slow.Arrive();
        await adding;
        That(Names(session) is ["slow.txt"] && await session.FlushForClose(() => true), "The file is kept");
    }

    private static async Task CanceledFiles()
    {
        await using var mail = new Mail(Storing());
        var form = new Form(new DraftSession(mail, Letter, Sender));
        var session = form.Session;
        session.CancelAttaching();
        var slow = new Stalled("slow.txt");
        var adding = session.AddFiles(Chosen(Ready("first.txt"), slow.File, Ready("last.txt")));
        await slow.Entered;
        await form.Type(form.Body, "Kept");
        session.CancelAttaching();
        That(!session.Attaching && await session.FlushForClose(() => true), "Canceling releases the draft at once");
        That(await adding is { Failure: null, Missing: [{ Name: "slow.txt" }, { Name: "last.txt" }] }, "The files left out are named");
        var before = session.Current;
        slow.Arrive();
        await Task.Delay(50);
        await Dispatcher.Settle();
        That(session.Current == before && Names(session) is ["first.txt"] && before.Body == "Kept", "The late file is ignored");

        // The picker can be the part that never returns.
        var picker = new TaskCompletionSource<IncomingFile[]>();
        adding = session.AddFiles(() => picker.Task);
        session.CancelAttaching();
        picker.SetResult([Ready("late.txt")]);
        await adding;
        await Dispatcher.Settle();
        That(session.Current == before && !session.Attaching, "A late choice is ignored too");
    }

    private static async Task ChooseAgain()
    {
        await using var mail = new Mail(Storing());
        var session = new DraftSession(mail, Letter, Sender);
        Stalled old = new("old.txt"), next = new("new.txt");
        long progress = 0;
        void Reading(long batch, IncomingFile[] left) => progress = batch;
        var first = session.AddFiles(Chosen(old.File), Reading);
        var firstBatch = session.FileBatch;
        await old.Entered;
        That(progress == firstBatch, "The first cancel button belongs to the first read");
        session.CancelAttaching(firstBatch);
        var second = session.AddFiles(Chosen(next.File), Reading);
        var secondBatch = session.FileBatch;
        await next.Entered;
        // Resume the first caller only once the new progress and cancel action are visible.
        old.Arrive();
        That(await first is { Missing: [{ Name: "old.txt" }] }, "The first caller has a cancellation to report");
        That(firstBatch != session.FileBatch && progress == secondBatch && session.FileBatch == secondBatch,
            "Only the second caller may clear progress or report a result");
        session.CancelAttaching(firstBatch);
        That(session.Attaching && Names(session).Length == 0, "An old cancel action cannot release the new batch");
        await Fails("attaching", () => session.Queue(session.Current));
        next.Arrive();
        await second;
        That(!session.Attaching && session.FileBatch == secondBatch && Names(session) is ["new.txt"],
            "The second choice owns cleanup even after the draft is released");
    }

    private static async Task FailedFile()
    {
        await using var mail = new Mail(Storing());
        var session = new DraftSession(mail, Letter, Sender);
        // A provider that gives up reports a cancellation of its own. That is a failure here.
        foreach (var problem in new Exception[] { new IOException(), new OperationCanceledException() })
        {
            session.Edit(d => d with { Attachments = [] });
            var added = await session.AddFiles(Chosen(Ready("first.txt"), Incoming("bad.txt", _ => Task.FromException<Stream>(problem)), Ready("last.txt")));
            That(added.Failure != null && added.Missing.Select(f => f.Name).SequenceEqual(["bad.txt", "last.txt"]), "Reported");
            That(!session.Attaching && Names(session) is ["first.txt"] && session.Current.Body == Letter.Body, "The rest stays");
        }
        That((await session.AddFiles(Chosen())).Missing.Length == 0 && !session.Attaching, "Choosing nothing");
        bool failed = false;
        try { await session.AddFiles(() => throw new IOException()); }
        catch (IOException) { failed = true; }
        That(failed && !session.Attaching && await session.FlushForClose(() => true), "A failed picker holds nothing up");
    }

    private static async Task FileLimit()
    {
        await using var mail = new Mail(Storing());
        var full = Letter with { Attachments = [new("big.bin", "text/plain", Convert.ToBase64String(new byte[Attachments.Limit - 2]))] };
        var session = new DraftSession(mail, full, Sender);
        static bool TooLarge(AddedFiles added) => added is { Missing.Length: 1, Failure: MailException { Code: "tooLarge" } };
        bool opened = false;
        That(TooLarge(await session.AddFiles(Chosen(Incoming("a", _ => { opened = true; return Task.FromResult(Stream.Null); }, 3)))) && !opened,
            "Refused before it is read");
        That(TooLarge(await session.AddFiles(Chosen(Ready("grown", 3, size: 1)))) && ReferenceEquals(session.Current, full), "It grew after the check");
        That((await session.AddFiles(Chosen(Ready("fits", 2)))).Missing.Length == 0 && Attachments.Size(session.Current) == Attachments.Limit, "Exactly full");
        // Never holds more than one message can carry.
        await Fails("tooLarge", () => Attachments.Read(new MemoryStream(new byte[Attachments.Limit + 1]), default));
    }
}
