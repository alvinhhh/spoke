using System.Text;

namespace Spoke;

public sealed record Proposal(Draft Original, Suggestion Result, Message[] Thread)
{
    // Older libraries returned just the full text. Never infer the boundary from a signature-like line in the suggestion.
    public string Message => Result.Message ?? Result.Text;
    public string Retained => Result.Text.StartsWith(Message, StringComparison.Ordinal)
        ? Result.Text[Message.Length..] : throw new MailException("invalid");

    public static bool TooLong(string message) => message.EnumerateRunes().Skip(16_384).Any();
}

// One open composer. It alone decides what counts as an edit, so revisions follow the person typing and not control events.
// Access from the window dispatcher only.
public sealed class DraftSession(Mail mail, Draft draft, string sender, bool stored = false, bool isNew = false)
{
    private sealed record Field(Func<string> Read, Action<string> Write, Func<Draft, string> Get, Func<Draft, string, Draft> Set, bool Lines)
    {
        public string Shown { get; set; } = "";
    }

    private static readonly Attachment[] None = [];
    private readonly SemaphoreSlim writes = new(1);
    private readonly List<Field> fields = [];
    private sealed record AwaitingSave(Draft Sent, Draft? BeforeReview = null);
    private AwaitingSave? unconfirmed;
    private (Draft Source, string Id)? recovering;
    public string? RecoveryFailure { get; private set; }
    public bool RecoveryChanged => RecoveryFailure != null;
    public bool RecoveryPending => recovering.HasValue;
    private bool locked;

    // Read once from the engine. A draft removed elsewhere no longer has a sender to ask for.
    public string Sender => sender;
    public Draft Current { get; private set; } = draft;
    // New messages and forwards have no bound reply thread.
    public bool CanSendAndDone => Current.ThreadId != null;
    // Only for a draft that is known to have started as a new message, because it was just composed or the engine says so. A forward and a
    // reply that lost its thread look the same from here, so nothing is concluded from the text. A recovered copy is another draft.
    private readonly bool startedNew = isNew || draft.NewComposition;
    private bool IsNewMessage => startedNew && Current.Id == openedId && Current.AccountId == openedAccount && Current.ThreadId == null;
    // Offered while the addresses still need a correction, so that the command doesn't vanish without a reason.
    public bool OffersSeparateSend => IsNewMessage && SeparateSend.IsOffered(Current);
    public string? SeparateSendIssue => IsNewMessage ? SeparateSend.Issue(Current) : "Only a new message can be sent separately.";
    public bool CanSendSeparately => SeparateSendIssue == null;
    public string SendSeparatelyLabel => SendLabel() + " separately";
    // Another window can queue this draft separately and take it back, so any later answer may be the first to say so. It stays true for
    // a recovered copy, which has the same people in it.
    private bool wasSeparate = draft.WasSeparate;
    public bool NeedsGroupReview => wasSeparate && SeparateSend.IsGroup(Current);
    private readonly string openedId = draft.Id, openedTo = draft.To, openedCc = draft.Cc;
    private readonly string openedAccount = draft.AccountId;
    private readonly string? openedThread = draft.ThreadId;
    public string CloseLabel => Stored || Dirty ? "Save and close" : "Close";

    public string SendLabel(bool andDone = false) =>
        (Current.SendAt == null ? "Send" : "Schedule") + (andDone ? " & Done" : "");

    public static string? SendTimeIssue(Draft message, long now, int? undoSeconds)
    {
        if (message.SendAt <= now)
            return "The send time has passed. Choose a future send time or use Clear times.";
        if (message.RemindAt is not long reminder) return null;

        // The store's minimum for scheduled mail is independent of the Outbox Undo window.
        int delay = message.SendAt != null ? 10 : undoSeconds ?? Appearance.DefaultUndoSeconds;
        long due = Math.Max(message.SendAt ?? now, now + delay);
        if (reminder > due) return null;
        return message.SendAt == due
            ? "Choose a reminder after the scheduled send time."
            : $"Choose a reminder more than {delay} seconds from now.";
    }

