using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// The OS model never runs here. Even the native test supplies its own answer.
internal static class DeviceModelTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("device model review", Review), ("device model refusal and stale drafts", Refusals),
        ("device model incomplete sources", Sources), ("device model cancellation", Stopping),
        ("device model editor changes", Editor), ("device model warning previews", Previews),
        ("device model preview validation", PreviewValidation), ("device model preview cancellation", PreviewCancellation)
    ];

    private const string Signed = "\n\n-- \nSam", Answer = "Friday works.", Edited = "Friday works for me.";
    private static readonly Draft Reply = new("d", "w", "t", "kim@client.example", "", "", "Delivery", "My message" + Signed,
        [new("note.txt", "text/plain", "YQ==")], null, null, 2);
    private static long Later => DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 300;
    private static DeviceModelRequest Request => new("r", "w", "d", "t", "Instructions", "Filtered input",
        ["a", "b"], [new("a", false, "First excerpt"), new("b", true, "Second excerpt")], 3, 1, true, Later);
    private static DeviceModelProposal Proposal => new("p", Answer, Answer + Signed, ["a", "b"], Reply.Revision, Later, [new("detail", "Friday")]);
    private static string Action(JsonElement r) => r.GetProperty("action").GetString()!;
    private static Draft Current(JsonElement r) => Wire.Read<Draft>(r.GetProperty("draft"));

    private static async Task Review()
    {
        var steps = new List<string>();
        var script = new Script().On("deviceModel", r =>
        {
            That(r.GetProperty("accountId").ValueEquals("w"), "Only the chosen mailbox");
            var action = Action(r);
            steps.Add(action);
            if (action is "begin" or "finish")
                That(Current(r).Attachments is [{ Name: "note.txt", Data: "" }], "File entries without data");
            switch (action)
            {
                case "status": return new { enabled = false };
                case "consent": return new { enabled = r.GetProperty("enabled").GetBoolean() };
                case "begin":
                    That(r.GetProperty("task").ValueEquals("write") && r.GetProperty("instruction").ValueEquals("Confirm"), "Task and instruction");
                    return Request;
                case "finish":
                    That(r.GetProperty("requestId").ValueEquals("r") && r.GetProperty("text").ValueEquals(Answer), "Complete model result");
                    return Proposal;
                case "check":
                    var draft = Current(r);
                    That(r.GetProperty("proposalId").ValueEquals("p") && r.GetProperty("message").ValueEquals(Edited) &&
                        draft.Attachments.SequenceEqual(Reply.Attachments), "Reviewed text with the complete draft");
                    return draft with { Body = Edited + Signed, Revision = draft.Revision + 1 };
                default: throw new MailException("invalid");
            }
        });
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        var client = mail.DeviceModel("w");
        That(!await client.Status() && await client.Consent(true), "Opt in");
        var request = await client.Begin(Reply, ModelTask.Write, "Confirm");
        That(request is { Instructions: "Instructions", Prompt: "Filtered input", SourceIds: ["a", "b"], Omitted: 3, Withheld: 1, Shortened: true,
            Sources: [{ Own: false, Text: "First excerpt" }, { Own: true, Text: "Second excerpt" }] }, "Exact prompt and excerpts");
        var proposal = await client.Finish(Reply, request, Answer);
        That(proposal is { Message: Answer, Warnings: [{ Kind: "detail", Text: "Friday" }] }, "Warnings available before review");
        That(request.ToString() == nameof(DeviceModelRequest) && proposal.ToString() == nameof(DeviceModelProposal) &&
            request.Sources[0].ToString() == nameof(ModelSource) && proposal.Warnings[0].ToString() == "detail", "No content in diagnostics");
        var changed = Reply with { Subject = "New subject", SendAt = Later, Revision = 3 };
        var edit = await client.Check(changed, proposal, Edited);
        That(edit with { Attachments = changed.Attachments } == changed with { Body = Edited + Signed, Revision = 4 }, "Only the reviewed body changes");
        That(!await client.Consent(false) && steps.SequenceEqual(["status", "consent", "begin", "finish", "check", "consent"]) &&
            engine.Calls.Length == 0, "No recorded content or implicit saves, sends or other requests");
    }

    private static async Task Refusals()
    {
        var checkedDraft = Reply with { Revision = 3, Body = Answer + Signed };
        var script = new Script().On("deviceModel", r => Action(r) switch
        {
            "begin" => Request,
            "finish" => Proposal,
            "check" => checkedDraft,
            "status" => new { },
            "consent" => new { enabled = false },
            _ => null
        });
        await using var mail = new Mail(script);
        var client = mail.DeviceModel("w");
        var other = mail.DeviceModel("h");
        await Fails("internal", () => client.Status());
        await Fails("conflict", () => client.Consent(true));
        await Fails("wrongAccount", () => other.Begin(Reply, ModelTask.Write));
        var request = await client.Begin(Reply, ModelTask.Write);
        await Fails("wrongAccount", () => other.Finish(Reply with { AccountId = "h" }, request, Answer));
        await Fails("conflict", () => client.Finish(Reply with { Id = "d2" }, request, Answer));
        await Fails("unavailable", () => client.Finish(Reply, request with { ExpiresAt = 1 }, Answer));
        var proposal = await client.Finish(Reply, request, Answer);
        await Fails("wrongAccount", () => other.Check(Reply with { AccountId = "h" }, proposal));
        await Fails("conflict", () => client.Check(Reply with { ThreadId = "other" }, proposal));
        await Fails("conflict", () => client.Check(Reply with { Revision = 1 }, proposal));
        await Fails("unavailable", () => client.Check(Reply, proposal with { ExpiresAt = 1 }));
        checkedDraft = checkedDraft with { AccountId = "h" };
        await Fails("wrongAccount", () => client.Check(Reply, proposal));
        foreach (var changed in new[] { Reply with { To = "" }, Reply with { Attachments = [] }, Reply with { Revision = 1 } })
        {
            checkedDraft = changed with { Body = Answer + Signed, Revision = changed.Revision + 1 };
            await Fails("conflict", () => client.Check(Reply, proposal));
        }
    }

    private static async Task Previews()
    {
        var snapshot = Reply with { Subject = "Updated subject", SendAt = Later, Revision = 3 };
        var steps = new List<string>();
        var messages = new List<string?>();
        var script = new Script().On("deviceModel", r =>
        {
            var action = Action(r);
            steps.Add(action);
            if (action == "begin") return Request;
            if (action == "finish") return Proposal;
            That(action is "preview" or "check", "Preview makes no model, save, send or cancellation requests");
            That(r.GetProperty("accountId").ValueEquals("w") && r.GetProperty("proposalId").ValueEquals("p"), "Bound review");
            That(Wire.Encode(Current(r)) == Wire.Encode(snapshot), "Preview and check use the same complete draft, including file data");
            // An unedited message is omitted from the request, not sent as null.
            var message = r.TryGetProperty("message", out var edited) ? edited.GetString()! : null;
            messages.Add(message);
            if (action == "check") return snapshot with { Body = message + Signed, Revision = snapshot.Revision + 1 };
            return new DeviceModelPreview(message == "I will deliver 5,000 units on Friday."
                ? [new("amount", "5,000"), new("commitment", "I will deliver")] : []);
        });
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        var client = mail.DeviceModel("w");
        var proposal = await client.Finish(Reply, await client.Begin(Reply, ModelTask.Write), Answer);
        That((await client.Preview(snapshot, proposal)).Warnings.Length == 0, "Original message can be previewed");
        var preview = await client.Preview(snapshot, proposal, "I will deliver 5,000 units on Friday.");
        That(preview.Warnings is [{ Kind: "amount", Text: "5,000" }, { Kind: "commitment" }] &&
            preview.ToString() == nameof(DeviceModelPreview), "Edited warnings and content-free diagnostics");
        That((await client.Preview(snapshot, proposal, Edited)).Warnings.Length == 0, "Removed details do not retain old warnings");
        var checkedDraft = await client.Check(snapshot, proposal, Edited);
        That(checkedDraft.Body == Edited + Signed && snapshot.Body == Reply.Body &&
            steps.SequenceEqual(["begin", "finish", "preview", "preview", "preview", "check"]) &&
            messages.SequenceEqual([null, "I will deliver 5,000 units on Friday.", Edited, Edited]) && engine.Calls.Length == 0,
            "Repeated previews leave the proposal and draft available for the original bare-draft check");
    }

    private static async Task PreviewValidation()
    {
        object response = new DeviceModelPreview([]);
        int previews = 0;
        var script = new Script().On("deviceModel", r =>
        {
            if (Action(r) == "begin") return Request;
            if (Action(r) == "finish") return Proposal;
            That(Action(r) == "preview", "Only preview validation requests");
            previews++;
            return response;
        });
        await using var mail = new Mail(script);
        var client = mail.DeviceModel("w");
        var proposal = await client.Finish(Reply, await client.Begin(Reply, ModelTask.Write), Answer);
        await Fails("wrongAccount", () => mail.DeviceModel("h").Preview(Reply with { AccountId = "h" }, proposal));
        await Fails("wrongAccount", () => client.Preview(Reply with { AccountId = "h" }, proposal));
        foreach (var stale in new[] { Reply with { Id = "other" }, Reply with { ThreadId = "other" },
            Reply with { Revision = 1 }, Reply with { Revision = long.MaxValue } })
            await Fails("conflict", () => client.Preview(stale, proposal));
        await Fails("unavailable", () => client.Preview(Reply, proposal with { ExpiresAt = 1 }));
        That(previews == 0, "Invalid review identity or revision is rejected before calling the engine");
        response = new DeviceModelPreview([new("originalDetail", "Friday")]);
        That((await client.Preview(Reply, proposal, Edited)).Warnings is [{ Kind: "originalDetail", Text: "Friday" }],
            "A detail from the original draft reaches review");
        foreach (var invalid in new ModelWarning[]?[]
        {
            null, [null!], [new("unknown", "Friday")], [new("detail", " ")],
            Enumerable.Repeat(new ModelWarning("detail", "Friday"), 13).ToArray()
        })
        {
            // Keep an explicit null. The app's own options would drop it, which is the missing field tested below.
            response = JsonSerializer.SerializeToElement(new { warnings = invalid }, JsonSerializerOptions.Web);
            await Fails("conflict", () => client.Preview(Reply, proposal, Edited));
        }
        response = new { };
        await Fails("internal", () => client.Preview(Reply, proposal, Edited));
        response = new DeviceModelPreview([]);
        That((await client.Preview(Reply, proposal, Edited)).Warnings.Length == 0, "Failed previews do not consume the proposal");
    }

    private static async Task PreviewCancellation()
    {
        using var stop = new CancellationTokenSource();
        int previews = 0;
        await using var mail = new Mail(new Script().On("deviceModel", r =>
        {
            if (Action(r) == "begin") return Request;
            if (Action(r) == "finish") return Proposal;
            That(Action(r) == "preview", "Stopping a preview does not revoke the proposal");
            previews++;
            if (previews == 1) stop.Cancel();
            return new DeviceModelPreview([new("detail", "Friday")]);
        }));
        var client = mail.DeviceModel("w");
        var proposal = await client.Finish(Reply, await client.Begin(Reply, ModelTask.Write), Answer);
        await Canceled(client.Preview(Reply, proposal, Edited, new CancellationToken(true)));
        That(previews == 0, "Already canceled previews never call the engine");
        await Canceled(client.Preview(Reply, proposal, Edited, stop.Token));
        That((await client.Preview(Reply, proposal, Answer)).Warnings is [{ Kind: "detail" }] && previews == 2,
            "Late canceled warnings are discarded and a newer preview can proceed");
    }

    private static async Task Sources()
    {
        var request = Request;
        var proposal = Proposal;
        int cancelled = 0;
        await using var mail = new Mail(new Script().On("deviceModel", r =>
        {
            if (Action(r) == "begin") return request;
            if (Action(r) == "finish") return proposal;
            That(Action(r) == "cancel" && r.GetProperty("id").ValueEquals("r"), "Drop the request and its proposal");
            cancelled++;
            return null;
        }));
        var client = mail.DeviceModel("w");
        async Task Refused(Func<Task> work)
        {
            var before = cancelled;
            await Fails("conflict", work);
            That(cancelled == before + 1, "The refused result was dropped");
        }
        foreach (var bad in new[]
        {
            Request with { AccountId = "h" }, Request with { DraftId = "d2" }, Request with { ThreadId = null },
            Request with { Sources = null! }, Request with { Sources = [Request.Sources[0]] },
            Request with { Sources = [Request.Sources[1], Request.Sources[0]] },
            Request with { Sources = [Request.Sources[0], Request.Sources[0]], SourceIds = ["a", "a"] },
            Request with { Sources = [Request.Sources[0], new("b", false, "")] }
        })
        {
            request = bad;
            await Refused(() => client.Begin(Reply, ModelTask.Write));
        }
        request = Request;
        await Refused(() => client.Begin(Reply, ModelTask.Shorten));
        foreach (var bad in new[] { Proposal with { SourceIds = ["a"] }, Proposal with { SourceIds = ["b", "a"] },
            Proposal with { Revision = 1 }, Proposal with { Text = "Different message" }, Proposal with { Warnings = [new("unknown", "Friday")] } })
        {
            proposal = bad;
            var valid = await client.Begin(Reply, ModelTask.Write);
            await Refused(() => client.Finish(Reply, valid, Answer));
        }
    }

    private static async Task Stopping()
    {
        foreach (var stop in new[] { "begin", "finish" })
        {
            using var source = new CancellationTokenSource();
            bool cancelled = false;
            await using var mail = new Mail(new Script().On("deviceModel", r =>
            {
                if (Action(r) == stop) source.Cancel();
                if (Action(r) == "begin") return Request;
                if (Action(r) == "finish") return Proposal;
                cancelled = Action(r) == "cancel" && r.GetProperty("id").ValueEquals("r");
                return null;
            }));
            var client = mail.DeviceModel("w");
            if (stop == "begin") await Canceled(client.Begin(Reply, ModelTask.Write, ct: source.Token));
            else await Canceled(client.Finish(Reply, await client.Begin(Reply, ModelTask.Write), Answer, source.Token));
            That(cancelled, "A result that arrived during cancellation was dropped");
        }
    }

    private static async Task Editor()
    {
        int checks = 0;
        var script = new Script().On("identity", _ => "sam@work.example").On("save", r => Current(r)).On("deviceModel", r =>
        {
            if (Action(r) == "begin") return Request;
            if (Action(r) == "finish") return Proposal;
            That(Action(r) == "check", "Check after review");
            checks++;
            return Reply with { Body = Edited + Signed, Revision = Reply.Revision + 1 };
        });
        await using var mail = new Mail(script);
        var client = mail.DeviceModel("w");
        var form = await Form.Open(mail, Reply);
        var original = form.Session.Current;
        var proposal = await client.Finish(original, await client.Begin(original, ModelTask.Write), Answer);
        That(await form.Session.ApplyDeviceModel(client, original, proposal, Edited, default), "Apply the reviewed edit");
        await form.Autosave;
        That(form.Session.Current.Body == Edited + Signed && form.Session.Current.Revision == original.Revision + 1, "Keep the signature");
        That(!await form.Session.ApplyDeviceModel(client, original, proposal, Edited, default) && checks == 1, "Stale review cannot replace the edit");
    }

    internal static async Task Native()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        var client = mail.DeviceModel("work");
        var draft = await mail.Compose("work", ComposeMode.Reply, "quote");
        That(!await client.Status(), "Off initially");
        await Fails("denied", () => client.Begin(draft, ModelTask.Write));
        That(await client.Consent(true) && !await mail.DeviceModel("personal").Status(), "One mailbox only");
        var request = await client.Begin(draft, ModelTask.Write, "Ask when they can deliver");
        That(request.SourceIds is ["q1", "q2"] && request.Sources.All(s => !s.Text.Contains('@')), "Filtered sample excerpts");
        var proposal = await client.Finish(draft, request, Answer);
        await Fails("unavailable", () => client.Finish(draft, request, Answer));
        That((await client.Preview(draft, proposal, "")).Warnings.Length == 0,
            "An empty preview has no claims and leaves acceptance validation to check");
        var firstPreview = await client.Preview(draft, proposal);
        var editedPreview = await client.Preview(draft, proposal, Edited);
        That(firstPreview.Warnings.Length <= 12 && editedPreview.Warnings.Length <= 12 &&
            draft.Revision == proposal.Revision, "Native previews return warnings without consuming or editing the proposal");
        await Fails("invalid", () => client.Check(draft, proposal, ""));
        var edit = await client.Check(draft, proposal, Edited);
        That(edit.Body.StartsWith(Edited, StringComparison.Ordinal) && edit.Revision == draft.Revision + 1, "User edit offered once");
        await Fails("unavailable", () => client.Check(draft, proposal));
        await Fails("unavailable", () => client.Preview(draft, proposal));
        request = await client.Begin(draft, ModelTask.Write, "Ask for details");
        await Fails("conflict", () => client.Finish(draft with { Body = "Changed", Revision = draft.Revision + 1 }, request, Answer));
        request = await client.Begin(draft, ModelTask.Write, "Ask for details");
        await client.Cancel(request.RequestId);
        await Fails("unavailable", () => client.Finish(draft, request, Answer));
        That(!await client.Consent(false) && !store.Engine.Calls.Any(c => c.Op is "save" or "queue"), "Nothing saved or sent by the model");
    }
}
