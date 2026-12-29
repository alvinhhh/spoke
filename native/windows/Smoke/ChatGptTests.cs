using System.Collections.Concurrent;
using System.Text.Json;
using static Spoke.Smoke.Expect;
using Fields = System.Collections.Generic.Dictionary<string, object?>;

namespace Spoke.Smoke;

// Everything is scripted. Nothing here reaches a credential store, a browser or the network.
internal static class ChatGptTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("ChatGPT commands carry only their own fields", Commands),
        ("ChatGPT refuses other mailboxes and incomplete replies", Boundary),
        ("ChatGPT pages open on OpenAI's hosts only", Destinations),
        ("ChatGPT sign-in opens one page and starts nothing else", SignIn),
        ("ChatGPT sign-in that is stopped, expired or misdirected", StoppedSignIn),
        ("ChatGPT credential store is read again only when asked", Locked),
        ("ChatGPT model check needs its own click", Check),
        ("ChatGPT approval covers only the text on screen", Approval),
        ("ChatGPT stream ends in the final text", Stream),
        ("ChatGPT draft that stops leaves no text", StoppedDraft),
        ("ChatGPT usage limits hold every request", Usage),
        ("ChatGPT page closes without waiting or restarting", Closing)
    ];
    private const long Start = 1_800_000_000;
    private const string Address = "https://auth.openai.com/authorize?state=abc&id_token_hint=private-token";
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);
    private static readonly Account Work = new("work", "sample", "me@example.invalid", "Me", [], "", true);

    // Like the engine, with fields the page must not show.
    private static Fields Failure(string kind, string recovery, int? after = null) => new()
    {
        ["kind"] = kind, ["recovery"] = recovery, ["message"] = kind + ".", ["retryAfterSeconds"] = after,
        ["reason"] = "private-reason", ["code"] = "private-code", ["requestId"] = "private-request"
    };

    // Answers like the engine, from memory.
    private sealed class Desk : IAsyncDisposable
    {
        public readonly Clock Clock = new(Start);
        public readonly Recorder Engine;
        public readonly Mail Mail;
        public readonly ChatGptPage Page;
        public readonly List<Uri> Opened = [];
        public readonly List<TimeSpan> Pauses = [];
        public bool StepPolls;
        public TaskCompletionSource? PendingPoll;
        private readonly List<(long Due, TaskCompletionSource Done)> waits = [];

        public string Status = "notConnected", Account = Work.Id;
        public string? Url = Address, Revocation, DraftId;
        public bool CanOpen = true;
        public Fields? Identity, SignIn, Usage, Preview, Draft;
        public Fields[]? Models;
        // Parts of the draft that polls return, in order. After them it just keeps running.
        public readonly ConcurrentQueue<Fields> Parts = [];
        public readonly ConcurrentDictionary<string, Fields> Refusals = [];
        // An action that waits until Release, and one whose reply is lost after it was done.
        public string? Hold, Lose;
        public bool HoldAfter;
        public readonly ManualResetEventSlim Held = new(), Release = new();
        private readonly Lock gate = new();
        private volatile bool canceled;
        private int serial;

        public Desk()
        {
            var script = new Script().On("chatgpt", Reply);
            // The engine stops only these for the page. Everything else it may still be doing runs on.
            script.Canceled = _ =>
            {
                if (Hold is not ("connect" or "verify")) return;
                canceled = true;
                Release.Set();
            };
            Engine = new(script);
            Mail = new(Engine);
            Page = NewPage();
        }

        public ChatGptPage NewPage() => new(Mail.ChatGpt(Work), page => { Opened.Add(page); return CanOpen; }, Clock, async (wait, ct) =>
        {
            // A test can release one poll at a time. Longer waits end when the test moves the clock.
            if (wait <= TimeSpan.FromMilliseconds(500))
            {
                Pauses.Add(wait);
                if (StepPolls)
                {
                    That(PendingPoll == null, "Only one poll is waiting");
                    PendingPoll = new(TaskCreationOptions.RunContinuationsAsynchronously);
                    await PendingPoll.Task.WaitAsync(ct);
                }
                else await Task.Delay(1, ct);
                return;
            }
            var done = new TaskCompletionSource();
            waits.Add((Clock.Now + (long)wait.TotalSeconds, done));
            await done.Task.WaitAsync(ct);
        });

        // Several fields at once, while the page may be polling.
        public void Set(Action change) { lock (gate) change(); }
        public string[] Actions => [.. Engine.Calls.Select(c => c.Request.GetProperty("action").GetString()!)];
        public int Count(string action) => Actions.Count(a => a == action);

        public async Task Pass(long seconds)
        {
            Clock.Now += seconds;
            foreach (var wait in waits.Where(w => w.Due <= Clock.Now).ToArray())
            {
                waits.Remove(wait);
                wait.Done.TrySetResult();
            }
            await Dispatcher.Settle();
        }

        public void Ready(bool verified = true)
        {
            Status = "ready";
            Identity = new()
            {
                ["label"] = "me@example.invalid", ["tag"] = "AAAA", ["email"] = "me@example.invalid", ["emailVerified"] = true, ["name"] = "Me"
            };
            Usage = new()
            {
                ["state"] = "ready", ["waitUntil"] = null, ["paused"] = false, ["maxRequests"] = 20, ["requestsStarted"] = 1,
                ["lastRequest"] = new Fields { ["inputTokens"] = 11, ["outputTokens"] = 3 }, ["manageUrl"] = "https://chatgpt.com/settings/usage"
            };
            Models = [Model("model-a", verified), Model("model-b", false)];
        }
        private static Fields Model(string slug, bool verified) =>
            new() { ["slug"] = slug, ["name"] = slug.ToUpperInvariant(), ["verified"] = verified, ["servedModel"] = null };

        public async Task<ChatGptPreview> Review()
        {
            Ready();
            await Page.Load();
            await Page.Preview();
            return Page.Review ?? throw new InvalidOperationException("No review");
        }

        public void Part(string delta, int cursor, bool more = false) =>
            Parts.Enqueue(new() { ["delta"] = delta, ["cursor"] = cursor, ["more"] = more });
        public void End(string phase, string? text = null, Fields? error = null) =>
            Parts.Enqueue(new() { ["phase"] = phase, ["text"] = text, ["error"] = error });

        private object? Reply(JsonElement request)
        {
            var action = request.GetProperty("action").GetString()!;
            string Text(string name) => request.GetProperty(name).GetString()!;
            That(request.GetProperty("accountId").GetString() == Work.Id, "Mailbox of every command");
            bool hold = Hold == action;
            if (!hold || HoldAfter) Set(Do);
            if (hold)
            {
                Held.Set();
                That(Release.Wait(Patience), "Released");
                if (canceled) throw new OperationCanceledException();
                if (!HoldAfter) Set(Do);
            }
            if (Lose == action) throw new MailException("internal");
            lock (gate) return View(action, request);

            void Do()
            {
                if (Refusals.ContainsKey(action)) return;
                switch (action)
                {
                    case "connect":
                        SignIn = new()
                        {
                            ["id"] = $"signin-{++serial}", ["phase"] = "waiting", ["expiresAt"] = Clock.Now + 900, ["showPlanWelcome"] = false
                        };
                        break;
                    case "cancel":
                        SignIn = Ended(SignIn, "waiting");
                        Draft = Ended(Draft, "running");
                        Fields? Ended(Fields? job, string running) => job == null || !Equals(job["id"], Text("id")) ? job
                            : Equals(job["phase"], running) ? new Fields(job) { ["phase"] = "cancelled" } : null;
                        break;
                    case "models": Models ??= [Model("model-a", false)]; break;
                    case "verify":
                        That(request.GetProperty("consent").GetBoolean(), "Consent");
                        Models = [.. Models!.Select(m => Equals(m["slug"], Text("model")) ? new Fields(m) { ["verified"] = true } : m)];
                        break;
                    case "setUsage":
                        bool paused = request.GetProperty("paused").GetBoolean();
                        int most = request.GetProperty("maxRequests").GetInt32();
                        Usage = new(Usage!) { ["paused"] = paused, ["maxRequests"] = most, ["state"] = paused ? "paused" : "ready" };
                        break;
                    case "resumeUsage": Usage = new(Usage!) { ["state"] = "ready" }; break;
                    case "preview":
                        Preview = new()
                        {
                            ["id"] = $"preview-{++serial}", ["expiresAt"] = Clock.Now + 300, ["thread"] = Text("thread"), ["goal"] = Text("goal"),
                            ["model"] = Text("model"), ["destination"] = "OpenAI", ["instructions"] = "Write a reply.",
                            ["input"] = "Can you confirm?",
                            ["cost"] = new Fields { ["requests"] = 1, ["requestsLeft"] = 19, ["summary"] = "One request." }
                        };
                        break;
                    case "approve":
                        That(Equals(Preview?["id"], Text("previewId")), "The approval names the current preview");
                        Draft = new()
                        {
                            ["id"] = $"draft-{++serial}", ["phase"] = "running", ["thread"] = Preview!["thread"], ["goal"] = Preview["goal"],
                            ["model"] = Preview["model"], ["delta"] = "", ["cursor"] = 0, ["more"] = false,
                            ["text"] = null, ["tokens"] = null, ["error"] = null
                        };
                        Preview = null;
                        break;
                    case "disconnect" or "forget":
                        Status = action == "forget" ? "notConnected" : "signedOut";
                        (SignIn, Models, Usage, Preview, Draft) = (null, null, null, null, null);
                        if (action == "forget") Identity = null;
                        break;
                }
            }
        }

        private Fields View(string action, JsonElement request)
        {
            if (action == "poll")
            {
                var part = new Fields(Draft!) { ["cursor"] = request.TryGetProperty("cursor", out var at) ? at.GetInt32() : 0 };
                if (DraftId != null) part["id"] = DraftId;
                if (Parts.TryDequeue(out var next)) foreach (var (name, value) in next) part[name] = value;
                if (!Equals(part["phase"], "running")) Draft = new(part) { ["delta"] = "" };
                return part;
            }
            var signIn = SignIn == null ? null : new Fields(SignIn) { ["url"] = action == "connect" ? Url : null };
            return new Fields
            {
                ["accountId"] = Account, ["status"] = Status, ["unavailable"] = null, ["identity"] = Identity, ["signIn"] = signIn,
                ["models"] = Models, ["usage"] = Usage, ["preview"] = Preview, ["draft"] = Draft,
                ["revocation"] = Revocation, ["error"] = Refusals.GetValueOrDefault(action)
            };
        }

        public async Task Reached() => That(await Task.Run(() => Held.Wait(Patience)), "In flight");
        public async ValueTask DisposeAsync()
        {
            Release.Set();
            await Page.Close();
            await Mail.DisposeAsync();
        }
    }

    private static async Task Until(Func<bool> done, string scenario)
    {
        var end = DateTime.UtcNow + Patience;
        while (!done())
        {
            That(DateTime.UtcNow < end, "Timed out: " + scenario);
            await Task.Delay(1);
        }
    }

    private static async Task Commands()
    {
        await using var desk = new Desk();
        desk.Ready();
        var client = desk.Mail.ChatGpt(Work);
        async Task Sends(string rest, Func<Task> run)
        {
            await run();
            var sent = desk.Engine.Calls[^1].Request.GetRawText();
            That(sent == """{"op":"chatgpt","accountId":"work","action":""" + rest + "}", sent);
        }
        await Sends("\"status\"", () => client.Status());
        await Sends("\"unlock\"", client.Unlock);
        await Sends("\"connect\"", () => client.Connect(false, default));
        await Sends("\"connect\",\"enablePlan\":true", () => client.Connect(true, default));
        await Sends("\"cancel\",\"id\":\"signin\"", () => client.Cancel("signin"));
        await Sends("\"models\"", () => client.Models(default));
        await Sends("\"verify\",\"model\":\"model-a\",\"consent\":true", () => client.Verify("model-a", true, default));
        await Sends("\"setUsage\",\"paused\":true,\"maxRequests\":7", () => client.SetUsage(true, 7));
        await Sends("\"resumeUsage\"", client.ResumeUsage);
        foreach (var (thread, name) in new[] { (ChatGptExample.VenueBooking, "venueBooking"), (ChatGptExample.InvoiceQuestion, "invoiceQuestion"),
            (ChatGptExample.HostileRequest, "hostileRequest") })
            foreach (var (goal, wanted) in new[] { (ChatGptGoal.Accept, "accept"), (ChatGptGoal.Decline, "decline"),
                (ChatGptGoal.AskForDetails, "askForDetails") })
                await Sends($"\"preview\",\"thread\":\"{name}\",\"goal\":\"{wanted}\",\"model\":\"model-a\"",
                    () => client.Preview(thread, goal, "model-a"));
        var preview = (await client.Preview(ChatGptExample.VenueBooking, ChatGptGoal.Accept, "model-a")).Preview!;
        var draft = (await client.Approve(preview)).Draft!;
        await Sends($"\"poll\",\"id\":\"{draft.Id}\"", () => client.Poll(draft, null, default));
        await Sends($"\"poll\",\"id\":\"{draft.Id}\",\"cursor\":5", () => client.Poll(draft, 5, default));
        await Sends("\"disconnect\"", client.Disconnect);
        await Sends("\"forget\"", client.Forget);

        int calls = desk.Engine.Calls.Length;
        await Fails("denied", async () => await client.Verify("model-a", false, default));
        foreach (int most in new[] { 0, 101 }) await Fails("invalid", async () => await client.SetUsage(false, most));
        await Fails("invalid", () => client.Preview((ChatGptExample)9, ChatGptGoal.Accept, "model-a"));
        await Fails("invalid", () => client.Preview(ChatGptExample.VenueBooking, (ChatGptGoal)9, "model-a"));
        That(desk.Engine.Calls.Length == calls, "Refused before the engine");
    }

    private static async Task Boundary()
    {
        await using var desk = new Desk();
        // PlanTests covers the connected mailboxes that can use a plan.
        foreach (var provider in new[] { "gmail", "sample", "future" })
            await Fails("denied", () => { desk.Mail.ChatGpt(Work with { Sample = false, Provider = provider }); return Task.CompletedTask; });
        That(desk.Engine.Calls.Length == 0, "Gmail and unknown providers reach nothing");

        var client = desk.Mail.ChatGpt(Work);
        async Task Refused(string code, Action broken)
        {
            desk.Ready();
            (desk.Account, desk.SignIn, desk.Preview, desk.Draft) = (Work.Id, null, null, null);
            desk.Refusals.Clear();
            broken();
            await Fails(code, () => client.Status());
        }
        await Refused("wrongAccount", () => desk.Account = "personal");
        await Refused("wrongAccount", () => desk.Account = "Work");
        await Refused("internal", () => desk.Status = "later");
        await Refused("internal", () => desk.Usage = null);
        await Refused("internal", () => desk.Identity = null);
        await Refused("internal", () => desk.Models = [new Fields()]);
        await Refused("internal", () => desk.Models = [null!]);
        await Refused("internal", () => desk.SignIn = new() { ["phase"] = "waiting" });
        await Refused("internal", () => desk.Preview = new() { ["id"] = "p", ["model"] = "model-a", ["destination"] = "OpenAI",
            ["instructions"] = "Write." });
        await Refused("internal", () => desk.Draft = new() { ["id"] = "d", ["model"] = "model-a", ["delta"] = "", ["phase"] = "completed" });
        await Refused("internal", () => desk.Refusals["status"] = new() { ["kind"] = "offline", ["recovery"] = "retry" });

        // Another mailbox's answer never becomes the page's state.
        await Refused("wrongAccount", () => desk.Account = "personal");
        await desk.Page.Load();
        That(desk.Page is { State: null, Trouble: { Place: ChatGptPlace.Connection, Next: ChatGptRecovery.Explain } }, "No foreign state");

        desk.Account = Work.Id;
        desk.Refusals["models"] = Failure("serverError", "report");
        await desk.Page.Load();
        await desk.Page.ListModels();
        That(desk.Page.Trouble is { Place: ChatGptPlace.Model, Next: ChatGptRecovery.Report, Message: "serverError." }, "Fixed message");
        That(!(Wire.Encode(desk.Page.State!) + desk.Page.State + desk.Page.Trouble).Contains("private-"), "No raw failure details");
        foreach (var (name, next) in new[] { ("none", ChatGptRecovery.None), ("enablePlanUsage", ChatGptRecovery.EnablePlanUsage),
            ("somethingNew", ChatGptRecovery.Explain), ("3", ChatGptRecovery.Explain), ("", ChatGptRecovery.Explain) })
            That(new ChatGptFailure(name, "Text").Next == next, "Recovery " + name);
    }

    private static async Task Destinations()
    {
        foreach (var good in new[] { Address, "https://auth.openai.com/", "https://auth.openai.com/a?next=https%3A%2F%2Fexample.invalid" })
            That(Mail.ChatGptClient.Site(good, "auth.openai.com")?.Host == "auth.openai.com", good);
        string?[] bad =
        [
            null, "", "https://auth.openai.com", "http://auth.openai.com/a", "https://auth.openai.com.example.invalid/a",
            "https://auth.openai.com:8443/a",
            "https://auth.openai.com@example.invalid/a", "https://me@auth.openai.com/a", "https://chatgpt.com/a", "https://AUTH.openai.com/a",
            "https://auth.openai.com\\@example.invalid/a", "https://auth.openai.com/a b", "https://auth.openai.com/a\nb",
            "https://auth.openai.com/\"a",
            " https://auth.openai.com/a", "file:///C:/Windows/notepad.exe", "ms-settings:privacy", "https://auth.openai.com/é"
        ];
        foreach (var address in bad)
        {
            That(Mail.ChatGptClient.Site(address, "auth.openai.com") == null, address ?? "null");
            await using var desk = new Desk { Url = address };
            await desk.Page.Load();
            await desk.Page.Connect();
            That(desk.Opened.Count == 0 && desk.Actions is ["status", "connect", "cancel"] && !desk.Page.SigningIn, "Never opened: " + address);
            That(desk.Page.Trouble is { Place: ChatGptPlace.Connection, Next: ChatGptRecovery.Explain }, "Explained");
        }

        await using var usage = new Desk();
        usage.Ready();
        await usage.Page.Load();
        That(usage.Page.State!.Usage!.ManagePage?.AbsoluteUri == "https://chatgpt.com/settings/usage", "Usage page");
        foreach (var address in new[] { null, "https://chatgpt.com.example.invalid/settings/usage", "http://chatgpt.com/settings/usage",
            "https://auth.openai.com/" })
            That((usage.Page.State!.Usage! with { ManageUrl = address }).ManagePage == null, "Usage page " + address);
    }

    private static async Task SignIn()
    {
        await using var desk = new Desk { StepPolls = true };
        // Each simulated timer tick must read the status exactly once and notify the page.
        async Task Poll(int count)
        {
            for (int i = 0; i < count; i++)
            {
                var tick = desk.PendingPoll ?? throw new InvalidOperationException("No sign-in poll scheduled");
                desk.PendingPoll = null;
                int before = desk.Engine.Calls.Length;
                var changed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                void Updated() => changed.TrySetResult();
                desk.Page.Changed += Updated;
                try
                {
                    tick.SetResult();
                    await changed.Task;
                }
                finally { desk.Page.Changed -= Updated; }
                That(desk.Actions.Skip(before).SequenceEqual(["status"]), "One status per poll");
            }
        }
        That(desk.Engine.Calls.Length == 0, "A page reads nothing before it opens");
        await desk.Page.Load();
        await Dispatcher.Settle();
        That(desk.Actions is ["status"] && desk.Page.CanConnect, "Opening only reads the state");

        await desk.Page.Connect();
        That(desk.Opened is [{ AbsoluteUri: Address }] && desk.Page.SigningIn, "One page");
        That(!Wire.Encode(desk.Page.State!).Contains("private-token"), "The address is not kept");
        await Poll(3).WaitAsync(Patience);
        That(desk.Count("status") == 4 && desk.Pauses.Count == 4 && desk.Pauses.All(p => p == TimeSpan.FromMilliseconds(500)), "Pace");
        // Only signed in. Using the plan is asked for separately.
        desk.Set(() => (desk.Status, desk.SignIn) = ("planAccessMissing", new Fields(desk.SignIn!) { ["phase"] = "completed" }));
        await Poll(1).WaitAsync(Patience);
        That(!desk.Page.SigningIn && desk.Page.State?.Status == ChatGptStatus.PlanAccessMissing, "Signed in");
        int calls = desk.Engine.Calls.Length;
        await Dispatcher.Settle();
        That(desk.PendingPoll == null && desk.Engine.Calls.Length == calls && desk.Opened.Count == 1, "Polling ends, and nothing follows by itself");

        await desk.Page.Connect();
        That(desk.Engine.Calls.Last(c => c.Request.GetProperty("action").GetString() == "connect").Request.GetProperty("enablePlan").GetBoolean(),
            "Plan use");
        desk.Set(() =>
        {
            desk.Ready(verified: false);
            desk.Models = null;
            desk.SignIn = new(desk.SignIn!) { ["phase"] = "completed", ["showPlanWelcome"] = true };
        });
        await Poll(1).WaitAsync(Patience);
        That(!desk.Page.SigningIn && desk.PendingPoll == null, "Plan allowed");
        That(desk.Page.State is { Status: ChatGptStatus.Ready, SignIn.ShowPlanWelcome: true }, "Welcome");
        That(desk.Actions.Distinct().Order().SequenceEqual(["connect", "status"]), "No model is listed or checked without a click");
        await desk.Page.CancelSignIn();
        That(desk.Page.State is { SignIn: null }, "Dismissed");

        desk.Revocation = "unconfirmed";
        await desk.Page.SignOut();
        That(desk.Page.State is { Status: ChatGptStatus.SignedOut, Revocation: "unconfirmed" }, "Signed out");
        await desk.Page.Forget();
        That(desk.Page.State is { Status: ChatGptStatus.NotConnected, Identity: null }, "Forgotten");
    }

    private static async Task StoppedSignIn()
    {
        // The engine had started the sign-in when its reply was dropped.
        await using (var desk = new Desk { Hold = "connect", HoldAfter = true })
        {
            await desk.Page.Load();
            var connecting = desk.Page.Connect();
            await desk.Reached();
            That(desk.Page.CanStop, "Can stop");
            desk.Page.Stop();
            await connecting;
            That(desk.Opened.Count == 0 && desk.Actions[^1] == "cancel" && !desk.Page.SigningIn && desk.Page.Trouble == null,
                "Stopped before the browser");
        }
        await using (var desk = new Desk { CanOpen = false })
        {
            await desk.Page.Load();
            await desk.Page.Connect();
            That(desk.Opened.Count == 1 && desk.Actions[^1] == "cancel" && desk.Page.Trouble?.Next == ChatGptRecovery.Retry, "No browser");
        }
        await using (var desk = new Desk())
        {
            await desk.Page.Load();
            await desk.Page.Connect();
            await desk.Page.CancelSignIn();
            await Task.Delay(20);
            int calls = desk.Engine.Calls.Length;
            await Task.Delay(20);
            That(!desk.Page.SigningIn && desk.Engine.Calls.Length == calls, "Canceled");

            await desk.Page.Connect();
            await desk.Pass(931);
            await Until(() => desk.Page is { SigningIn: false, Step: null, Trouble: not null }, "Expired");
            That(desk.Actions[^1] == "cancel" && desk.Page.Trouble!.Next == ChatGptRecovery.Retry, "The engine stops too");

            await desk.Page.Connect();
            desk.Set(() => desk.SignIn = new(desk.SignIn!) { ["phase"] = "failed", ["error"] = Failure("consentDeclined", "signIn") });
            await Until(() => !desk.Page.SigningIn, "Declined");
            That(desk.Page is { Trouble: { Message: "consentDeclined.", Next: ChatGptRecovery.SignIn }, CanConnect: true } &&
                desk.Opened.Count == 3, "Can try again");
        }
    }

    private static async Task Locked()
    {
        await using var desk = new Desk { Status = "locked" };
        desk.Refusals["status"] = desk.Refusals["unlock"] = Failure("credentialStoreLocked", "unlock");
        await desk.Page.Load();
        await Task.Delay(20);
        That(desk.Actions is ["status"] && desk.Page is { State.Error.Next: ChatGptRecovery.Unlock, Trouble: null }, "One message, no retry");
        await desk.Page.Unlock();
        That(desk.Page.State?.Status == ChatGptStatus.Locked, "Still locked");
        desk.Refusals.Clear();
        desk.Ready();
        await desk.Page.Unlock();
        That(desk.Page.State is { Status: ChatGptStatus.Ready, Error: null } && desk.Count("unlock") == 2, "Unlocked");
    }

    private static async Task Check()
    {
        await using var desk = new Desk();
        desk.Ready(verified: false);
        desk.Models = null;
        await desk.Page.Load();
        await desk.Page.Verify();
        await desk.Page.Preview();
        That(desk.Actions is ["status"], "No model, no request");
        await desk.Page.ListModels();
        That(desk.Page.Choice is { Slug: "model-a", Verified: false } && desk.Count("verify") == 0, "Listing checks nothing");
        await desk.Page.Preview();
        That(desk.Count("preview") == 0, "Unchecked model");

        desk.Hold = "verify";
        var checking = desk.Page.Verify();
        await desk.Reached();
        await desk.Page.Verify();
        await desk.Page.ListModels();
        desk.Page.Stop();
        await checking;
        That(desk.Count("verify") == 1 && desk.Count("models") == 1 && desk.Page.Choice is { Verified: false } &&
            desk.Page.Trouble is { Place: ChatGptPlace.Model, Next: ChatGptRecovery.Explain }, "Stopped once, and says that it may count");
        desk.Hold = null;
        await desk.Page.Verify();
        That(desk.Count("verify") == 2 && desk.Page.Choice is { Verified: true }, "Checked");
        await desk.Page.Verify();
        That(desk.Count("verify") == 2, "Checked only once");
    }

    private static async Task Approval()
    {
        async Task Stale(string scenario, Func<Desk, Task> change)
        {
            await using var desk = new Desk();
            var shown = await desk.Review();
            That(shown is { Instructions: "Write a reply.", Input: "Can you confirm?", Destination: "OpenAI" } && desk.Count("approve") == 0,
                "Exact text, not sent");
            await change(desk);
            await desk.Page.Approve(shown);
            That(desk.Count("approve") == 0, scenario);
        }
        await Stale("Another model", d => { d.Page.Choose("model-b"); return Task.CompletedTask; });
        await Stale("Another example", d => { d.Page.Choose(ChatGptExample.HostileRequest, ChatGptGoal.Accept); return Task.CompletedTask; });
        await Stale("Another goal", d => { d.Page.Choose(ChatGptExample.VenueBooking, ChatGptGoal.Decline); return Task.CompletedTask; });
        await Stale("Closed", d => { d.Page.CloseReview(); return Task.CompletedTask; });
        await Stale("Expired", d => d.Pass(300));
        await Stale("Newer preview", d => d.Page.Preview());
        await Stale("Changed text under the same ID", d => { d.Preview = new(d.Preview!) { ["input"] = "Something else" }; return d.Page.Load(); });
        await Stale("Another ChatGPT account", d => { d.Identity = new(d.Identity!) { ["tag"] = "BBBB" }; return d.Page.Load(); });
        await Stale("Signed out", d => d.Page.SignOut());
        await Stale("Paused", d => d.Page.SetLimits(true, 20));

        await using (var desk = new Desk())
        {
            var shown = await desk.Review();
            await desk.Page.Approve(shown with { Input = "Typed by someone else" });
            That(desk.Count("approve") == 0, "Text that was never on screen");
            // A refusal that the engine can predict leaves the approval usable, after the wait it asks for.
            desk.Refusals["approve"] = Failure("busy", "retry", 30);
            await desk.Page.Approve(shown);
            That(desk.Page.Review == shown && desk.Page.Trouble is { Place: ChatGptPlace.Example, RetryAt: Start + 30 }, "Kept");
            desk.Refusals.Clear();
            await desk.Page.Approve(shown);
            That(desk.Count("approve") == 1 && !desk.Page.CanSpend(ChatGptPlace.Example), "Waits");
            await desk.Pass(30);
            await desk.Page.Approve(shown);
            await desk.Page.Approve(shown);
            That(desk.Count("approve") == 2 && desk.Page is { Review: null, Unfinished: not null } && desk.Page.Sent == shown, "Sent once");
        }
        await using (var desk = new Desk { Lose = "approve" })
        {
            await desk.Page.Approve(await desk.Review());
            desk.End("completed", "Final text.");
            await Until(() => desk.Page.Suggestion != null, "The draft is found again");
            That(desk.Count("approve") == 1 && desk.Page is { Trouble: null, Sent: null }, "A lost reply never sends twice");
        }
    }

    private static async Task Stream()
    {
        await using var desk = new Desk();
        var seen = new List<string?>();
        desk.Page.Streamed += () => seen.Add(desk.Page.Unfinished);
        var shown = await desk.Review();
        desk.Part("Grüße", 7, more: true);
        desk.Part(", Kim", 12);
        desk.End("completed", "Hello Kim.");
        desk.Usage = new(desk.Usage!) { ["requestsStarted"] = 2 };
        await desk.Page.Approve(shown);
        That(desk.Page is { Unfinished: not null, Suggestion: null } && !desk.Page.CanChoose, "Unfinished text is not for editing");
        await Until(() => desk.Page is { Suggestion: not null, Step: null } && desk.Actions[^1] == "status", "Completed");
        That(seen.SequenceEqual(["Grüße", "Grüße, Kim"]) && desk.Page.Unfinished == null, "Provisional text in order");
        var cursors = desk.Engine.Calls.Where(c => c.Request.GetProperty("action").GetString() == "poll")
            .Select(c => c.Request.TryGetProperty("cursor", out var at) ? at.GetInt32() : (int?)null);
        That(cursors.SequenceEqual([null, 7, 12]), "Cursors");
        That(desk.Pauses is [{ TotalMilliseconds: 150 }], "More text is read at once");
        That(desk.Page.Suggestion is { Example: ChatGptExample.VenueBooking, Text: "Hello Kim." } && desk.Page.Sent == shown,
            "Final text replaces it");
        That(desk.Page.State!.Usage is { RequestsStarted: 2, LastRequest: { InputTokens: 11, OutputTokens: 3 } }, "Usage is read again");

        var kept = desk.Page.Suggestion;
        await desk.Page.SetLimits(false, 30);
        That(ReferenceEquals(desk.Page.Suggestion, kept), "The same suggestion, so edits stay");
        That(desk.Engine.Calls.All(c => c.Op == "chatgpt"), "No draft, save or send");
        await desk.Page.DropDraft();
        That(desk.Page is { Suggestion: null, Trouble: null } && desk.Actions[^1] == "cancel", "Discarded");
    }

    private static async Task StoppedDraft()
    {
        await using (var desk = new Desk())
        {
            var shown = await desk.Review();
            desk.Part("Partial", 7);
            await desk.Page.Approve(shown);
            await Until(() => desk.Page.Unfinished == "Partial", "Streaming");
            // The text goes at once, even while a limit is being saved.
            desk.Hold = "setUsage";
            var saving = desk.Page.SetLimits(false, 5);
            await desk.Reached();
            var stopping = desk.Page.DropDraft();
            That(desk.Page is { Unfinished: null, Suggestion: null }, "No text");
            desk.Hold = null;
            desk.Release.Set();
            await saving;
            await stopping;
            That(desk.Actions[^1] == "cancel" && desk.Page.Trouble is { Place: ChatGptPlace.Example, Next: ChatGptRecovery.Explain }, "Canceled");
            await Task.Delay(20);
            int polls = desk.Count("poll");
            await Task.Delay(20);
            That(desk.Count("poll") == polls && desk.Page.Suggestion == null, "No more polls");
        }
        await using (var desk = new Desk())
        {
            var shown = await desk.Review();
            desk.Part("Partial", 7);
            desk.End("failed", error: Failure("offline", "reviewAgain"));
            await desk.Page.Approve(shown);
            await Until(() => desk.Page is { Trouble: not null, Step: null } && desk.Actions[^1] == "status", "Failed");
            That(desk.Page is { Unfinished: null, Suggestion: null, Review: null, Trouble: { Message: "offline.",
                Next: ChatGptRecovery.ReviewAgain } } &&
                desk.Count("approve") == 1, "No text and no second request");
        }
        // Another draft's text, a cursor that runs backward and a draft that never ends.
        foreach (var (scenario, broken) in new (string, Action<Desk>)[]
        {
            ("Another draft", d => d.DraftId = "other"),
            ("Backward", d => { d.Part("Partial", 7); d.Part("", 3); }),
            ("Text without progress", d => d.Part("Partial", 0)),
            ("Incomplete", d => d.End("completed"))
        })
        {
            await using var desk = new Desk();
            var shown = await desk.Review();
            broken(desk);
            await desk.Page.Approve(shown);
            await Until(() => desk.Page is { Trouble: not null, Step: null }, scenario);
            That(desk.Page is { Unfinished: null, Suggestion: null, Trouble.Next: ChatGptRecovery.ReviewAgain } && desk.Actions[^1] == "cancel",
                scenario);
        }
        await using (var desk = new Desk())
        {
            await desk.Page.Approve(await desk.Review());
            await Until(() => desk.Count("poll") > 2, "Polling");
            await desk.Pass(211);
            await Until(() => desk.Page is { Trouble: not null, Step: null }, "Endless");
            That(desk.Page.Unfinished == null && desk.Actions[^1] == "cancel", "Given up");
        }
    }

    private static async Task Usage()
    {
        await using var desk = new Desk();
        var shown = await desk.Review();
        foreach (var (state, block) in new[] { ("capReached", ChatGptUsageState.CapReached), ("limitReached", ChatGptUsageState.LimitReached),
            ("notEligible", ChatGptUsageState.NotEligible) })
        {
            desk.Usage = new(desk.Usage!) { ["state"] = state };
            await desk.Page.Load();
            await desk.Page.Approve(shown);
            desk.Page.Choose("model-b");
            await desk.Page.Verify();
            desk.Page.Choose("model-a");
            That(desk.Page.Block == block && desk.Count("approve") + desk.Count("verify") + desk.Count("resumeUsage") == 0, state);
        }
        await desk.Page.Resume();
        That(desk.Page.Block == null && desk.Count("resumeUsage") == 1, "Resumed by the user");

        await desk.Page.SetLimits(true, 500);
        That(desk.Page is { Block: ChatGptUsageState.Paused, State.Usage: { Paused: true, MaxRequests: 100 } }, "Paused, within the range");
        await desk.Page.SetLimits(false, 5);
        That(desk.Page is { Block: null, State.Usage.MaxRequests: 5 }, "Saved limit");

        desk.Usage = new(desk.Usage!) { ["state"] = "waitUntil", ["waitUntil"] = Start + 60 };
        await desk.Page.Load();
        That(desk.Page.Block == ChatGptUsageState.WaitUntil && !desk.Page.CanSpend(ChatGptPlace.Example), "Waiting");
        int calls = desk.Engine.Calls.Length, shows = 0;
        desk.Page.Changed += () => shows++;
        await desk.Pass(60);
        That(desk.Page.Block == null && desk.Page.CanSpend(ChatGptPlace.Example) && shows > 0 && desk.Engine.Calls.Length == calls,
            "The wait ends without a request");
    }

    private static async Task Closing()
    {
        await using (var desk = new Desk())
        {
            await desk.Page.Approve(await desk.Review());
            await Until(() => desk.Count("poll") > 2, "Polling");
            int shows = 0;
            desk.Page.Changed += () => shows++;
            await desk.Page.Close();
            await Task.Delay(20);
            int calls = desk.Engine.Calls.Length;
            await Task.Delay(20);
            await desk.Page.Load();
            await desk.Page.ListModels();
            That(desk.Engine.Calls.Length == calls && shows == 0 && desk.Count("cancel") == 0, "A closed page is quiet, and the draft goes on");
            // The next page finds the draft that the user approved.
            desk.End("completed", "Final text.");
            var next = desk.NewPage();
            await next.Load();
            await Until(() => next.Suggestion != null, "Found again");
            That(next.Suggestion!.Text == "Final text." && desk.Count("approve") == 1, "Not sent again");
            await next.Close();
        }
        await using (var desk = new Desk { Hold = "connect", HoldAfter = true })
        {
            await desk.Page.Load();
            _ = desk.Page.Connect();
            await desk.Reached();
            await desk.Page.Close();
            That(desk.Opened.Count == 0 && desk.Actions[^1] == "cancel", "Closing stops a sign-in whose page never opened");
        }
        await using (var desk = new Desk { Hold = "disconnect" })
        {
            desk.Ready();
            await desk.Page.Load();
            var leaving = desk.Page.SignOut();
            await desk.Reached();
            await desk.Page.Close();
            That(!leaving.IsCompleted, "Closing does not wait for OpenAI");
            desk.Release.Set();
            await leaving;
            That(desk.Status == "signedOut", "Signing out finishes");
        }
        // The window closes while a sign-in waits in the browser.
        await using (var desk = new Desk())
        {
            await desk.Page.Load();
            await desk.Page.Connect();
            await desk.Mail.DisposeAsync();
            int calls = desk.Engine.Calls.Length;
            await Task.Delay(20);
            That(desk.Engine.Closed && desk.Engine.Calls.Length == calls, "No call after the store closed");
        }
    }
}
