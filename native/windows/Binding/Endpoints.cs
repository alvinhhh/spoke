using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace Spoke;

public enum ModelTask { Write, Shorten, Expand, ChangeTone, Translate }
public sealed record ModelEndpoint(string Provider, string? BaseUrl, string Model)
{
    // What a connected mailbox can use. Its mail only ever goes to a server on this PC.
    public static readonly string[] LocalProviders = ["ollama", "lmStudio", "openaiCompatible", "anthropicCompatible"];

    // Ollama's names for models that its local server runs in the cloud. Other servers can forward
    // requests without saying so, which is why the user confirms it as well.
    internal static bool IsCloud(string model) =>
        model.Contains(":cloud", StringComparison.OrdinalIgnoreCase) || model.Contains("-cloud", StringComparison.OrdinalIgnoreCase);

    // The engine's canonical form has a numeric address, so no name is ever looked up.
    internal bool OnThisPC() => BaseUrl != null && Regex.IsMatch(BaseUrl,
        @"\Ahttps?://(127(\.(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])){3}|\[::1\])(:[0-9]{1,5})?(/|\z)", RegexOptions.CultureInvariant);

    public override string ToString() => Provider;
}
// LocalOnly marks a connected mailbox and SampleOnly fictional mail. An eligible status has exactly one of them.
public sealed record EndpointStatus(bool Eligible, bool SampleOnly, bool LocalOnly, bool Enabled, ModelEndpoint? Endpoint,
    string? EndpointId, bool Loopback);
// One excerpt exactly as the prompt contains it. The ID is opaque and never shown.
public sealed record ModelSource(string Id, bool Own, string Text)
{
    public override string ToString() => nameof(ModelSource);
}
// Sources run oldest first and match SourceIds one to one.
public sealed record ModelPreview(string RequestId, string AccountId, string? ThreadId, string DraftId, string EndpointId,
    ModelEndpoint Endpoint, bool Loopback, string Instructions, string Prompt, string[] SourceIds,
    ModelSource[] Sources, int Omitted, int Withheld, bool Shortened, long ExpiresAt)
{
    // Missing fields arrive as null, so an incomplete reply fails here as well.
    internal bool Fits(Draft draft) => AccountId == draft.AccountId && DraftId == draft.Id && ThreadId == draft.ThreadId &&
        SourceIds != null && Sources != null && Sources.All(s => s is { Id.Length: > 0, Text: not null }) &&
        Sources.Select(s => s.Id).SequenceEqual(SourceIds) && SourceIds.Distinct().Count() == SourceIds.Length &&
        (ThreadId != null || Sources.Length == 0);
    public override string ToString() => nameof(ModelPreview);
}
public sealed record ModelWarning(string Kind, string Text)
{
    public override string ToString() => Kind;
}
public sealed record ModelProposal(string ProposalId, string Message, string Text, string[] SourceIds, long Revision,
    long ExpiresAt, ModelWarning[] Warnings)
{
    public override string ToString() => nameof(ModelProposal);
}
// For a connected mailbox, Cloud says that the model runs on this PC with forwarding off. Spoke can't check that.
public readonly record struct ModelApproval(bool Cloud, bool Billing)
{
    internal void Require()
    {
        if (!Cloud || !Billing) throw new MailException("denied");
    }
}

internal sealed record ModelList(string EndpointId, string[] Models);

// Write the API key as a JSON string straight from the vault bytes. Ordinary byte arrays would be base64.
[JsonConverter(typeof(KeyConverter))]
internal sealed class ModelKey(byte[] value)
{
    public ReadOnlySpan<byte> Value => value;
}

internal sealed class KeyConverter : JsonConverter<ModelKey>
{
    public override ModelKey Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options) => throw new NotSupportedException();
    public override void Write(Utf8JsonWriter writer, ModelKey key, JsonSerializerOptions options) => writer.WriteStringValue(key.Value);
}

public sealed partial class Mail
{
    private readonly SemaphoreSlim endpointChanges = new(1);
    public Endpoints Models(Account account, Vault vault) => new(this, account, vault);

