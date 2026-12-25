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
public sealed class DraftSession(Mail mail, Draft draft, string sender, bool stored = false)
{
    private sealed record Field(Func<string> Read, Action<string> Write, Func<Draft, string> Get, Func<Draft, string, Draft> Set, bool Lines)
    {
        public string Shown { get; set; } = "";
    }

    private static readonly Attachment[] None = [];
    private readonly SemaphoreSlim writes = new(1);
    private readonly List<Field> fields = [];
    private bool locked;

    // Read once from the engine. A draft removed elsewhere no longer has a sender to ask for.
    public string Sender => sender;
    public Draft Current { get; private set; } = draft;
    // Whether the engine has this draft at all. A new one starts at revision 0, but a stored one can have that revision too.
    public bool Stored { get; private set; } = stored || draft.Revision != 0;
    // The last revision that the engine confirmed, or the one a new draft started with.
    public long Saved { get; private set; } = draft.Revision;
    // Every write names it, so that a version this editor never showed is neither replaced, discarded nor sent.
    private long Expected => Stored ? Saved : Mail.NotStored;
    public bool Dirty => Saved < Current.Revision;
    public DraftTracking Tracking { get; } = new(mail, draft.AccountId, draft.Id);

    // Raised for every edit, however it was noticed. Autosave starts here.
    public event Action? Changed;
    // The stored draft changed elsewhere and these edits continue as a separate draft.
    public event Action? Copied;

    // With an address that was chosen for the draft (chosen), a draft that would send from another one doesn't open.
    public static async Task<DraftSession> Open(Mail mail, Draft draft, bool stored = false, string? chosen = null)
    {
        var sender = await mail.Identity(draft);
        var session = new DraftSession(mail, draft, sender, stored);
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

    public void Attach(Attachment file)
    {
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
            if (!locked) await work();
        }
        finally { writes.Release(); }
    }

    private async Task Write()
    {
        for (bool copied = false; Dirty;)
        {
            var sent = Current;
            try
            {
                var answer = await mail.Save(sent, Expected);
                if (!answer.Matches(sent))
                    throw new MailException("internal");
                (Stored, Saved) = (true, answer.Revision);
            }
            // Conflict means a newer version is stored. WrongAccount means the draft was removed elsewhere.
            catch (MailException e) when (!copied && e.Code is "conflict" or "wrongAccount")
            {
                copied = true;
                await Copy(sent);
            }
        }
    }

    // Keep both versions. The other one stays where it is, and these edits get their own encrypted draft.
    private async Task Copy(Draft mine)
    {
        var fresh = await mail.RecoverDraft(mine, sender);
        // The editor may still be taking input while the copy is being saved.
        // Retain every later edit and write it against the new first revision.
        Current = Current with
        {
            Id = fresh.Id,
            ThreadId = fresh.ThreadId,
            Revision = Current.Revision == mine.Revision ? fresh.Revision : fresh.Revision + 1,
            SendAt = Current.SendAt == mine.SendAt ? null : Current.SendAt,
            RemindAt = Current.RemindAt == mine.RemindAt ? null : Current.RemindAt
        };
        (Stored, Saved) = (true, fresh.Revision);
        Tracking.Move(fresh.Id);
        Copied?.Invoke();
    }

    public static Task<Draft> Recreate(Mail mail, Draft lost, string sender) => mail.RecoverDraft(lost, sender);

    // The confirmation named this exact draft, and what it asks for if that was known. Send nothing else.
    public Task<Outgoing> Queue(Draft confirmed, TrackingSettings? asks = null) => Finish(async () =>
    {
        if (Current != confirmed) throw new MailException("changed");
        Attachments.Check(Current);
        if (!Stored && Current.Revision == 0) Current = Current with { Revision = 1 };
        var id = Current.Id;
        await Write();
        if (Current.Id != id) throw new MailException("changed");
        // The engine takes the choices it has stored, so an unsaved one stops here.
        await Tracking.Flush();
        if (asks != null && Tracking.Current != asks) throw new MailException("changed");
        return await mail.Queue(Current, Sender, Expected);
    });

    public Task Discard() => Finish(async () =>
    {
        if (!Stored) return true;
        try { await mail.Discard(Current.AccountId, Current.Id, Expected); }
        // A newer version stays. One that was already removed elsewhere needs nothing more.
        catch (MailException e) when (e.Code == "conflict") { if (!await Gone()) throw; }
        return true;
    });

    private async Task<bool> Gone()
    {
        try { await mail.OpenDraft(Current.AccountId, Current.Id); }
        catch (MailException e) { return e.Code == "unavailable"; }
        return false;
    }

    // Late control events must not write to a draft that has been queued or discarded.
    private async Task<T> Finish<T>(Func<Task<T>> work)
    {
        Capture();
        await writes.WaitAsync();
        locked = Tracking.Locked = true;
        try { return await work(); }
        catch { locked = Tracking.Locked = false; throw; }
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
            await Write();
            if (locked || !await IsCurrent(proposal, ct)) return false;
            var original = proposal.Original;
            var retained = proposal.Retained;
            var body = editedBody == null ? proposal.Result.Text : editedBody + retained;
            if (proposal.Result.ProposalId is string id)
            {
                Draft applied;
                try { applied = await mail.ApplySuggestion(original, id, editedBody, Expected); }
                catch (MailException e) when (e.Code is "conflict" or "invalid" or "suggestionsOff" or "unavailable") { return false; }
                if (applied.Id != original.Id || applied.AccountId != original.AccountId) throw new MailException("wrongAccount");
                if (applied.Revision <= original.Revision ||
                    !applied.Matches(original with { Body = applied.Body, Revision = applied.Revision })) throw new MailException("internal");
                // The result is stored, so this is what the next save follows.
                (Stored, Saved) = (true, applied.Revision);
                Capture();
                if (Current != original)
                {
                    // Typed while the engine worked. Save these edits over its result.
                    Current = Current with { Revision = Math.Max(Current.Revision, applied.Revision + 1) };
                    await Write();
                    return false;
                }
                Current = original with { Body = applied.Body, Revision = applied.Revision };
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
            if (ct.IsCancellationRequested || Current != original || result.Body != expected ||
                result.Revision != checked(original.Revision + 1) || result with { Body = original.Body,
                    Revision = original.Revision, Attachments = original.Attachments } != original ||
                !result.Attachments.SequenceEqual(original.Attachments)) return false;
            Edit(d => d with { Body = result.Body });
            return true;
        }
        finally { writes.Release(); }
    }
}
