using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// The chatgpt op. docs/chatgpt-api.md explains every field. It takes no text of any kind. A sample mailbox sends only conversations
// built into the engine. Connected mailboxes use the endpoint op after the user reviews and approves each request.
public enum ChatGptExample { VenueBooking, InvoiceQuestion, HostileRequest }
public enum ChatGptGoal { Accept, Decline, AskForDetails }
public enum ChatGptStatus { Unavailable, NotConnected, Locked, Unreadable, SignedOut, PlanAccessMissing, Ready }
public enum ChatGptSignInPhase { Starting, Waiting, Completed, Failed, Cancelled }
public enum ChatGptDraftPhase { Running, Completed, Failed, Cancelled }
public enum ChatGptUsageState { Ready, Paused, CapReached, LimitReached, NotEligible, WaitUntil }
public enum ChatGptRecovery
{
    None, Retry, Unlock, Forget, SignIn, EnablePlanUsage, ManageUsage, AdjustControls, ChooseModel, ReviewAgain, Explain, Report
}

// Message is fixed text from Spoke. The reason, code and request ID in the reply are left out on purpose.
public sealed record ChatGptFailure(string Recovery, string Message, long? RetryAfterSeconds = null)
{
    // A step this version doesn't know is only explained.
    [JsonIgnore]
    public ChatGptRecovery Next => Enum.GetValues<ChatGptRecovery>()
        .Where(r => string.Equals(r.ToString(), Recovery, StringComparison.OrdinalIgnoreCase)).DefaultIfEmpty(ChatGptRecovery.Explain).First();
    public override string ToString() => nameof(ChatGptFailure);
}
public sealed record ChatGptUnavailable(string Reason, string[]? Pending);
public sealed record ChatGptIdentity(string Label, string Tag, string? Email, bool EmailVerified, string? Name)
{
    public override string ToString() => nameof(ChatGptIdentity);
}
public sealed record ChatGptSignIn(string Id, ChatGptSignInPhase Phase, long? ExpiresAt, bool ShowPlanWelcome, ChatGptFailure? Error)
{
    [JsonIgnore]
    public bool Running => Phase is ChatGptSignInPhase.Starting or ChatGptSignInPhase.Waiting;
}
public sealed record ChatGptModel(string Slug, string Name, bool Verified, string? ServedModel);
public sealed record ChatGptTokens(long InputTokens, long OutputTokens);
public sealed record ChatGptUsage(ChatGptUsageState State, long? WaitUntil, bool Paused, int MaxRequests, int RequestsStarted,
    ChatGptTokens? LastRequest, string? ManageUrl)
{
    // OpenAI's page for plan usage, or null if the address is on any other site.
    [JsonIgnore]
    public Uri? ManagePage => Mail.ChatGptClient.Site(ManageUrl, "chatgpt.com");

    // Why no request may start, or null.
    public ChatGptUsageState? Block(long now) => this switch
    {
        { State: ChatGptUsageState.Ready, Paused: false } => null,
        { Paused: true } => ChatGptUsageState.Paused,
        { State: ChatGptUsageState.WaitUntil } when (WaitUntil ?? 0) <= now => null,
        _ => State
    };
}
public sealed record ChatGptCost(string Summary);
public sealed record ChatGptPreview(string Id, long ExpiresAt, ChatGptExample Thread, ChatGptGoal Goal, string Model,
    string Destination, string Instructions, string Input, ChatGptCost Cost)
{
    public override string ToString() => nameof(ChatGptPreview);
}
public sealed record ChatGptDraft(string Id, ChatGptDraftPhase Phase, ChatGptExample Thread, ChatGptGoal Goal, string Model,
    string Delta, int Cursor, bool More, string? Text, ChatGptFailure? Error)
{
    public override string ToString() => nameof(ChatGptDraft);
}
public sealed record ChatGptState(string AccountId, ChatGptStatus Status, ChatGptUnavailable? Unavailable, ChatGptIdentity? Identity,
    ChatGptSignIn? SignIn, ChatGptModel[]? Models, ChatGptUsage? Usage, ChatGptPreview? Preview, ChatGptDraft? Draft,
    string? Revocation, ChatGptFailure? Error)
{
    // The models that passed the test message. Only these can write.
    [JsonIgnore]
    public ChatGptModel[] Tested => this is { Status: ChatGptStatus.Ready, Usage: not null, Error: null, Models: not null }
        && SignIn?.Running != true ? [.. Models.Where(m => m.Verified)] : [];
    public override string ToString() => nameof(ChatGptState);
}

