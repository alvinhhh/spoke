using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SendUndoTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("send undo withdraws one exact ticket once", ExactTicket),
        ("send undo identifies the queued To address and counts other recipients privately", RecipientNotice),
        ("send undo respects missing previews and mailbox scope", PrivateNotice),
        ("sign-in changes update the visible send without extending or redirecting Undo", SignInChanged),
        ("send undo is short, also for a scheduled message", Window),
        ("a message sent now keeps the undo delay it was sent with", ChosenDelay),
        ("undo delay request, also after a missing draft review", DelayRequest),
        ("reminders must follow the earliest send time", ReminderTimes),
        ("an expired time keeps the reviewed draft editable", ExpiredTime),
        ("send undo is not offered without a ticket or after the send time", NotOffered),
        ("a refused or expired send undo is final", Refused),
        ("a lost send undo answer restores only a withdrawn draft as sent", LostAnswer),
        ("an unanswered send undo retries the same ticket and never guesses", Unanswered),
        ("a second send undo cannot join the first", Concurrent),
        ("close waits for Undo or Cancel and edit behind an earlier local write", CloseDuringCancellation),
        ("keeping the window open explains where a withdrawn message went", KeepOpenAfterCancellation),
        ("an attachment keeps the editor open without losing another message’s withdrawal", CloseDuringFileChoice),
        ("close during draft reopening remembers the completed withdrawal", CloseDuringReopen),
        ("a failed file read while close waits keeps the draft open", FileFailureDuringClose),
        ("close checks queued sends across mailboxes regardless of send time", CloseWithQueuedMail),
        ("close uses the confirmed send time after a reschedule", CloseDuringReschedule),
        ("close waits for the withdrawal receipt without waiting for sync", CloseDuringRecovery),
        ("close checks all accepted Outbox changes and ignores a dismissed picker", CloseWithSeveralEdits),
        ("send time choices use calendar days and reject skipped, repeated and elapsed times", TimeChoices),
        ("queued send shortcuts use the original time and avoid clock changes", QueuedTimeChoices),
        ("reader actions identify one future reply in one mailbox", ReaderReplies),
        ("conversation clocks follow queued replies through cancellation", ReplyClocks),
        ("a canceled reader reply only reopens for its visit, revision and sender", ReaderRecovery),
        ("a new send time names one ticket and keeps the message queued", Rescheduled),
        ("a stale ticket cannot change the send time", StaleReschedule)
    ];

    private const long Start = 2_000_000_000;
    private static readonly Draft Letter = new("d1", "work", "thread", "kim@client.example", "lee@client.example",
        "audit@work.example", "Quote", "First\nline", [new("quote.txt", "text/plain", "cXVvdGU=")], null, null, 4);
    private static readonly Outgoing Queued = new("work", "d1", "Quote", Start + 10, "queued", "ticket-1");
    private static string Request(string op) => $$"""{"op":"{{op}}","accountId":"work","draftId":"d1","ticket":"ticket-1"}""";

    // Every withdrawal and state question names the one ticket, and nothing else writes or sends.
    private static bool OnlyCancels(Recorder engine, int times) =>
        engine.Calls.Where(c => c.Op == "cancelSend").Select(c => c.Request.GetRawText()).SequenceEqual(Enumerable.Repeat(Request("cancelSend"), times)) &&
        engine.Calls.Where(c => c.Op == "sendState").All(c => c.Request.GetRawText() == Request("sendState")) &&
        engine.Calls.All(c => c.Op is "cancelSend" or "sendState" or "openDraft");

    private static async Task RecipientNotice()
    {
        var engine = new Recorder(new Script());
        await using var mail = new Mail(engine);
        var single = Letter with { Cc = "", Bcc = "" };
        var item = Queued with { ToPreview = single.To, FromPreview = "sales@work.example" };
        var undo = new SendUndo(mail, item, single, () => Start);
        That(undo.Notice(_ => "soon") == "Queued. To kim@client.example · Quote · From sales@work.example" &&
            undo.ActionLabel == "Undo send", "One recipient needs no count or repeated button text");

        var draft = Letter with
        {
            To = "\"Kim, A; B\" <kim@client.example>; lee@client.example, ana@client.example",
            Cc = "team@work.example", Bcc = "\"Audit, West\" <audit@work.example>; copy@work.example"
        };
        var done = item with { DoneAfterSend = true, ToPreview = draft.To, Subject = "Quote\r\nupdate" };
        undo = new SendUndo(mail, done, draft, () => Start);
        const string detail = " To kim@client.example +5 more · Quote update · From sales@work.example";
        That(undo.Notice(_ => "soon") == "Queued · Done after sending." + detail, "Only the first To address is named");
        That(undo.UpdateSignIn([done with { NeedsSignIn = true, ToPreview = "other@client.example", FromPreview = null }]) &&
            undo.Notice(_ => "soon") == "Queued. Sign in again to send · Done after sending." + detail &&
            undo.Until == done.Due, "Refresh keeps the original recipient, sender and deadline");

        var longList = draft with { To = draft.To + ", " + new string('a', 500) + " <last@client.example>" };
        var later = done with { Due = Start + 3600, ToPreview = longList.To[..500] + "…", FromPreview = null, Subject = "" };
        undo = new SendUndo(mail, later, longList with { SendAt = later.Due }, () => Start);
        That(undo.Notice(_ => "soon") == "Sends soon · Done after sending. Edit in Outbox. To kim@client.example +6 more" &&
            undo.ActionLabel == "Cancel and edit" && engine.Calls.Length == 0, "A clipped preview still counts the full queued list locally");
    }

    private static async Task PrivateNotice()
    {
        await using var mail = new Mail(new Script());
        string Notice(Outgoing item, Draft draft) => new SendUndo(mail, item, draft, () => Start).Notice(_ => "soon");
        var queued = Queued with { FromPreview = "sales@work.example", ToPreview = Letter.To };
        foreach (var item in new[] { queued with { AccountId = "home" }, queued with { DraftId = "d2" },
            queued with { Ticket = "" }, queued with { ToPreview = null }, queued with { ToPreview = " " },
            queued with { ToPreview = "kim@clie…" }, queued with { ToPreview = "kim@client.example.org" } })
            That(Notice(item, Letter) == "Queued.", "Hidden or mismatched details stay out of Undo");
        var copies = Letter with { To = "" };
        That(Notice(Queued, copies) == "Queued. 2 recipients" &&
            Notice(Queued, copies with { Cc = "" }) == "Queued. 1 recipient" &&
            Notice(Queued, copies with { Cc = "", Bcc = "" }) == "Queued.",
            "Neither Cc nor Bcc supplies a missing To address");
    }

    private static async Task SignInChanged()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        long now = Start;
        var undo = new SendUndo(mail, Queued, Letter, () => now);
        static string Time(long _) => "Wednesday at 3 PM";
        var held = Queued with { NeedsSignIn = true };
        That(undo.Notice(Time) == "Queued." && !undo.UpdateSignIn([]), "A missing row does not imply a sign-in change");
        foreach (var other in new[] {
            held with { AccountId = "home" }, held with { DraftId = "d2" }, held with { Ticket = "ticket-2" },
            held with { Due = held.Due + 20 }, held with { State = "sending" }, held with { State = "uncertain" } })
            That(!undo.UpdateSignIn([other]), "Only the original waiting message can update Undo");

        now += 4;
        That(undo.UpdateSignIn([held]) && undo.Notice(Time) == "Queued. Sign in again to send." &&
            !undo.UpdateSignIn([held]) && undo.Until == Queued.Due, "A pause keeps the original deadline");
        now += 5;
        That(undo.UpdateSignIn([Queued]) && undo.Notice(Time) == "Queued." && undo.Until == Queued.Due,
            "Reconnect does not buy more time");
        var returned = await undo.Withdraw();
        That(returned.Id == Letter.Id && returned.AccountId == Letter.AccountId &&
            OnlyCancels(engine, 1) && !undo.UpdateSignIn([held]),
            "Undo withdrew that same ticket and cannot be revived");

        var later = held with { DoneAfterSend = true, Due = Start + 3600 };
        var scheduled = new SendUndo(mail, later, Letter with { SendAt = later.Due }, () => now);
        That(scheduled.Notice(Time) == "Queued for Wednesday at 3 PM. Sign in again to send · Done after sending. Edit in Outbox." &&
            scheduled.UpdateSignIn([later with { NeedsSignIn = false }]) &&
            scheduled.Notice(Time) == "Sends Wednesday at 3 PM · Done after sending. Edit in Outbox.",
            "A paused schedule keeps both its time and filing action");
        now = scheduled.Until;
        That(!scheduled.UpdateSignIn([later]), "An expired cancellation cannot return");
    }

    private static async Task ExactTicket()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, Queued, Letter, () => Start);
        That(undo.Offered && undo.Until == Queued.Due && undo.Store == mail && undo.Item == Queued, "Undo ends when the message leaves");
        That(undo.Matches(Queued with { State = "failed" }) && !undo.Matches(Queued with { AccountId = "personal" }) &&
            !undo.Matches(Queued with { DraftId = "d2" }) && !undo.Matches(Queued with { Ticket = "ticket-2" }),
            "Editing a different Outbox item must leave this Undo available");
        var draft = await undo.Withdraw();
        That(draft.Matches(Letter) && draft.AccountId == "work" && draft.Cc == Letter.Cc && draft.Bcc == Letter.Bcc &&
            draft.Attachments.SequenceEqual(Letter.Attachments) && !undo.Late && !undo.CanRetry,
            "The editor gets the account, addresses and files of the message that was queued");
        await Fails("changed", undo.Withdraw);
        That(OnlyCancels(engine, 1) && engine.Calls.Length == 1, "One request names the account, draft and ticket, and nothing is repeated or sent");
    }

    private static async Task Window()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        long now = Start;
        var later = Queued with { Due = Start + 86_400 };
        var undo = new SendUndo(mail, later, Letter with { SendAt = later.Due }, () => now);
        That(undo.ActionLabel == "Cancel and edit", "A scheduled message names both the cancellation and the editor it opens");
        That(undo.Offered && undo.Until == Start + SendUndo.ScheduledSeconds, "A scheduled message has its own short Undo");
        now = undo.Until;
        await Fails("conflict", undo.Withdraw);
        That(undo.Late && !undo.CanRetry && engine.Calls.Length == 0, "After that the message stays queued for Outbox");
    }

    private static async Task ChosenDelay()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        foreach (int seconds in Appearance.UndoChoices)
        {
            var waiting = Queued with { Due = Start + seconds };
            var undo = new SendUndo(mail, waiting, Letter, () => Start, seconds);
            That(undo.Seconds == seconds && undo.Until == waiting.Due, $"Undo lasts all {seconds} seconds");
            That(new SendUndo(mail, waiting, Letter, () => Start + 2, seconds).Until == waiting.Due, "A slow answer doesn't extend Undo past the send time");
            That(new SendUndo(mail, waiting with { Due = Start + 86_400 }, Letter, () => Start, seconds).Until == Start + seconds,
                "A later send time doesn't extend the delay that was chosen");
            That(new SendUndo(mail, waiting with { Due = Start + 86_400 }, Letter with { SendAt = Start + 86_400 }, () => Start, seconds).Until ==
                Start + SendUndo.ScheduledSeconds, "The choice doesn't change Undo for a scheduled message");
        }
        long now = Start + 29;
        var last = new SendUndo(mail, Queued with { Due = Start + 30 }, Letter, () => now, 30);
        That((await last.Withdraw()).Matches(Letter) && OnlyCancels(engine, 1), "The longest delay can be used to its end");
    }

    private static async Task DelayRequest()
    {
        static int? Delay(Recorder engine) =>
            engine.Calls.Last().Request.TryGetProperty("undoSeconds", out var value) ? value.GetInt32() : null;
        foreach (bool done in new[] { false, true })
        {
            var op = done ? "queueAndDone" : "queue";
            var engine = new Recorder(new Script().On(op, _ => Queued));
            await using var mail = new Mail(engine);
            Task<Outgoing> Send(Draft draft, int? seconds) =>
                done ? mail.QueueAndDone(draft, undoSeconds: seconds) : mail.Queue(draft, undoSeconds: seconds);
            foreach (int seconds in Appearance.UndoChoices)
            {
                var queued = await Send(Letter, seconds);
                That(new SendUndo(mail, queued, Letter, () => Start, seconds).ActionLabel == "Undo send",
                    "Send and Send & Done name the action even when the delay matches the scheduled window");
                That(Delay(engine) == seconds, "A message sent now names the delay");
            }
            await Send(Letter, null);
            That(Delay(engine) == null, "Without a choice the field is left out");
            await Send(Letter with { SendAt = Start + 3600 }, 30);
            That(Delay(engine) == null, "A scheduled message never names a delay");

            // The provider lost the draft, so it is reviewed and sent again as the same submission.
            engine = new Recorder(new Script().On(op, r =>
                r.GetProperty("acknowledgeMissing").GetBoolean() ? Queued : throw new MailException("draftMissing")));
            await using var reviewed = new Mail(engine);
            var session = new DraftSession(reviewed, Letter, "kim@work.example");
            var item = await session.QueueWithMissingReview(Letter, null, false, _ => Task.FromResult(true), done, 20);
            var sends = engine.Calls.Where(c => c.Op == op).ToArray();
            That(item == Queued && sends.Length == 2 && sends.All(c => c.Request.GetProperty("undoSeconds").GetInt32() == 20),
                "The reviewed send keeps the delay of the first try");
        }
    }

    private static Task ReminderTimes()
    {
        foreach (int seconds in Appearance.UndoChoices)
        {
            void Check(long? sendAt, long due)
            {
                var draft = Letter with { SendAt = sendAt };
                That(DraftSession.SendTimeIssue(draft, Start, seconds) == null, "A reminder is optional");
                foreach (int offset in new[] { -1, 0, 1 })
                {
                    var timed = draft with { RemindAt = due + offset };
                    var issue = DraftSession.SendTimeIssue(timed, Start, seconds);
                    That(offset > 0 ? issue == null : issue?.Contains("reminder") == true,
                        $"Reminder at due {offset:+0;-0;0} seconds, send time {sendAt}, Undo {seconds}");
                }
            }
            Check(null, Start + seconds);
            Check(Start + 1, Start + 10);
            Check(Start + 3600, Start + 3600);
        }
        foreach (long at in new[] { Start - 1, Start })
            That(DraftSession.SendTimeIssue(Letter with { SendAt = at }, Start, 5)?.Contains("future send time") == true,
                "A stale schedule needs a new send time even without a reminder");
        return Task.CompletedTask;
    }

    private static async Task ExpiredTime()
    {
        foreach (bool done in new[] { false, true })
        {
            var engine = new Recorder(new Script());
            await using var mail = new Mail(engine);
            var draft = Letter with { RemindAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() };
            var session = new DraftSession(mail, draft, "kim@work.example");
            bool reviewed = false;
            await Fails("invalid", () => session.QueueWithMissingReview(draft, null, true, refused =>
            {
                reviewed = refused == draft;
                return Task.FromResult(true);
            }, done, 30));
            That(reviewed && engine.Calls.Length == 0 && session.Current == draft && !session.SendUncertain,
                "After review, an expired reminder cannot queue or change the draft");
            session.Edit(d => d with { RemindAt = null });
            That(session.Current.RemindAt == null, "The sender can correct the reminder");
        }
    }

    private static async Task NotOffered()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        foreach (var item in new[] { Queued with { Ticket = "" }, Queued with { Ticket = " " }, Queued with { Due = Start } })
        {
            var undo = new SendUndo(mail, item, Letter, () => Start);
            That(!undo.Offered, "No Undo without a ticket or time");
            await Fails("changed", undo.Withdraw);
        }
        That(engine.Calls.Length == 0, "The draft ID alone never withdraws a message");
    }

    private static async Task Refused()
    {
        foreach (var code in new[] { "conflict", "uncertain" })
        {
            var engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException(code))
                .On("sendState", _ => "withdrawn").On("openDraft", _ => Letter));
            await using var mail = new Mail(engine);
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails(code, undo.Withdraw);
            That(undo.Late && !undo.CanRetry, "The store's refusal is final");
            await Fails("changed", undo.Withdraw);
            That(OnlyCancels(engine, 1) && engine.Calls.Length == 1, "A refused Undo opens no draft and asks once");
        }
    }

    private static async Task LostAnswer()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException("storage"))
            .On("sendState", _ => "withdrawn").On("openDraft", _ => Letter));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            var draft = await undo.Withdraw();
            That(draft.Matches(Letter) && !undo.Late && !undo.CanRetry &&
                engine.Calls.Select(c => c.Op).SequenceEqual(["cancelSend", "sendState", "openDraft"]) && OnlyCancels(engine, 1),
                "The ticket was withdrawn and the draft is editable as sent");
            await Fails("changed", undo.Withdraw);
            That(engine.Calls.Length == 3, "Nothing follows a restored draft");
        }

        // Somebody else's version is never opened as the message that was sent.
        engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException("storage"))
            .On("sendState", _ => "withdrawn").On("openDraft", _ => Letter with { Body = "Another version", Revision = 5 }));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails("storage", undo.Withdraw);
            That(!undo.Late && !undo.CanRetry, "Where the message is now can't be said");
            await Fails("changed", undo.Withdraw);
            That(OnlyCancels(engine, 1), "No second request for a ticket that is gone");
        }

        // An editable draft proves nothing without the state of its ticket.
        engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException("storage")).On("openDraft", _ => Letter));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails("storage", undo.Withdraw);
            That(undo.CanRetry && !undo.Late && engine.Count("openDraft") == 0, "The draft is not opened on a guess");
        }
    }

    private static async Task Unanswered()
    {
        // Still queued: the same ticket may be tried again, and then succeeds.
        int tries = 0;
        var engine = new Recorder(new Script().On("cancelSend", _ => ++tries == 1 ? throw new MailException("storage") : Letter)
            .On("sendState", _ => "queued"));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails("storage", undo.Withdraw);
            That(undo.CanRetry && !undo.Late, "A message that is still queued can be withdrawn again");
            That((await undo.Withdraw()).Matches(Letter) && !undo.CanRetry && OnlyCancels(engine, 2), "The retry names the same ticket");
        }

        // Already on its way: no retry.
        engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException("storage")).On("sendState", _ => "sending"));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails("storage", undo.Withdraw);
            That(undo.Late && !undo.CanRetry, "A message being delivered is too late to take back");
            await Fails("changed", undo.Withdraw);
            That(OnlyCancels(engine, 1), "Nothing more is asked of a message under way");
        }

        // No state either. A refusal of the retry can't say whether the first try withdrew the message.
        tries = 0;
        engine = new Recorder(new Script().On("cancelSend", _ => throw new MailException(++tries == 1 ? "storage" : "conflict")));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => Start);
            await Fails("storage", undo.Withdraw);
            That(undo.CanRetry && !undo.Late, "Unknown, with time to ask again");
            await Fails("conflict", undo.Withdraw);
            That(!undo.CanRetry && !undo.Late, "Unknown, and not called too late");
            await Fails("changed", undo.Withdraw);
            That(OnlyCancels(engine, 2) && engine.Count("openDraft") == 0, "No third request and no draft opened");
        }

        // The time can run out while the first try waits.
        long now = Start;
        engine = new Recorder(new Script().On("cancelSend", _ =>
        {
            now = Queued.Due;
            throw new MailException("storage");
        }));
        await using (var mail = new Mail(engine))
        {
            var undo = new SendUndo(mail, Queued, Letter, () => now);
            await Fails("storage", undo.Withdraw);
            That(!undo.CanRetry && !undo.Late, "No retry after the send time");
            await Fails("conflict", undo.Withdraw);
            That(!undo.Late && OnlyCancels(engine, 1), "The expired retry withdraws nothing and still isn't called too late");
        }
    }

    private static async Task Concurrent()
    {
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        var engine = new Recorder(new Script().On("cancelSend", _ =>
        {
            entered.TrySetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Released the engine call");
            return Letter;
        }));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, Queued, Letter, () => Start);
        var first = undo.Withdraw();
        await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
        await Fails("changed", undo.Withdraw);
        release.Set();
        That((await first).Matches(Letter) && OnlyCancels(engine, 1) && engine.Calls.Length == 1, "The button and the key together withdraw once");
    }

    private static async Task KeepOpenAfterCancellation()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        var edits = new OutboxEdits();
        var verified = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var cancel = edits.Cancel(mail, Queued, () => verified.Task);
        string? message = null;
        var close = edits.CanClose(() => Task.CompletedTask, () => Task.FromResult(false), receipt => message = receipt.Message());
        verified.SetResult(true);
        That((await cancel).Matches(Letter) && !await close && message == "Message moved to Drafts.",
            "Keep open explains the edit that finished during close");
        message = null;
        That(!await edits.CanClose(() => Task.CompletedTask, () => Task.FromResult(false), receipt => message = receipt.Message()) && message == "",
            "Another close cannot report the same change again");
    }

    private static async Task CloseDuringFileChoice()
    {
        var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        var editor = new DraftSession(mail, Letter with { Id = "d2" }, "kim@work.example");
        var picker = new TaskCompletionSource<IncomingFile[]>(TaskCreationOptions.RunContinuationsAsynchronously);
        var adding = editor.AddFiles(() => picker.Task);
        var batch = editor.FileBatch;
        var edits = new OutboxEdits();
        var verified = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var cancel = edits.Cancel(mail, Queued, () => verified.Task);
        OutboxEdits.Receipt received = default;
        var close = edits.CanClose(() => Task.CompletedTask, () => editor.FlushForClose(() => true), receipt => received = receipt);
        verified.SetResult(true);
        That((await cancel).Matches(Letter) && !await close && editor.Attaching && received.Drafts == 1,
            "The send result survives a close blocked by another draft’s files");
        editor.CancelAttaching(batch);
        picker.SetResult([]);
        await adding;
        That(!editor.Attaching && OnlyCancels(engine, 1), "Cancel files leaves the withdrawal alone");
    }

    private static async Task CloseDuringReopen()
    {
        foreach (var op in new[] { "undo", "cancel", "abandon" })
        {
            var engine = new Recorder(new Script().On("cancelSend", _ => Letter).On("abandon", _ => new { }));
            await using var mail = new Mail(engine);
            var edits = new OutboxEdits();
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            Task Show() { entered.SetResult(); return resume.Task; }
            Task edit = op switch
            {
                "undo" => edits.Undo(new(mail, Queued, Letter, () => Start), _ => Show()),
                "cancel" => edits.Cancel(mail, Queued, reopen: _ => Show()),
                _ => edits.Abandon(mail, Queued with { State = "uncertain" }, "message", () => Task.FromResult(true), Show)
            };
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            That(!edits.Busy, "Account changes do not wait on the editor");
            var settle = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            OutboxEdits.Receipt result = default;
            var close = edits.CanClose(() => settle.Task, () => Task.FromResult(false), receipt => result = receipt);
            resume.SetResult();
            await edit;
            settle.SetResult();
            That(!await close && result == new OutboxEdits.Receipt(Drafts: 1), op + " is visible after Keep open");
            That(await edits.CanClose(() => Task.CompletedTask, () => Task.FromResult(true), receipt => result = receipt)
                && result == default, "The next close has no stale draft");
            That(op == "abandon" ? engine.Calls.Length == 1 && engine.Calls[0].Op == "abandon" : OnlyCancels(engine, 1), "Only one withdrawal");
        }
    }

    private static async Task FileFailureDuringClose()
    {
        foreach (var fails in new[] { true, false })
        {
            var engine = new Recorder(new Script().On("cancelSend", _ => Letter));
            await using var mail = new Mail(engine);
            var editor = new DraftSession(mail, Letter with { Id = "d2" }, "kim@work.example", stored: true);
            var picker = new TaskCompletionSource<IncomingFile[]>(TaskCreationOptions.RunContinuationsAsynchronously);
            var files = editor.AddFiles(() => picker.Task);
            var edits = new OutboxEdits();
            var confirm = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            var cancel = edits.Cancel(mail, Queued, () => confirm.Task);
            OutboxEdits.Receipt result = default;
            var close = edits.CanClose(() => Task.CompletedTask, () => editor.FlushForClose(() => true, files),
                receipt => result = receipt);
            picker.SetResult(fails ? [new("broken.txt", "text/plain", _ => Task.FromResult(1L), _ => throw new IOException())] : []);
            That(((await files).Failure != null) == fails && !editor.Attaching, "The file picker has finished");
            confirm.SetResult(true);
            That((await cancel).Matches(Letter) && await close != fails && result.Drafts == 1,
                "A failed attachment blocks exit, a dismissed picker does not");
            That(await editor.FlushForClose(() => true), "The user can close after seeing the failure");
        }
    }

    private static async Task CloseDuringCancellation()
    {
        foreach (bool undo in new[] { true, false })
        foreach (string? failure in new string?[] { null, "conflict", "storage" })
        {
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            using var release = new ManualResetEventSlim();
            bool withdrawn = false;
            var engine = new Recorder(new Script().On("tick", _ =>
            {
                entered.SetResult();
                That(release.Wait(TimeSpan.FromSeconds(10)), "Released the edit lane");
                return null;
            }).On("cancelSend", _ =>
            {
                if (failure != null) throw new MailException(failure);
                withdrawn = true;
                return Letter;
            }).On("outbox", _ => withdrawn ? Array.Empty<Outgoing>() : new[] { Queued }));
            await using var mail = new Mail(engine);
            var edits = new OutboxEdits();
            var tick = mail.Tick();
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
            var edit = undo ? edits.Undo(new(mail, Queued, Letter, () => Start)) : edits.Cancel(mail, Queued);
            string? warning = null;
            async Task Close()
            {
                if (await edits.CanClose(() => Task.CompletedTask, () => OutboxEdits.ConfirmExit(mail, (_, _) => Task.FromResult(false)),
                    result => warning = result.Issue)) await mail.DisposeAsync();
            }
            var close = Close();
            try
            {
                That(!close.IsCompleted && edits.Busy && engine.Calls.Length == 1 && !engine.Closed,
                    "Close has neither checked queued sends nor disposed the store while the edit is waiting");
            }
            finally { release.Set(); }
            await tick;
            if (failure == null) That((await edit).Matches(Letter), "Cancellation returned the queued draft");
            else await Fails(failure, () => edit);
            await close;
            That(!edits.Busy && engine.Calls.Single(c => c.Op == "cancelSend").Request.GetRawText() == Request("cancelSend"),
                "The original ticket reached the engine exactly once");
            if (failure == null)
                That(engine.Closed && withdrawn && warning == null && engine.Count("outbox") == 1,
                    "Only the empty post-cancellation Outbox allowed disposal");
            else
            {
                That(!engine.Closed && engine.Count("outbox") == 0 && warning != null &&
                    warning.Contains(!undo ? "cancellation" : failure == "conflict" ? "Too late" : "unknown"),
                    "Refused and unconfirmed withdrawals stop close with the specific warning");
                That((await mail.Outbox()).Single() == Queued && await edits.Drain() == default,
                    "The store remains usable and the warning belongs only to the interrupted close");
            }
        }
    }

    private static async Task CloseWithQueuedMail()
    {
        var later = Queued with { AccountId = "home", Due = Start + 86400 };
        Outgoing[] items = [];
        var engine = new Recorder(new Script().On("outbox", _ => items));
        await using var mail = new Mail(engine);
        Task<bool> Unexpected(int count, long next) => throw new InvalidOperationException("No send needs Spoke to stay open");
        That(await OutboxEdits.ConfirmExit(mail, Unexpected), "An empty Outbox exits without asking");
        items = [Queued with { DraftId = "held", NeedsSignIn = true }, Queued with { DraftId = "sent", State = "submitted" },
            Queued with { DraftId = "unknown", State = "uncertain" }];
        That(await OutboxEdits.ConfirmExit(mail, Unexpected), "Sign-in and non-queued states do not prompt");

        items = [.. items, later];
        That(!await OutboxEdits.ConfirmExit(mail, (count, next) =>
        {
            That(count == 1 && next == later.Due, "Tomorrow's send in another mailbox is enough to prompt");
            return Task.FromResult(false);
        }), "Keeping Spoke running vetoes shutdown");
        items = [.. items, Queued, Queued with { DraftId = "d2", Due = Start - 1 }];
        bool asked = false;
        That(await OutboxEdits.ConfirmExit(mail, (count, next) =>
        {
            asked = true;
            That(count == 3 && next == Start - 1, "Overdue, imminent and later sends share one prompt");
            return Task.FromResult(true);
        }) && asked, "Explicit exit allows shutdown");
        That(engine.Calls.Length == 4 && engine.Calls.All(call => call.Op == "outbox" &&
            !call.Request.TryGetProperty("accountId", out _)), "Each decision only reads the full Outbox once");
    }

    private static async Task CloseDuringReschedule()
    {
        foreach (bool refused in new[] { false, true })
        {
            var item = Queued with { Due = Start + 3600 };
            var engine = new Recorder(new Script().On("rescheduleSend", r =>
            {
                if (refused) throw new MailException("invalid");
                return item = item with { Due = r.GetProperty("until").GetInt64(), Ticket = "new" };
            }).On("outbox", _ => new[] { item }));
            await using var mail = new Mail(engine);
            var edits = new OutboxEdits();
            var verified = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            var move = edits.ChangeTime(mail, item, () => Task.FromResult<long?>(Start + 30), () => verified.Task);
            string? warning = null;
            bool prompted = false;
            Task<bool> Ready() => OutboxEdits.ConfirmExit(mail, (count, next) =>
            {
                prompted = count == 1 && next == Start + 30;
                return Task.FromResult(false);
            });
            var close = edits.CanClose(() => Task.CompletedTask, Ready, result => warning = result.Message());
            That(!close.IsCompleted && engine.Calls.Length == 0, "An accepted time includes the reader ticket check");
            verified.SetResult(true);
            if (refused) await Fails("invalid", () => move);
            else That((await move)?.Ticket == "new", "The confirmed time got a new ticket");
            That(!await close && engine.Count("rescheduleSend") == 1 && (refused
                ? warning?.Contains("later time") == true && engine.Count("outbox") == 0
                : warning == "Send time updated." && prompted), "Refusal vetoes closing, otherwise the prompt sees the new imminent send");
        }
    }

    private static async Task CloseDuringRecovery()
    {
        var syncing = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var checking = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var finishSync = new ManualResetEventSlim();
        using var answer = new ManualResetEventSlim();
        var engine = new Recorder(new Script().On("sync", _ =>
        {
            syncing.SetResult();
            That(finishSync.Wait(TimeSpan.FromSeconds(10)), "Released sync");
            return new SyncPage(false, 0);
        }).On("cancelSend", _ => throw new MailException("storage")).On("sendState", _ =>
        {
            checking.SetResult();
            That(answer.Wait(TimeSpan.FromSeconds(10)), "Released the ticket check");
            return "withdrawn";
        }).On("openDraft", _ => Letter));
        await using var mail = new Mail(engine);
        var edits = new OutboxEdits();
        var sync = mail.Sync("work", "synthetic");
        try
        {
            await syncing.Task.WaitAsync(TimeSpan.FromSeconds(10));
            var undo = edits.Undo(new(mail, Queued, Letter, () => Start));
            await checking.Task.WaitAsync(TimeSpan.FromSeconds(10));
            var close = edits.CanClose(() => Task.CompletedTask, () => Task.FromResult(engine.Count("openDraft") == 1),
                result => That(result == new OutboxEdits.Receipt(Drafts: 1), "Lost answer recovered exactly one draft"));
            That(!close.IsCompleted, "The lost answer is still being checked");
            answer.Set();
            That(await close.WaitAsync(TimeSpan.FromSeconds(5)) && !sync.IsCompleted && (await undo).Matches(Letter),
                "Only a matching withdrawn draft clears the close check while unrelated sync is still held");
        }
        finally { answer.Set(); finishSync.Set(); }
        await sync;
    }

    private static async Task CloseWithSeveralEdits()
    {
        var engine = new Recorder(new Script().On("abandon", _ => new { }).On("retry", _ => null));
        await using var mail = new Mail(engine);
        var edits = new OutboxEdits();
        var verified = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var confirmed = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var settled = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var cancel = edits.Cancel(mail, Queued, () => verified.Task);
        var abandon = edits.Abandon(mail, Queued with { DraftId = "d2", State = "uncertain" }, "message", () => confirmed.Task);
        string? warning = null;
        var close = edits.CanClose(() => settled.Task, () => Task.FromResult(true), result => warning = result.Message("Retry discard."));
        verified.SetResult(false);
        await Fails("conflict", () => cancel);
        settled.SetResult();
        await Dispatcher.Settle();
        That(!close.IsCompleted, "The first refusal does not release another pending change");
        confirmed.SetResult(true);
        That(await abandon && !await close && warning?.Contains("cancellation") == true &&
            warning.EndsWith("Message moved to Drafts. Retry discard.", StringComparison.Ordinal) && engine.Count("abandon") == 1,
            "A refusal during another close wait is retained after the second edit succeeds");

        var changed = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var withdraw = edits.Cancel(mail, Queued, () => changed.Task);
        var move = edits.ChangeTime(mail, Queued with { DraftId = "d3" }, () => Task.FromResult<long?>(Start + 60), () => changed.Task);
        var both = edits.CanClose(() => Task.CompletedTask, () => Task.FromResult(true), result => warning = result.Message());
        changed.SetResult(false);
        await Fails("conflict", () => withdraw);
        await Fails("conflict", () => move);
        That(!await both && warning?.Contains("cancellation") == true && warning.Contains("Send time not changed"),
            "Closing reports both a refused cancellation and a refused time change");

        var picker = new TaskCompletionSource<long?>(TaskCreationOptions.RunContinuationsAsynchronously);
        var choose = edits.ChangeTime(mail, Queued, () => picker.Task);
        var retry = edits.Retry(mail, "work");
        var again = edits.CanClose(() => { picker.SetResult(null); return Task.CompletedTask; },
            () => Task.FromResult(engine.Count("retry") == 1), result => That(result == default, "A dismissed picker has no confirmation"));
        That(await again && await choose == null && engine.Calls.Length == 2,
            "A later close dismisses an unconfirmed time without submitting it or losing a retry");
        await retry;
    }

    private static Task TimeChoices()
    {
        var now = new DateTime(2026, 12, 31, 15, 59, 0);
        That(Timeline.SendTimes(now).Select(o => o.At).SequenceEqual([
            new DateTime(2026, 12, 31, 18, 0, 0), new DateTime(2027, 1, 1, 8, 0, 0), new DateTime(2027, 1, 7, 8, 0, 0)
        ]), "Evening, tomorrow and next week cross into January at the stated local hour");
        That(Timeline.SendTimes(now.AddMinutes(1)).First().Title == "Tomorrow", "This evening leaves the menu at 4 PM");
        var zone = TimeZoneInfo.FindSystemTimeZoneById(OperatingSystem.IsWindows() ? "Pacific Standard Time" : "America/Los_Angeles");
        var spring = new DateTime(2026, 3, 8);
        var fall = new DateTime(2026, 11, 1);
        That(Timeline.FutureTime(spring, new(2, 30, 0), 0, zone) == null &&
             Timeline.FutureTime(fall, new(1, 30, 0), 0, zone) == null, "Never guess a missing or repeated minute");
        long expected = new DateTimeOffset(2026, 3, 8, 8, 0, 0, TimeSpan.FromHours(-7)).ToUnixTimeSeconds();
        That(Timeline.FutureTime(spring, new(8, 0, 0), expected - 1, zone) == expected &&
             Timeline.FutureTime(spring, new(8, 0, 0), expected, zone) == null, "Apply the chosen day's offset and recheck the deadline");
        return Task.CompletedTask;
    }

    private static Task QueuedTimeChoices()
    {
        var now = new DateTime(2026, 12, 28, 10, 0, 50);
        var after = new DateTimeOffset(now, TimeSpan.Zero).ToUnixTimeSeconds() + 10;
        var due = new DateTime(2026, 12, 31, 23, 45, 38);
        var choices = Timeline.SendChoices(now, due, after, TimeZoneInfo.Utc).ToArray();
        That(Timeline.FutureTime(due, TimeSpan.FromSeconds(-1), after, TimeZoneInfo.Utc) == null &&
            Timeline.FutureTime(due, TimeSpan.FromDays(1), after, TimeZoneInfo.Utc) == null,
            "The empty picker sentinel and an invalid time must not roll into an adjacent day.");
        That(choices.Length == 2 && choices[0].Title == "+1 hour" && choices[0].At == new DateTime(2027, 1, 1, 0, 45, 0) &&
              choices[1].Title == "+1 day" && choices[1].At == new DateTime(2027, 1, 1, 23, 45, 0),
            "Both shortcuts start at the scheduled minute and cross the year boundary.");

        var defaults = Timeline.SendTimes(now).ToArray();
        foreach (DateTime? original in new DateTime?[] { null, now.AddDays(-2) })
            That(Timeline.SendChoices(now, original, after, TimeZoneInfo.Utc).Select(c => (c.Title, c.At)).SequenceEqual(defaults),
                "Drafts and long-overdue sends keep the usual choices.");
        var overdue = new DateTime(2026, 12, 28, 9, 1, 0);
        var late = Timeline.SendChoices(now, overdue, after, TimeZoneInfo.Utc).ToArray();
        That(late[0].Title == "+1 day" && late[0].At == overdue.AddDays(1) && late.All(c => c.Title != "+1 hour"),
            "Only the relative time beyond the lead window is available.");

        var zone = TimeZoneInfo.FindSystemTimeZoneById(OperatingSystem.IsWindows() ? "Pacific Standard Time" : "America/Los_Angeles");
        foreach (var transition in new[] { new DateTime(2026, 3, 8, 2, 30, 0), new DateTime(2026, 11, 1, 1, 30, 0) })
        {
            var before = transition.AddDays(-2);
            That(!Timeline.SendChoices(before, transition.AddHours(-1), 0, zone).Any(c => c.Title == "+1 hour") &&
                  !Timeline.SendChoices(before, transition.AddDays(-1), 0, zone).Any(c => c.Title == "+1 day"),
                "Neither shortcut offers a skipped or repeated local minute.");
        }
        var morning = new DateTime(2026, 3, 7, 8, 15, 0);
        var next = Timeline.SendChoices(morning, morning, 0, zone).Single(c => c.Title == "+1 day");
        That(next.At == morning.AddDays(1) &&
              next.Seconds == new DateTimeOffset(2026, 3, 8, 8, 15, 0, TimeSpan.FromHours(-7)).ToUnixTimeSeconds(),
            "Tomorrow keeps the local time across the spring clock change.");
        return Task.CompletedTask;
    }

    private static Task ReplyClocks()
    {
        var key = new ThreadKey("work", "thread");
        var immediate = Queued with { ThreadId = key.ThreadId, DoneAfterSend = true };
        var scheduled = immediate with { DraftId = "d2", Ticket = "two", Due = Start + 86400, DoneAfterSend = false };
        var other = immediate with { AccountId = "personal" };
        var personal = new ThreadKey(other.AccountId, key.ThreadId);
        var index = Outgoing.ReaderReplies([immediate, scheduled, other], _ => "soon", Start);
        That(index.Count == 2 && index.ContainsKey(key) && index.ContainsKey(personal) && index[key].Item == null,
            "Multiple queued replies share a clock even when no single reply can be edited");
        index = Outgoing.ReaderReplies([scheduled, other], _ => "soon", Start);
        That(index.ContainsKey(key), "Undoing Send & Done leaves the scheduled reply marked");
        index = Outgoing.ReaderReplies([other], _ => "soon", Start);
        That(!index.ContainsKey(key) && index.ContainsKey(personal), "Canceling the last reply clears only its mailbox");
        That(Outgoing.ReaderReplies([immediate], _ => "soon", immediate.Due).ContainsKey(key),
            "An immediate send stays marked until its state changes");
        That(Outgoing.ReaderReplies([Queued, immediate with { ThreadId = "" }, immediate with { ThreadId = " " },
            immediate with { AccountId = "" }, immediate with { AccountId = " " }], _ => "soon", Start).Count == 0,
            "Missing thread or mailbox IDs cannot mark a conversation");
        foreach (var state in new[] { "sending", "submitted", "failed", "uncertain", "canceled", "unknown" })
            That(Outgoing.ReaderReplies([immediate with { State = state }], _ => "soon", Start).Count == 0,
                "Only queued replies mark a conversation");
        return Task.CompletedTask;
    }

    private static Task ReaderReplies()
    {
        var key = new ThreadKey("work", "thread");
        var reply = Queued with { ThreadId = key.ThreadId, ToPreview = Letter.To, Due = Start + 3600, DoneAfterSend = true };
        Outgoing? Target(params Outgoing[] items) => Outgoing.ReaderReplies(items, _ => "soon", Start).GetValueOrDefault(key).Item;
        var second = reply with { DraftId = "d2", Ticket = "two", DoneAfterSend = false };
        That(Target(reply, reply with { AccountId = "personal" }, second with { ThreadId = "other" }) == reply,
            "Identical times and recipients in other threads or accounts do not change the target");
        That(Target(reply, second) == null && Target(reply, reply) == null &&
            Target(reply, reply with { ThreadId = "other" }) == null, "Mixed filing groups and duplicate drafts keep Open Outbox");
        foreach (var state in new[] { "sending", "failed", "uncertain", "unknown" })
            That(Target(reply, second with { State = state }) == null, "A second pending delivery keeps Open Outbox");
        foreach (var row in new[] { reply with { Ticket = " " }, reply with { DraftId = "" }, reply with { Due = Start },
            reply with { Due = long.MaxValue }, reply with { ToPreview = null }, reply with { ToPreview = " " } })
            That(Outgoing.ReaderReplies([row], _ => "soon", Start)[key].Item == null, "An unsafe reply retains its summary only");
        var moved = reply with { Ticket = "replacement" };
        That(Target(moved) == moved && Target(moved) != reply && Target(reply with { State = "sending" }) == null,
            "A refresh invalidates the old button even when the displayed summary is unchanged");
        return Task.CompletedTask;
    }

    private static async Task ReaderRecovery()
    {
        var reply = Queued with { ThreadId = Letter.ThreadId, ToPreview = Letter.To };
        var saved = Letter;
        string sender = "alias@work.example";
        var engine = new Recorder(new Script().On("openDraft", _ => saved).On("identity", _ => sender));
        await using var mail = new Mail(engine);
        bool here = false;
        Task<string?> Restore() => reply.RestoredSender(mail, Letter, () => here);
        That(await Restore() == null, "Leaving before the cancellation returns never opens a draft");
        here = true;
        foreach (var wrong in new[] { Letter with { ThreadId = "other" }, Letter with { AccountId = "personal" }, Letter with { Id = "other" } })
            That(await reply.RestoredSender(mail, wrong, () => here) == null, "A mismatched withdrawal is never opened");
        That(engine.Calls.Length == 0, "No reads for another visit or another draft");
        foreach (var step in new[] { "openDraft", "identity" })
        {
            here = true;
            engine.Before = op => { if (op == step) here = false; };
            That(await Restore() == null, "Leaving during " + step + " invalidates the editor");
        }
        That(engine.Count("identity") == 1, "A stale draft read stops before the sender lookup");
        engine.Before = null;
        here = true;
        saved = Letter with { Revision = Letter.Revision + 1 };
        await Fails("changed", Restore);
        saved = Letter with { ThreadId = "other" };
        That(await Restore() == null, "A different saved reply cannot replace the withdrawn one");
        saved = Letter;
        var alias = await Restore();
        That(alias == sender, "Keep the draft's original alias");
        sender = "primary@work.example";
        await Fails("wrongAccount", () => DraftSession.Open(mail, Letter, true, alias));
        That(engine.Calls.All(c => c.Op is "openDraft" or "identity"), "Recovery never writes or requeues a draft");
    }

    private static async Task Rescheduled()
    {
        const long until = Start + 86_400;
        var waiting = Queued with { ThreadId = "thread", DoneAfterSend = true };
        var engine = new Recorder(new Script().On("rescheduleSend", r => waiting with
        {
            Due = r.GetProperty("until").GetInt64(), Ticket = "ticket-2"
        }).On("cancelSend", _ => Letter));
        await using var mail = new Mail(engine);
        var undo = new SendUndo(mail, waiting, Letter, () => Start);
        var moved = await mail.RescheduleSend(waiting, until);
        That(moved == waiting with { Due = until, Ticket = "ticket-2" } && moved.State == "queued" && moved.FilingNote == "Done after sending",
            "The same message stays queued for the new time, with its Done choice and a new ticket");
        That(engine.Calls.Single().Request.GetRawText() ==
            $$"""{"op":"rescheduleSend","accountId":"work","draftId":"d1","ticket":"ticket-1","until":{{until}}}""",
            "One request names the account, draft, ticket and time, and nothing is withdrawn or queued again");
        That(undo.Matches(waiting) && !undo.Matches(moved), "The Undo of the earlier ticket doesn't claim the moved send");
        var restored = await new SendUndo(mail, moved, Letter, () => Start).Withdraw();
        var withdrawal = engine.Calls.Last();
        That(restored.Matches(Letter) && withdrawal.Op == "cancelSend" && withdrawal.Request.GetProperty("ticket").GetString() == "ticket-2",
            "Taking the moved send back names its new ticket");

        engine.Clear();
        foreach (var ticket in new[] { "", " " })
            await Fails("conflict", () => mail.RescheduleSend(waiting with { Ticket = ticket }, until));
        That(engine.Calls.Length == 0, "A send without a ticket is never moved");

        var other = new Recorder(new Script().On("rescheduleSend", _ => waiting with { DraftId = "d2", Ticket = "ticket-2" }));
        await using var wrong = new Mail(other);
        await Fails("wrongAccount", () => wrong.RescheduleSend(waiting, until));
        other = new Recorder(new Script().On("rescheduleSend", _ => waiting with { AccountId = "personal", Ticket = "ticket-2" }));
        await using var elsewhere = new Mail(other);
        await Fails("wrongAccount", () => elsewhere.RescheduleSend(waiting, until));

        foreach (var answer in new[]
        {
            moved with { Ticket = waiting.Ticket }, moved with { Ticket = " " }, moved with { Due = until + 1 },
            moved with { State = "sending" }, moved with { ThreadId = "another" }, moved with { DoneAfterSend = false }
        })
        {
            await using var invalid = new Mail(new Recorder(new Script().On("rescheduleSend", _ => answer)));
            await Fails("internal", () => invalid.RescheduleSend(waiting, until));
        }
    }

    private static async Task StaleReschedule()
    {
        var current = Queued with { Due = Start + 3600 };
        var first = current;
        int issued = 1;
        var engine = new Recorder(new Script().On("rescheduleSend", r =>
        {
            if (r.GetProperty("ticket").GetString() != current.Ticket) throw new MailException("conflict");
            return current = current with { Due = r.GetProperty("until").GetInt64(), Ticket = $"ticket-{++issued}" };
        }).On("outbox", _ => new[] { current }));
        await using var mail = new Mail(engine);
        var moved = await mail.RescheduleSend(first, Start + 7200);
        That(moved is { Ticket: "ticket-2", Due: Start + 7200 }, "The first change gets the next ticket");
        await Fails("conflict", () => mail.RescheduleSend(first, Start + 9000));
        That((await mail.Outbox()).Single() == moved, "A refused change leaves the message queued for the time of its current ticket");
        That(engine.Count("rescheduleSend") == 2 && engine.Calls.All(c => c.Op is "rescheduleSend" or "outbox"),
            "A stale ticket is asked once, and nothing is withdrawn, queued or sent because of it");
        var again = await mail.RescheduleSend(moved, Start + 9000);
        That(again is { Ticket: "ticket-3", Due: Start + 9000 } && (await mail.Outbox()).Single() == again, "The current ticket still moves it");
    }

    // A scheduled reply moves to a later time without leaving the queue, and only its current ticket can move or withdraw it.
    internal static async Task RescheduledSample()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        long now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        var reply = await mail.Compose("work", ComposeMode.Reply, "quote");
        var session = await DraftSession.Open(mail, reply with { To = "kim@client.example", Body = "Later", SendAt = now + 3600 }, false);
        var queued = await session.Queue(session.Current);
        store.Engine.Clear();

        var moved = await mail.RescheduleSend(queued, now + 7200);
        That(moved == queued with { Due = now + 7200, Ticket = moved.Ticket } && moved.State == "queued" &&
            !string.IsNullOrWhiteSpace(moved.Ticket) && moved.Ticket != queued.Ticket, "The same send waits for the new time under a new ticket");
        That((await mail.Outbox()).Single() == moved, "Outbox lists it once, with the new time");

        static async Task Refused(Func<Task> work)
        {
            try { await work(); }
            catch (MailException) { return; }
            throw new InvalidOperationException("Expected a refusal");
        }
        await Refused(() => mail.RescheduleSend(queued, now + 9000));
        await Refused(() => mail.RescheduleSend(moved, now + 5));
        await Fails("conflict", () => mail.CancelSend(queued));
        That((await mail.Outbox()).Single() == moved, "A stale ticket or a time that is too close changes nothing");
        That(store.Engine.Calls.All(c => c.Op is not ("queue" or "queueAndDone" or "tick")), "Changing the time sends and queues nothing");

        var restored = await mail.CancelSend(moved);
        That(restored.Id == moved.DraftId && restored.AccountId == "work" && (await mail.Outbox()).Length == 0,
            "The new ticket still returns the message to editing");
    }

    // Two replies wait, Undo takes back the later one, and the other is reopened from Outbox after changing folders.
    internal static async Task TwoAccounts()
    {
        foreach (bool scheduled in new[] { true, false })
        {
            await using var store = await Store.Sample();
            var mail = store.Mail;
            // Sample mail leaves only on a tick, so a held clock keeps a slow runner inside the undo window.
            long now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            async Task<(Outgoing Item, Draft Sent)> Send(string account, string thread)
            {
                var reply = await mail.Compose(account, ComposeMode.Reply, thread);
                var session = await DraftSession.Open(mail, reply with
                {
                    To = account == "work" ? "kim@client.example" : "lee@client.example",
                    Cc = "copy@client.example", Bcc = "hidden@client.example",
                    Body = "Reply from " + account, SendAt = scheduled ? now + 3600 : null
                }, false);
                var item = await session.Queue(session.Current);
                return (item, session.Current);
            }
            var (work, workSent) = await Send("work", "quote");
            var (personal, personalSent) = await Send("personal", "weekend");
            That(work.AccountId == "work" && personal.AccountId == "personal" && work.Ticket != personal.Ticket, "Each account has its own send");
            var summaries = Outgoing.ReplyNotices(await mail.Outbox(), _ => "soon");
            That(summaries.Count == 2 && summaries[new("work", "quote")] == "Reply queued · soon · To kim@client.example · From alex@northwind.example" &&
                summaries[new("personal", "weekend")] == "Reply queued · soon · To lee@client.example · From alex@harbor.example",
                "Reply notices show the queued recipient and sender for each mailbox and omit Cc and Bcc");
            var earlier = new SendUndo(mail, work, workSent, () => now);
            var latest = new SendUndo(mail, personal, personalSent, () => now);
            That(earlier.Offered && latest.Offered, "Both can be taken back");
            store.Engine.Clear();

            var draft = await latest.Withdraw();
            That(draft.Matches(personalSent), "Undo returns the later reply as sent, in its own account");
            That((await mail.Outbox()).Single() == work, "The other account's reply still waits under the same ticket");

            var editor = await DraftSession.Open(mail, draft, true);
            That(await editor.FlushForClose(() => true), "The restored reply closes when the folder changes");
            await mail.List(null, View.Sent);
            That((await mail.Outbox("personal")).Length == 0, "Nothing waits in the account that was undone");
            var listed = (await mail.Outbox("work")).Single();
            var restored = await mail.CancelSend(listed);
            That(restored.Matches(workSent) && (await mail.Outbox()).Length == 0, "Outbox returns the other reply as sent");
            That((await mail.OpenDraft("personal", personal.DraftId)).Matches(personalSent), "The first restored reply is still a draft");
            That(store.Engine.Calls.Where(c => c.Op == "cancelSend").Select(c => c.Request.GetProperty("ticket").GetString())
                .SequenceEqual([personal.Ticket, work.Ticket]), "Each withdrawal names its own ticket, once");
            That(store.Engine.Calls.All(c => c.Op is not ("queue" or "queueAndDone" or "tick")), "Restoring sends nothing");

            // The old Undo can't reach the same reply once it is queued again.
            var again = await mail.Queue(restored);
            await Fails("conflict", earlier.Withdraw);
            That(earlier.Late && !earlier.CanRetry && (await mail.Outbox()).Single() == again, "The new send stays queued");
        }
    }
}