    // A selection and its key change together. Never hold this lane across a network request.
    public sealed class Endpoints
    {
        private readonly Mail mail;
        private readonly string accountId;
        private readonly bool sample;
        private readonly Vault vault;
        internal Endpoints(Mail mail, Account account, Vault vault) =>
            (this.mail, accountId, sample, this.vault) = (mail, account.Id, account.Sample, vault);

        private void Permit(ModelEndpoint endpoint)
        {
            if (sample) return;
            if (!ModelEndpoint.LocalProviders.Contains(endpoint.Provider)) throw new MailException("denied");
            if (ModelEndpoint.IsCloud(endpoint.Model)) throw new MailException("cloudModel");
        }

        // The engine decides. A connected mailbox also needs an address on this PC here, whatever the engine says.
        private EndpointStatus Eligible(EndpointStatus status)
        {
            if (status is not { Eligible: true } || status.SampleOnly != sample || status.LocalOnly == sample) throw new MailException("denied");
            if (sample || status.Endpoint is not { } endpoint) return status;
            Permit(endpoint);
            return status.Loopback && endpoint.OnThisPC() ? status : throw new MailException("denied");
        }

        public async Task<EndpointStatus> Status(CancellationToken ct = default)
        {
            var saved = await mail.EndpointStatus(accountId, ct).ConfigureAwait(false);
            // Rust reports a remote route left on a connected mailbox as disabled. Keep its
            // identity for stale-settings checks. Inspect still requires an eligible target.
            if (!sample && saved is { Eligible: false, Enabled: false, SampleOnly: true, LocalOnly: true,
                Loopback: false, Endpoint: not null } && !string.IsNullOrWhiteSpace(saved.EndpointId)) return saved;
            return Eligible(saved);
        }

        public async Task<EndpointStatus> Inspect(ModelEndpoint endpoint, CancellationToken ct = default)
        {
            Permit(endpoint);
            return Eligible(await mail.Call<EndpointStatus>(new { op = "endpoint", accountId, action = "inspect", endpoint }, ct).ConfigureAwait(false));
        }

        private static void Require(bool valid)
        {
            if (!valid) throw new MailException("conflict");
        }

        private async Task Validate(EndpointStatus target, CancellationToken ct)
        {
            Require(target.Endpoint != null && !string.IsNullOrEmpty(target.EndpointId));
            Require(await Inspect(target.Endpoint!, ct).ConfigureAwait(false) == target);
        }

        private static void ValidateKey(byte[]? key, bool loopback)
        {
            if (key is not { Length: > 0 })
            {
                if (!loopback) throw new MailException("unauthorized");
            }
            else if (key.Length > 4096 || key.Any(b => b is < 33 or > 126)) throw new MailException("unauthorized");
        }

        // A null key can reuse the current destination's credential. An empty key explicitly clears it on loopback.
        // Keys passed here and to Discover are consumed even when approval or validation fails.
        private async Task<byte[]?> ResolveKey(EndpointStatus target, EndpointStatus saved, byte[]? key, CancellationToken ct)
        {
            if (key == null && saved.Enabled && saved.EndpointId == target.EndpointId)
                key = await Task.Run(() => vault.EndpointKey(accountId, target.EndpointId!), ct).ConfigureAwait(false);
            try { ValidateKey(key, target.Loopback); return key; }
            catch { Clear(key); throw; }
        }

        private static void Clear(byte[]? key)
        {
            if (key != null) CryptographicOperations.ZeroMemory(key);
        }

