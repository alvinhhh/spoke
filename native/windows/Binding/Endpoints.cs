using System.Diagnostics.CodeAnalysis;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace Spoke;

public enum ModelTask { Write, Shorten, Expand, ChangeTone, Translate }
public sealed record ModelEndpoint(string Provider, string? BaseUrl, string Model)
{
    // These two always run on this PC. A compatible server can be here or elsewhere.
    private static readonly string[] OnlyLocal = ["ollama", "lmStudio"], Compatible = ["openaiCompatible", "anthropicCompatible"],
        Named = ["openai", "anthropic", "gemini", "mistral", "xai", "deepseek"];

    public static bool GmailDirectOnly(Account account) => !account.Sample && account.Kind == Spoke.Provider.Gmail;

    public static string[] ProvidersFor(Account account) => !account.Sample && account.Kind == null ? []
        : GmailDirectOnly(account) ? ["openai", "anthropic", .. OnlyLocal, .. Compatible] : [.. Named, .. OnlyLocal, .. Compatible];

    private bool DirectApi => (Provider, BaseUrl) is ("openai", "https://api.openai.com/v1") or ("anthropic", "https://api.anthropic.com/v1");
    internal bool CanUseRemote(bool gmail) => !RunsHere && Elsewhere() && (!gmail || DirectApi);
    internal bool Hosted => Named.Contains(Provider);
    internal bool RunsHere => OnlyLocal.Contains(Provider);

    // Ollama's names for models that its local server runs in the cloud. Other servers can forward
    // requests without saying so, which is why the user confirms it as well.
    internal static bool IsCloud(string model) =>
        model.Contains(":cloud", StringComparison.OrdinalIgnoreCase) || model.Contains("-cloud", StringComparison.OrdinalIgnoreCase);

    // The engine's canonical form has a numeric address, so no name is ever looked up.
    internal bool OnThisPC() => BaseUrl != null && Regex.IsMatch(BaseUrl,
        @"\Ahttps?://(127(\.(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])){3}|\[::1\])(:[0-9]{1,5})?(/|\z)", RegexOptions.CultureInvariant);

    // A server elsewhere needs HTTPS. Another spelling of an address on this PC isn't one.
    internal bool Elsewhere() => !OnThisPC() && BaseUrl != null && BaseUrl.StartsWith("https://", StringComparison.Ordinal) &&
        BaseUrl.AsSpan().IndexOfAny("@?#\\") < 0 && Uri.TryCreate(BaseUrl, UriKind.Absolute, out var uri) && uri.Host.Length > 0 && !uri.IsLoopback;

    public override string ToString() => Provider;
}
// Reject an older engine's local-only status when requesting Gmail's direct APIs.
// A saved route that is no longer allowed is ineligible, disabled and SampleOnly.
public sealed record EndpointStatus(bool Eligible, bool SampleOnly, bool LocalOnly, bool Enabled, ModelEndpoint? Endpoint,
    string? EndpointId, bool Loopback, bool GmailDirectOnly = false);
// One excerpt exactly as the prompt contains it. The ID is opaque and never shown.
public sealed record ModelSource(string Id, bool Own, string Text)
{
    public override string ToString() => nameof(ModelSource);

