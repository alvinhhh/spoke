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
        ("model sources stay bound to the approved request", Sources),
        ("connected mail reaches only a model server on this PC", Connected),
        ("connected mail refuses other providers, addresses and cloud models", LocalOnly),
        ("blocked saved endpoints can be disconnected or replaced locally", BlockedRoute),
        ("local model keys follow their connected mailbox", ConnectedKeys)
    ];
    private static readonly Account Work = new("work", "sample", "me@example.invalid", "Me", [], "", true);
    private static readonly ModelEndpoint Remote = new("openaiCompatible", "https://example.invalid/v1", "example");
    private static readonly EndpointStatus Off = new(true, true, false, false, null, null, false);
    private static readonly Account Real = new("real", "graph", "real@example.invalid", "Real", [], "", false);
    private static readonly ModelEndpoint Local = new("ollama", null, "small");
    private const string LocalBase = "http://127.0.0.1:11434/v1";
    private static readonly EndpointStatus RealOff = new(true, false, true, false, null, null, false);
    private static readonly ModelApproval Yes = new(true, true);
    private static readonly Draft Original = new("draft", Work.Id, null, "", "", "", "Example", "Original", [], null, null, 1);
    private static long Later => DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 90;

    private sealed class Server
    {
        public EndpointStatus Saved = Off;
        public string Generation = "a";
        // As the engine answers: connected mail needs loopback, sample mail can use any server.
        public Account Owner = Work;
        public string? Key = "synthetic-key";
        public string[] Models = ["one", "two"];
        public Func<EndpointStatus, EndpointStatus> OnRoute = status => status;
        public int Calls, Lists, Submissions, Setups, Checks, Cancels;
        public string[] Proposed = [];
        public Func<ModelPreview, object> OnPreview = preview => preview;
        public Action? OnCheck, OnSubmit, OnStatus;
        public readonly Script Engine = new();
        public Server() => Engine.On("endpoint", Endpoint);
        private EndpointStatus Route(ModelEndpoint target, bool enabled)
        {
            var address = target.Provider == "ollama" ? LocalBase : target.BaseUrl!.Replace("//localhost", "//127.0.0.1");
            bool loopback = address.StartsWith("http://127.0.0.1"), eligible = Owner.Sample || loopback;
            var id = Generation + address;
            // Only the canonical form of a local server differs from what was asked for.
            if (loopback) target = target with { BaseUrl = address };
            return OnRoute(new(eligible, Owner.Sample || !eligible, !Owner.Sample,
                eligible && (enabled || target == Saved.Endpoint && id == Saved.EndpointId), target, id, loopback));
        }
        private object? Endpoint(JsonElement request)
        {
            Calls++;
            var action = request.GetProperty("action").GetString();
            That(request.GetProperty("accountId").GetString() == Owner.Id, "Mailbox");
            bool network = action is "submit" or "discover";
            if (network || action == "setup")
                That(request.GetProperty("confirmCloud").GetBoolean() && request.GetProperty("confirmBilling").GetBoolean(), "Both permissions");
            if (network)
                That((request.TryGetProperty("apiKey", out var sent) ? sent.GetString() : null) == Key, "Destination-bound key");
            else That(!request.TryGetProperty("apiKey", out _), "No key in settings, preview or check");
            switch (action)
            {
                case "status": OnStatus?.Invoke(); return Saved;
                case "inspect":
                case "setup":
                    var target = Wire.Read<ModelEndpoint>(request.GetProperty("endpoint"));
                    if (action == "inspect") return Route(target, false);
                    Setups++;
                    return Saved = Route(target, true);
                case "discover":
                    Lists++;
                    return new { endpointId = request.GetProperty("endpointId").GetString(), models = Models };
                case "preview":
                    var draft = Wire.Read<Draft>(request.GetProperty("draft"));
                    return OnPreview(new("request", draft.AccountId, draft.ThreadId, draft.Id, Saved.EndpointId!, Saved.Endpoint!, Saved.Loopback,
                        "System", "Input", [], [], 1, 2, true, Later));
                case "submit":
                    Submissions++;
                    OnSubmit?.Invoke();
                    return new ModelProposal("proposal", "Hello", "Hello\n\nSignature", Proposed, 1, Later, [new("placeholder", "Example")]);
                case "check":
                    Checks++;
                    OnCheck?.Invoke();
                    var text = request.TryGetProperty("message", out var edit) ? edit.GetString() : "Hello";
                    return Original with { AccountId = Owner.Id, Body = text + "\n\nSignature", Revision = 2 };
                case "disconnect": return Saved = Owner.Sample ? Off : RealOff;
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

    private static Task Connected() => StandIn.WithVault(async (root, vault) =>
    {
        var provider = new Server { Owner = Real, Saved = RealOff, Key = null, Models = ["small", "large:120b-cloud", "Tiny:CLOUD"] };
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Real, vault);
        That(await client.Status() == RealOff, "Available, and off until it is set up");
        var target = await client.Inspect(Local);
        That(target is { Loopback: true, LocalOnly: true, SampleOnly: false, Enabled: false, Endpoint.BaseUrl: LocalBase }, "Canonical address on this PC");
        That(await client.Inspect(new("openaiCompatible", "http://localhost:8080/v1", "small")) is
            { Endpoint.BaseUrl: "http://127.0.0.1:8080/v1" }, "Localhost becomes a numeric address");

        foreach (var partial in new ModelApproval[] { default, new(true, false), new(false, true) })
        {
            await Fails("denied", () => client.Discover(target, null, partial, default));
            await Fails("denied", () => client.Setup(RealOff, target, null, partial));
        }
        That(provider is { Lists: 0, Setups: 0 }, "Both confirmations come first");
        That((await client.Discover(target, null, Yes, default)).SequenceEqual(["small"]), "Cloud models are left out of the list");
        That(await client.Status() == RealOff && !Directory.EnumerateFiles(root).Any(), "Listing saves nothing");

        await client.Setup(RealOff, target, null, Yes);
        var saved = await client.Status();
        That(saved == target with { Enabled = true }, "Selected for this mailbox");
        var draft = Original with { AccountId = Real.Id };
        await Fails("conflict", () => client.Preview(Original, saved, ModelTask.Write, "Example", default));
        var preview = await client.Preview(draft, saved, ModelTask.Write, "Example", default);
        That(preview.Loopback && provider.Submissions == 0, "A preview sends nothing");
        foreach (var partial in new ModelApproval[] { default, new(true, false), new(false, true) })
            await Fails("denied", () => client.Submit(draft, preview, partial, default));
        await Fails("conflict", () => client.Submit(draft, preview with { Loopback = false }, Yes, default));
        That(provider.Submissions == 0, "Each request needs both confirmations and the reviewed server");
        var proposal = await client.Submit(draft, preview, Yes, default);
        That(provider is { Submissions: 1, Checks: 0 }, "One request, which applies nothing");
        var session = new DraftSession(mail, draft, Real.Email);
        That(session.Current.Body == "Original" && await session.ApplyModel(client, draft, proposal, null, default) &&
            session.Current is { Body: "Hello\n\nSignature", Revision: 2 } && session.Dirty, "Accepted text remains an unsaved edit");

        // A failed server is reported. Nothing else is tried in its place.
        provider.OnSubmit = () => throw new MailException("offline");
        await Fails("offline", () => client.Submit(draft, preview, Yes, default));
        That(provider.Submissions == 2 && await client.Status() == saved, "No retry and no other route");
        await client.Disconnect(saved);
        That(await client.Status() == RealOff, "Disconnected");
        await Fails("conflict", () => client.Submit(draft, preview, Yes, default));
        That(provider.Submissions == 2, "Nothing is sent after disconnecting");
    });

    private static Task LocalOnly() => StandIn.WithVault(async (_, vault) =>
    {
        var provider = new Server { Owner = Real, Saved = RealOff };
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Real, vault);
        foreach (var id in new[] { "openai", "anthropic", "gemini", "mistral", "xai", "deepseek", "unknown" })
            await Fails("denied", () => client.Inspect(new(id, null, "small")));
        foreach (var model in new[] { "large:120b-cloud", "small:cloud", "small:CLOUD" })
            await Fails("cloudModel", () => client.Inspect(Local with { Model = model }));
        That(provider.Calls == 0, "Refused before the engine is asked");

        await Fails("denied", () => client.Inspect(Remote));
        foreach (var address in new[] { "https://models.example/v1", "http://localhost:8080/v1", "http://127.0.0.1.example/v1", "http://127.1/v1",
            "http://127.0.0.01/v1", "http://127.0.0.256/v1", "http://192.168.0.2/v1", "http://0.0.0.0/v1", "http://user@127.0.0.1/v1",
            "http://127.0.0.1@models.example/v1", "ftp://127.0.0.1/v1", "" })
        {
            provider.OnRoute = status => status with { Endpoint = status.Endpoint! with { BaseUrl = address } };
            await Fails("denied", () => client.Inspect(Local));
            // Not even one that is saved already.
            provider.Saved = new(true, false, true, true, Local with { BaseUrl = address }, "id", true);
            await Fails("denied", () => client.Status());
        }
        foreach (var address in new[] { LocalBase, "http://127.0.0.2:8080/v1", "http://[::1]:8080/v1", "https://127.0.0.1/v1" })
        {
            provider.OnRoute = status => status with { Endpoint = status.Endpoint! with { BaseUrl = address } };
            That((await client.Inspect(Local)).Endpoint!.BaseUrl == address, "An address on this PC");
        }

        // The engine and the kind of mailbox have to agree, in both directions.
        foreach (var change in new Func<EndpointStatus, EndpointStatus>[]
        {
            s => s with { Eligible = false }, s => s with { SampleOnly = true }, s => s with { LocalOnly = false }, s => s with { Loopback = false }
        })
        {
            provider.OnRoute = change;
            await Fails("denied", () => client.Inspect(Local));
        }
        provider.OnRoute = status => status;
        provider.Saved = Off;
        await Fails("denied", () => client.Status());
        provider.Saved = RealOff;
        await Fails("denied", () => mail.Models(Real with { Sample = true }, vault).Status());
        That(provider is { Setups: 0, Lists: 0, Submissions: 0 }, "Nothing was saved or sent");
    });

    private static Task BlockedRoute() => StandIn.WithVault(async (_, vault) =>
    {
        var blocked = new EndpointStatus(false, true, true, false, Remote, "old", false);
        var provider = new Server { Owner = Real, Saved = blocked, Key = null };
        await using var mail = new Mail(provider.Engine);
        var client = mail.Models(Real, vault);
        vault.StoreEndpoint(Real.Id, "old", [1]);
        vault.StoreEndpoint(Work.Id, "old", [2]);
        var saved = await client.Status();
        That(saved == blocked, "Settings retain the identity of the disabled route");
        await Fails("conflict", () => client.Preview(Original with { AccountId = Real.Id }, saved, ModelTask.Write, "", default));
        await Fails("denied", () => client.Discover(saved, null, Yes, default));
        await Fails("denied", () => client.Setup(saved, saved, null, Yes));
        That(provider is { Lists: 0, Setups: 0, Submissions: 0 }, "A blocked route is never a target");
        await client.Reconcile();
        That(vault.EndpointKey(Real.Id, "old") == null && vault.EndpointKey(Work.Id, "old") is [2],
            "Reconciliation retires only the affected mailbox's key");

        var target = await client.Inspect(Local);
        provider.Saved = blocked with { EndpointId = "changed" };
        await Fails("conflict", () => client.Disconnect(saved));
        await Fails("conflict", () => client.Setup(saved, target, null, Yes));
        await client.Disconnect(await client.Status());
        That(provider.Saved == RealOff, "The blocked route can be removed");
        provider.Saved = blocked;
        vault.StoreEndpoint(Real.Id, "old", [1]);
        await client.Discover(target, null, Yes, default);
        await client.Setup(saved, target, null, Yes);
        That(await client.Status() == target with { Enabled = true } && vault.EndpointKey(Real.Id, "old") == null,
            "A reviewed local server can replace the blocked route without reusing its key");
    });

    private static Task ConnectedKeys() => StandIn.WithVault(async (root, vault) =>
    {
        var provider = new Server { Owner = Real, Saved = RealOff };
        provider.Engine.On("accounts", _ => new[] { Real });
        string current;
        await using (var mail = new Mail(provider.Engine))
        {
            var client = mail.Models(Real, vault);
            await client.Setup(RealOff, await client.Inspect(Local), "synthetic-key"u8.ToArray(), Yes);
            var saved = await client.Status();
            current = saved.EndpointId!;
            await client.Discover(saved, null, Yes, default);
            var other = await client.Inspect(new("lmStudio", "http://127.0.0.1:1234/v1", "small"));
            provider.Key = null;
            await client.Discover(other, null, Yes, default);
            That(provider.Lists == 2 && vault.EndpointKey("other", current) == null, "Another server or mailbox never gets this key");
        }

        vault.StoreEndpoint(Real.Id, "obsolete", "obsolete"u8.ToArray());
        await using (var opened = (await Session.Open(vault, false, new Mail(provider.Engine))).Mail)
            That(vault.EndpointKey(Real.Id, "obsolete") == null && vault.EndpointKey(Real.Id, current) is { Length: > 0 },
                "Opening connected mail keeps only the selected key");
        vault.BeginEndpointChange(Real.Id);
        await using (var opened = (await Session.Open(vault, false, new Mail(provider.Engine))).Mail)
            That(!vault.EndpointChangePending(Real.Id) && provider.Saved == RealOff && !Directory.EnumerateFiles(root).Any(),
                "Opening connected mail clears an interrupted change");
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