        public async Task Setup(EndpointStatus previous, EndpointStatus target, byte[]? key, ModelApproval approval, CancellationToken ct = default)
        {
            try
            {
                approval.Require();
                await mail.endpointChanges.WaitAsync(ct).ConfigureAwait(false);
                try
                {
                    Require(await Status(ct).ConfigureAwait(false) == previous);
                    await Validate(target, ct).ConfigureAwait(false);
                    if (string.IsNullOrEmpty(target.Endpoint!.Model)) throw new MailException("invalid");
                    bool reuse = key == null && previous.Enabled && previous.EndpointId == target.EndpointId;
                    key = await ResolveKey(target, previous, key, ct).ConfigureAwait(false);
                    if (!reuse) await Task.Run(() => vault.BeginEndpointChange(accountId), ct).ConfigureAwait(false);
                    EndpointStatus saved;
                    try
                    {
                        saved = await mail.Call<EndpointStatus>(new
                        {
                            op = "endpoint", accountId, action = "setup", target.Endpoint, confirmCloud = approval.Cloud, confirmBilling = approval.Billing
                        }, ct, stored: true).ConfigureAwait(false);
                    }
                    catch
                    {
                        if (!reuse) await Task.Run(() => vault.EndEndpointChange(accountId)).ConfigureAwait(false);
                        throw;
                    }
                    // Once Rust has saved the route, finish the vault change even if the window is closing.
                    try
                    {
                        await Task.Run(() =>
                        {
                            Require(saved == target with { Enabled = true });
                            vault.ForgetEndpoint(accountId, reuse ? target.EndpointId : null);
                            if (!reuse && key is { Length: > 0 }) vault.StoreEndpoint(accountId, target.EndpointId!, key);
                            if (!reuse) vault.EndEndpointChange(accountId);
                        }).ConfigureAwait(false);
                    }
                    catch
                    {
                        try { await RecoverChange().ConfigureAwait(false); }
                        catch (Exception) { } // Preserve the original failure. A pending marker keeps the old key unusable.
                        throw;
                    }
                }
                finally { mail.endpointChanges.Release(); }
            }
            finally { Clear(key); }
        }

        private async Task ClearSelection(CancellationToken ct)
        {
            var status = await mail.Call<EndpointStatus>(new { op = "endpoint", accountId, action = "disconnect" }, ct, stored: true).ConfigureAwait(false);
            Require(!status.Enabled && status.EndpointId == null);
        }

        // Already holding endpointChanges. Always attempt both operations, and leave the marker
        // in place if either fails so the next open can try again.
        private async Task RecoverChange()
        {
            try { await ClearSelection(default).ConfigureAwait(false); }
            finally { await Task.Run(() => vault.ForgetEndpoint(accountId)).ConfigureAwait(false); }
            await Task.Run(() => vault.EndEndpointChange(accountId)).ConfigureAwait(false);
        }

        internal async Task Reconcile()
        {
            await mail.endpointChanges.WaitAsync().ConfigureAwait(false);
            try
            {
                if (await Task.Run(() => vault.EndpointChangePending(accountId)).ConfigureAwait(false))
                    await RecoverChange().ConfigureAwait(false);
                else
                {
                    var status = await Status().ConfigureAwait(false);
                    await Task.Run(() => vault.ForgetEndpoint(accountId, status.Enabled ? status.EndpointId : null)).ConfigureAwait(false);
                }
            }
            finally { mail.endpointChanges.Release(); }
        }

        public async Task Disconnect(EndpointStatus previous, CancellationToken ct = default)
        {
            await mail.endpointChanges.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                Require(await Status(ct).ConfigureAwait(false) == previous);
                await ClearSelection(ct).ConfigureAwait(false);
                await Task.Run(() =>
                {
                    vault.ForgetEndpoint(accountId);
                    vault.EndEndpointChange(accountId);
                }).ConfigureAwait(false);
            }
            finally { mail.endpointChanges.Release(); }
        }

