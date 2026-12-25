using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class EndpointTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("endpoint approvals, routing and credential lifetime", Credentials),
        ("endpoint recovery after failed or interrupted rotation", Recovery),
        ("model interruption before and during submission", Interruption),
        ("endpoint review, unsaved changes and cancellation", Review),
        ("model sources stay bound to the approved request", Sources)
    ];
    private static readonly Account Work = new("work", "sample", "me@example.invalid", "Me", [], "", true);
    private static readonly ModelEndpoint Remote = new("openaiCompatible", "https://example.invalid/v1", "example");
    private static readonly EndpointStatus Off = new(true, true, false, null, null, false);
    private static readonly ModelApproval Yes = new(true, true);
    private static readonly Draft Original = new("draft", Work.Id, null, "", "", "", "Example", "Original", [], null, null, 1);
    private static long Later => DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 90;

    private sealed class Server
    {
        public EndpointStatus Saved = Off;
        public string Generation = "a";
        public int Lists, Submissions, Setups, Checks, Cancels;
        public string[] Proposed = [];
        public Func<ModelPreview, object> OnPreview = preview => preview;
        public Action? OnCheck, OnSubmit, OnStatus;
        public readonly Script Engine = new();
        public Server() => Engine.On("endpoint", Endpoint);
        private object? Endpoint(JsonElement request)
        {
            var action = request.GetProperty("action").GetString();
            That(request.GetProperty("accountId").GetString() == Work.Id, "Mailbox");
            bool network = action is "submit" or "discover";
            if (network || action == "setup")
                That(request.GetProperty("confirmCloud").GetBoolean() && request.GetProperty("confirmBilling").GetBoolean(), "Both permissions");
            if (network)
                That(request.GetProperty("apiKey").ValueEquals("synthetic-key"), "Destination-bound key");
            else That(!request.TryGetProperty("apiKey", out _), "No key in settings, preview or check");
            switch (action)
            {
                case "status": OnStatus?.Invoke(); return Saved;
                case "inspect":
                case "setup":
                    var target = Wire.Read<ModelEndpoint>(request.GetProperty("endpoint"));
                    var id = Generation + target.BaseUrl;
                    if (action == "setup") { Setups++; return Saved = new(true, true, true, target, id, false); }
                    return new EndpointStatus(true, true, target == Saved.Endpoint && id == Saved.EndpointId, target, id, false);
                case "discover":
                    Lists++;
                    return new { endpointId = request.GetProperty("endpointId").GetString(), models = new[] { "one", "two" } };
                case "preview":
                    var draft = Wire.Read<Draft>(request.GetProperty("draft"));
                    return OnPreview(new("request", draft.AccountId, draft.ThreadId, draft.Id, Saved.EndpointId!, Saved.Endpoint!, false,
                        "System", "Input", [], [], 1, 2, true, Later));
                case "submit":
                    Submissions++;
                    OnSubmit?.Invoke();
                    return new ModelProposal("proposal", "Hello", "Hello\n\nSignature", Proposed, 1, Later, [new("placeholder", "Example")]);
                case "check":
                    Checks++;
                    OnCheck?.Invoke();
                    var text = request.TryGetProperty("message", out var edit) ? edit.GetString() : "Hello";
                    return Original with { Body = text + "\n\nSignature", Revision = 2 };
                case "disconnect": Saved = Off; return Saved;
                case "cancel": Cancels++; return null;
                default: throw new InvalidOperationException("Unexpected endpoint action");
            }
        }
    }

    private static Task Credentials() => StandIn.WithVault(async (root, vault) =>
    {
        var provider = new Server();
        await using var mail = new Mail(provider.Engine);
        await Fails("denied", () => mail.Models(Work with { Sample = false }, vault).Status());
        var client = mail.Models(Work, vault);
        var inspected = await client.Inspect(Remote);
        var key = "synthetic-key"u8.ToArray();
        await Fails("denied", () => client.Setup(Off, inspected, key, new(true, false)));
        That(key.All(b => b == 0) && provider.Setups == 0, "Declining charges consumes the key without setup");
        await Fails("denied", () => client.Discover(inspected, null, new(false, true), default));
        That(provider.Lists == 0, "Declining cloud processing blocks discovery");
        key = "synthetic-key"u8.ToArray();
        var listed = await client.Discover(inspected, key, Yes, default);
        That(listed.SequenceEqual(["one", "two"]) && key.All(b => b == 0) && !Directory.EnumerateFiles(root).Any(), "Discovery never saves");
        key = "synthetic-key"u8.ToArray();
        await client.Setup(Off, inspected, key, Yes);
        var saved = await client.Status();
        That(key.All(b => b == 0) && vault.EndpointKey("other", saved.EndpointId!) == null, "Clear input and isolate mailbox keys");
        await client.Setup(saved, await client.Inspect(Remote with { Model = "second" }), null, Yes);
        saved = await client.Status();
        await client.Discover(saved, null, Yes, default);
        var changed = await client.Inspect(Remote with { BaseUrl = "https://other.invalid/v1" });
        await Fails("unauthorized", () => client.Discover(changed, null, Yes, default));
        await Fails("unauthorized", () => client.Setup(saved, changed, null, Yes));
        That(provider.Lists == 2 && provider.Setups == 2, "New destination never borrows the first key");
        provider.Generation = "b";
        await Fails("conflict", () => client.Discover(saved, null, Yes, default));
        await Fails("conflict", () => client.Setup(saved, changed, "synthetic-key"u8.ToArray(), Yes));
        await client.Setup(saved, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        That(vault.EndpointKey("work", saved.EndpointId!) == null, "Previous generation deleted");
        await client.Disconnect(await client.Status());
        That(!Directory.EnumerateFiles(root).Any(), "Disconnect deletes the key");
        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        vault.Forget("work");
        That(!Directory.EnumerateFiles(root).Any(), "Mailbox removal deletes model keys");
    });

    private static Task Recovery() => StandIn.WithVault(async (root, vault) =>
    {
        var provider = new Server();
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Work, vault);
        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        var saved = await client.Status();
        var id = saved.EndpointId!;

        // Simulate a residual credential at the old path when a write fails after the engine save.
        var failing = new Vault(root, (_, _) =>
        {
            vault.StoreEndpoint(Work.Id, id, "residual"u8.ToArray());
            throw new IOException("Synthetic write failure");
        }, (_, _) => throw new InvalidOperationException("Rotation must not read the old key"));
        var replacement = "replacement"u8.ToArray();
        try
        {
            await mail.Models(Work, failing).Setup(saved, saved, replacement, Yes);
            throw new InvalidOperationException("Failed vault change reported success");
        }
        catch (IOException) { }
        That(replacement.All(b => b == 0) && provider.Setups == 2 && await client.Status() == Off &&
            vault.EndpointKey(Work.Id, id) == null, "A failed rotation disconnects and removes residual keys");

        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        vault.StoreEndpoint(Work.Id, "obsolete", "obsolete"u8.ToArray());
        await client.Reconcile();
        That(vault.EndpointKey(Work.Id, "obsolete") == null, "Reconciliation drops nonselected credentials");
        await client.Discover(saved, null, Yes, default);
        vault.BeginEndpointChange(Work.Id);
        await Fails("storage", () => client.Discover(saved, null, Yes, default));
        That(provider.Lists == 1, "An unfinished same-ID change blocks old-key access");
        await client.Reconcile();
        That(await client.Status() == Off && vault.EndpointKey(Work.Id, id) == null, "Reopening clears interrupted changes");
    });

    private static Task Interruption() => StandIn.WithVault(async (_, vault) =>
    {
        var provider = new Server();
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Work, vault);
        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        var preview = await client.Preview(Original, await client.Status(), ModelTask.Write, "Example", default);
        provider.OnStatus = () => throw new OperationCanceledException();
        await Canceled(client.Submit(Original, preview, Yes, default));
        That(provider.Submissions == 0, "No submission during interrupted preparation");
        provider.OnStatus = null;
        provider.OnSubmit = () => throw new OperationCanceledException();
        await Fails("modelInterrupted", () => client.Submit(Original, preview, Yes, default));
        That(provider.Submissions == 1, "Unexpected interruption surfaces without another attempt");
    });

    private static Task Review() => StandIn.WithVault(async (_, vault) =>
    {
        var provider = new Server();
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Work, vault);
        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        var saved = await client.Status();
        var preview = await client.Preview(Original, saved, ModelTask.Write, "Example", default);
        That(preview is { Instructions: "System", Prompt: "Input", Omitted: 1, Withheld: 2, Shortened: true }, "Exact preview");
        await Fails("denied", () => client.Submit(Original, preview, new(false, true), default));
        await Fails("conflict", () => client.Submit(Original, preview with { ExpiresAt = 0 }, Yes, default));
        await Fails("conflict", () => client.Submit(Original, preview with { EndpointId = "different" }, Yes, default));
        That(provider.Submissions == 0, "No attempt before approval and route validation");
        var proposal = await client.Submit(Original, preview, Yes, default);
        That(proposal.Warnings is [{ Kind: "placeholder" }] && proposal.Text.EndsWith("Signature"), "Review text and warning");
        var session = new DraftSession(mail, Original, "me@example.invalid");
        That(await session.ApplyModel(client, Original, proposal, "Edited", default) &&
            session.Current is { Body: "Edited\n\nSignature", Revision: 2 } && session.Dirty, "Accepted text remains an unsaved edit");
        That(!await session.ApplyModel(client, Original, proposal, null, default) && provider.Checks == 1, "No stale application");
        session = new DraftSession(mail, Original, "me@example.invalid");
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        provider.OnCheck = () => { entered.Set(); release.Wait(TimeSpan.FromSeconds(10)); };
        var applying = session.ApplyModel(client, Original, proposal, null, default);
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Check in flight");
        session.Edit(d => d with { Body = "Typed during review" });
        release.Set();
        That(!await applying && session.Current.Body == "Typed during review", "Late check preserves typing");
        entered.Reset();
        release.Reset();
        provider.OnSubmit = () => { entered.Set(); release.Wait(TimeSpan.FromSeconds(10)); };
        provider.Engine.Canceled = _ => release.Set();
        using var stop = new CancellationTokenSource();
        var sending = client.Submit(Original, preview, Yes, stop.Token);
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Submission in flight");
        stop.Cancel();
        await Canceled(sending);
        That(release.IsSet && provider.Submissions == 2, "Host cancellation and no retry");
    });

    private static Task Sources() => StandIn.WithVault(async (_, vault) =>
    {
        ModelSource first = new("a", true, "The total is $400."), correction = new("c", false, "Correction: $450.");
        static ModelPreview With(ModelPreview preview, params ModelSource[] sources) =>
            preview with { SourceIds = [.. sources.Select(s => s.Id)], Sources = sources };
        var provider = new Server { OnPreview = p => With(p, first, correction), Proposed = ["a", "c"] };
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Work, vault);
        await client.Setup(Off, await client.Inspect(Remote), "synthetic-key"u8.ToArray(), Yes);
        var saved = await client.Status();
        var reply = Original with { ThreadId = "thread" };
        Task<ModelPreview> Ask(Draft draft, ModelTask task = ModelTask.Write) => client.Preview(draft, saved, task, "Example", default);

        var preview = await Ask(reply);
        That(preview.ThreadId == "thread" && preview.Sources.SequenceEqual([first, correction]), "Exact excerpts, ending with the correction");
        await client.Submit(reply, preview, Yes, default);
        foreach (string[] ids in new string[][] { ["c", "a"], ["a"], ["a", "c", "d"], [] })
        {
            provider.Proposed = ids;
            await Fails("conflict", () => client.Submit(reply, preview, Yes, default));
        }

        int sent = provider.Submissions;
        await Fails("conflict", () => client.Submit(reply with { ThreadId = "other" }, preview, Yes, default));
        await Fails("conflict", () => client.Submit(reply with { Id = "other" }, preview, Yes, default));
        await Fails("conflict", () => client.Submit(reply, preview with { AccountId = "other" }, Yes, default));
        await Fails("conflict", () => client.Submit(reply, preview with { Sources = [correction, first] }, Yes, default));
        That(provider.Submissions == sent, "Nothing is sent for sources of another request");

        foreach (var broken in new Func<ModelPreview, object>[]
        {
            p => With(p, first, correction) with { AccountId = "other" },
            p => With(p, first, correction) with { ThreadId = "other" },
            p => With(p, first, correction) with { ThreadId = null },
            p => With(p, first, correction) with { DraftId = "other" },
            p => With(p, first, correction) with { Sources = [correction, first] },
            p => With(p, first, correction) with { Sources = [first] },
            p => With(p, first, correction) with { SourceIds = ["a"] },
            p => With(p, first, first),
            p => With(p, first with { Id = "" }),
            p => p with { Sources = null! },
            p => p with { Sources = [null!] },
            p => With(p, first with { Text = null! })
        })
        {
            provider.OnPreview = broken;
            int cancels = provider.Cancels;
            await Fails("conflict", () => Ask(reply));
            That(provider.Cancels == cancels + 1, "A mismatched preview is revoked");
        }
        provider.OnPreview = p => With(p, first);
        await Fails("conflict", () => Ask(Original));
        await Fails("conflict", () => Ask(reply, ModelTask.Shorten));
        provider.OnPreview = p => p;
        That((await Ask(reply, ModelTask.Shorten)).Sources.Length == 0, "Draft-only tasks have no sources");
    });

    // Only local operations against the native library. Neither discovery nor submit belongs in this test.
    public static Task Native() => StandIn.WithVault(async (_, vault) =>
    {
        await using var store = await Store.Sample();
        var client = store.Mail.Models(store.Work, vault);
        var inspected = await client.Inspect(new("ollama", null, "sample"));
        That(inspected is { Enabled: false, Loopback: true, Endpoint.BaseUrl: "http://127.0.0.1:11434/v1" }, "Canonical loopback");
        await client.Setup(await client.Status(), inspected, null, Yes);
        await store.Restart();
        client = store.Mail.Models(store.Work, vault);
        var saved = await client.Status();
        That(saved == inspected with { Enabled = true }, "Selection survives restart");
        var draft = await store.Mail.Compose("work", ComposeMode.Reply, "quote");
        var request = await client.Preview(draft, saved, ModelTask.Write, "Write a fictional reply", default);
        That(request.SourceIds.Length > 0 && request.Prompt.Contains("Write a fictional reply") && request.Instructions.Length > 0, "Exact native context");
        That(request.AccountId == draft.AccountId && request.DraftId == draft.Id && request.ThreadId == draft.ThreadId &&
            request.Sources.Select(s => s.Id).SequenceEqual(request.SourceIds) &&
            request.Sources.All(s => s.Text.Length > 0), "Native sources belong to this draft");
        await client.Cancel(request.RequestId);
        await client.Disconnect(saved);
        That(await client.Status() == Off, "Disconnected");
        vault.StoreEndpoint("work", "orphan", "obsolete"u8.ToArray());
        var reopened = await Session.Open(vault, sample: true);
        await using var reopenedMail = reopened.Mail;
        That(vault.EndpointKey("work", "orphan") == null, "Sample session opening cleans up disconnected credentials");
    });
}