public sealed record PlanIdentity(string Label, string Tag)
{
    public override string ToString() => nameof(PlanIdentity);
}
// One request from a draft in a connected mailbox, word for word. Sources run oldest first and match SourceIds one to one.
public sealed record PlanPreview(string RequestId, string AccountId, string? ThreadId, string DraftId, string Service, string Model,
    PlanIdentity Identity, string Cost, string Instructions, string Prompt, string[] SourceIds, ModelSource[] Sources,
    int Omitted, int Withheld, bool Shortened, long ExpiresAt)
{
    // A plan preview must never carry a second destination.
    public string? EndpointId { get; init; }
    public JsonElement? Endpoint { get; init; }
    public bool? Loopback { get; init; }
    internal bool Fits(Draft draft) => Service == "chatgpt" && EndpointId == null && Endpoint == null && Loopback == null &&
        RequestId is { Length: > 0 } && Model is { Length: > 0 } && Identity is { Label.Length: > 0, Tag.Length: > 0 } &&
        !string.IsNullOrWhiteSpace(Cost) && !string.IsNullOrWhiteSpace(Instructions) && !string.IsNullOrWhiteSpace(Prompt) &&
        ModelSource.Bound(draft, AccountId, DraftId, ThreadId, SourceIds, Sources);
    public override string ToString() => nameof(PlanPreview);
}

// The page can hold an ID token. It is null when nothing safe can be opened, and it must not be kept, shown or logged.
public sealed record ChatGptConnect(ChatGptState State, Uri? Page)
{
    public override string ToString() => nameof(ChatGptConnect);
}

public sealed partial class Mail
{
    public ChatGptClient ChatGpt(Account account) => ChatGptClient.Offered(account) ? new(this, account) : throw new MailException("denied");

    // Every call stays off the edit and sync lanes, because even reading the state can wait for the credential store.
    public sealed class ChatGptClient
    {
        private readonly Mail mail;
        private readonly string accountId;
        private readonly bool gmail;
        internal ChatGptClient(Mail mail, Account account) =>
            (this.mail, accountId, Sample, gmail) = (mail, account.Id, account.Sample, ModelEndpoint.GmailDirectOnly(account));

        // A sample mailbox has only the built-in examples, and a connected one only its own drafts.
        public bool Sample { get; }
        public static bool Offered(Account account) => account.Sample || Writes(account);
        // The same mailboxes that can use a cloud service.
        public static bool Writes(Account account) => !account.Sample && account.Kind != null;

        private sealed record SignInPage(string? Url);
        private sealed record PageReply(SignInPage? SignIn);

        // An https address on exactly this host, or null. The prefix ends the name of the host, so what follows it can't add
        // a user, a port or another site.
        internal static Uri? Site(string? address, string host) =>
            address != null && address.StartsWith($"https://{host}/", StringComparison.Ordinal) &&
            address.All(c => c is > ' ' and <= '~' and not ('\\' or '"' or '<' or '>')) && Uri.TryCreate(address, UriKind.Absolute, out var page) &&
            page is { Scheme: "https", IsDefaultPort: true, UserInfo: "" } && page.Host == host ? page : null;

        private static void Require(bool valid, string code = "internal")
        {
            if (!valid) throw new MailException(code);
        }

        private async Task<T> Send<T>(object request, CancellationToken ct, bool stored = false, bool sensitive = false)
        {
            try { return await mail.Call<T>(request, ct, stored: stored, sensitive: sensitive).ConfigureAwait(false); }
            // What the parser says can quote the reply.
            catch (Exception e) when (e is JsonException or InvalidOperationException and not ObjectDisposedException or KeyNotFoundException)
            {
                throw new MailException("internal");
            }
        }

        private async Task<ChatGptState> Ask(object request, CancellationToken ct = default, bool stored = false) =>
            Check(await Send<ChatGptState>(request, ct, stored).ConfigureAwait(false));

