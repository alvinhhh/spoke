using System.Net;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public sealed record PairStatus([property: JsonRequired] bool Enabled, PairDevice[] Devices, [property: JsonRequired] string? Address)
{
    public override string ToString() => nameof(PairStatus);
}

public sealed record PairPoll(bool Enabled, PairDevice[] Devices, string? Address, PairPrompt[] Prompts)
{
    public override string ToString() => nameof(PairPoll);
}

public sealed record PairDevice(string Id, string Name, long PairedAt, [property: JsonRequired] long? LastSeen)
{
    public override string ToString() => nameof(PairDevice);
}

public sealed record PairInvitation(string[] Rows, long ExpiresAt)
{
    public override string ToString() => nameof(PairInvitation);
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed record PairPrompt(string PromptId, string Kind, string? Name, PairDevice? Replaces,
    PairDevice? Device, PairBrief? Brief, bool Writing)
{
    public override string ToString() => nameof(PairPrompt);
}

public sealed record PairBrief(string Instruction, PairExcerpt[] Excerpts)
{
    public override string ToString() => nameof(PairBrief);
}

public sealed record PairExcerpt([property: JsonRequired] bool Mine, string Text)
{
    public override string ToString() => nameof(PairExcerpt);
}

public sealed record PairWriting(string WritingId, string Instructions, string Prompt)
{
    public override string ToString() => nameof(PairWriting);
}

public sealed partial class Mail
{
    public PairingClient Pairing() => new(this);

    public sealed class PairingClient
    {
        private readonly Mail mail;
        private const long MaxUnixTime = 253402300799; // DateTimeOffset.MaxValue in Unix seconds.
        internal PairingClient(Mail mail) => this.mail = mail;

        // An approval can wait for the phone. Pause, decline and revocation must be able to interrupt it.
        private async Task<T> Ask<T>(object request, CancellationToken ct, Func<JsonElement, T> read, bool stored = false)
        {
            try
            {
                return read(await mail.Call<JsonElement>(request, ct, stored: stored, sensitive: true).ConfigureAwait(false));
            }
            // Neither a parser diagnostic nor an unexpected error string may quote private data.
            catch (Exception e) when (e is JsonException or InvalidOperationException and not ObjectDisposedException or KeyNotFoundException)
            {
                throw new MailException("internal");
            }
            catch (MailException e) when (e.Code is not ("invalid" or "tooLarge" or "address" or "invitation" or "code" or
                "declined" or "expired" or "offline" or "notPaired" or "wrongDevice" or "replayed" or "scope" or "stale" or
                "failed" or "busy" or "protocol" or "unsupported" or "locked" or "storage" or "internal" or "unavailable" or
                "denied" or "conflict"))
            {
                throw new MailException("internal");
            }
        }

        private Task Done(object request, CancellationToken ct) => Ask<Unit>(request, ct,
            data => data.ValueKind == JsonValueKind.Null ? default : throw new MailException("internal"), stored: true);

        private static bool Local(string address) =>
            IPEndPoint.TryParse(address, out var endpoint) && endpoint.Port > 0 && endpoint.ToString() == address &&
            (IPAddress.IsLoopback(endpoint.Address) || endpoint.Address.IsIPv6UniqueLocal ||
             endpoint.Address.GetAddressBytes() is [10, _, _, _] or [172, >= 16 and <= 31, _, _] or [192, 168, _, _] or [169, 254, _, _]);

        private static bool Name(string? name) => !string.IsNullOrWhiteSpace(name) && Encoding.UTF8.GetByteCount(name) <= 64 &&
            !name.Any(c => char.IsControl(c) || c is '\u061c' or '\u200b' or '\u200e' or '\u200f' or '\ufeff' or
                >= '\u2028' and <= '\u202e' or >= '\u2060' and <= '\u206f');

        private static bool Device(PairDevice? d) => d != null && !string.IsNullOrWhiteSpace(d.Id) &&
            d.Id.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_') && Name(d.Name) &&
            d.PairedAt is > 0 and <= MaxUnixTime && d.LastSeen is null or > 0 and <= MaxUnixTime;

        private static PairStatus ReadStatus(JsonElement data)
        {
            var s = Wire.Read<PairStatus>(data);
            return s.Devices is { Length: <= 8 } && s.Devices.All(Device) &&
                s.Devices.DistinctBy(d => d.Id).Count() == s.Devices.Length &&
                (s.Address == null || Local(s.Address)) && (s.Enabled || s.Address == null && s.Devices.Length == 0)
                ? s : throw new MailException("internal");
        }