    // A recovered copy has a new ID and may have lost its original delivery warnings.
    // Keep the confirmation for that copy, scheduled mail and any uncertain choice.
    public bool CanSendReplyDirectly(Draft requested, TrackingSettings? settings, DeliveryIssues issues) =>
        Current == requested && Current.Id == openedId && Current.AccountId == openedAccount
        && !string.IsNullOrEmpty(openedThread) && Current.ThreadId == openedThread
        && Current.To == openedTo && Current.Cc == openedCc
        && !RecoveryPending && !SendUncertain && !DiscardPending && !saveUnverified && !NeedsGroupReview
        && Current.SendAt == null && !string.IsNullOrWhiteSpace(Current.Subject)
        && !string.IsNullOrWhiteSpace(Current.To) && string.IsNullOrWhiteSpace(Current.Bcc)
        && settings is { Pixel: false, Receipt: false } && settings.AccountId == Current.AccountId
        && !issues.Drafts.Any(d => d.DraftId == Current.Id)
        && !issues.Uncertain.Any(d => d.DraftId == Current.Id)
        && !issues.Earlier.Any(d => d.DraftId == Current.Id);

    // Whether the engine has this draft at all. A new one starts at revision 0, but a stored one can have that revision too.
    public bool Stored { get; private set; } = stored || draft.Revision != 0;
    // The last revision that the engine confirmed, or the one a new draft started with.
    public long Saved { get; private set; } = draft.Revision;
    // Every write names it, so that a version this editor never showed is neither replaced, discarded nor sent.
    private long Expected => Stored ? Saved : Mail.NotStored;
    public bool Dirty => Saved < Current.Revision || unconfirmed != null;
    // A rejected discard can expose an edit in a different window. We must
    // keep the old revision as our write guard without claiming it is saved.
    private bool saveUnverified;
    public bool SavedInStore => Stored && !Dirty && !saveUnverified && !SendUncertain;

    private void ConfirmSaved(long revision) => (Stored, Saved, saveUnverified) = (true, revision, false);
    // A discard can be retried against the same revision. A send needs review in Outbox or Sent.
    public bool DiscardPending { get; private set; }
    public bool SendUncertain { get; private set; }
    public DraftTracking Tracking { get; } = new(mail, draft.AccountId, draft.Id);

    // Raised for every edit, however it was noticed. Autosave starts here.
    public event Action? Changed;
    // The stored draft changed elsewhere and these edits continue as a separate draft.
    public event Action? Copied;

    // With an address that was chosen for the draft (chosen), a draft that would send from another one doesn't open.
    public static async Task<DraftSession> Open(Mail mail, Draft draft, bool stored = false, string? chosen = null,
        bool isNew = false)
    {
        var sender = await mail.Identity(draft);
        var session = new DraftSession(mail, draft, sender, stored, isNew);
        session.VerifyChosen(chosen);
        return session;
    }

    public void VerifyChosen(string? chosen)
    {
        if (chosen != null && !sender.Equals(chosen, StringComparison.OrdinalIgnoreCase)) throw new MailException("wrongAccount");
    }

    public string FromLine(Account account)
    {
        if (account.Id != Current.AccountId) throw new MailException("wrongAccount");
        return sender.Equals(account.Email, StringComparison.OrdinalIgnoreCase) || account.Sample
            ? sender : $"{sender} · through {account.Email}";
    }

    // Whether the mailbox may no longer send from this draft's address. The draft keeps that address all the same.
    public async Task<bool> SenderGone(Account account)
    {
        if (!Stored) return false;
        if ((await mail.SenderOptions(account, Current.Id)).PreviousSender is not string previous) return false;
        return previous.Equals(sender, StringComparison.OrdinalIgnoreCase) ? true : throw new MailException("wrongAccount");
    }

    // Saves this draft, then copies exactly that version to a draft that sends from the primary address. This one stays.
    public async Task<Draft> CopyFromPrimary(Account account)
    {
        Draft? copy = null;
        var id = Current.Id;
        await Exclusive(async () =>
        {
            await Write();
            if (!Stored || Current.Id != id) throw new MailException("changed");
            copy = await mail.CopyFromPrimary(account, Current, sender, Saved);
        });
        return copy ?? throw new MailException("changed");
    }