        // Recheck the destination and read the key during the same interval. Setup, disconnect and
        // removal must not interleave between those steps. Rust checks the identifiers again on use.
        private async Task<(EndpointStatus Saved, byte[]? Key)> Prepare(EndpointStatus target, byte[]? key, bool discover, CancellationToken ct)
        {
            await mail.endpointChanges.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                var saved = await Status(ct).ConfigureAwait(false);
                if (discover) await Validate(target, ct).ConfigureAwait(false);
                else Require(saved.Enabled && saved == target);
                return (saved, await ResolveKey(target, saved, key, ct).ConfigureAwait(false));
            }
            finally { mail.endpointChanges.Release(); }
        }

        public async Task<string[]> Discover(EndpointStatus target, byte[]? key, ModelApproval approval, CancellationToken ct)
        {
            try
            {
                approval.Require();
                (var saved, key) = await Prepare(target, key, true, ct).ConfigureAwait(false);
                var list = await mail.Call<ModelList>(new
                {
                    op = "endpoint", accountId, action = "discover", target.Endpoint, target.EndpointId,
                    confirmCloud = approval.Cloud, confirmBilling = approval.Billing, apiKey = Secret(key)
                }, ct, sensitive: true).ConfigureAwait(false);
                Require(list.EndpointId == target.EndpointId && await Status(ct).ConfigureAwait(false) == saved);
                return sample ? list.Models : [.. list.Models.Where(m => !ModelEndpoint.IsCloud(m))];
            }
            finally { Clear(key); }
        }

        private static ModelKey? Secret(byte[]? key) => key is { Length: > 0 } ? new(key) : null;

        public async Task<ModelPreview> Preview(Draft draft, EndpointStatus saved, ModelTask task, string instruction, CancellationToken ct)
        {
            Require(draft.AccountId == accountId && saved.Enabled && saved.EndpointId != null && await Status(ct).ConfigureAwait(false) == saved);
            var preview = await mail.Call<ModelPreview>(new
            {
                op = "endpoint", accountId, action = "preview", saved.EndpointId, draft, task, instruction
            }, ct, stored: true, sensitive: true).ConfigureAwait(false);
            if (!preview.Fits(draft) || task != ModelTask.Write && preview.Sources.Length > 0 ||
                preview.EndpointId != saved.EndpointId || preview.Endpoint != saved.Endpoint || preview.Loopback != saved.Loopback || ct.IsCancellationRequested)
            {
                await Cancel(preview.RequestId).ConfigureAwait(false);
                ct.ThrowIfCancellationRequested();
                throw new MailException("conflict");
            }
            return preview;
        }

        public async Task<ModelProposal> Submit(Draft draft, ModelPreview preview, ModelApproval approval, CancellationToken ct)
        {
            approval.Require();
            Require(draft.AccountId == accountId && preview.Fits(draft) && preview.ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds());
            var selected = new EndpointStatus(true, sample, !sample, true, preview.Endpoint, preview.EndpointId, preview.Loopback);
            var (_, key) = await Prepare(selected, null, false, ct).ConfigureAwait(false);
            try
            {
                var proposal = await mail.Call<ModelProposal>(new
                {
                    op = "endpoint", accountId, action = "submit", preview.RequestId, preview.EndpointId, draft,
                    confirmCloud = approval.Cloud, confirmBilling = approval.Billing, apiKey = Secret(key)
                }, ct, sensitive: true).ConfigureAwait(false);
                Require(proposal.Revision == draft.Revision && proposal.SourceIds.SequenceEqual(preview.SourceIds));
                return proposal;
            }
            catch (OperationCanceledException) when (!ct.IsCancellationRequested && !mail.lifetime.IsCancellationRequested)
            {
                // Only the submit command can have transmitted text. Status and key lookup run above.
                throw new MailException("modelInterrupted");
            }
            finally { Clear(key); }
        }

        internal Task<Draft> Check(Draft draft, ModelProposal proposal, string? message, CancellationToken ct)
        {
            Require(draft.AccountId == accountId && proposal.Revision == draft.Revision && proposal.ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds());
            return mail.Call<Draft>(new { op = "endpoint", accountId, action = "check", proposal.ProposalId, draft, message }, ct, sensitive: true);
        }

        public async Task Cancel(string id)
        {
            try { await mail.Call<Unit>(new { op = "endpoint", accountId, action = "cancel", id }).ConfigureAwait(false); }
            catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
        }
    }
}