        // Missing fields arrive as null, so an incomplete reply fails here as well.
        private ChatGptState Check(ChatGptState state)
        {
            Require(state.AccountId == accountId, "wrongAccount");
            // Built-in examples never belong to a connected mailbox.
            Require(Sample || state is { Preview: null, Draft: null });
            Require(Sound(state.Error) && Sound(state.SignIn?.Error) && (state.SignIn == null || state.SignIn.Id is { Length: > 0 }) &&
                (state.Models == null || state.Models.All(m => m is { Slug.Length: > 0, Name: not null })) &&
                (state.Preview == null || state.Preview is { Id.Length: > 0, Model.Length: > 0, Destination.Length: > 0,
                    Instructions: not null, Input: not null, Cost.Summary: not null }) &&
                (state.Draft == null || Sound(state.Draft)) && (state.Identity == null || state.Identity is { Label.Length: > 0, Tag: not null }) &&
                (state.Status != ChatGptStatus.Ready || state is { Identity: not null, Usage: not null }));
            return state;
        }
        private static bool Sound(ChatGptFailure? failure) => failure is null or { Message.Length: > 0 };
        private static bool Sound(ChatGptDraft draft) => draft is { Id.Length: > 0, Model.Length: > 0, Delta: not null, Cursor: >= 0 } &&
            Sound(draft.Error) && (draft.Phase != ChatGptDraftPhase.Completed || draft.Text != null);

        public Task<ChatGptState> Status(CancellationToken ct = default) => Ask(new { op = "chatgpt", accountId, action = "status" }, ct);
        public Task<ChatGptState> Unlock() => Ask(new { op = "chatgpt", accountId, action = "unlock" });

        // The state comes back without the address. Only this method ever sees it as text.
        public async Task<ChatGptConnect> Connect(bool enablePlan, CancellationToken ct)
        {
            var reply = await Send<JsonElement>(new
            {
                op = "chatgpt", accountId, action = "connect", enablePlan = enablePlan ? true : (bool?)null
            }, ct).ConfigureAwait(false);
            try
            {
                var state = Check(Wire.Read<ChatGptState>(reply));
                return new(state, state.SignIn?.Phase == ChatGptSignInPhase.Waiting
                    ? Site(Wire.Read<PageReply>(reply).SignIn?.Url, "auth.openai.com") : null);
            }
            catch (JsonException) { throw new MailException("internal"); }
        }

        // Stops a sign-in or a draft that runs, and dismisses one that has ended.
        public Task<ChatGptState> Cancel(string id) => Ask(new { op = "chatgpt", accountId, action = "cancel", id });
        public Task<ChatGptState> Models(CancellationToken ct) => Ask(new { op = "chatgpt", accountId, action = "models" }, ct);

        // Sends the fixed test message, which uses the plan. Consent comes only from the button that agrees to that.
        public Task<ChatGptState> Verify(string model, bool consent, CancellationToken ct)
        {
            Require(consent, "denied");
            return Ask(new { op = "chatgpt", accountId, action = "verify", model, consent }, ct);
        }

        public Task<ChatGptState> SetUsage(bool paused, int maxRequests)
        {
            Require(maxRequests is >= 1 and <= 100, "invalid");
            return Ask(new { op = "chatgpt", accountId, action = "setUsage", paused, maxRequests });
        }
        public Task<ChatGptState> ResumeUsage() => Ask(new { op = "chatgpt", accountId, action = "resumeUsage" });

        // Prepares the exact text to approve and sends nothing.
        public async Task<ChatGptState> Preview(ChatGptExample thread, ChatGptGoal goal, string model)
        {
            Require(Sample, "denied");
            Require(Enum.IsDefined(thread) && Enum.IsDefined(goal), "invalid");
            var state = await Ask(new { op = "chatgpt", accountId, action = "preview", thread, goal, model }).ConfigureAwait(false);
            Require(state.Error != null ||
                state.Preview is ChatGptPreview made && (made.Thread, made.Goal, made.Model) == (thread, goal, model), "conflict");
            return state;
        }

        // Spends one approval on one request.
        public async Task<ChatGptState> Approve(ChatGptPreview shown)
        {
            Require(Sample, "denied");
            var state = await Ask(new { op = "chatgpt", accountId, action = "approve", previewId = shown.Id }).ConfigureAwait(false);
            Require(state.Error != null || state.Draft is ChatGptDraft made &&
                (made.Thread, made.Goal, made.Model) == (shown.Thread, shown.Goal, shown.Model), "conflict");
            return state;
        }

        public async Task<ChatGptDraft> Poll(ChatGptDraft job, int? cursor, CancellationToken ct)
        {
            Require(Sample, "denied");
            var request = new { op = "chatgpt", accountId, action = "poll", job.Id, cursor };
            var part = await Send<ChatGptDraft>(request, ct).ConfigureAwait(false);
            Require(Sound(part) && (part.Id, part.Thread, part.Goal, part.Model) == (job.Id, job.Thread, job.Goal, job.Model) &&
                part.Cursor >= (cursor ?? 0) && (part.Delta.Length == 0 || part.Cursor > (cursor ?? 0)), "conflict");
            return part;
        }