    // Saves this draft, then keeps it beside the version from elsewhere. Saves wait until that is done. Null means that both are kept,
    // but this editor has newer text by now, so the answer must not replace it.
    public async Task<Draft?> KeepBoth()
    {
        Draft? kept = null;
        bool done = false;
        var id = Current.Id;
        await Exclusive(async () =>
        {
            await Write();
            if (!Stored || Current.Id != id) throw new MailException("changed");
            var saved = Current;
            var answer = await mail.KeepLocal(saved.AccountId, id);
            if (answer.AccountId != saved.AccountId) throw new MailException("wrongAccount");
            done = true;
            Capture();
            if (Current == saved) kept = answer;
        });
        return done ? kept : throw new MailException("changed");
    }

    public void Bind(Func<string> read, Action<string> write, Func<Draft, string> get, Func<Draft, string, Draft> set, bool lines = false)
    {
        var field = new Field(read, write, get, set, lines);
        fields.Add(field);
        Show(field);
    }

    private void Show(Field field)
    {
        field.Shown = Plain(field.Get(Current), field.Lines);
        field.Write(field.Shown);
    }

    // WinUI text boxes keep line breaks as \r. A single-line box drops everything after one.
    internal static string Plain(string text, bool lines = true)
    {
        text = text.Replace("\r\n", "\n").Replace('\r', '\n');
        return lines ? text : text.Replace('\n', ' ');
    }

    // Reads the controls. TextChanged arrives after the setter returns, for loaded text as well as for typing,
    // so only a difference from the text last shown is an edit.
    public void Capture()
    {
        if (locked) return;
        var next = Current;
        foreach (var field in fields)
        {
            var text = Plain(field.Read(), field.Lines);
            if (text == field.Shown) continue;
            field.Shown = text;
            next = field.Set(next, text);
        }
        Change(next);
    }

    // An edit made by a command. Controls follow the draft.
    public void Edit(Func<Draft, Draft> change)
    {
        Capture();
        if (locked) return;
        Change(change(Current));
        Refresh();
    }

    // Puts a snippet where the cursor is. The control inserts it, so its own undo takes it back.
    public void Insert(Snippet snippet, Action<string> put)
    {
        if (snippet.AccountId != Current.AccountId) throw new MailException("wrongAccount");
        put(snippet.Text.Replace('\n', '\r'));
        Capture();
    }

    private void Refresh()
    {
        foreach (var field in fields)
            if (Plain(field.Get(Current), field.Lines) != field.Shown) Show(field);
    }

    private void Change(Draft next)
    {
        if (next with { Revision = 0, Attachments = None } == Current with { Revision = 0, Attachments = None } &&
            next.Attachments.SequenceEqual(Current.Attachments)) return;
        Current = next with { Revision = checked(Current.Revision + 1) };
        Changed?.Invoke();
    }

    // Files were chosen for this draft and are not all in it yet. Until then it can't be sent, closed or discarded.
    private CancellationTokenSource? adding;
    public bool Attaching => adding != null;
    // Remains current through the caller's cleanup, even after cancellation releases the draft.
    public long FileBatch { get; private set; }

