using System.Collections.Concurrent;
using System.Net;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class PairingSessionTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("pairing requires the selected private network", Trust),
        ("closing interrupts a listener that is starting", Closing),
        ("local pairing request returns only the answer", Complete),
        ("pairing cancellation discards late output", CanceledOutput),
        ("pairing model failure declines the request", FailedModel),
        ("a poll during return cannot cancel the answer", PollWhileReturning),
        ("a phone can be stopped during return", StopWhileReturning),
        ("two stops consume a request once", StopTwice),
        ("a second phone is declined while a model is stopping", RestartWhileCanceling),
        ("a failed pause is retried and reported", PauseFailure)
    ];

    private const string Ip = "192.168.1.20", Address = Ip + ":48972";
    private static readonly PairPrompt Draft = new("prompt", "draft", null, null,
        new("phone", "Spoke phone", 1, null), new("Reply", [new(false, "Question")]), false);

    private static Task<string[]> Available() => Task.FromResult(new[] { Ip });

    private sealed class Device
    {
        public readonly ConcurrentQueue<string> Steps = new();
        public readonly TaskCompletionSource Started = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public readonly TaskCompletionSource<string> Output = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public CancellationToken ModelToken;
        public Action? Returning, Pausing;
        public Action<string>? Declining;

        public Mail Open() => new(new Script().On("pairing", request =>
        {
            var action = request.GetProperty("action").GetString()!;
            Steps.Enqueue(action);
            switch (action)
            {
                case "listen":
                    That(request.GetProperty("address").ValueEquals(Address), "Use the selected address only");
                    return new PairStatus(true, [], Address);
                case "beginWriting": return new PairWriting("once", "Instructions", "Excerpt");
                case "finishWriting":
                    That(request.GetProperty("writingId").ValueEquals("once") && request.GetProperty("text").ValueEquals("Answer"),
                        "Use the same request and the unmodified local model output");
                    Returning?.Invoke();
                    return null;
                case "pause": Pausing?.Invoke(); return null;
                case "decline": Declining?.Invoke(request.GetProperty("promptId").GetString()!); return null;
                default: throw new InvalidOperationException("Unexpected pairing request");
            }
        }));

        public Task<string> Model(string instructions, string prompt, CancellationToken token)
        {
            That(instructions == "Instructions" && prompt == "Excerpt", "Use exactly the engine's request");
            ModelToken = token;
            Started.SetResult();
            return Output.Task;
        }
    }

    private static async Task Trust()
    {
        foreach (var ip in new[] { "10.0.0.4", "172.16.0.1", "172.31.255.254", Ip, "fd00::8" })
            That(PairingSession.PrivateAddress(IPAddress.Parse(ip)), "Eligible address");
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        foreach (var ip in new[] { "0.0.0.0", "::", "127.0.0.1", "localhost", "172.32.1.1", "100.64.0.1", "169.254.1.2",
            "::1", "::ffff:192.168.1.20", "2001:db8::1", "fd00::8%4", "10.1", "fe80::3" })
            await Fails("address", () => session.Start(ip, true));
        await Fails("denied", () => session.Start(Ip, false));
        await Fails("address", () => session.Start("10.0.0.4", true));
        await Fails("conflict", () => session.Generate(Draft));
        That(device.Steps.All(s => s is "pause" or "decline"), "No listener or model before trust and a current network");
    }

    private static async Task Closing()
    {
        var device = new Device();
        await using var mail = device.Open();
        var addresses = new TaskCompletionSource<string[]>(TaskCreationOptions.RunContinuationsAsynchronously);
        var session = new PairingSession(mail, () => addresses.Task, device.Model);
        var start = session.Start(Ip, true);
        var stop = session.DisposeAsync();
        addresses.SetResult([Ip]);
        await Canceled(start);
        await stop;
        await Canceled(session.Start(Ip, true));
        await session.DisposeAsync();
        That(device.Steps.All(s => s == "pause") && session.Token.IsCancellationRequested, "Closing prevents a late bind");
    }

    private static async Task Complete()
    {
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        await session.Start(Ip, true);
        var generating = session.Generate(Draft);
        await device.Started.Task;
        await Fails("conflict", () => session.Generate(Draft));
        session.Observe(new(true, [Draft.Device!], Address, [Draft with { Writing = true }]));
        session.CancelWriting("other");
        That(!device.ModelToken.IsCancellationRequested, "Only the current request can cancel this response");
        device.Output.SetResult("Answer");
        await generating;
        That(device.Steps.SequenceEqual(["listen", "beginWriting", "finishWriting"]), "Exactly one approved answer");
    }

    private static async Task PollWhileReturning()
    {
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        await session.Start(Ip, true);
        device.Returning = () => session.Observe(new(true, [Draft.Device!], Address, []));
        device.Output.SetResult("Answer");
        await session.Generate(Draft);
        That(!device.ModelToken.IsCancellationRequested && !device.Steps.Contains("decline"),
            "The engine removes an approved prompt before network delivery");
    }

    private static async Task StopWhileReturning()
    {
        foreach (var alreadyDelivered in new[] { false, true })
        {
            var device = new Device();
            await using var mail = device.Open();
            await using var session = new PairingSession(mail, Available, device.Model);
            await session.Start(Ip, true);
            device.Returning = () =>
            {
                That(session.CancelWriting(Draft.PromptId), "Report that the reply may be in transit");
                if (!alreadyDelivered) throw new OperationCanceledException();
            };
            device.Output.SetResult("Answer");
            // A confirmed return must survive a late stop. It cannot be taken back.
            if (alreadyDelivered) await session.Generate(Draft);
            else await Canceled(session.Generate(Draft));
            That(device.ModelToken.IsCancellationRequested && device.Steps.Count(s => s == "finishWriting") == 1,
                "Stop still reaches the returning request with no automatic retry");
        }
    }

    private static async Task StopTwice()
    {
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        await session.Start(Ip, true);
        int declines = 0;
        device.Declining = _ => { if (Interlocked.Increment(ref declines) > 1) throw new MailException("conflict"); };
        var generating = session.Generate(Draft);
        await device.Started.Task;
        That(!session.CancelWriting(Draft.PromptId), "Nothing is in transit during generation");
        device.Output.SetResult("Answer");
        await Canceled(generating);
        await session.Client.Decline(Draft.PromptId);
        That(declines == 2 && !device.Steps.Contains("finishWriting"), "No error if the panel also declines");
        device.Declining = _ => throw new MailException("offline");
        await Fails("offline", () => session.Client.Decline(Draft.PromptId));
    }

    private static async Task RestartWhileCanceling()
    {
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        await session.Start(Ip, true);
        var pending = session.Generate(Draft);
        await device.Started.Task;
        await session.StopListening();
        await session.Start(Ip, true);
        var declined = new ConcurrentQueue<string>();
        device.Declining = declined.Enqueue;
        await Fails("conflict", () => session.Generate(Draft with { PromptId = "next" }));
        That(declined.SequenceEqual(["next"]), "The next phone is not left waiting");
        device.Output.SetResult("Answer");
        await Canceled(pending);
        That(device.Steps.Count(s => s == "beginWriting") == 1 && !device.Steps.Contains("finishWriting"),
            "No generation for the other phone or delivery from the previous session");
    }

    private static async Task PauseFailure()
    {
        foreach (int failures in new[] { 1, 2 })
        {
            var device = new Device();
            int attempts = 0;
            device.Pausing = () => { if (++attempts <= failures) throw new MailException("internal"); };
            await using var mail = device.Open();
            var session = new PairingSession(mail, Available, device.Model);
            await session.Start(Ip, true);
            var closing = session.DisposeAsync().AsTask();
            if (failures == 1) await closing;
            else await Fails("internal", () => closing);
            That(attempts == 2 && session.Token.IsCancellationRequested && closing == session.DisposeAsync().AsTask(),
                "Observe the same bounded close even on a second failure");
        }
    }

    private static async Task CanceledOutput()
    {
        foreach (var reason in new[] { "decline", "expired", "stop", "close" })
        {
            var device = new Device();
            await using var mail = device.Open();
            await using var session = new PairingSession(mail, Available, device.Model);
            await session.Start(Ip, true);
            var generating = session.Generate(Draft);
            await device.Started.Task;
            switch (reason)
            {
                case "decline": session.CancelWriting(Draft.PromptId); break;
                case "expired": session.Observe(new(true, [Draft.Device!], Address, [])); break;
                case "stop": await session.StopListening(); break;
                case "close": await session.DisposeAsync(); break;
            }
            That(device.ModelToken.IsCancellationRequested, "Stop the local model");
            device.Output.SetResult("Answer");
            await Canceled(generating);
            That(!device.Steps.Contains("finishWriting"), "Never return a canceled model result");
        }
    }

    private static async Task FailedModel()
    {
        var device = new Device();
        await using var mail = device.Open();
        await using var session = new PairingSession(mail, Available, device.Model);
        await session.Start(Ip, true);
        device.Output.SetException(new MailException("modelBusy"));
        await Fails("modelBusy", () => session.Generate(Draft));
        That(device.Steps.SequenceEqual(["listen", "beginWriting", "decline"]), "No retry or fallback after failure");
    }

    // Actual encrypted stores. This never opens a listener or runs a model.
    public static async Task Native()
    {
        await using var store = await Store.Sample();
        var client = store.Mail.Pairing();
        That(await client.Status() is { Enabled: false, Address: null }, "Off on first launch");
        That(await client.Enable() is { Enabled: true, Address: null, Devices: [] }, "No implicit invitation");
        await client.Pause();
        await store.Restart();
        client = store.Mail.Pairing();
        That(await client.Status() is { Enabled: true, Address: null }, "No listener after restart");
        await client.Disable();
        await store.Restart();
        That(await store.Mail.Pairing().Status() is { Enabled: false, Address: null, Devices: [] }, "Removal persisted");
    }

    // The store that the connected app opens. This PC's own mailboxes play no part, so it has none.
    public static Task NativeConnected() => StandIn.WithVault(async (_, vault) =>
    {
        await using (var mail = await vault.Open(false))
        {
            var client = mail.Pairing();
            That((await mail.Accounts()).Length == 0 && !await client.Kept(), "Off on first launch");
            That(await client.Enable() is { Enabled: true, Address: null, Devices: [] }, "Turned on without a sample mailbox");
            await Fails("unavailable", () => client.Invite());
            await client.Pause();
        }
        await using (var mail = await vault.Open(false))
        {
            var client = mail.Pairing();
            That(await client.Kept() && await client.Status() is { Enabled: true, Address: null }, "Kept, but not listening after a restart");
            await client.Disable();
        }
        await using (var mail = await vault.Open(false)) That(!await mail.Pairing().Kept(), "Turned off for good");
    });
}
