using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class PairingTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("desktop pairing and writing", Review), ("desktop pairing refusals", Refusals),
        ("desktop pairing interruption", Interrupt), ("desktop pairing left to remove", Leftover)
    ];

    private const string Address = "192.168.1.20:48972";
    private static readonly PairDevice Phone = new("phone-id", "Sample phone", 100, null);
    private static readonly PairStatus Active = new(true, [Phone], Address);
    private static string[] Rows => Enumerable.Repeat(new string('0', 21), 21).ToArray();
    private static long Later => DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 120;

    // The engine includes explicit nulls, even where outgoing requests omit optional fields.
    private static JsonElement Reply(object value) => JsonSerializer.SerializeToElement(value, JsonSerializerOptions.Web);
    private static JsonElement Poll(params object[] prompts) => Reply(new { Active.Enabled, Active.Devices, Active.Address, prompts });

    private static async Task Review()
    {
        var steps = new List<string>();
        var engine = new Recorder(new Script().On("pairing", r =>
        {
            var action = r.GetProperty("action").GetString()!;
            steps.Add(action);
            switch (action)
            {
                case "status": return Reply(new PairStatus(false, [], null));
                case "enable": return Reply(Active with { Address = null });
                case "listen":
                    That(r.GetProperty("address").ValueEquals(Address) && r.GetProperty("trusted").GetBoolean(), "Chosen network only");
                    return Reply(Active);
                case "invite": return new PairInvitation(Rows, Later);
                case "poll":
                    return Poll(new { promptId = "p", kind = "phone", name = "Phone", replaces = Phone },
                        new { promptId = "d", kind = "draft", device = Phone, writing = false,
                            brief = new PairBrief("", [new(false, "Question"), new(true, "Answer")]) });
                case "approvePhone":
                    That(r.GetProperty("promptId").ValueEquals("p") && r.GetProperty("code").ValueEquals("001234"), "Code retains leading zeros");
                    return Reply(Phone);
                case "beginWriting":
                    That(r.GetProperty("promptId").ValueEquals("d"), "Only the approved prompt");
                    return new PairWriting("w", "Instructions", "Prompt");
                case "finishWriting":
                    That(r.GetProperty("promptId").ValueEquals("d") && r.GetProperty("writingId").ValueEquals("w") &&
                        r.GetProperty("text").ValueEquals("Result") && r.EnumerateObject().Count() == 5, "Only the answer and handles");
                    return null;
                case "remove":
                    That(r.GetProperty("deviceId").ValueEquals(Phone.Id), "Remove by ID");
                    return Reply(Active with { Devices = [] });
                default: return null;
            }
        }));
        await using var mail = new Mail(engine);
        var client = mail.Pairing();
        That(await client.Status() is { Enabled: false, Devices: [], Address: null }, "Disabled without listening");
        That(await client.Enable() is { Enabled: true, Address: null }, "Enable separately");
        var status = await client.Listen(Address, true);
        var invitation = await client.Invite();
        That(status.Address == Address && invitation.Rows.SequenceEqual(Rows), "Invitation on the chosen address");
        var poll = await client.Poll();
        That(poll.Prompts is [{ Name: "Phone", Replaces.Id: "phone-id" }, { Device.Id: "phone-id", Writing: false,
            Brief: { Instruction: "", Excerpts: [{ Mine: false, Text: "Question" }, { Mine: true, Text: "Answer" }] } }], "Full review");
        That(await client.ApprovePhone("p", "001234") == Phone, "Paired phone");
        await client.CancelInvite();
        var writing = await client.BeginWriting("d");
        That(writing is { Instructions: "Instructions", Prompt: "Prompt" }, "Input for a fresh session");
        await client.FinishWriting("d", writing.WritingId, "Result");
        var brief = poll.Prompts[1].Brief!;
        foreach (var value in new object[] { status, invitation, poll, Phone, poll.Prompts[0], writing, brief, brief.Excerpts[0] })
            That(value.ToString() == value.GetType().Name, "No pairing content in diagnostics");
        That((await client.Remove(Phone.Id)).Devices.Length == 0, "Revocation refreshed the list");
        await client.Pause();
        await client.Disable();
        That(engine.Calls.Length == 0 && steps.SequenceEqual(["status", "enable", "listen", "invite", "poll", "approvePhone",
            "cancelInvite", "beginWriting", "finishWriting", "remove", "pause", "disable"]), "Sensitive calls only, no other mail operations");
    }

    private static async Task Refusals()
    {
        object reply = Reply(Active);
        int calls = 0;
        var script = new Script().On("pairing", _ => { calls++; return reply; });
        await using var mail = new Mail(script);
        var client = mail.Pairing();
        await Fails("denied", () => client.Listen(Address, false));
        await Fails("address", () => client.Listen("0.0.0.0:48972", true));
        await Fails("code", () => client.ApprovePhone("p", "１２３４５６"));
        That(calls == 0, "No implicit trust or invalid code sent");
        await Fails("conflict", () => client.Remove(Phone.Id));
        await Fails("internal", () => client.Pause());
        reply = Reply(Active with { Enabled = false });
        await Fails("internal", () => client.Status());
        reply = new PairInvitation(Rows, 1);
        await Fails("expired", () => client.Invite());
        foreach (var row in new[] { "1", new string('2', 21) })
        {
            var rows = Rows;
            rows[0] = row;
            reply = new PairInvitation(rows, Later);
            await Fails("internal", () => client.Invite());
        }
        var brief = new PairBrief("Instruction", [new(true, "Text")]);
        reply = Poll(new { kind = "phone", promptId = "p", name = "Phone", replaces = (PairDevice?)null });
        That((await client.Poll()).Prompts is [{ Replaces: null }], "Explicitly new phone");
        foreach (var bad in new object[]
        {
            new { kind = "desktop", promptId = "p", code = "001234", name = "Phone", replaces = Phone },
            new { kind = "phone", promptId = "p", code = "001234", name = "Phone", replaces = Phone },
            new { kind = "phone", promptId = "p", name = "Phone" },
            new { kind = "draft", promptId = "d", device = Phone, brief },
            new { kind = "draft", promptId = "d", device = Phone with { Id = "other" }, brief, writing = false },
            new { kind = "draft", promptId = "d", device = Phone, brief = new { instruction = "", excerpts = new[] { new { text = "Text" } } }, writing = false }
        })
        {
            reply = Poll(bad);
            await Fails("internal", () => client.Poll());
        }
        reply = new PairWriting("", "Instructions", "Prompt");
        await Fails("internal", () => client.BeginWriting("d"));
        script.On("pairing", _ => throw new MailException("private text"));
        await Fails("internal", () => client.Status());
        script.On("pairing", _ => throw new MailException("code"));
        await Fails("code", () => client.ApprovePhone("p", "001234"));
    }

    // Decides whether an install that can't write still offers to remove phones.
    private static async Task Leftover()
    {
        object reply = Reply(new PairStatus(false, [], null));
        var actions = new List<string>();
        var script = new Script().On("pairing", r => { actions.Add(r.GetProperty("action").GetString()!); return reply; });
        await using var mail = new Mail(script);
        var client = mail.Pairing();
        That(!await client.Kept(), "Nothing to remove when pairing is off");
        reply = Reply(new PairStatus(true, [], null));
        That(await client.Kept(), "Pairing without a phone can still be turned off");
        That(actions.All(a => a == "status"), "Looking never turns pairing on or listens");
        script.On("pairing", _ => throw new MailException("locked"));
        That(await client.Kept(), "A pairing that can't be read can still be removed");
    }

    private static async Task Interrupt()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        using var stop = new CancellationTokenSource();
        var script = new Script { Canceled = _ => release.Set() }.On("pairing", r =>
        {
            switch (r.GetProperty("action").GetString())
            {
                case "approvePhone":
                    started.SetResult();
                    if (!release.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException();
                    throw new OperationCanceledException();
                case "poll": return Poll();
                case "decline":
                    That(r.GetProperty("promptId").ValueEquals("p"), "Decline by prompt ID");
                    return null;
                case "pause": return null;
                default: throw new MailException("invalid");
            }
        });
        await using var mail = new Mail(script);
        var client = mail.Pairing();
        var approval = client.ApprovePhone("p", "001234", stop.Token);
        try
        {
            await started.Task.WaitAsync(TimeSpan.FromSeconds(5));
            await Task.WhenAll(client.Poll(), client.Decline("p"), client.Pause()).WaitAsync(TimeSpan.FromSeconds(5));
            That(!approval.IsCompleted, "Controls return independently of approval");
            stop.Cancel();
            await Canceled(approval.WaitAsync(TimeSpan.FromSeconds(5)));
        }
        finally { release.Set(); }
    }
}