    // Adds the files one by one and reports those that are still missing before each. A read that hangs can't be stopped
    // for certain, so canceling leaves it behind and ignores what it returns. Files that were already added stay.
    public async Task<AddedFiles> AddFiles(Func<Task<IncomingFile[]>> choose, Action<long, IncomingFile[]>? reading = null)
    {
        if (locked) throw new MailException("changed");
        if (Attaching) throw new MailException("attaching");
        var batch = ++FileBatch;
        // Not disposed, because an abandoned read may still use the token.
        var source = adding = new CancellationTokenSource();
        var ct = source.Token;
        IncomingFile[] left = [];
        try
        {
            left = await choose().WaitAsync(ct);
            while (left is [var next, ..])
            {
                ct.ThrowIfCancellationRequested();
                reading?.Invoke(batch, left);
                // Refuse a file that is too large before reading it.
                Attachments.Check(Current, await Task.Run(() => next.Size(ct), ct).WaitAsync(ct));
                var data = await Task.Run(async () =>
                {
                    await using var input = await next.Open(ct);
                    return await Attachments.Read(input, ct);
                }, ct).WaitAsync(ct);
                // The answer can arrive just before the cancellation does.
                ct.ThrowIfCancellationRequested();
                Attach(new(next.Name, next.Type, data));
                left = left[1..];
            }
            return new([]);
        }
        catch (Exception) when (ct.IsCancellationRequested) { return new(left); }
        catch (Exception e) when (left.Length > 0) { return new(left, e); }
        finally { if (adding == source) adding = null; }
    }

    public void CancelAttaching(long batch)
    {
        if (FileBatch == batch) CancelAttaching();
    }

    public void CancelAttaching()
    {
        var source = adding;
        adding = null;
        // The system's own cancellation must not hold up the window.
        _ = source?.CancelAsync();
    }

    public void Attach(Attachment file)
    {
        if (locked) throw new MailException("changed");
        Attachments.Check(Current, Attachments.Size(file));
        Edit(d => d with { Attachments = [.. d.Attachments, file] });
    }

    public Task Flush() => Exclusive(Write);

    // An untouched new draft is stored only when asked for.
    public Task Save() => Exclusive(() =>
    {
        if (!Stored && Current.Revision == 0) Current = Current with { Revision = 1 };
        return Write();
    });

    private async Task Exclusive(Func<Task> work)
    {
        Capture();
        await writes.WaitAsync();
        try
        {
            // A save that waited behind Queue or Discard must not bring the draft back.
            if (DiscardPending) throw new MailException("storage");
            if (!locked) await work();
        }
        finally { writes.Release(); }
    }

    // A save can reach the store without its answer reaching the editor. Don't replay an undone
    // edit or fork a copy on retry. Only the exact version we sent can advance the expected revision.
    private async Task<bool> CheckLastSave(bool discarding = false)
    {
        if (unconfirmed is not { } attempt) return false;
        var sent = attempt.Sent;
        bool confirmed = false;
        try
        {
            var found = await mail.OpenDraft(sent.AccountId, sent.Id);
            if (found.AccountId != sent.AccountId || found.Id != sent.Id) throw new MailException("wrongAccount");
            wasSeparate |= found.WasSeparate;
            if (found.Matches(sent))
            {
                ConfirmSaved(sent.Revision);
                confirmed = true;
                if (attempt.BeforeReview is Draft before)
                {
                    Capture();
                    if (Current == before)
                    {
                        Current = sent;
                        Refresh();
                    }
                    else
                    {
                        // Typing during a review takes precedence over the committed suggestion.
                        Current = Current with { Revision = Math.Max(Current.Revision, checked(sent.Revision + 1)) };
                    }
                }
            }
            else if (discarding && !Stored)
                throw new MailException("conflict");
        }
        // A normal save can recover newer local edits after a conflict. For discard only
        // a missing item proves that there is nothing to remove, even for a first save.
        catch (MailException e) when (e.Code == "unavailable" || !discarding && e.Code == "conflict") { }
        unconfirmed = null;
        return confirmed;
    }

    private async Task Write()
    {
        if (RecoveryChanged) throw new MailException("conflict");
        await CheckLastSave();
        bool copied = recovering.HasValue;
        if (recovering is { } pending) await Copy(pending.Source);
        while (true)
        {
            // A control may have changed while we waited for another writer, a save or a copy.
            // Its TextChanged can arrive after the caller has already closed the editor.
            Capture();
            if (!Dirty) return;
            var sent = Current;
            try
            {
                var answer = await mail.Save(sent, Expected);
                if (!answer.Matches(sent))
                    throw new MailException("internal");
                wasSeparate |= answer.WasSeparate;
                ConfirmSaved(answer.Revision);
            }
            // Conflict means a newer version is stored. WrongAccount means the draft was removed elsewhere.
            catch (MailException e) when (e.Code is "conflict" or "wrongAccount")
            {
                if (copied) throw;
                copied = true;
                await Copy(sent);
            }
            catch
            {
                unconfirmed = new(sent);
                throw;
            }
        }
    }