        private static PairPoll ReadPoll(JsonElement data)
        {
            var s = ReadStatus(data);
            var prompts = data.GetProperty("prompts");
            if (prompts.GetArrayLength() > 9) throw new MailException("internal");
            var result = new List<PairPrompt>();
            foreach (var raw in prompts.EnumerateArray())
            {
                var p = Wire.Read<PairPrompt>(raw);
                // A missing replacement or writing flag could change what the user agrees to.
                bool valid = p.Kind switch
                {
                    "phone" => Name(p.Name) && raw.TryGetProperty("replaces", out _) && raw.EnumerateObject().Count() == 4 &&
                        (p.Replaces == null || Known(p.Replaces)),
                    "draft" => Known(p.Device) && raw.TryGetProperty("writing", out _) && raw.EnumerateObject().Count() == 5 &&
                        p.Brief is { Instruction: not null, Excerpts.Length: > 0 and <= 50 } brief &&
                        brief.Excerpts.All(e => e != null && !string.IsNullOrWhiteSpace(e.Text)) &&
                        Encoding.UTF8.GetByteCount(brief.Instruction) <= 1024 && brief.Excerpts.Sum(e => Encoding.UTF8.GetByteCount(e.Text)) <= 16384,
                    _ => false
                };
                if (!valid || !s.Enabled || string.IsNullOrWhiteSpace(p.PromptId) || result.Any(r => r.PromptId == p.PromptId))
                    throw new MailException("internal");
                result.Add(p);
            }
            return new(s.Enabled, s.Devices, s.Address, [.. result]);

            // Last contact can advance between opening the request and polling.
            bool Known(PairDevice? d) => d != null && Device(d) && s.Devices.Any(current =>
                current.Id == d.Id && current.Name == d.Name && current.PairedAt == d.PairedAt);
        }

        public Task<PairStatus> Status(CancellationToken ct = default) =>
            Ask(new { op = "pairing", action = "status" }, ct, ReadStatus);

        // Whether there may be a pairing to remove. One that can't be read counts too.
        public async Task<bool> Kept(CancellationToken ct = default)
        {
            try { return (await Status(ct).ConfigureAwait(false)).Enabled; }
            catch (MailException) { return true; }
        }

        public Task<PairStatus> Enable(CancellationToken ct = default) =>
            Ask(new { op = "pairing", action = "enable" }, ct, data =>
                ReadStatus(data) is { Enabled: true } s ? s : throw new MailException("conflict"), stored: true);

        public Task<PairStatus> Remove(string deviceId, CancellationToken ct = default) =>
            Ask(new { op = "pairing", action = "remove", deviceId }, ct, data =>
                ReadStatus(data) is { Enabled: true } s && s.Devices.All(d => d.Id != deviceId)
                    ? s : throw new MailException("conflict"), stored: true);

        public Task<PairStatus> Listen(string address, bool trusted, CancellationToken ct = default)
        {
            if (!trusted) throw new MailException("denied");
            if (!Local(address)) throw new MailException("address");
            return Ask(new { op = "pairing", action = "listen", address, trusted }, ct, data =>
                ReadStatus(data) is { Enabled: true } s && s.Address == address ? s : throw new MailException("conflict"), stored: true);
        }

        public Task Pause(CancellationToken ct = default) => Done(new { op = "pairing", action = "pause" }, ct);
        public Task Disable(CancellationToken ct = default) => Done(new { op = "pairing", action = "disable" }, ct);

        public Task<PairInvitation> Invite(CancellationToken ct = default) =>
            Ask(new { op = "pairing", action = "invite" }, ct, data =>
            {
                var qr = Wire.Read<PairInvitation>(data);
                if (qr.Rows is not { Length: >= 21 and <= 177 } rows || rows.Length % 4 != 1 ||
                    rows.Any(row => row == null || row.Length != rows.Length || row.Any(c => c is not ('0' or '1'))) ||
                    qr.ExpiresAt > MaxUnixTime) throw new MailException("internal");
                return qr.ExpiresAt > DateTimeOffset.UtcNow.ToUnixTimeSeconds() ? qr : throw new MailException("expired");
            });

        public Task CancelInvite(CancellationToken ct = default) => Done(new { op = "pairing", action = "cancelInvite" }, ct);
        public Task<PairPoll> Poll(CancellationToken ct = default) => Ask(new { op = "pairing", action = "poll" }, ct, ReadPoll);

        public Task<PairDevice> ApprovePhone(string promptId, string code, CancellationToken ct = default)
        {
            if (code is not { Length: 6 } || !code.All(char.IsAsciiDigit)) throw new MailException("code");
            return Ask(new { op = "pairing", action = "approvePhone", promptId, code }, ct, data =>
            {
                var phone = Wire.Read<PairDevice>(data);
                return Device(phone) ? phone : throw new MailException("internal");
            }, stored: true);
        }

        public async Task Decline(string promptId, CancellationToken ct = default)
        {
            try { await Done(new { op = "pairing", action = "decline", promptId }, ct).ConfigureAwait(false); }
            catch (MailException e) when (e.Code == "conflict") { } // Another stop or the engine already consumed it.
        }

        public Task<PairWriting> BeginWriting(string promptId, CancellationToken ct = default) =>
            Ask(new { op = "pairing", action = "beginWriting", promptId }, ct, data =>
            {
                var writing = Wire.Read<PairWriting>(data);
                return !string.IsNullOrWhiteSpace(writing.WritingId) && !string.IsNullOrWhiteSpace(writing.Instructions) &&
                    !string.IsNullOrWhiteSpace(writing.Prompt) ? writing : throw new MailException("internal");
            });

        public Task FinishWriting(string promptId, string writingId, string text, CancellationToken ct = default) =>
            Done(new { op = "pairing", action = "finishWriting", promptId, writingId, text }, ct);
    }
}
