using System.Net;

namespace Spoke;

// Owns one panel's listener and local model request. The engine owns trust,
// invitations, consent, expiry and the connection to the phone.
public sealed class PairingSession(Mail mail, Func<Task<string[]>> addresses,
    Func<string, string, CancellationToken, Task<string>> generate) : IAsyncDisposable
{
    private readonly Lock gate = new();
    private readonly SemaphoreSlim transition = new(1);
    private readonly CancellationTokenSource panel = new();
    private CancellationTokenSource? listener;
    private sealed class Answer(string id, CancellationToken listener) : IDisposable
    {
        public string Id { get; } = id;
        public CancellationTokenSource Source { get; } = CancellationTokenSource.CreateLinkedTokenSource(listener);
        public bool Returning { get; set; }
        public void Dispose() => Source.Dispose();
    }

    private Answer? writing;
    private Task? closing;

    public Mail.PairingClient Client { get; } = mail.Pairing();
    public CancellationToken Token => panel.Token;

    // Only private IPv4 and unscoped local IPv6 addresses belong in the picker.
    public static bool PrivateAddress(IPAddress ip) =>
        ip.GetAddressBytes() is [10, _, _, _] or [172, >= 16 and <= 31, _, _] or [192, 168, _, _] ||
        ip.IsIPv6UniqueLocal && ip.ScopeId == 0;

    public async Task<PairStatus> Start(string ip, bool trusted)
    {
        if (!trusted) throw new MailException("denied");
        if (!IPAddress.TryParse(ip, out var address) || address.ToString() != ip || !PrivateAddress(address))
            throw new MailException("address");
        await transition.WaitAsync(Token).ConfigureAwait(false);
        try
        {
            CancellationTokenSource source;
            lock (gate)
            {
                Token.ThrowIfCancellationRequested();
                if (listener != null) throw new MailException("conflict");
                listener = source = CancellationTokenSource.CreateLinkedTokenSource(Token);
            }
            try
            {
                if (!(await addresses().ConfigureAwait(false)).Contains(ip, StringComparer.Ordinal)) throw new MailException("address");
                var endpoint = new IPEndPoint(address, 48972).ToString();
                var status = await Client.Listen(endpoint, true, source.Token).ConfigureAwait(false);
                source.Token.ThrowIfCancellationRequested();
                return status;
            }
            catch
            {
                lock (gate) listener = null;
                source.Cancel();
                source.Dispose();
                // A listener may have opened just before cancellation or a rejected reply.
                await Client.Pause().ConfigureAwait(false);
                throw;
            }
        }
        finally { transition.Release(); }
    }

    public async Task StopListening()
    {
        lock (gate) listener?.Cancel();
        await transition.WaitAsync().ConfigureAwait(false);
        try
        {
            lock (gate)
            {
                listener?.Cancel();
                listener?.Dispose();
                listener = null;
            }
            // This also interrupts a pending phone approval, on a separate call.
            await Client.Pause().ConfigureAwait(false);
        }
        finally { transition.Release(); }
    }

    // True means the result was already in transit. The phone may still receive it.
    public bool CancelWriting(string promptId)
    {
        lock (gate)
        {
            if (writing is not { } work || work.Id != promptId) return false;
            work.Source.Cancel();
            return work.Returning;
        }
    }

    public void Observe(PairPoll poll)
    {
        lock (gate)
        {
            // The engine takes the prompt out of the queue before returning an answer.
            // Its disappearance then means delivery has started, not that the phone hung up.
            if (writing is { Returning: false } work && !poll.Prompts.Any(p => p.PromptId == work.Id && p.Kind == "draft"))
                work.Source.Cancel();
        }
    }

    public async Task Generate(PairPrompt prompt)
    {
        var id = prompt.PromptId;
        var valid = prompt is { Kind: "draft", Device: not null, Brief: not null, Writing: false };
        Answer? work = null;
        lock (gate)
        {
            Token.ThrowIfCancellationRequested();
            // A second click on the same request must never decline the first click.
            if (writing?.Id == id) throw new MailException("conflict");
            if (valid && listener is { IsCancellationRequested: false } && writing == null)
                writing = work = new Answer(id, listener.Token);
        }
        try
        {
            if (!valid) throw new MailException("invalid");
            if (work == null) throw new MailException("conflict");
            var token = work.Source.Token;
            var request = await Client.BeginWriting(id, token).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            var answer = await generate(request.Instructions, request.Prompt, token).ConfigureAwait(false);
            lock (gate)
            {
                // Some model implementations complete with a partial answer on cancellation.
                token.ThrowIfCancellationRequested();
                work.Returning = true;
            }
            await Client.FinishWriting(id, request.WritingId, answer, token).ConfigureAwait(false);
        }
        catch
        {
            if (prompt is { Kind: "draft", Writing: false } && !Token.IsCancellationRequested)
            {
                try { await Client.Decline(id).ConfigureAwait(false); }
                catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
            }
            throw;
        }
        finally
        {
            if (work != null)
            {
                lock (gate) writing = null;
                work.Dispose();
            }
        }
    }

    private async Task Close()
    {
        // Pause is idempotent. A second failure is observed by the window on disposal.
        try { await StopListening().ConfigureAwait(false); }
        catch (MailException) { await StopListening().ConfigureAwait(false); }
    }

    public ValueTask DisposeAsync()
    {
        lock (gate)
        {
            panel.Cancel();
            return new(closing ??= Close());
        }
    }
}