    // Keep both versions. The other one stays where it is, and these edits get their own encrypted draft.
    private async Task Copy(Draft mine)
    {
        var request = recovering ??= (mine, Guid.NewGuid().ToString("N"));
        Draft fresh;
        try { fresh = await mail.RecoverDraft(request.Source, sender, request.Id); }
        catch (MailException e) when (e.Code is "conflict" or "invalid" or "tooLarge")
        {
            // A permanent refusal needs a decision. Never fork another copy on a timer.
            RecoveryFailure = e.Code;
            throw;
        }
        recovering = null;
        wasSeparate |= fresh.WasSeparate;
        // The editor may still be taking input while the copy is being saved.
        // Retain every later edit and write it against the new first revision.
        Current = Current with
        {
            Id = fresh.Id,
            ThreadId = fresh.ThreadId,
            NewComposition = fresh.NewComposition,
            Revision = Current.Revision == mine.Revision ? fresh.Revision : fresh.Revision + 1,
            SendAt = Current.SendAt == mine.SendAt ? null : Current.SendAt,
            RemindAt = Current.RemindAt == mine.RemindAt ? null : Current.RemindAt
        };
        ConfirmSaved(fresh.Revision);
        Tracking.Move(fresh.Id);
        Copied?.Invoke();
    }

    public Task SaveSeparateCopy() => Exclusive(async () =>
    {
        if (!RecoveryChanged) throw new MailException("changed");
        RecoveryFailure = null;
        recovering = null;
        await Copy(Current);
        await Write();
    });

    public static Task<Draft> Recreate(Mail mail, Draft lost, string sender, string? recoveryId = null) =>
        mail.RecoverDraft(lost, sender, recoveryId);

    // The provider can lose the draft after the delivery report was read. A normal send
    // confirmation never authorizes that case. Ask once about the exact version refused.
    // Done and separate copies belong only to this attempt and its reviewed retry, never to the draft.
    // One message to everyone, after the draft was queued separately, is another such question. groupConfirmed means that the send
    // confirmation already asked it. Each is asked once, and an answer covers only the exact version it was asked about.
    public async Task<Outgoing?> QueueWithMissingReview(Draft confirmed, TrackingSettings? asks, bool missing,
        Func<Draft, Task<bool>> confirmMissing, bool sendAndDone = false, int? undoSeconds = null,
        bool separately = false, bool groupConfirmed = false, Func<Draft, Task<bool>>? confirmGroup = null)
    {
        CheckOperation(asks, sendAndDone, separately);
        bool missingConfirmed = false, askGroup = false;
        while (true)
        {
            if (missing || askGroup)
            {
                Capture();
                if (Current != confirmed || Tracking.Current != asks) throw new MailException("changed");
                if (!await (missing ? confirmMissing : confirmGroup!)(confirmed)) return null;
                if (missing) missingConfirmed = true;
                else groupConfirmed = true;
            }
            Draft? refused = null;
            try
            {
                return await QueueCore(confirmed, asks, missingConfirmed, d => refused = d, sendAndDone, undoSeconds, separately, groupConfirmed);
            }
            catch (MailException e) when (refused != null && (e.Code == "draftMissing" ? !missingConfirmed
                : e.Code == "groupConfirmationRequired" && !separately && !groupConfirmed && confirmGroup != null))
            {
                confirmed = refused!;
                missing = e.Code == "draftMissing";
                askGroup = !missing;
            }
        }
    }

    // Separate copies are only made with the delivery choices that the confirmation named, so those have to be known.
    private void CheckOperation(TrackingSettings? asks, bool sendAndDone, bool separately)
    {
        if (sendAndDone && !CanSendAndDone || separately && (sendAndDone || asks == null || !CanSendSeparately))
            throw new MailException("invalid");
    }