    // Whether a preview belongs to this draft and lists its excerpts one to one.
    // Missing fields arrive as null, so an incomplete reply fails here as well.
    internal static bool Bound(Draft draft, string accountId, string draftId, string? threadId, string[] ids, ModelSource[] sources) =>
        accountId == draft.AccountId && draftId == draft.Id && threadId == draft.ThreadId &&
        ids != null && sources != null && sources.All(s => s is { Id.Length: > 0, Text: not null }) &&
        sources.Select(s => s.Id).SequenceEqual(ids) && ids.Distinct().Count() == ids.Length &&
        (threadId != null || sources.Length == 0);
}
// Sources run oldest first and match SourceIds one to one.
public sealed record ModelPreview(string RequestId, string AccountId, string? ThreadId, string DraftId, string EndpointId,
    ModelEndpoint Endpoint, bool Loopback, string Instructions, string Prompt, string[] SourceIds,
    ModelSource[] Sources, int Omitted, int Withheld, bool Shortened, long ExpiresAt)
{
    internal bool Fits(Draft draft) => ModelSource.Bound(draft, AccountId, DraftId, ThreadId, SourceIds, Sources);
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
// Cloud allows the reviewed destination to receive the text. For a connected mailbox and a server on this PC, it says
// that the model runs here with forwarding off. Spoke can't check that.
public readonly record struct ModelApproval(bool Cloud, bool Billing, bool NoTraining = false)
{
    internal void Require(bool needsNoTraining = false)
    {
        if (!Cloud || !Billing || (needsNoTraining && !NoTraining)) throw new MailException("denied");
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

    // A model server and a ChatGPT plan share proposals. Checking one spends it and saves nothing.
    private Task<Draft> CheckProposal(string accountId, Draft draft, ModelProposal proposal, string? message, CancellationToken ct)
    {
        if (draft.AccountId != accountId || proposal.Revision != draft.Revision || proposal.ExpiresAt <= DateTimeOffset.UtcNow.ToUnixTimeSeconds())
            throw new MailException("conflict");
        return Call<Draft>(new { op = "endpoint", accountId, action = "check", proposal.ProposalId, draft, message }, ct, sensitive: true);
    }

    // The ID of a request also revokes the proposal it led to.
    private async Task CancelRequest(string accountId, string id)
    {
        try { await Call<Unit>(new { op = "endpoint", accountId, action = "cancel", id }).ConfigureAwait(false); }
        catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
    }

    // A selection and its key change together. Never hold this lane across a network request.
    public sealed class Endpoints
    {
        private readonly Mail mail;
        private readonly string accountId;
        private readonly bool sample, gmail;
        private readonly string[] providers;
        private readonly Vault vault;
        internal Endpoints(Mail mail, Account account, Vault vault)
        {
            (this.mail, accountId, sample, this.vault) = (mail, account.Id, account.Sample, vault);
            (gmail, providers) = (ModelEndpoint.GmailDirectOnly(account), ModelEndpoint.ProvidersFor(account));
        }

        private static void Allow([DoesNotReturnIf(false)] bool valid)
        {
            if (!valid) throw new MailException("denied");
        }

        private void Permit(ModelEndpoint endpoint)
        {
            Allow(providers.Contains(endpoint.Provider) && endpoint.Model != null);
            if ((endpoint.RunsHere || (gmail && !endpoint.Hosted)) && ModelEndpoint.IsCloud(endpoint.Model)) throw new MailException("cloudModel");
        }

        // The engine decides. Its answer also has to fit the mailbox's provider and the address itself.
        private EndpointStatus Eligible(EndpointStatus status)
        {
            Allow(status is { Eligible: true } && status.SampleOnly == sample && !status.LocalOnly && status.GmailDirectOnly == gmail);
            if (status.Endpoint is not { } endpoint)
            {
                Allow(status is { Enabled: false, EndpointId: null, Loopback: false });
                return status;
            }
            Permit(endpoint);
            Allow(!string.IsNullOrWhiteSpace(status.EndpointId) && (status.Loopback
                ? endpoint.OnThisPC() && !endpoint.Hosted
                : endpoint.CanUseRemote(gmail)));
            if (status.Loopback && ModelEndpoint.IsCloud(endpoint.Model)) throw new MailException("cloudModel");
            return status;
        }

        public async Task<EndpointStatus> Status(CancellationToken ct = default)
        {
            Allow(providers.Length > 0);
            var saved = await mail.EndpointStatus(accountId, ct).ConfigureAwait(false);
            // Rust reports a remote route that this mailbox never approved as disabled. Keep its
            // identity for stale-settings checks. Inspect still requires an eligible target.
            if (!sample && saved is { Eligible: false, Enabled: false, SampleOnly: true, Loopback: false, Endpoint: { } old } &&
                !saved.LocalOnly && saved.GmailDirectOnly == gmail && !old.OnThisPC() && !string.IsNullOrWhiteSpace(saved.EndpointId)) return saved;
            return Eligible(saved);
        }

        public async Task<EndpointStatus> Inspect(ModelEndpoint endpoint, CancellationToken ct = default)
        {
            Permit(endpoint);
            var found = Eligible(await mail.Call<EndpointStatus>(new { op = "endpoint", accountId, action = "inspect", endpoint }, ct).ConfigureAwait(false));
            // Only the address has a canonical form.
            Allow(found.Endpoint is { } target && target.Provider == endpoint.Provider && target.Model == endpoint.Model);
            return found;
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
                return target.Loopback ? [.. list.Models.Where(m => !ModelEndpoint.IsCloud(m))] : list.Models;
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
            approval.Require(gmail && !preview.Loopback);
            Require(draft.AccountId == accountId && preview.Fits(draft) && preview.ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds());
            var selected = new EndpointStatus(true, sample, false, true, preview.Endpoint, preview.EndpointId, preview.Loopback, gmail);
            var (_, key) = await Prepare(selected, null, false, ct).ConfigureAwait(false);
            try
            {
                var proposal = await mail.Call<ModelProposal>(new
                {
                    op = "endpoint", accountId, action = "submit", preview.RequestId, preview.EndpointId, draft,
                    confirmNoTraining = gmail && !preview.Loopback ? (bool?)approval.NoTraining : null,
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

        internal Task<Draft> Check(Draft draft, ModelProposal proposal, string? message, CancellationToken ct) =>
            mail.CheckProposal(accountId, draft, proposal, message, ct);

        public Task Cancel(string id) => mail.CancelRequest(accountId, id);
    }
}