        // Closing the window shortens the wait for OpenAI. The tokens are erased on this device either way.
        public Task<ChatGptState> Disconnect() => Ask(new { op = "chatgpt", accountId, action = "disconnect" }, stored: true);
        public Task<ChatGptState> Forget() => Ask(new { op = "chatgpt", accountId, action = "forget" }, stored: true);

        // The same ChatGPT account and a tested model, or nothing is prepared or sent. Rust checks both again.
        private async Task Confirm(PlanIdentity identity, string model, CancellationToken ct)
        {
            var state = await Status(ct).ConfigureAwait(false);
            Require(state.Identity is { Tag.Length: > 0 } now && new PlanIdentity(now.Label, now.Tag) == identity &&
                state.Tested.Any(m => m.Slug == model) && state.Usage?.Block(DateTimeOffset.UtcNow.ToUnixTimeSeconds()) == null, "conflict");
        }

        // Prepares the exact text to approve for a draft in a connected mailbox and sends nothing.
        public async Task<PlanPreview> PreviewPlan(Draft draft, ChatGptIdentity identity, string model, ModelTask task, string instruction,
            CancellationToken ct)
        {
            Require(!Sample, "denied");
            Require(draft.AccountId == accountId, "conflict");
            var plan = new PlanIdentity(identity.Label, identity.Tag);
            await Confirm(plan, model, ct).ConfigureAwait(false);
            var preview = await Send<PlanPreview>(new
            {
                op = "endpoint", accountId, action = "previewPlan", model, draft, task, instruction
            }, ct, stored: true, sensitive: true).ConfigureAwait(false);
            if (!preview.Fits(draft) || task != ModelTask.Write && preview.Sources.Length > 0 || preview.Model != model ||
                preview.Identity != plan || ct.IsCancellationRequested)
            {
                await CancelPlan(preview.RequestId).ConfigureAwait(false);
                ct.ThrowIfCancellationRequested();
                throw new MailException("conflict");
            }
            return preview;
        }

        // Sends the text that was just approved, once. There is no key, no other service and no second attempt.
        public async Task<ModelProposal> SubmitPlan(Draft draft, PlanPreview preview, ModelApproval approval, CancellationToken ct)
        {
            Require(!Sample, "denied");
            approval.Require(gmail);
            Require(draft.AccountId == accountId && preview.Fits(draft) && preview.ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds(), "conflict");
            await Confirm(preview.Identity, preview.Model, ct).ConfigureAwait(false);
            try
            {
                var proposal = await Send<ModelProposal>(new
                {
                    op = "endpoint", accountId, action = "submitPlan", preview.RequestId, draft,
                    confirmNoTraining = gmail ? (bool?)approval.NoTraining : null,
                    confirmCloud = approval.Cloud, confirmBilling = approval.Billing
                }, ct, sensitive: true).ConfigureAwait(false);
                Require(proposal is { ProposalId.Length: > 0, Message: not null, Text: not null, SourceIds: not null, Warnings: not null });
                Require(proposal.Revision == draft.Revision && proposal.SourceIds.SequenceEqual(preview.SourceIds), "conflict");
                return proposal;
            }
            catch (OperationCanceledException) when (!ct.IsCancellationRequested && !mail.lifetime.IsCancellationRequested)
            {
                // Only this command can have transmitted text.
                throw new MailException("modelInterrupted");
            }
        }

        internal Task<Draft> Check(Draft draft, ModelProposal proposal, string? message, CancellationToken ct)
        {
            Require(!Sample, "denied");
            return mail.CheckProposal(accountId, draft, proposal, message, ct);
        }

        public Task CancelPlan(string id) => mail.CancelRequest(accountId, id);
    }
}

public enum ChatGptStep { Loading, Unlocking, Connecting, Listing, Checking, Previewing, Sending, Saving, Cancelling, Leaving }
// Where on the page something belongs.
public enum ChatGptPlace { Connection, Model, Example, Limits }
public sealed record ChatGptTrouble(ChatGptPlace Place, ChatGptRecovery Next, string Message, long? RetryAt)
{
    public override string ToString() => nameof(ChatGptTrouble);
}
// A finished draft. It is only shown for editing. Nothing else in Spoke reads it.
public sealed record ChatGptSuggestion(string Id, ChatGptExample Example, string Text)
{
    public override string ToString() => nameof(ChatGptSuggestion);
}