    // The confirmation named this exact draft, and what it asks for if that was known. Send nothing else.
    public Task<Outgoing> Queue(Draft confirmed, TrackingSettings? asks = null, bool acknowledgeMissing = false) =>
        QueueCore(confirmed, asks, acknowledgeMissing, null, false);

    public Task<Outgoing> QueueAndDone(Draft confirmed, TrackingSettings? asks = null, bool acknowledgeMissing = false) =>
        QueueCore(confirmed, asks, acknowledgeMissing, null, true);

    private Task<Outgoing> QueueCore(Draft confirmed, TrackingSettings? asks, bool acknowledgeMissing,
        Action<Draft>? onRefused, bool sendAndDone, int? undoSeconds = null, bool separately = false,
        bool acknowledgeGroup = false) => Finish(async () =>
    {
        if (Current != confirmed) throw new MailException("changed");
        CheckOperation(asks, sendAndDone, separately);
        Attachments.Check(Current);
        if (!Stored && Current.Revision == 0) Current = Current with { Revision = 1 };
        // Neither approval can follow even a first-save revision change.
        var reviewed = acknowledgeMissing || acknowledgeGroup ? confirmed : Current;
        await Write();
        if (Current != reviewed) throw new MailException("changed");
        // The engine takes the choices it has stored, so an unsaved one stops here.
        await Tracking.Flush();
        if ((asks != null || acknowledgeMissing) && Tracking.Current != asks) throw new MailException("changed");
        // Saving or reviewing a missing draft can take us past the chosen time.
        if (SendTimeIssue(Current, DateTimeOffset.UtcNow.ToUnixTimeSeconds(), undoSeconds) != null)
            throw new MailException("invalid");
        try
        {
            // The save may have been the first to say that the draft was queued separately.
            if (!separately && !acknowledgeGroup && NeedsGroupReview) throw new MailException("groupConfirmationRequired");
            var outgoing = separately
                ? await mail.QueueSeparately(Current, Sender, SeparateSend.Recipients(Current)!.Length, asks!, Expected, acknowledgeMissing, undoSeconds)
                : sendAndDone
                ? await mail.QueueAndDone(Current, Sender, Expected, acknowledgeMissing, undoSeconds, acknowledgeGroup)
                : await mail.Queue(Current, Sender, Expected, acknowledgeMissing, undoSeconds, acknowledgeGroup);
            if (outgoing.AccountId != Current.AccountId || outgoing.DraftId != Current.Id)
                throw new MailException("internal");
            return outgoing;
        }
        catch (MailException e) when (e.Code is "draftMissing" or "groupConfirmationRequired")
        {
            if (e.Code == "groupConfirmationRequired") wasSeparate = true;
            // Finish unlocks the editor and captures pending typing before the caller gets the error.
            onRefused?.Invoke(reviewed);
            throw;
        }
        catch (Exception e) when (e is not MailException { Code: "invalid" or "conflict" or "wrongAccount" or
            "senderUnavailable" or "tooLarge" or "originalGone" or "originalChanged" or "emptyReply" or "deliveryChanged" })
        {
            // A lost answer may mean the message is already on its way. The outbox has no revision,
            // and a withdrawn and requeued draft can have another ticket. Never infer our send from its ID.
            if (await StillEditable()) throw;
            SendUncertain = true;
            throw new MailException("uncertain");
        }
    });

    private async Task<bool> StillEditable()
    {
        try { return (await mail.OpenDraft(Current.AccountId, Current.Id)).Matches(Current); }
        catch { return false; }
    }

    // Only the unsaved changes are abandoned. Neither draft is safe to remove by ID.
    public Task DropLocalEdits(Draft confirmed) => Finish(() =>
    {
        if (!RecoveryPending || Current != confirmed) throw new MailException("changed");
        return Task.FromResult(true);
    });

