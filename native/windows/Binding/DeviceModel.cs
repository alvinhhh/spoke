using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// Only the excerpts already in the prompt belong in the review.
public sealed record DeviceModelRequest(string RequestId, string AccountId, string DraftId, string? ThreadId,
    string Instructions, string Prompt, string[] SourceIds, ModelSource[] Sources, [property: JsonRequired] int Omitted,
    [property: JsonRequired] int Withheld, [property: JsonRequired] bool Shortened, long ExpiresAt)
{
    [JsonIgnore] internal long Revision { get; init; }
    public override string ToString() => nameof(DeviceModelRequest);

    internal bool Fits(Draft draft, ModelTask task) =>
        AccountId == draft.AccountId && DraftId == draft.Id && ThreadId == draft.ThreadId &&
        !string.IsNullOrWhiteSpace(RequestId) && !string.IsNullOrWhiteSpace(Instructions) && !string.IsNullOrWhiteSpace(Prompt) &&
        Omitted >= 0 && Withheld >= 0 && ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds() &&
        SourceIds != null && Sources != null && (Sources.Length == 0 || task == ModelTask.Write && !string.IsNullOrWhiteSpace(ThreadId)) &&
        Sources.All(s => s != null && !string.IsNullOrWhiteSpace(s.Id) && !string.IsNullOrWhiteSpace(s.Text)) &&
        Sources.Select(s => s.Id).SequenceEqual(SourceIds) && SourceIds.Distinct().Count() == SourceIds.Length;
}

public sealed record DeviceModelProposal(string ProposalId, string Message, string Text, string[] SourceIds,
    [property: JsonRequired] long Revision, long ExpiresAt, ModelWarning[] Warnings)
{
    // Rust returns the proposal for the request ID. Keep its binding without retaining the prompt.
    [JsonIgnore] public string AccountId { get; internal init; } = "";
    [JsonIgnore] public string DraftId { get; internal init; } = "";
    [JsonIgnore] public string? ThreadId { get; internal init; }
    public override string ToString() => nameof(DeviceModelProposal);

    internal bool Fits(Draft draft, DeviceModelRequest request) =>
        !string.IsNullOrWhiteSpace(ProposalId) && !string.IsNullOrWhiteSpace(Message) &&
        Text != null && Text.StartsWith(Message, StringComparison.Ordinal) &&
        Revision == draft.Revision && ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds() &&
        SourceIds != null && SourceIds.SequenceEqual(request.SourceIds) && DeviceModelPreview.Valid(Warnings);
}

public sealed record DeviceModelPreview([property: JsonRequired] ModelWarning[] Warnings)
{
    public override string ToString() => nameof(DeviceModelPreview);

    internal static bool Valid(ModelWarning[]? warnings) => warnings is { Length: <= 12 } &&
        warnings.All(w => w != null && !string.IsNullOrWhiteSpace(w.Text) &&
            w.Kind is "amount" or "detail" or "originalDetail" or "attachment" or "commitment" or "link" or "placeholder");
}

public sealed partial class Mail
{
    public DeviceModelClient DeviceModel(string accountId) => new(this, accountId);

    // Only the app runs the OS model. These calls prepare its input and validate its complete answer and the user's edit.
    public sealed class DeviceModelClient
    {
        private readonly Mail mail;
        private readonly string accountId;
        internal DeviceModelClient(Mail mail, string accountId) => (this.mail, this.accountId) = (mail, accountId);
        private sealed record Choice([property: JsonRequired] bool Enabled);

        private async Task<T> Ask<T>(object request, CancellationToken ct, bool stored = false)
        {
            try { return await mail.Call<T>(request, ct, stored: stored, sensitive: true).ConfigureAwait(false); }
            // Parser errors can quote the message.
            catch (Exception e) when (e is JsonException or InvalidOperationException and not ObjectDisposedException or KeyNotFoundException)
            {
                throw new MailException("internal");
            }
        }

        public async Task<bool> Status(CancellationToken ct = default) =>
            (await Ask<Choice>(new { op = "deviceModel", accountId, action = "status" }, ct).ConfigureAwait(false)).Enabled;

        public async Task<bool> Consent(bool enabled, CancellationToken ct = default)
        {
            var choice = await Ask<Choice>(new { op = "deviceModel", accountId, action = "consent", enabled }, ct, stored: true).ConfigureAwait(false);
            return choice.Enabled == enabled ? enabled : throw new MailException("conflict");
        }

        private void RequireDraft(Draft draft)
        {
            if (string.IsNullOrWhiteSpace(accountId) || draft.AccountId != accountId || string.IsNullOrWhiteSpace(draft.Id))
                throw new MailException("wrongAccount");
        }

