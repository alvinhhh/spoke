namespace Spoke;

public sealed record Proposal(Draft Original, Suggestion Result, Message[] Thread);

// One open composer. It alone decides what counts as an edit, so revisions follow the person typing and not control events.
// Access from the window dispatcher only.
public sealed class DraftSession(Mail mail, Draft draft, string sender)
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
    public long Saved { get; private set; } = draft.Revision;
    public bool Dirty => Saved < Current.Revision;
    public DraftTracking Tracking { get; } = new(mail, draft.AccountId, draft.Id);

    // Raised for every edit, however it was noticed. Autosave starts here.
    public event Action? Changed;
    // The stored draft changed elsewhere and these edits continue as a separate draft.
    public event Action? Copied;

    public static async Task<DraftSession> Open(Mail mail, Draft draft) => new(mail, draft, await mail.Identity(draft));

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
        if (Current.Revision == 0) Current = Current with { Revision = 1 };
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
                var stored = await mail.Save(sent);
                if (stored.Id != sent.Id || stored.AccountId != sent.AccountId || stored.Revision != sent.Revision)
                    throw new MailException("internal");
                Saved = stored.Revision;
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
        var fresh = await Blank(mail, mine, sender);
        Current = Current with { Id = fresh.Id, Revision = fresh.Revision + 1 };
        Saved = fresh.Revision;
        Tracking.Move(fresh.Id);
        Copied?.Invoke();
    }

    // Stores the text, files and sender of a removed or conflicting draft as a new one.
    public static async Task<Draft> Recreate(Mail mail, Draft lost, string sender)
    {
        var fresh = await Blank(mail, lost, sender);
        return await mail.Save(lost with { Id = fresh.Id, Revision = fresh.Revision + 1 });
    }

    private static async Task<Draft> Blank(Mail mail, Draft like, string sender)
    {
        var fresh = await mail.Compose(like.AccountId, like.ThreadId == null ? ComposeMode.New : ComposeMode.Reply, like.ThreadId, sender);
        return fresh.Id != like.Id && fresh.AccountId == like.AccountId && fresh.ThreadId == like.ThreadId
            ? fresh : throw new MailException("wrongAccount");
    }

    // The confirmation named this exact draft, and what it asks for if that was known. Send nothing else.
    public Task<Outgoing> Queue(Draft confirmed, TrackingSettings? asks = null) => Finish(async () =>
    {
        if (Current != confirmed) throw new MailException("changed");
        Attachments.Check(Current);
        if (Current.Revision == 0) Current = Current with { Revision = 1 };
        var id = Current.Id;
        await Write();
        if (Current.Id != id) throw new MailException("changed");
        // The engine takes the choices it has stored, so an unsaved one stops here.
        await Tracking.Flush();
        if (asks != null && Tracking.Current != asks) throw new MailException("changed");
        return await mail.Queue(Current, Sender);
    });

    public Task Discard() => Finish(async () =>
    {
        if (Saved > 0) await mail.Discard(Current.AccountId, Current.Id);
        return true;
    });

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

    // Replaces only the message text. Returns false, leaving the draft alone, if it or its thread moved on.
    public async Task<bool> Apply(Proposal proposal, string? editedBody, CancellationToken ct)
    {
        await writes.WaitAsync(ct);
        try
        {
            await Write();
            if (locked || !await IsCurrent(proposal, ct)) return false;
            var original = proposal.Original;
            var body = editedBody ?? proposal.Result.Text;
            if (proposal.Result.ProposalId is string id)
            {
                Draft applied;
                try { applied = await mail.ApplySuggestion(original, id, editedBody); }
                catch (MailException e) when (e.Code is "conflict" or "invalid" or "suggestionsOff" or "unavailable") { return false; }
                if (applied.Id != original.Id || applied.AccountId != original.AccountId) throw new MailException("wrongAccount");
                Capture();
                if (Current != original)
                {
                    // Typed while the engine worked. Its result may already be stored, so save these edits over it.
                    Current = Current with { Revision = Math.Max(Current.Revision, applied.Revision + 1) };
                    await Write();
                    return false;
                }
                Current = original with { Body = applied.Body, Revision = Math.Max(applied.Revision, original.Revision + 1) };
            }
            // The text that was reviewed is the text that gets stored, however the engine combined it.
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