    public Task Discard() => Finish(async () =>
    {
        if (RecoveryPending) throw new MailException(RecoveryFailure ?? "changed");
        await CheckLastSave(discarding: true);
        if (!Stored) return true;
        // A failed save may have left our previous version intact. Discard
        // names only our acknowledged revision, never the one read by ID.
        saveUnverified = true;
        try { await mail.Discard(Current.AccountId, Current.Id, Expected); }
        catch
        {
            // A newer version stays. A missing draft also confirms a discard whose reply was lost.
            // If even the read failed, no save may turn the deletion into a recovery copy.
            bool gone;
            try { gone = await Gone(); }
            catch
            {
                DiscardPending = true;
                throw new MailException("storage");
            }
            if (!gone) throw;
        }
        return true;
    }, discard: true);

    private async Task<bool> Gone()
    {
        try
        {
            var found = await mail.OpenDraft(Current.AccountId, Current.Id);
            if (found.AccountId != Current.AccountId || found.Id != Current.Id) throw new MailException("wrongAccount");
            saveUnverified = !found.Matches(Current);
        }
        catch (MailException e) when (e.Code is "unavailable" or "conflict") { return e.Code == "unavailable"; }
        return false;
    }

    // Late control events must not write to a draft that has been queued or discarded.
    private async Task<T> Finish<T>(Func<Task<T>> work, bool discard = false)
    {
        Capture();
        if (locked && !(discard && DiscardPending)) throw new MailException("changed");
        if (Attaching) throw new MailException("attaching");
        DiscardPending = false;
        // The pane is disabled at confirmation. Freeze its current contents
        // before waiting behind an autosave, including any pending TextChanged.
        var original = Current;
        locked = Tracking.Locked = true;
        await writes.WaitAsync();
        try
        {
            // An in-flight Apply can commit a new revision of this draft. Discard follows our own
            // acknowledged revision, never a recovery copy. Send still requires the full confirmation.
            if (discard ? Current.Id != original.Id || Current.AccountId != original.AccountId : Current != original)
                throw new MailException("changed");
            return await work();
        }
        catch
        {
            if (!DiscardPending && !SendUncertain)
            {
                locked = Tracking.Locked = false;
                Capture();
            }
            throw;
        }
        finally { writes.Release(); }
    }

    public async Task<Proposal> Suggest(string instruction, CancellationToken ct)
    {
        await Flush();
        var original = Current;
        var thread = await Thread(original, ct);
        var result = await mail.Suggest(original, instruction, ct);
        Review.Sources(result, thread);
        return new(original, result, thread);
    }

    private async Task<Message[]> Thread(Draft source, CancellationToken ct) =>
        source.ThreadId is string id ? await mail.Thread(new(source.AccountId, id), ct) : [];

    public async Task<bool> IsCurrent(Proposal proposal, CancellationToken ct)
    {
        var latest = await Thread(proposal.Original, ct);
        Capture();
        return Review.CanApply(proposal.Original, Current, proposal.Result, proposal.Thread, latest,
            DateTimeOffset.UtcNow.ToUnixTimeSeconds());
    }

    // The engine checks the saved revision and conversation. Also check the controls on both sides of the call.
    public async Task<ModelWarning[]> SuggestionWarnings(Proposal proposal, string message, CancellationToken ct)
    {
        void Check()
        {
            ct.ThrowIfCancellationRequested();
            Capture();
            if (locked || Current != proposal.Original) throw new MailException("changed");
        }
        Check();
        if (proposal.Result.ProposalId is not string id || Proposal.TooLong(message)) throw new MailException("invalid");
        var warnings = await mail.SuggestionWarnings(proposal.Original, id, message, ct);
        Check();
        return warnings;
    }