// One mailbox's ChatGPT page without its controls. Use it from one thread, like the window it belongs to.
//
// One action runs at a time, because each reply replaces the whole state. By itself the page only reads that state and follows
// what the user started. Closing it ends every wait. A sign-in in the browser, an approved draft and signing out still finish.
public sealed class ChatGptPage
{
    private static readonly TimeSpan SignInPause = TimeSpan.FromMilliseconds(500), DraftPause = TimeSpan.FromMilliseconds(150);
    private readonly Mail.ChatGptClient client;
    private readonly Func<Uri, bool> browse;
    private readonly TimeProvider time;
    private readonly Func<TimeSpan, CancellationToken, Task> pause;
    // Sign-ins and drafts whose outcome this page has already dealt with.
    private readonly HashSet<string> settled = [];
    private readonly QuerySlot signInWatch = new(), draftWatch = new(), alarm = new();
    private (ChatGptPreview Preview, ChatGptIdentity? Identity)? reviewed;
    private (string Id, ChatGptPreview Preview)? approved;
    private CancellationTokenSource? stopping;
    private Task running = Task.CompletedTask;
    private bool closed;

    public ChatGptPage(Mail.ChatGptClient client, Func<Uri, bool> browse, TimeProvider? time = null,
        Func<TimeSpan, CancellationToken, Task>? pause = null)
    {
        (this.client, this.browse, this.time) = (client, browse, time ?? TimeProvider.System);
        this.pause = pause ?? Task.Delay;
    }

    // Something else to show. Streamed means that only the unfinished text grew.
    public event Action? Changed, Streamed;
    // Whether this page offers the built-in examples. A connected mailbox has only the connection, models and limits.
    public bool Sample => client.Sample;
    public ChatGptState? State { get; private set; }
    public ChatGptStep? Step { get; private set; }
    public ChatGptTrouble? Trouble { get; private set; }
    // Text of the draft that is being written, or null.
    public string? Unfinished { get; private set; }
    public ChatGptSuggestion? Suggestion { get; private set; }
    // The request behind the current draft, word for word. It is null when this page didn't see that draft start.
    public ChatGptPreview? Sent => approved is ({ } id, { } preview) && State?.Draft?.Id == id ? preview : null;
    public string Model { get; private set; } = "";
    public ChatGptExample Example { get; private set; }
    public ChatGptGoal Goal { get; private set; }

    private long Now => time.GetUtcNow().ToUnixTimeSeconds();
    public ChatGptModel? Choice => State?.Models?.FirstOrDefault(m => m.Slug == Model);
    public bool SigningIn => Step == ChatGptStep.Connecting || State?.SignIn is { Running: true };
    public bool Busy => Step != null || SigningIn;
    // These wait for OpenAI, and stopping them loses nothing.
    public bool CanStop => Step is ChatGptStep.Connecting or ChatGptStep.Listing or ChatGptStep.Checking;

    // The text to approve. It leaves the page as soon as the choices, the connection or the engine's copy say something else.
    public ChatGptPreview? Review => reviewed is ({ } seen, { } identity) && State is { Status: ChatGptStatus.Ready, Preview: { } kept } &&
        (kept with { Cost = seen.Cost }) == seen && State.Identity == identity &&
        (seen.Thread, seen.Goal, seen.Model) == (Example, Goal, Model) ? seen : null;
    public bool Expired(ChatGptPreview preview) => preview.ExpiresAt <= Now;

    // Why no request may start, or null.
    public ChatGptUsageState? Block => State?.Usage?.Block(Now);
    private bool Held(ChatGptPlace place) => Trouble is { RetryAt: long at } trouble && trouble.Place == place && at > Now;
    // Whether a button at this place may ask OpenAI for something, and whether it may use the plan.
    public bool CanAsk(ChatGptPlace place) => !closed && !Busy && Unfinished == null && !Held(place);
    public bool CanSpend(ChatGptPlace place) => CanAsk(place) && State?.Status == ChatGptStatus.Ready && Block == null;
    public bool CanConnect => !closed && Step == null && Unfinished == null && !Held(ChatGptPlace.Connection);

    // Reading the state and saving limits take too little time to hold the choices.
    public bool CanChoose => !closed && !SigningIn && Unfinished == null && (Step is null or ChatGptStep.Loading or ChatGptStep.Saving);

