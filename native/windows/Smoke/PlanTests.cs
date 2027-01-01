using System.Text.Json;
using static Spoke.Smoke.Expect;
using Fields = System.Collections.Generic.Dictionary<string, object?>;

namespace Spoke.Smoke;

// Writing with a ChatGPT plan in connected mailboxes. The engine is scripted and nothing reaches OpenAI.
internal static class PlanTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("ChatGPT plan writing for Gmail, Outlook, IMAP and POP3", Mailboxes),
        ("ChatGPT plan requests carry no key or other route", Commands),
        ("ChatGPT plan preview stays bound to its draft, model and account", Bound),
        ("ChatGPT plan sends only what was approved", Approval),
        ("ChatGPT plan text is applied only after review", Applying),
        ("ChatGPT plan request that stops or fails is not repeated", Stopped),
        ("ChatGPT page of a connected mailbox has no examples", Page)
    ];
    private static readonly Account Real = new("real", "graph", "real@example.invalid", "Real", [], "", false);
    private static readonly Draft Original = new("draft", Real.Id, "thread", "", "", "", "Example", "Original", [], null, null, 1);
    private static readonly ChatGptIdentity Me = new("me@example.invalid", "AAAA", "me@example.invalid", true, "Me");
    private static readonly PlanIdentity Plan = new(Me.Label, Me.Tag);
    private static readonly ModelSource First = new("a", true, "The total is $400."), Last = new("b", false, "Correction: $450.");
    private static readonly ModelApproval Yes = new(true, true);
    private static readonly ModelApproval[] Partial = [default, new(true, false), new(false, true)];
    private static long Later => DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 90;

    private sealed class Server
    {
        public Account Owner = Real;
        public string Status = "ready";
        public ChatGptIdentity? Identity = Me;
        public ChatGptSignIn? SignIn;
        public ChatGptFailure? Error;
        public bool Paused;
        public bool Verified = true;
        public object? SamplePreview, SampleDraft;
        public string[] Proposed = ["a", "b"];
        public Func<PlanPreview, object> OnPreview = preview => preview;
        public Func<ModelProposal, object> OnProposal = proposal => proposal;
        public Action? OnSubmit, OnCheck;
        // Every request in order, as the engine got it.
        public readonly List<(string Action, string Json)> Requests = [];
        public readonly Script Engine = new();
        public Server() => Engine.On("chatgpt", ChatGpt).On("endpoint", Endpoint);
        public int Count(string action) { lock (Requests) return Requests.Count(r => r.Action == action); }
        public string Sent(string action) { lock (Requests) return Requests.Last(r => r.Action == action).Json; }

        private string Note(JsonElement request)
        {
            That(request.GetProperty("accountId").GetString() == Owner.Id, "Mailbox of every request");
            var action = request.GetProperty("action").GetString()!;
            lock (Requests) Requests.Add((action, request.GetRawText()));
            return action;
        }

        private object? ChatGpt(JsonElement request)
        {
            Note(request);
            return new Fields
            {
                ["accountId"] = Owner.Id, ["status"] = Status, ["identity"] = Identity,
                ["models"] = new[] { new ChatGptModel("model-a", "Model A", Verified, null), new ChatGptModel("model-b", "Model B", false, null) },
                ["signIn"] = SignIn, ["error"] = Error,
                ["usage"] = new ChatGptUsage(ChatGptUsageState.Ready, null, Paused, 20, 1, null, "https://chatgpt.com/settings/usage"),
                ["preview"] = SamplePreview, ["draft"] = SampleDraft
            };
        }

        private object? Endpoint(JsonElement request)
        {
            switch (Note(request))
            {
                case "previewPlan":
                    var draft = Wire.Read<Draft>(request.GetProperty("draft"));
                    ModelSource[] sources = request.GetProperty("task").GetString() == "write" && draft.ThreadId != null ? [First, Last] : [];
                    return OnPreview(new("request", draft.AccountId, draft.ThreadId, draft.Id, "chatgpt", request.GetProperty("model").GetString()!,
                        Plan, "Uses your plan.", "System", "Input", [.. sources.Select(s => s.Id)], sources, 1, 2, true, Later));
                case "submitPlan":
                    OnSubmit?.Invoke();
                    return OnProposal(new("proposal", "Hello", "Hello\n\nSignature", Proposed, 1, Later, [new("amount", "$450")]));
                case "check":
                    OnCheck?.Invoke();
                    var text = request.TryGetProperty("message", out var edit) ? edit.GetString() : "Hello";
                    return Original with { Body = text + "\n\nSignature", Revision = 2 };
                case "cancel": return null;
                default: throw new InvalidOperationException("Unexpected endpoint action");
            }
        }
    }

    private static Task<PlanPreview> Ask(Mail.ChatGptClient client, Draft? draft = null, ModelTask task = ModelTask.Write,
        ChatGptIdentity? identity = null, string model = "model-a", CancellationToken ct = default) =>
        client.PreviewPlan(draft ?? Original, identity ?? Me, model, task, "Example", ct);

    private static async Task Mailboxes()
    {
        foreach (var kind in new[] { "graph", "imap", "pop3", "gmail" })
        {
            var account = Real with { Id = kind, Provider = kind };
            var server = new Server { Owner = account };
            await using var mail = new Mail(server.Engine);
            That(Mail.ChatGptClient.Writes(account) && Mail.ChatGptClient.Offered(account), kind);
            var client = mail.ChatGpt(account);
            That(server.Requests.Count == 0, "Nothing is asked before the user does");
            That((await Ask(client, Original with { AccountId = kind })).AccountId == kind, "Preview for " + kind);
            if (kind == "gmail")
            {
                var draft = Original with { AccountId = kind };
                var request = await Ask(client, draft);
                await Fails("denied", () => client.SubmitPlan(draft, request, Yes, default));
                That(server.Count("submitPlan") == 0, "A Gmail request needs the extra confirmation");
                await client.SubmitPlan(draft, request, Yes with { NoTraining = true }, default);
                using var sent = JsonDocument.Parse(server.Sent("submitPlan"));
                That(sent.RootElement.GetProperty("confirmNoTraining").GetBoolean(), "Gmail approval travels with this request");
            }
            // The built-in examples have no place here.
            await Fails("denied", () => client.Preview(ChatGptExample.VenueBooking, ChatGptGoal.Accept, "model-a"));
            await Fails("denied", () => client.Approve(new("p", Later, ChatGptExample.VenueBooking, ChatGptGoal.Accept, "model-a", "OpenAI", "", "",
                new("One request."))));
            That(server.Count("preview") + server.Count("approve") == 0, "No example reaches the engine");
            server.SamplePreview = new Fields { ["id"] = "p", ["expiresAt"] = Later, ["thread"] = "venueBooking", ["goal"] = "accept", ["model"] = "model-a",
                ["destination"] = "OpenAI", ["instructions"] = "Write.", ["input"] = "Text", ["cost"] = new Fields { ["summary"] = "One request." } };
            await Fails("internal", () => client.Status());
            (server.SamplePreview, server.SampleDraft) = (null, new Fields { ["id"] = "d", ["phase"] = "completed", ["thread"] = "venueBooking",
                ["goal"] = "accept", ["model"] = "model-a", ["delta"] = "", ["cursor"] = 0, ["more"] = false, ["text"] = "Hello" });
            await Fails("internal", () => client.Status());
        }

        foreach (var provider in new[] { "future", "" })
        {
            var account = Real with { Provider = provider };
            var server = new Server();
            await using var mail = new Mail(server.Engine);
            That(!Mail.ChatGptClient.Writes(account) && !Mail.ChatGptClient.Offered(account), "Refused: " + provider);
            await Fails("denied", () => { mail.ChatGpt(account); return Task.CompletedTask; });
            That(server.Requests.Count == 0, "Refused before the engine is asked");
        }

        var sample = Real with { Provider = "sample", Sample = true };
        var examples = new Server();
        await using var fictional = new Mail(examples.Engine);
        var only = fictional.ChatGpt(sample);
        That(!Mail.ChatGptClient.Writes(sample) && Mail.ChatGptClient.Offered(sample) && only.Sample, "Sample mail has only the examples");
        await Fails("denied", () => Ask(only));
        That(examples.Requests.Count == 0, "No draft text leaves a sample mailbox this way");
    }

    private static async Task Commands()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var client = mail.ChatGpt(Real);
        var preview = await Ask(client);
        await client.SubmitPlan(Original, preview, Yes, default);
        await client.CancelPlan(preview.RequestId);
        var draft = Wire.Encode(Original);
        var prepared = "{\"op\":\"endpoint\",\"accountId\":\"real\",\"action\":\"previewPlan\",\"model\":\"model-a\",\"draft\":" + draft +
            ",\"task\":\"write\",\"instruction\":\"Example\"}";
        var submitted = "{\"op\":\"endpoint\",\"accountId\":\"real\",\"action\":\"submitPlan\",\"requestId\":\"request\",\"draft\":" + draft +
            ",\"confirmCloud\":true,\"confirmBilling\":true}";
        That(server.Sent("previewPlan") == prepared, server.Sent("previewPlan"));
        That(server.Sent("submitPlan") == submitted, server.Sent("submitPlan"));
        That(server.Requests.Select(r => r.Action).SequenceEqual(["status", "previewPlan", "status", "submitPlan", "cancel"]),
            "The connection is read again before each step, and nothing else is asked");
        That(server.Requests.All(r => !r.Json.Contains("apiKey") && !r.Json.Contains("endpointId")), "No key and no model server");
        That(!(preview + "" + preview.Identity).Contains("Input") && !preview.ToString().Contains('@'), "Nothing private in a log line");
    }

    private static async Task Bound()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var client = mail.ChatGpt(Real);
        var preview = await Ask(client);
        That(preview is { Instructions: "System", Prompt: "Input", Cost: "Uses your plan.", Omitted: 1, Withheld: 2, Shortened: true } &&
            preview.Identity == Plan && preview.Sources.SequenceEqual([First, Last]) && server.Count("submitPlan") == 0, "Everything to review, unsent");
        That((await Ask(client, task: ModelTask.Shorten)).Sources.Length == 0, "Rewrites use the message alone");

        int prepared = server.Count("previewPlan");
        await Fails("conflict", () => Ask(client, Original with { AccountId = "other" }));
        await Fails("conflict", () => Ask(client, model: "model-b"));
        await Fails("conflict", () => Ask(client, model: "unlisted"));
        await Fails("conflict", () => Ask(client, identity: Me with { Tag = "BBBB" }));
        foreach (var status in new[] { "notConnected", "signedOut", "planAccessMissing", "locked", "unavailable" })
        {
            server.Status = status;
            await Fails("conflict", () => Ask(client));
        }
        server.Status = "ready";
        That(server.Count("previewPlan") == prepared, "Only a tested model of the account on screen");

        foreach (var broken in new Func<PlanPreview, object>[]
        {
            p => p with { AccountId = "other" }, p => p with { DraftId = "other" }, p => p with { ThreadId = "other" }, p => p with { ThreadId = null },
            p => p with { Service = "openai" }, p => p with { Service = null! }, p => p with { Model = "model-b" }, p => p with { Identity = null! },
            p => p with { Identity = Plan with { Tag = "BBBB" } }, p => p with { Identity = Plan with { Label = "other@example.invalid" } },
            p => p with { Cost = "" }, p => p with { Cost = null! }, p => p with { Instructions = null! }, p => p with { Prompt = "" },
            p => p with { Instructions = " " }, p => p with { Prompt = " " }, p => p with { Identity = Plan with { Tag = "" } },
            p => p with { Loopback = false }, p => p with { EndpointId = "server" }, p => p with { Endpoint = JsonSerializer.SerializeToElement(new { }) },
            p => p with { Sources = [Last, First] }, p => p with { Sources = null! }, p => p with { SourceIds = ["a"] }
        })
        {
            server.OnPreview = broken;
            int cancels = server.Count("cancel");
            await Fails("conflict", () => Ask(client));
            That(server.Count("cancel") == cancels + 1, "A mismatched preview is revoked");
        }
        server.OnPreview = p => p with { SourceIds = ["a"], Sources = [First] };
        await Fails("conflict", () => Ask(client, task: ModelTask.Translate));
        That(server.Count("submitPlan") == 0, "Previews send nothing");
    }

    private static async Task Approval()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var client = mail.ChatGpt(Real);
        var preview = await Ask(client);
        foreach (var partial in Partial) await Fails("denied", () => client.SubmitPlan(Original, preview, partial, default));
        foreach (var draft in new[] { Original with { AccountId = "other" }, Original with { Id = "other" }, Original with { ThreadId = null } })
            await Fails("conflict", () => client.SubmitPlan(draft, preview, Yes, default));
        foreach (var changed in new[] { preview with { ExpiresAt = 0 }, preview with { Model = "model-b" }, preview with { Service = "openai" },
            preview with { Identity = Plan with { Tag = "BBBB" } }, preview with { Cost = "" }, preview with { Sources = [First] } })
            await Fails("conflict", () => client.SubmitPlan(Original, changed, Yes, default));

        // The connection changed while the request was on screen.
        async Task Changed(Action change)
        {
            change();
            await Fails("conflict", () => client.SubmitPlan(Original, preview, Yes, default));
            (server.Identity, server.Status, server.Verified) = (Me, "ready", true);
            (server.SignIn, server.Error, server.Paused) = (null, null, false);
        }
        await Changed(() => server.Identity = Me with { Tag = "BBBB" });
        await Changed(() => server.Verified = false);
        await Changed(() => server.SignIn = new("another", ChatGptSignInPhase.Waiting, Later, false, null));
        await Changed(() => server.Error = new("signIn", "Sign in again."));
        await Changed(() => server.Paused = true);
        await Changed(() => (server.Identity, server.Status) = (null, "signedOut"));
        That(server.Count("submitPlan") == 0, "Nothing is sent without approval of exactly this request");

        await client.SubmitPlan(Original, preview, Yes, default);
        That(server.Count("submitPlan") == 1, "One request");
        foreach (string[] ids in new string[][] { ["b", "a"], ["a"], [] })
        {
            server.Proposed = ids;
            await Fails("conflict", () => client.SubmitPlan(Original, preview, Yes, default));
        }
        server.Proposed = ["a", "b"];
        server.OnProposal = p => p with { Revision = 2 };
        await Fails("conflict", () => client.SubmitPlan(Original, preview, Yes, default));
        foreach (var broken in new Func<ModelProposal, object>[] { p => p with { Text = null! }, p => p with { Warnings = null! },
            p => p with { SourceIds = null! }, p => p with { ProposalId = "" } })
        {
            server.OnProposal = broken;
            await Fails("internal", () => client.SubmitPlan(Original, preview, Yes, default));
        }
    }

    private static async Task Applying()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var client = mail.ChatGpt(Real);
        var proposal = await client.SubmitPlan(Original, await Ask(client), Yes, default);
        var session = new DraftSession(mail, Original, Real.Email);
        That(session.Current == Original && !session.Dirty && server.Count("check") == 0, "An answer changes nothing by itself");
        That(await session.ApplyModel(client, Original, proposal, "Edited", default) &&
            session.Current is { Body: "Edited\n\nSignature", Revision: 2 } && session.Dirty, "Accepted text remains an unsaved edit");
        That(!await session.ApplyModel(client, Original, proposal, null, default) && server.Count("check") == 1, "No stale application");
        await Fails("conflict", () => new DraftSession(mail, Original, Real.Email).ApplyModel(client, Original, proposal with { ExpiresAt = 0 }, null, default));

        // Typing while the answer is being checked wins.
        session = new DraftSession(mail, Original, Real.Email);
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        server.OnCheck = () => { entered.Set(); release.Wait(TimeSpan.FromSeconds(10)); };
        var applying = session.ApplyModel(client, Original, proposal, null, default);
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Check in flight");
        session.Edit(d => d with { Body = "Typed during review" });
        release.Set();
        That(!await applying && session.Current.Body == "Typed during review", "Late check preserves typing");
        That(server.Requests.All(r => r.Action is "status" or "previewPlan" or "submitPlan" or "check"), "Nothing is saved or sent as mail");
    }

    private static async Task Stopped()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var client = mail.ChatGpt(Real);
        var preview = await Ask(client);
        foreach (var code in new[] { "offline", "rateLimited", "unauthorized", "denied", "changed" })
        {
            server.OnSubmit = () => throw new MailException(code);
            await Fails(code, () => client.SubmitPlan(Original, preview, Yes, default));
        }
        That(server.Count("submitPlan") == 5 && server.Requests.All(r => r.Action is "status" or "previewPlan" or "submitPlan"),
            "One attempt each, and no other route");
        server.OnSubmit = () => throw new OperationCanceledException();
        await Fails("modelInterrupted", () => client.SubmitPlan(Original, preview, Yes, default));

        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        server.OnSubmit = () => { entered.Set(); release.Wait(TimeSpan.FromSeconds(10)); };
        server.Engine.Canceled = _ => release.Set();
        using var stop = new CancellationTokenSource();
        var sending = client.SubmitPlan(Original, preview, Yes, stop.Token);
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Submission in flight");
        stop.Cancel();
        await Canceled(sending);
        That(release.IsSet && server.Count("submitPlan") == 7, "Canceled without a retry");

        // A preview that arrives after the user left is revoked.
        using var left = new CancellationTokenSource();
        server.OnPreview = p => { left.Cancel(); return p; };
        await Canceled(Ask(client, ct: left.Token));
        That(server.Count("cancel") == 1, "Late preview revoked");
    }

    private static async Task Page()
    {
        var server = new Server();
        await using var mail = new Mail(server.Engine);
        var page = new ChatGptPage(mail.ChatGpt(Real), _ => throw new InvalidOperationException("No browser"));
        That(!page.Sample && server.Requests.Count == 0, "A page reads nothing before it opens");
        await page.Load();
        That(page is { Trouble: null, Choice.Verified: true, Block: null } && page.State!.Tested is [{ Slug: "model-a" }], "Connection and models");
        await page.Preview();
        await page.Approve(new("p", Later, ChatGptExample.VenueBooking, ChatGptGoal.Accept, "model-a", "OpenAI", "", "", new("One request.")));
        That(page is { Review: null, Trouble: null } && server.Requests.Select(r => r.Action).SequenceEqual(["status"]), "No example can start");
        await page.Close();
    }
}