        // Begin and finish use file entries without data. Preview and check share the full snapshot.
        private static Draft WithoutData(Draft draft) => draft with
        {
            Attachments = [.. draft.Attachments.Select(file => file with { Data = "" })]
        };

        public async Task<DeviceModelRequest> Begin(Draft draft, ModelTask task, string? instruction = null, CancellationToken ct = default)
        {
            RequireDraft(draft);
            if (!Enum.IsDefined(task)) throw new MailException("invalid");
            // Recover the ID even when the user stops just as the engine opens a request.
            var request = await Ask<DeviceModelRequest>(new
            {
                op = "deviceModel", accountId, action = "begin", draft = WithoutData(draft), task, instruction
            }, ct, stored: true).ConfigureAwait(false);
            if (ct.IsCancellationRequested || !request.Fits(draft, task))
            {
                if (!string.IsNullOrWhiteSpace(request.RequestId)) await Cancel(request.RequestId).ConfigureAwait(false);
                ct.ThrowIfCancellationRequested();
                throw new MailException("conflict");
            }
            return request with { Revision = draft.Revision };
        }

        public async Task<DeviceModelProposal> Finish(Draft draft, DeviceModelRequest request, string text, CancellationToken ct = default)
        {
            RequireDraft(draft);
            if (request.AccountId != accountId) throw new MailException("wrongAccount");
            if (request.DraftId != draft.Id || request.ThreadId != draft.ThreadId || draft.Revision < request.Revision)
                throw new MailException("conflict");
            if (request.ExpiresAt <= DateTimeOffset.UtcNow.ToUnixTimeSeconds()) throw new MailException("unavailable");
            var proposal = await Ask<DeviceModelProposal>(new
            {
                op = "deviceModel", accountId, action = "finish", request.RequestId, draft = WithoutData(draft), text
            }, ct, stored: true).ConfigureAwait(false);
            if (ct.IsCancellationRequested || !proposal.Fits(draft, request))
            {
                // Cancelling the request also drops any proposal made from it.
                await Cancel(request.RequestId).ConfigureAwait(false);
                ct.ThrowIfCancellationRequested();
                throw new MailException("conflict");
            }
            return proposal with { AccountId = accountId, DraftId = draft.Id, ThreadId = draft.ThreadId };
        }

        private void RequireProposal(Draft draft, DeviceModelProposal proposal)
        {
            RequireDraft(draft);
            if (proposal.AccountId != accountId) throw new MailException("wrongAccount");
            if (proposal.DraftId != draft.Id || proposal.ThreadId != draft.ThreadId || draft.Revision < proposal.Revision ||
                draft.Revision == long.MaxValue) throw new MailException("conflict");
            if (proposal.ExpiresAt <= DateTimeOffset.UtcNow.ToUnixTimeSeconds()) throw new MailException("unavailable");
        }

        // Preview does not consume the proposal or change the draft.
        public async Task<DeviceModelPreview> Preview(Draft draft, DeviceModelProposal proposal, string? message = null,
            CancellationToken ct = default)
        {
            ct.ThrowIfCancellationRequested();
            RequireProposal(draft, proposal);
            var preview = await Ask<DeviceModelPreview>(new
            {
                op = "deviceModel", accountId, action = "preview", proposal.ProposalId, draft, message
            }, ct).ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            RequireProposal(draft, proposal);
            if (preview == null || !DeviceModelPreview.Valid(preview.Warnings)) throw new MailException("conflict");
            return preview;
        }

        // Check only returns an edit. The editor still owns applying and saving it.
        public async Task<Draft> Check(Draft draft, DeviceModelProposal proposal, string? message = null, CancellationToken ct = default)
        {
            RequireProposal(draft, proposal);
            var edit = await Ask<Draft>(new
            {
                op = "deviceModel", accountId, action = "check", proposal.ProposalId, draft, message
            }, ct).ConfigureAwait(false);
            if (edit.AccountId != accountId) throw new MailException("wrongAccount");
            if (string.IsNullOrWhiteSpace(edit.Body) || message == null && edit.Body != proposal.Text ||
                edit.Attachments == null || !edit.Attachments.SequenceEqual(draft.Attachments) ||
                edit != draft with { Body = edit.Body, Revision = draft.Revision + 1, Attachments = edit.Attachments })
                throw new MailException("conflict");
            return edit;
        }

        public async Task Cancel(string id)
        {
            try { await Ask<Unit>(new { op = "deviceModel", accountId, action = "cancel", id }, default).ConfigureAwait(false); }
            catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
        }
    }
}