    public void Choose(string model)
    {
        if (!CanChoose || model == Model || State?.Models?.Any(m => m.Slug == model) != true) return;
        Model = model;
        Raise();
    }
    public void Choose(ChatGptExample example, ChatGptGoal goal)
    {
        if (!CanChoose || (example, goal) == (Example, Goal)) return;
        (Example, Goal) = (example, goal);
        Raise();
    }

    public Task Load() => Act(ChatGptStep.Loading, ChatGptPlace.Connection, client.Status);
    public Task Unlock() => Act(ChatGptStep.Unlocking, ChatGptPlace.Connection, _ => client.Unlock());

    // Signs in, or asks again for the plan if the user only signed in. During a sign-in this opens a new page for it.
    public Task Connect()
    {
        if (!CanConnect) return Task.CompletedTask;
        bool enablePlan = State?.Status == ChatGptStatus.PlanAccessMissing || Trouble?.Next == ChatGptRecovery.EnablePlanUsage;
        return Act(ChatGptStep.Connecting, ChatGptPlace.Connection, async ct =>
        {
            var (state, page) = await client.Connect(enablePlan, ct);
            if (state.SignIn is not { Phase: ChatGptSignInPhase.Waiting } signIn) return state;
            ct.ThrowIfCancellationRequested();
            if (page != null && browse(page)) return state;
            var stopped = await client.Cancel(signIn.Id);
            return stopped with
            {
                Error = page == null
                    ? new(nameof(ChatGptRecovery.Explain), "The sign-in page wasn’t on OpenAI’s site, so Spoke didn’t open it.")
                    : new(nameof(ChatGptRecovery.Retry), "Spoke couldn’t open your browser. Try again.")
            };
        });
    }

    // Stops what is waiting for OpenAI.
    public void Stop() { if (CanStop) stopping?.Cancel(); }
    // Stops a sign-in in the browser, or dismisses one that has ended.
    public Task CancelSignIn() => State?.SignIn is ChatGptSignIn signIn
        ? Act(ChatGptStep.Cancelling, ChatGptPlace.Connection, _ => client.Cancel(signIn.Id)) : Task.CompletedTask;
    public Task SignOut() => Act(ChatGptStep.Leaving, ChatGptPlace.Connection, _ => client.Disconnect());
    public Task Forget() => Act(ChatGptStep.Leaving, ChatGptPlace.Connection, _ => client.Forget());

    public Task ListModels() => CanAsk(ChatGptPlace.Model) ? Act(ChatGptStep.Listing, ChatGptPlace.Model, client.Models) : Task.CompletedTask;
    // Sends the test message. Only the button that agrees to it calls this.
    public Task Verify() => Choice is { Verified: false } choice && CanSpend(ChatGptPlace.Model)
        ? Act(ChatGptStep.Checking, ChatGptPlace.Model, ct => client.Verify(choice.Slug, true, ct)) : Task.CompletedTask;

    public Task SetLimits(bool paused, int maxRequests) => State?.Usage == null ? Task.CompletedTask
        : Act(ChatGptStep.Saving, ChatGptPlace.Limits, _ => client.SetUsage(paused, Math.Clamp(maxRequests, 1, 100)));
    // The user says that they changed something in ChatGPT.
    public Task Resume() => Act(ChatGptStep.Saving, ChatGptPlace.Limits, _ => client.ResumeUsage());

    public Task Preview()
    {
        if (!Sample || Choice is not { Verified: true } choice || Busy || Unfinished != null) return Task.CompletedTask;
        var (example, goal) = (Example, Goal);
        reviewed = null;
        return Act(ChatGptStep.Previewing, ChatGptPlace.Example, async _ =>
        {
            var state = await client.Preview(example, goal, choice.Slug);
            if (state is { Error: null, Preview: ChatGptPreview made }) reviewed = (made, state.Identity);
            return state;
        });
    }
    public void CloseReview()
    {
        reviewed = null;
        Raise();
    }

    // Sends the text the user just read, once. Only the button under that text calls this.
    public Task Approve(ChatGptPreview shown)
    {
        if (!Sample || shown != Review || Expired(shown) || !CanSpend(ChatGptPlace.Example)) return Task.CompletedTask;
        return Act(ChatGptStep.Sending, ChatGptPlace.Example, async _ =>
        {
            var state = await client.Approve(shown);
            if (state is { Error: null, Draft: ChatGptDraft draft }) (reviewed, approved) = (null, (draft.Id, shown));
            return state;
        });
    }