    // Replaces only the message text. Returns false, leaving the draft alone, if it or its thread moved on.
    public async Task<bool> Apply(Proposal proposal, string? editedBody, CancellationToken ct)
    {
        await writes.WaitAsync(ct);
        try
        {
            if (locked) return false;
            await Write();
            if (locked || !await IsCurrent(proposal, ct) || locked) return false;
            var original = proposal.Original;
            var retained = proposal.Retained;
            var body = editedBody == null ? proposal.Result.Text : editedBody + retained;
            if (proposal.Result.ProposalId is string id)
            {
                Draft applied;
                try { applied = await mail.ApplySuggestion(original, id, editedBody, Expected); }
                catch (MailException e) when (e.Code is "conflict" or "invalid" or "suggestionsOff" or "unavailable") { return false; }
                catch (Exception e) when (e is not (ObjectDisposedException or OperationCanceledException or MailException { Code: "wrongAccount" }))
                {
                    // Applying a suggestion is a write. Never submit it again after a lost
                    // acknowledgment, and never adopt a different revision or message.
                    var expected = original with { Revision = checked(original.Revision + 1), Body = body };
                    unconfirmed = new(expected, original);
                    try
                    {
                        if (!await CheckLastSave()) throw;
                        if (!locked && Current != expected) await Write();
                        return !locked && Current == expected;
                    }
                    finally
                    {
                        if (!locked && unconfirmed != null) Changed?.Invoke();
                    }
                }
                if (applied.Id != original.Id || applied.AccountId != original.AccountId) throw new MailException("wrongAccount");
                if (applied.Revision <= original.Revision ||
                    !applied.Matches(original with { Body = applied.Body, Revision = applied.Revision })) throw new MailException("internal");
                // The result is stored, so this is what the next save follows.
                ConfirmSaved(applied.Revision);
                Capture();
                if (Current != original)
                {
                    // Typed while the engine worked. Save these edits over its result.
                    Current = Current with { Revision = Math.Max(Current.Revision, applied.Revision + 1) };
                    if (!locked) await Write();
                    return false;
                }
                Current = original with { Body = applied.Body, Revision = applied.Revision };
                if (locked)
                {
                    Refresh();
                    return false;
                }
                // The engine placed this edit above the original signature and history. A second save of the edit alone would erase them.
                if (proposal.Result.Message != null) body = applied.Body;
            }
            // Older proposals were reviewed and edited as a single, complete body.
            Change(Current with { Body = body });
            Refresh();
            await Write();
            return true;
        }
        finally { writes.Release(); }
    }

    public async Task Reject(Proposal proposal)
    {
        if (proposal.Result.ProposalId is not string id) return;
        try { await mail.CancelSuggestion(proposal.Original.AccountId, id); }
        catch (MailException) { }
    }

    // A model check consumes the proposal but does not save it. Keep normal editing and autosave
    // live while it runs, then compare the controls again before replacing just the reviewed body.
    public Task<bool> ApplyModel(Mail.Endpoints endpoints, Draft original, ModelProposal proposal,
        string? message, CancellationToken ct) =>
        ApplyReview(original, proposal.Text, proposal.Message, message, ct, () => endpoints.Check(original, proposal, message, ct));

    public Task<bool> ApplyModel(Mail.ChatGptClient client, Draft original, ModelProposal proposal,
        string? message, CancellationToken ct) =>
        ApplyReview(original, proposal.Text, proposal.Message, message, ct, () => client.Check(original, proposal, message, ct));

    public Task<bool> ApplyDeviceModel(Mail.DeviceModelClient client, Draft original, DeviceModelProposal proposal,
        string? message, CancellationToken ct) =>
        ApplyReview(original, proposal.Text, proposal.Message, message, ct, () => client.Check(original, proposal, message, ct));

    private async Task<bool> ApplyReview(Draft original, string text, string suggested, string? message,
        CancellationToken ct, Func<Task<Draft>> check)
    {
        await writes.WaitAsync(ct);
        try
        {
            Capture();
            if (locked || Current != original) return false;
            if (!text.StartsWith(suggested, StringComparison.Ordinal)) return false;
            var expected = message == null ? text : message + text[suggested.Length..];
            var result = await check();
            Capture();
            if (locked || ct.IsCancellationRequested || Current != original || result.Body != expected ||
                result.Revision != checked(original.Revision + 1) || result with { Body = original.Body,
                    Revision = original.Revision, Attachments = original.Attachments } != original ||
                !result.Attachments.SequenceEqual(original.Attachments)) return false;
            Edit(d => d with { Body = result.Body });
            return true;
        }
        finally { writes.Release(); }
    }
}