    // Stops the draft if it is still being written, and drops its text either way.
    public Task DropDraft() => DropDraft(null);
    private async Task DropDraft(ChatGptFailure? why)
    {
        if (State?.Draft is not ChatGptDraft draft) return;
        why ??= Unfinished == null ? null : new(nameof(ChatGptRecovery.Explain), "Stopped. The request may still count toward your plan.");
        Unfollow();
        settled.Add(draft.Id);
        Suggestion = null;
        Raise();
        while (Step != null) await running;
        await Act(ChatGptStep.Cancelling, ChatGptPlace.Example, _ => client.Cancel(draft.Id));
        if (why == null) return;
        Report(ChatGptPlace.Example, why);
        Raise();
    }

    // Ends every wait of this page. The task completes once what could be stopped has stopped.
    public Task Close()
    {
        closed = true;
        signInWatch.Cancel();
        draftWatch.Cancel();
        alarm.Cancel();
        bool ending = CanStop;
        Stop();
        return ending ? running : Task.CompletedTask;
    }

    private void Raise() { if (!closed) Changed?.Invoke(); }

    private Task Act(ChatGptStep next, ChatGptPlace place, Func<CancellationToken, Task<ChatGptState>> work) =>
        Step != null || closed && next != ChatGptStep.Cancelling ? Task.CompletedTask : running = Run(next, place, work);

    // Runs one action and keeps its reply. It never throws.
    private async Task Run(ChatGptStep next, ChatGptPlace place, Func<CancellationToken, Task<ChatGptState>> work)
    {
        Step = next;
        // Reading the state again after a draft is no reason to take down a message.
        if (next != ChatGptStep.Loading || State == null) Trouble = null;
        // Its next reply would be older than this action.
        signInWatch.Cancel();
        using var source = new CancellationTokenSource();
        stopping = source;
        var before = State?.Draft?.Id;
        Raise();
        try
        {
            var state = await work(source.Token);
            Keep(state);
            if (state.Error != null) Report(place, state.Error);
        }
        catch (ObjectDisposedException) { }
        catch (Exception e)
        {
            bool stopped = source.IsCancellationRequested;
            // The engine may have started something before the reply was lost. Nothing is ever sent again because of that.
            if (stopped || next is ChatGptStep.Connecting or ChatGptStep.Sending) await Recover(next);
            // If the request did start, asking the user to try again would send it twice.
            bool sent = next == ChatGptStep.Sending && State?.Draft?.Id is string draft && draft != before;
            if (!stopped && !sent) Report(place, e is MailException { Code: "wrongAccount" }
                ? new(nameof(ChatGptRecovery.Explain), "This account changed. Close this page and open it again.")
                : new(nameof(ChatGptRecovery.Retry), "Spoke couldn’t do that. Try again."));
            else if (next == ChatGptStep.Checking)
                Report(place, new(nameof(ChatGptRecovery.Explain), "Stopped. The test message may still count toward your plan."));
        }
        finally
        {
            stopping = null;
            Step = null;
            Follow();
            Raise();
        }
    }

    private async Task Recover(ChatGptStep step)
    {
        try
        {
            var state = await client.Status();
            // The page of this sign-in never opened, so nobody could finish it.
            if (step == ChatGptStep.Connecting && state.SignIn is { Running: true } signIn) state = await client.Cancel(signIn.Id);
            Keep(state);
        }
        catch (Exception) { } // The next reply has the state.
    }

    private void Keep(ChatGptState state)
    {
        State = state;
        var models = state.Models ?? [];
        if (models.All(m => m.Slug != Model)) Model = (models.FirstOrDefault(m => m.Verified) ?? models.FirstOrDefault())?.Slug ?? "";
        if (state.SignIn is { Error: ChatGptFailure error } signIn && settled.Add(signIn.Id)) Report(ChatGptPlace.Connection, error);
        if (Suggestion?.Id != state.Draft?.Id) Suggestion = null;
        if (state.Draft == null) Unfollow();
        else Settle(state.Draft);
        Wake();
    }

    // Replaces the unfinished text with the outcome, once.
    private void Settle(ChatGptDraft draft)
    {
        if (draft.Phase == ChatGptDraftPhase.Running) return;
        Unfollow();
        if (!settled.Add(draft.Id)) return;
        if (draft.Phase == ChatGptDraftPhase.Completed) Suggestion = new(draft.Id, draft.Thread, draft.Text!);
        else if (draft.Error != null) Report(ChatGptPlace.Example, draft.Error);
    }

    private void Report(ChatGptPlace place, ChatGptFailure failure)
    {
        // The user stopped it, or the state has a message of its own.
        if (failure.Next == ChatGptRecovery.None || State?.Status is ChatGptStatus.Locked or ChatGptStatus.Unreadable) return;
        Trouble = new(place, failure.Next, failure.Message, failure.RetryAfterSeconds is long wait ? Now + Math.Clamp(wait, 0, 604_800) : null);
        Wake();
    }

    private void Follow()
    {
        if (closed) return;
        if (State?.SignIn is { Running: true } signIn && !settled.Contains(signIn.Id)) _ = WatchSignIn(signIn);
        if (State?.Draft is { Phase: ChatGptDraftPhase.Running } draft && Unfinished == null && !settled.Contains(draft.Id)) _ = WatchDraft(draft);
    }

    private void Unfollow()
    {
        draftWatch.Cancel();
        Unfinished = null;
    }

    private async Task WatchSignIn(ChatGptSignIn signIn)
    {
        var source = signInWatch.Start();
        var ct = source.Token;
        // The engine ends it by itself. The rest is slack for a slow reply.
        long start = Now, end = (signIn.ExpiresAt is long at && at > start && at < start + 3600 ? at : start + 900) + 30;
        bool lost = false;
        try
        {
            while (State?.SignIn is { Running: true } current && current.Id == signIn.Id)
            {
                await pause(SignInPause, ct);
                if (Now >= end) { lost = true; break; }
                var state = await client.Status(ct);
                ct.ThrowIfCancellationRequested();
                Keep(state);
                Raise();
            }
        }
        catch (ObjectDisposedException) { }
        catch (Exception) { lost = !ct.IsCancellationRequested; }
        finally { signInWatch.Finish(source); }
        if (!lost || closed || Step != null) return;
        settled.Add(signIn.Id);
        await Act(ChatGptStep.Cancelling, ChatGptPlace.Connection, _ => client.Cancel(signIn.Id));
        Report(ChatGptPlace.Connection, new(nameof(ChatGptRecovery.Retry), "The sign-in stopped. Try again."));
        Raise();
    }

    private async Task WatchDraft(ChatGptDraft job)
    {
        var source = draftWatch.Start();
        var ct = source.Token;
        // The engine ends it after three minutes. The rest is slack for a slow reply.
        long end = Now + 210;
        int? cursor = null;
        Unfinished = "";
        bool lost = false;
        try
        {
            while (true)
            {
                var part = await client.Poll(job, cursor, ct);
                ct.ThrowIfCancellationRequested();
                if (part.Phase != ChatGptDraftPhase.Running)
                {
                    Settle(part);
                    Raise();
                    break;
                }
                if (part.Delta.Length > 0)
                {
                    Unfinished += part.Delta;
                    if (!closed) Streamed?.Invoke();
                }
                bool more = part.More && part.Cursor > (cursor ?? 0);
                cursor = part.Cursor;
                if (Now >= end) { lost = true; break; }
                if (!more) await pause(DraftPause, ct);
            }
        }
        catch (ObjectDisposedException) { return; }
        catch (Exception)
        {
            if (ct.IsCancellationRequested) return;
            lost = true;
        }
        finally { draftWatch.Finish(source); }
        if (closed) return;
        if (lost)
        {
            await DropDraft(new(nameof(ChatGptRecovery.ReviewAgain),
                "The draft stopped. It may still count toward your plan. Preview it again to retry."));
            return;
        }
        // What it used of the plan is known now. An action that runs may have read it before that.
        while (Step != null) await running;
        await Load();
    }

    // Shows the page again when the next wait on it ends. There is never more than one alarm.
    private void Wake()
    {
        alarm.Cancel();
        if (closed) return;
        long now = Now;
        var ends = new[] { Trouble?.RetryAt, State?.Preview?.ExpiresAt, State?.Usage?.WaitUntil }
            .OfType<long>().Where(at => at > now).ToArray();
        if (ends.Length > 0) _ = Ring(TimeSpan.FromSeconds(Math.Min(ends.Min() - now, 3600)));
    }

    private async Task Ring(TimeSpan wait)
    {
        var source = alarm.Start();
        try { await pause(wait, source.Token); }
        catch (OperationCanceledException) { return; }
        finally { alarm.Finish(source); }
        if (closed) return;
        Wake();
        Raise();
    }
}
