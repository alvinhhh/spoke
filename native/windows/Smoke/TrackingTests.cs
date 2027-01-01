using System.Collections.Concurrent;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// Read receipts and tracked images of outgoing mail. Every address is reserved for examples and nothing here contacts one.
internal static class TrackingTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("tracking requests of one mailbox", Requests), ("image service confirmed by its exact address", Approval),
        ("tracked images require a choice for each service", ImageChoice),
        ("Spoke image service offered only by its exact address", SpokeOffer),
        ("Spoke image service requires explicit choices", SpokeChoice),
        ("Spoke image service offer stays out of requests", SpokeRequests),
        ("sample opens toggle preserves receipt requests", SampleOpens),
        ("Sent with Spoke default and mailbox choice", FooterDefault), ("Sent with Spoke choice of one draft", FooterChoice),
        ("draft close captures edits made during a tracking save", LeaveDuringChoice),
        ("slow tracking choice", Slow), ("tracking choice that cannot be saved", Refused), ("tracking settings that cannot be read", Unreadable),
        ("tracking choice under another draft ID", Moved), ("replaced image service", Replaced),
        ("last opt-out wins when the image service changes mid-save", OptOutWhileReplacing),
        ("delivery choices on discard Undo", UndoChoices), ("lost discard Undo response", ReplayUndo),
        ("tracked copies with the same subject", Copies), ("late image check in reopened history", LateCheck),
        ("image results", Results), ("image history in pages", Pages), ("image requests take turns with sync", Turns)
    ];

    private const string Service = "https://images.example.org", Other = "https://other.example.org";
    private static readonly Account Work = new("w", "graph", "sam@work.example", "Sam", [], "", false);
    private static readonly Draft Letter = new("d1", "w", null, "kim@client.example", "", "", "Quote", "Hello", [], null, null, 1);
    private static readonly TrackingSettings Nothing = new("w", false, null, false, false), On = Nothing with { Origin = Service, Pixel = true };
    private static readonly ImageEvent Sent = new("e1", "Aubergine", Service, 1_000, 9_000_000_000, null, "active");
    private static T Field<T>(JsonElement request, string name) => Wire.Read<T>(request.GetProperty(name));
    private static string? Text(JsonElement request, string name) => request.TryGetProperty(name, out var value) ? value.GetString() : null;

    // One mailbox with the engine's rules for a choice. A draft without its own follows the mailbox.
    private sealed class Mailbox
    {
        private int drafts = 1;
        private readonly ConcurrentQueue<string> log = [];
        public TrackingSettings Defaults = On;
        public readonly ConcurrentDictionary<string, TrackingSettings> Choices = [];
        public readonly ConcurrentDictionary<string, Draft> Drafts = new() { ["d1"] = Letter };
        public readonly ConcurrentQueue<TrackingSettings> Queued = [];
        public Func<string, string?> Refusal = _ => null;
        public Action<string>? Before;
        public readonly Mail Mail;
        public string[] Log => [.. log];

        // The service is always the mailbox's. An image chosen for another one is off.
        public TrackingSettings Asks(string draft) => Choices.TryGetValue(draft, out var own)
            ? Defaults with { Pixel = own.Pixel && own.Origin == Defaults.Origin, Receipt = own.Receipt, SpokeFooter = own.SpokeFooter } : Defaults;

        public Mailbox() => Mail = new(new Script().On("tracking", Track).On("identity", _ => "sam@work.example").On("discard", _ => null)
            .On("recoverDraft", r =>
            {
                var next = Field<Draft>(r, "draft") with { Id = "d" + Interlocked.Increment(ref drafts),
                    SendAt = null, RemindAt = null, Revision = 1 };
                if (r.TryGetProperty("restoreDelivery", out var settings)) Choices[next.Id] = Wire.Read<TrackingSettings>(settings);
                return Drafts[next.Id] = next;
            })
            .On("save", r =>
            {
                var draft = Field<Draft>(r, "draft");
                if (Drafts.TryGetValue(draft.Id, out var stored) && stored.Revision >= draft.Revision && stored.Body != draft.Body) throw new MailException("conflict");
                return Drafts[draft.Id] = draft;
            })
            .On("queue", r =>
            {
                var draft = Field<Draft>(r, "draft");
                log.Enqueue("queue");
                Queued.Enqueue(Asks(draft.Id));
                return new Outgoing("w", draft.Id, draft.Subject, 1, "queued");
            }));

        private object Track(JsonElement r)
        {
            var action = Text(r, "action")!;
            log.Enqueue(action);
            Before?.Invoke(action);
            if (Refusal(action) is string code) throw new MailException(code);
            var draft = Text(r, "draftId");
            if (action == "status") return draft == null ? Defaults : Asks(draft);
            That(action == "choose" && Text(r, "accountId") == "w" && r.TryGetProperty("origin", out _), "Only choices for this mailbox that name a service or none");
            if (Text(r, "origin") != Defaults.Origin) throw new MailException("conflict");
            return Choices[draft!] = Defaults with { Pixel = Field<bool>(r, "pixel"), Receipt = Field<bool>(r, "receipt"), SpokeFooter = Field<bool>(r, "spokeFooter") };
        }
    }

    private static async Task Requests()
    {
        var asked = new ConcurrentQueue<string>();
        object answer = Nothing;
        await using var mail = new Mail(new Script().On("tracking", r => { asked.Enqueue(r.GetRawText()); return answer; }));
        var client = mail.Tracking(Work);
        That(await client.Status() == Nothing, "No service to begin with");
        await mail.TrackingStatus("w", "d1");
        answer = On;
        await client.Configure(On, confirmed: true);
        await mail.ChooseTracking("d1", On);
        answer = Nothing with { Receipt = true };
        await client.Configure(Nothing with { Receipt = true }, confirmed: true);
        await mail.ChooseTracking("d1", Nothing with { Receipt = true });
        answer = new[] { Sent };
        That(await client.Events() is ([var only], false) && only == Sent, "Local events");
        answer = Sent with { FirstLoadAt = 2_000 };
        await client.Check(Sent);
        answer = Sent with { State = "revoked" };
        await client.Revoke(Sent);
        That(asked.SequenceEqual([
            """{"op":"tracking","accountId":"w","action":"status"}""",
            """{"op":"tracking","accountId":"w","action":"status","draftId":"d1"}""",
            """{"op":"tracking","accountId":"w","action":"configure","origin":"https://images.example.org","pixel":true,"receipt":false,"spokeFooter":true,"confirmed":true}""",
            """{"op":"tracking","accountId":"w","action":"choose","draftId":"d1","origin":"https://images.example.org","pixel":true,"receipt":false,"spokeFooter":true}""",
            """{"op":"tracking","accountId":"w","action":"configure","origin":null,"pixel":false,"receipt":true,"spokeFooter":true,"confirmed":true}""",
            """{"op":"tracking","accountId":"w","action":"choose","draftId":"d1","origin":null,"pixel":false,"receipt":true,"spokeFooter":true}""",
            """{"op":"tracking","accountId":"w","action":"events"}""",
            """{"op":"tracking","accountId":"w","action":"refresh","eventId":"e1","origin":"https://images.example.org"}""",
            """{"op":"tracking","accountId":"w","action":"revoke","eventId":"e1","origin":"https://images.example.org"}"""]), "Requests as documented");

        // Whatever comes back has to be about this mailbox and this image.
        foreach (var foreign in new[] { On with { AccountId = "h" }, On with { Sample = true } })
        {
            answer = foreign;
            await Fails("wrongAccount", () => client.Status());
            await Fails("wrongAccount", () => client.Configure(On, confirmed: true));
            await Fails("wrongAccount", () => client.Configure(foreign, confirmed: true));
        }
        answer = On with { AccountId = "h" };
        await Fails("wrongAccount", () => mail.TrackingStatus("w", "d1"));
        await Fails("wrongAccount", () => mail.ChooseTracking("d1", On));
        foreach (var strange in new[] { Sent with { EventId = "e2" }, Sent with { Origin = Other } })
        {
            answer = strange;
            await Fails("internal", () => client.Check(Sent));
            answer = strange with { State = "revoked" };
            await Fails("internal", () => client.Revoke(Sent));
        }
        foreach (var state in new[] { "active", "missing", "removing" })
        {
            answer = Sent with { State = state };
            await Fails("imageKept", () => client.Revoke(Sent));
        }
    }

    private static Task ImageChoice()
    {
        var first = new TrackingSelection(Nothing);
        first.EditAddress("images.example.org");
        var off = On with { Pixel = false };
        That(!first.Pixel && first.Settings(Service, false) == off, "Entering the first service leaves both requests off");
        var receipt = first.Settings(Service, true);
        That(receipt == off with { Receipt = true } && receipt.DefaultSummary() ==
            "By default, ask for a read receipt without adding a tracked image.", "A receipt alone adds no image");
        That(!new TrackingSelection(receipt).Pixel, "Reopening the service keeps images off");
        first.ChooseImage(true);
        That(first.Settings(Service, false) == On, "An explicit choice enables the first service");
        first.EditAddress(Other);
        That(!first.Pixel, "A new address clears an unsaved choice too");

        var edit = new TrackingSelection(On);
        That(edit.Pixel && edit.Settings(" HTTPS://Images.Example.ORG:443/ ", true) == On with { Receipt = true },
            "An equivalent address keeps the enabled service when only receipts change");
        edit.EditAddress(Other);
        That(!edit.Pixel && edit.Settings(Other, true) == receipt with { Origin = Other }, "Replacement keeps only the receipt");
        edit.ChooseImage(true);
        That(edit.Settings(Other, true) == On with { Origin = Other, Receipt = true }, "The replacement needs its own choice");
        That(edit.Settings(Other + ":8443", true) == receipt with { Origin = Other + ":8443" },
            "Saving a different port cannot reuse a checked box even before the edit event");
        foreach (var address in new[] { "", "https://", Other })
        {
            var changed = new TrackingSelection(On);
            changed.EditAddress(address);
            changed.EditAddress(Service);
            That(changed.Settings(Service, false) == off, "Typing the original address again never enables images");
        }
        var remove = new TrackingSelection(On);
        That(remove.Settings(" ", true) == Nothing with { Receipt = true }, "Removing the service still allows receipt requests");
        return Task.CompletedTask;
    }

    private const string Hosted = "https://spoke-open.alvinhua.ng";

    // The settings as the engine returns them when a build offers a service.
    private static object Offering(TrackingSettings settings, string? hostedOrigin) =>
        new { settings.AccountId, settings.Sample, settings.Origin, settings.Pixel, settings.Receipt, settings.SpokeFooter, hostedOrigin };

    private static async Task SpokeOffer()
    {
        var asked = new ConcurrentQueue<string>();
        object answer = Nothing;
        await using var mail = new Mail(new Script().On("tracking", r => { asked.Enqueue(r.GetRawText()); return answer; }));
        var client = mail.Tracking(Work);
        That(await client.Options() == (Nothing, false), "An engine without the field offers nothing");
        foreach (var settings in new[] { Nothing, On, Nothing with { Origin = Hosted }, Nothing with { SpokeFooter = false } })
        {
            answer = Offering(settings, Hosted);
            That(await client.Options() == (settings, true) && await client.Status() == settings, "An offer changes no setting");
        }
        foreach (var other in new[] { null, "", Service, Hosted + "/", Hosted + ":443", "HTTPS://SPOKE-OPEN.ALVINHUA.NG", "http://spoke-open.alvinhua.ng",
            Hosted + ".example.org" })
        {
            answer = Offering(Nothing, other);
            That(await client.Options() == (Nothing, false), "Not offered: " + other);
        }
        answer = Offering(Nothing with { Sample = true }, Hosted);
        That(await mail.Tracking(Work with { Sample = true }).Options() == (Nothing with { Sample = true }, false), "Sample mail gets no offer");
        await Fails("wrongAccount", () => client.Options());
        answer = Offering(Nothing with { AccountId = "h" }, Hosted);
        await Fails("wrongAccount", () => client.Options());
        That(asked.Distinct().SequenceEqual(["""{"op":"tracking","accountId":"w","action":"status"}"""]), "Looking for an offer only reads the settings");
    }

    private static Task SpokeChoice()
    {
        var plain = new TrackingSelection(On);
        That(plain.SwitchLabel == null && plain.Switch(Service) == Service && plain.Pixel, "Without an offer there is nothing to switch to");

        var first = new TrackingSelection(Nothing, offersSpoke: true);
        That(first.SwitchLabel == "Use Spoke’s service" && first.Settings("", false) == Nothing, "An offer alone leaves the mailbox without a service");
        var address = first.Switch("");
        var off = Nothing with { Origin = Hosted };
        That(address == Hosted && !first.Pixel && first.Settings(address, false) == off, "Choosing the service doesn't turn on images");
        first.ChooseImage(true);
        That(first.Settings(address, false) == off with { Pixel = true }, "Images need their own choice");
        That(first.SwitchLabel == "Use a custom service" && first.Switch(address) == "" && first.Settings("", true) == Nothing with { Receipt = true },
            "Going back leaves no service, and receipts need none");

        var own = new TrackingSelection(On, offersSpoke: true);
        That(own.SwitchLabel == "Use Spoke’s service" && own.Pixel && own.Settings(Service, false) == On, "An offer doesn't replace a custom service");
        address = own.Switch(Service);
        That(address == Hosted && !own.Pixel && own.Settings(address, true) == off with { Receipt = true }, "The choice for the custom service doesn't carry over");
        address = own.Switch(address);
        That(address == Service && own.Settings(address, false) == On with { Pixel = false }, "The custom address comes back, with images off");
        own.ChooseImage(true);
        That(own.Settings(address, false) == On, "Images can be chosen again for it");
        That(own.Switch("https://images") == Hosted && own.Switch(Hosted) == "https://images", "An unfinished address comes back as typed");

        var saved = new TrackingSelection(off with { Pixel = true }, offersSpoke: true);
        That(saved.SwitchLabel == "Use a custom service" && saved.Pixel && saved.Settings(Hosted, false) == off with { Pixel = true }, "A saved choice stays");
        That(saved.Switch(Hosted) == "" && saved.Switch("") == Hosted && !saved.Pixel, "Coming back to it doesn't turn images on");

        var told = off.ServiceDisclosure();
        That(told.Contains("image ID, request times and a broad client category") && told.Contains("up to 365 days") && told.Contains("up to 7 more") &&
            told.Contains("doesn’t send the service account details, email addresses, subjects"), "The confirmation says what Spoke's service gets");
        told = On.ServiceDisclosure();
        That(told.Contains("Links last up to 14 days") && told.Contains("decides how long it keeps its records") && told.Contains("broad client category") &&
            !told.Contains("365") && !told.Contains("Cloudflare"), "It promises no retention for another service");
        return Task.CompletedTask;
    }

    private static async Task SpokeRequests()
    {
        var asked = new ConcurrentQueue<string>();
        var chosen = Nothing with { Origin = Hosted, Pixel = true };
        await using var mail = new Mail(new Script().On("tracking", r => { asked.Enqueue(r.GetRawText()); return Offering(chosen, Hosted); })
            .On("recoverDraft", r =>
            {
                asked.Enqueue(r.GetRawText());
                return Field<Draft>(r, "draft") with { Id = "d2", SendAt = null, RemindAt = null, Revision = 1 };
            }));
        var client = mail.Tracking(Work);
        await Fails("denied", () => client.Configure(chosen, confirmed: false));
        That(asked.IsEmpty, "Spoke's service needs the confirmation too");
        var (settings, _) = await client.Options();
        That(await client.Configure(settings, confirmed: true) == chosen, "The answer to a change may repeat the offer");
        await mail.ChooseTracking("d1", settings);
        var undo = new DiscardUndo(mail);
        undo.Remember(Letter, Work.Email, await DraftTracking.Read(mail, Letter));
        await undo.Restore();
        That(undo.KeptTracking && asked.Any(r => r.Contains("\"restoreDelivery\":{")), "Undo restores the choices of the draft");
        That(asked.All(r => !r.Contains("hostedOrigin", StringComparison.OrdinalIgnoreCase)), "No request repeats the offer");
    }

    private static async Task Approval()
    {
        That(On.Change(" ", true, true) == Nothing with { Receipt = true }, "No address, no image, and the receipt stays as chosen");
        foreach (var typed in new[] { Service, " HTTPS://Images.Example.ORG:443/ ", "images.example.org", "https://images.example.org/" })
            That(TrackingSettings.Service(typed) == Service, typed);
        That(TrackingSettings.Service("https://images.example.org:8443/") == Service + ":8443", "Another port stays visible");
        foreach (var typed in Unusable) await Fails("trackingAddress", () => Task.FromResult(On.Change(typed, true, false)));

        int calls = 0;
        object? answer = On;
        await using var mail = new Mail(new Script().On("tracking", _ => { calls++; return answer is string code ? throw new MailException(code) : answer; }));
        var client = mail.Tracking(Work);
        await Fails("denied", () => client.Configure(On, confirmed: false));
        That(calls == 0, "Nothing is asked without a confirmation");
        That(await client.Configure(On, confirmed: true) == On, "Confirmed");
        foreach (var other in new[] { On with { Origin = Other }, On with { Receipt = true }, On with { Pixel = false }, On with { SpokeFooter = false } })
        {
            answer = other;
            await Fails("internal", () => client.Configure(On, confirmed: true));
        }
        foreach (var (engine, shown) in new[] { ("invalid", "trackingAddress"), ("conflict", "trackingBusy"), ("storage", "storage") })
        {
            answer = engine;
            await Fails(shown, () => client.Configure(On, confirmed: true));
        }
    }

    private static readonly string[] Unusable =
    [
        "http://images.example.org", "https://images.example.org/v1", "https://images.example.org//", "https://images.example.org?a=b", "https://images.example.org#a",
        "https://sam@images.example.org", "https://sam:pw@images.example.org", "https://@images.example.org", "https://images", "https://127.0.0.1", "https://[::1]",
        "https:\\\\images.example.org", "https://images.example.org:99999", "https://bücher.example.org", "https://images.example.org, https://other.example.org", "ftp://images.example.org"
    ];

    private static async Task SampleOpens()
    {
        var asked = new ConcurrentQueue<string>();
        var sample = Work with { Sample = true };
        var saved = Nothing with { Sample = true, Receipt = true };
        await using var mail = new Mail(new Script().On("tracking", request =>
        {
            asked.Enqueue(request.GetRawText());
            That(Text(request, "action") == "configure" && Text(request, "origin") == Service && Field<bool>(request, "confirmed"),
                "Sample opens use the existing confirmed configuration with its example origin");
            return saved = saved with { Origin = Service, Pixel = Field<bool>(request, "pixel"), Receipt = Field<bool>(request, "receipt") };
        }));
        var client = mail.Tracking(sample);
        saved = await client.Configure(saved.SampleOpens(true), confirmed: true);
        That(saved is { Sample: true, Pixel: true, Receipt: true } && saved.Origin == Service,
            "Enabling sample opens preserves receipt requests");
        saved = await client.Configure(saved.SampleOpens(false), confirmed: true);
        That(saved is { Pixel: false, Receipt: true } && saved.Origin == Service, "Disabling clears only the pixel choice");
        saved = await client.Configure((saved with { Receipt = false }).SampleOpens(true), confirmed: true);
        That(saved is { Pixel: true, Receipt: false }, "Enabling does not turn on receipt requests");
        That(asked.Count == 3 && asked.All(request => !request.Contains("refresh") && !request.Contains("revoke")),
            "The toggle only configures local sample settings");
        await Fails("denied", () => Task.FromResult(On.SampleOpens(true)));
        That(asked.Count == 3 && On.Origin == Service && !On.Receipt, "Connected accounts cannot use the sample choice");
    }

    private static async Task FooterDefault()
    {
        var asked = new ConcurrentQueue<string>();
        object answer = new { accountId = "w", sample = false, origin = Service, pixel = false, receipt = true };
        await using var mail = new Mail(new Script().On("tracking", r => { asked.Enqueue(r.GetRawText()); return answer; }));
        var client = mail.Tracking(Work);
        var saved = On with { Pixel = false, Receipt = true };
        var off = saved with { SpokeFooter = false };
        That(saved.SpokeFooter && await client.Status() == saved && (await client.Options()).Settings == saved &&
            await mail.TrackingStatus("w", "d1") == saved, "An answer without the field means on and changes no other choice");
        await Fails("internal", () => client.Configure(off, confirmed: true));
        await Fails("internal", () => mail.ChooseTracking("d1", off));

        asked.Clear();
        foreach (var next in new[] { off, saved })
        {
            answer = next;
            That(new TrackingSelection(next).Settings(Service, next.Receipt) == next, "Other edits in Settings keep the choice");
            That(await client.Configure(next, confirmed: true) == next && await client.Status() == next &&
                (await client.Options()).Settings == next && await mail.ChooseTracking("d1", next) == next, "Stored and read as chosen");
        }
        string Change(string action, string draft, string footer, string confirmed) => $$"""
            {"op":"tracking","accountId":"w","action":"{{action}}"{{draft}},"origin":"https://images.example.org","pixel":false,"receipt":true,"spokeFooter":{{footer}}{{confirmed}}}
            """;
        That(asked.Where(r => !r.Contains("\"status\"")).SequenceEqual(new[] { "false", "true" }.SelectMany(footer => new[]
        {
            Change("configure", "", footer, ",\"confirmed\":true"), Change("choose", ",\"draftId\":\"d1\"", footer, "")
        })), "Both values are sent, and nothing else changes with them");

        That(Nothing.Change("", true, false) == Nothing && (Nothing with { SpokeFooter = false }).Change(Service, false, false) ==
            Nothing with { Origin = Service, SpokeFooter = false }, "Neither value adds an image or a receipt");
        That((off with { Sample = true }).SampleOpens(true) is { SpokeFooter: false, Receipt: true }, "Sample opens keep it too");
        That(saved.FooterSummary().Contains("is on") && off.FooterSummary().Contains("is off") && saved.DefaultSummary() == off.DefaultSummary(),
            "It has its own summary");
    }

    private static async Task FooterChoice()
    {
        // Turning it off or on changes nothing else, whatever the draft asked for.
        foreach (var defaults in new[] { Nothing, On, On with { Pixel = false, Receipt = true }, Nothing with { SpokeFooter = false } })
        {
            var box = new Mailbox { Defaults = defaults };
            await using var mail = box.Mail;
            var form = await Form.Open(mail, Letter);
            var tracking = form.Session.Tracking;
            await tracking.Load();
            That(tracking.Current == defaults, "A draft follows its mailbox");
            var other = defaults with { SpokeFooter = !defaults.SpokeFooter };
            await tracking.Choose(footer: other.SpokeFooter);
            That(tracking.Current == other && box.Asks("d1") == other && box.Defaults == defaults, "Only the footer of this draft changes");
            await tracking.Choose(receipt: !defaults.Receipt);
            That(box.Asks("d1") == other with { Receipt = !defaults.Receipt }, "Another choice keeps it");
            await tracking.Choose(receipt: defaults.Receipt);
            await form.Session.Queue(form.Session.Current, await tracking.Settle());
            That(box.Queued.Single() == other, "Sent as chosen");

            var undo = new DiscardUndo(mail);
            undo.Remember(Letter, Work.Email, other);
            var back = await undo.Restore() ?? throw new InvalidOperationException("Missing draft");
            That(undo.KeptTracking && box.Asks(back.Id) == other, "Undo restores it");
            box.Before = action => { if (action == "status") foreach (var id in box.Choices.Keys) box.Choices[id] = defaults; };
            undo = new DiscardUndo(mail);
            undo.Remember(Letter, Work.Email, other);
            await undo.Restore();
            That(!undo.KeptTracking, "A lost choice is reported");
        }

        // The mailbox moved to another service while the draft was open.
        var moved = new Mailbox();
        await using var store = moved.Mail;
        var draft = new DraftTracking(store, "w", "d1");
        await draft.Load();
        moved.Defaults = On with { Origin = Other };
        await Fails("trackingChanged", () => draft.Choose(footer: false));
        That(draft.Current == moved.Defaults with { Pixel = false, SpokeFooter = false } && moved.Asks("d1") == draft.Current,
            "The footer choice survives and adds no image from the other service");
    }

    private static async Task LeaveDuringChoice()
    {
        foreach (bool takenOver in new[] { false, true })
        {
            var box = new Mailbox();
            await using var mail = box.Mail;
            var session = new DraftSession(mail, Letter, Work.Email);
            string body = "";
            session.Bind(() => body, text => body = text, d => d.Body, (d, text) => d with { Body = text }, lines: true);
            await session.Tracking.Load();
            using var entered = new ManualResetEventSlim();
            using var release = new ManualResetEventSlim();
            box.Before = action =>
            {
                if (action != "choose") return;
                entered.Set();
                That(release.Wait(TimeSpan.FromSeconds(20)), "Tracking save released");
            };
            var choice = session.Tracking.Choose(receipt: true);
            That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Tracking save reached the store");
            bool here = true;
            var leave = session.FlushForClose(() => here);
            That(!leave.IsCompleted, "The editor waits for tracking");
            // TextChanged has not run. Send or Discard may have taken ownership meanwhile.
            body = "Last edit";
            here = !takenOver;
            release.Set();
            await choice;
            That(await leave == here, "Only the same editor can close");
            That(box.Drafts["d1"].Body == (here ? body : Letter.Body), "Save only while still responsible for this draft");
            That(!session.Dirty && !session.Tracking.Unsaved, "No acknowledged work remains");
        }
    }

    private static async Task Slow()
    {
        var box = new Mailbox();
        await using var mail = box.Mail;
        var form = await Form.Open(mail, Letter);
        var tracking = form.Session.Tracking;
        await tracking.Load();
        That(tracking.Current == On, "A draft follows its mailbox");
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        box.Before = action =>
        {
            if (action != "choose") return;
            entered.Set();
            That(release.Wait(TimeSpan.FromSeconds(20)), "Released");
        };
        var first = tracking.Choose(pixel: false);
        That(tracking is { Unsaved: true, Current.Pixel: false }, "A choice shows at once");
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(10))), "Choice on its way");
        await form.Type(form.Body, "Typed meanwhile");
        That(!form.Session.Dirty && box.Drafts["d1"].Body == "Typed meanwhile", "The text is saved without waiting");
        var second = tracking.Choose(receipt: true);
        var asks = tracking.Settle();
        var sending = form.Session.Queue(form.Session.Current);
        var late = tracking.Choose(pixel: true);
        await Task.Delay(100);
        await Dispatcher.Settle();
        That(late.IsCompletedSuccessfully && !asks.IsCompleted && !sending.IsCompleted && box.Queued.IsEmpty, "Sending waits for the choice");
        release.Set();
        await Task.WhenAll(first, second, sending);
        var wanted = On with { Pixel = false, Receipt = true };
        That(await asks == wanted && tracking.Current == wanted && !tracking.Unsaved, "The last choice counts");
        That(box.Queued.Single() == wanted && box.Log.SequenceEqual(["status", "choose", "choose", "queue"]), "Queued with it, and only after it was stored");
    }

    private static async Task Refused()
    {
        var box = new Mailbox();
        await using var mail = box.Mail;
        var form = await Form.Open(mail, Letter);
        var tracking = form.Session.Tracking;
        int shown = 0;
        tracking.Changed += () => shown++;
        await tracking.Load();
        // The engine fails, or answers with something that was not chosen.
        foreach (var (code, told) in new[] { ("internal", "trackingUnsaved"), ("unavailable", "trackingUnsaved"), ("conflict", "trackingUnsaved"), ("storage", "storage") })
        {
            box.Refusal = action => action == "choose" ? code : null;
            shown = 0;
            await Fails(told, () => tracking.Choose(pixel: false));
            That(tracking is { Unsaved: true, Current.Pixel: false } && tracking.Problem?.Code == told && shown >= 2, code + " leaves the choice open and shows it");
            await Fails(told, () => tracking.Settle());
            await Fails(told, () => form.Session.Queue(form.Session.Current));
        }
        box.Refusal = _ => null;
        box.Before = action => { if (action == "choose") box.Defaults = On with { Receipt = !box.Defaults.Receipt, AccountId = "h" }; };
        await Fails("trackingUnsaved", () => tracking.Choose(pixel: false));
        (box.Before, box.Defaults) = (null, On);
        That(box.Queued.IsEmpty, "Nothing is sent");
        await form.Type(form.Body, "Still editable");
        That(!form.Session.Dirty && box.Drafts["d1"].Body == "Still editable", "Writing goes on");

        var asks = await tracking.Settle();
        That(asks == On with { Pixel = false } && tracking is { Unsaved: false, Problem: null }, "The next attempt stores it");
        await tracking.Choose(receipt: true);
        await Fails("changed", () => form.Session.Queue(form.Session.Current, asks));
        That(box.Queued.IsEmpty, "Only what the confirmation named is sent");
        await form.Session.Queue(form.Session.Current, await tracking.Settle());
        That(box.Queued.Single() == On with { Pixel = false, Receipt = true }, "Sent as chosen");
    }

    private static async Task Unreadable()
    {
        var box = new Mailbox { Refusal = action => action == "status" ? "invalid" : null };
        await using var mail = box.Mail;
        var form = await Form.Open(mail, Letter);
        var tracking = form.Session.Tracking;
        await Fails("trackingUnknown", tracking.Load);
        That(tracking is { Current: null, Unsaved: false, Problem.Code: "trackingUnknown" }, "Unknown is not the same as off");
        await Fails("trackingUnknown", () => tracking.Choose(pixel: false));
        That(await tracking.Settle() == null, "The confirmation can say so");
        await form.Type(form.Body, "Saved all the same");
        await form.Session.Queue(form.Session.Current, null);
        That(box.Queued.Count == 1 && box.Drafts["d1"].Body == "Saved all the same" && !box.Log.Contains("choose"), "A message without a choice still goes out");

        box = new Mailbox { Refusal = action => action == "status" ? "invalid" : null };
        await using var second = box.Mail;
        form = await Form.Open(second, Letter);
        await Fails("trackingUnknown", form.Session.Tracking.Load);
        box.Refusal = _ => null;
        That(await form.Session.Tracking.Settle() == On && form.Session.Tracking.Problem == null, "Sending asks once more");
    }

    private static async Task Moved()
    {
        // The stored draft changed somewhere else, so the text goes on in a new draft. A choice of the old one must not be lost there.
        foreach (bool early in new[] { false, true })
        {
            var box = new Mailbox { Choices = { ["d1"] = On with { Pixel = false, Receipt = true } } };
            await using var mail = box.Mail;
            var form = await Form.Open(mail, Letter);
            var tracking = form.Session.Tracking;
            using var release = new ManualResetEventSlim(!early);
            box.Before = action => { if (action == "status") That(release.Wait(TimeSpan.FromSeconds(20)), "Released"); };
            var loading = tracking.Load();
            if (!early) await loading;
            box.Refusal = action => action == "choose" ? "internal" : null;
            box.Drafts["d1"] = Letter with { Revision = 2, Body = "Theirs" };
            await form.Type(form.Body, "Mine");
            var copy = form.Session.Current.Id;
            That(form.Copies == 1 && copy != "d1" && box.Drafts[copy].Body == "Mine" && !form.Session.Dirty, "The text is safe first");
            release.Set();
            if (early) await Fails("trackingUnsaved", () => loading);
            await Dispatcher.Settle();
            await Fails("trackingUnsaved", () => form.Session.Queue(form.Session.Current));
            That(box.Queued.IsEmpty && box.Asks(copy) == On, "The copy is not sent with the mailbox's settings instead");
            box.Refusal = _ => null;
            That(await tracking.Settle() == On with { Pixel = false, Receipt = true } && box.Asks(copy) == tracking.Current, "It keeps the choice");
            await form.Session.Queue(form.Session.Current, tracking.Current);
            That(box.Queued.Single() == tracking.Current, "And is sent with it");
        }
    }

    private static async Task UndoChoices()
    {
        var again = new Mailbox { Choices = { ["d1"] = On with { Pixel = false } } };
        await using var store = again.Mail;
        async Task<(Draft Draft, bool Kept)> Undo(TrackingSettings? settings)
        {
            var lost = new DiscardUndo(store);
            lost.Remember(Letter, Work.Email, settings);
            var copy = await lost.Restore() ?? throw new InvalidOperationException("Missing draft");
            That(lost.Restored == 1 && !lost.CanRetry && copy.Id != Letter.Id, "Keep the recovered text even when settings are unknown");
            return (copy, lost.KeptTracking);
        }
        var before = await DraftTracking.Read(store, Letter);
        var (back, kept) = await Undo(before);
        That(kept && again.Asks(back.Id) == before, "Undoing a discard restores the choice");
        again.Before = action =>
        {
            if (action == "status")
                foreach (var (id, choice) in again.Choices)
                    if (choice.Receipt) again.Choices[id] = choice with { Receipt = false };
        };
        (back, kept) = await Undo(On with { Receipt = true });
        That(!kept && again.Asks(back.Id) == On, "A lost receipt alone warrants a warning, even when the image stayed on");
        again.Before = null;
        again.Defaults = On with { Origin = Other };
        (back, kept) = await Undo(On with { Receipt = true });
        That(!kept && again.Asks(back.Id) is { Origin: Other, Pixel: false, Receipt: true },
            "Report the lost image and never move it to another service");
        again.Defaults = On;
        again.Refusal = _ => "internal";
        That(!(await Undo(before)).Kept && !(await Undo(null)).Kept, "Missing or unreadable settings are reported");
        That(await DraftTracking.Read(store, Letter) == null, "An unreadable choice doesn't stop a discard");
        That(again.Log.All(action => action == "status"), "Undo only reads delivery settings");
    }

    private static async Task ReplayUndo()
    {
        foreach (var edit in new[] { false, true })
        {
            var before = Nothing with { Receipt = true };
            var current = Nothing;
            var file = new Attachment("quote.txt", "text/plain", "QQ==");
            var source = Letter with { Attachments = [file] };
            Draft? recovered = null;
            var engine = new Recorder(new Script().On("recoverDraft", r =>
            {
                if (recovered != null) return recovered;
                recovered = Field<Draft>(r, "draft") with { Id = "back" };
                current = Field<TrackingSettings>(r, "restoreDelivery");
                throw new MailException("storage");
            }).On("tracking", r => current));
            await using var mail = new Mail(engine);
            var lost = new DiscardUndo(mail);
            lost.Remember(source, Work.Email, before);
            await Fails("storage", () => lost.Restore());
            That(lost.CanRetry && lost.Restored == 0 && current == before, "The receipt was stored before the response was lost");
            source.Attachments[0] = file with { Name = "edited.txt" };
            if (edit) current = current with { Receipt = false };
            var copy = await lost.Restore();
            var calls = engine.Calls;
            That(calls.Select(c => c.Op).SequenceEqual(["recoverDraft", "recoverDraft", "tracking"]) &&
                Guid.TryParseExact(Text(calls[0].Request, "recoveryId"), "N", out _) &&
                calls[0].Request.GetRawText() == calls[1].Request.GetRawText() &&
                calls[0].Request.GetProperty("restoreDelivery").GetRawText() ==
                    """{"accountId":"w","sample":false,"origin":null,"pixel":false,"receipt":true,"spokeFooter":true}""" &&
                Text(calls[2].Request, "action") == "status" && Text(calls[2].Request, "draftId") == "back",
                "Retry the exact request and only read the recovered choice");
            That(copy is { Id: "back", Attachments: [{ Name: "quote.txt" }] } && !lost.CanRetry && lost.Restored == 1 &&
                lost.KeptTracking == !edit && current.Receipt == !edit, "Report a changed receipt without enabling it again");
        }
    }

    private static async Task OptOutWhileReplacing()
    {
        var box = new Mailbox { Defaults = On with { Pixel = false } };
        await using var mail = box.Mail;
        var draft = new DraftTracking(mail, "w", Letter.Id);
        await draft.Load();
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        box.Before = action =>
        {
            if (action != "choose") return;
            entered.Set();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Choice released");
        };
        var first = draft.Choose(pixel: true, receipt: true);
        That(await Task.Run(() => entered.Wait(TimeSpan.FromSeconds(5))), "Choice entered");
        box.Defaults = On with { Origin = Other };
        var last = draft.Choose(pixel: false, receipt: false, footer: false);
        release.Set();
        await Fails("trackingChanged", () => first);
        await Fails("trackingChanged", () => last);
        var off = box.Defaults with { Pixel = false, Receipt = false, SpokeFooter = false };
        That(draft.Current == off && box.Asks(Letter.Id) == off && !draft.Unsaved,
            "The replacement service must not restore a receipt or a footer turned off during the save");
    }

    private static async Task Replaced()
    {
        foreach (var origin in new[] { Other, null })
        {
            var box = new Mailbox();
            await using var mail = box.Mail;
            var form = await Form.Open(mail, Letter);
            var tracking = form.Session.Tracking;
            await tracking.Load();
            box.Defaults = Nothing with { Origin = origin, Pixel = origin != null };
            await Fails("trackingChanged", () => tracking.Choose(receipt: true));
            var kept = box.Defaults with { Pixel = false, Receipt = true };
            That(tracking.Current == kept && !tracking.Unsaved && box.Asks("d1") == kept, "The receipt is stored and the other service is not used");
            That(await tracking.Settle() == kept && tracking.Problem?.Code == "trackingChanged", "The next confirmation shows that, and the draft still says why");
            await tracking.Choose(receipt: false);
            That(tracking is { Problem: null, Unsaved: false } && box.Asks("d1") == kept with { Receipt = false }, "Until somebody chooses again");
        }
        var follow = new Mailbox();
        await using var store = follow.Mail;
        var draft = new DraftTracking(store, "w", "d1");
        await draft.Load();
        follow.Defaults = Nothing with { Receipt = true };
        await draft.Reload();
        That(draft.Current == follow.Defaults, "A draft without its own choice follows new settings");
        try { await draft.Choose(pixel: true); throw new InvalidOperationException("Image without a service"); }
        catch (MailException e) when (e.Code == "invalid") { }
        That(!draft.Unsaved, "No image without a service");
    }

    private static async Task Copies()
    {
        const string May = "may@client.example", Lee = "lee@client.example";
        static string At(long at) => "at " + at;
        var may = Sent with { EventId = "may", Recipient = May };
        var lee = Sent with { EventId = "lee", Recipient = Lee };
        That(may.ActionName("Check now") == "Check now for the copy to " + May && lee.ActionName(lee.StopAction + "…") == "Stop tracking for the copy to " + Lee,
            "Each action names its copy");
        var group = lee with { RecipientCount = 3 };
        That(group.CopyAddress == null && group.Label("Plans", At) == "Plans · Shared by 3 recipients · Added at 1000" &&
            group.ActionName(group.StopAction) == "Stop tracking for all 3 recipients",
            "A shared image never names one person, even with an unexpected address in the result");
        var retry = lee with { State = "removing" };
        That(retry.ActionName(retry.StopAction) == "Retry deletion for the copy to " + Lee,
            "A retry names the copy whose deletion was not confirmed");
        That(may.Label("Aubergine", At) == $"Aubergine · To: {May} · Added at 1000" && lee.Label("Aubergine", At, "\n") == $"Aubergine\nTo: {Lee}\nAdded at 1000",
            "Messages and the confirmation tell the copies apart");
        That(may.Label("Aubergine", At) != (may with { CreatedAt = 1_001 }).Label("Aubergine", At), "The date separates two copies to one person");

        foreach (var raw in new[]
        {
            null, "", " ", May + ", " + Lee, May + "; " + Lee, May + " " + Lee, $"May <{May}>", $"<{May}>", $"\"May\" {May}", "Team:" + May, May + " (May)",
            " " + May, May + "\n", May + "\0", "may\u0007@client.example", "may\u202e@client.example", "may\u200b@client.example", "may", "@client.example", "may@",
            "may@client@example", "may@client..example", ".may@client.example", "may@client.example.", "\"may\"@client.example", "may\\@client.example",
            new string('m', 65) + "@client.example"
        })
        {
            var unnamed = Sent with { Recipient = raw };
            That(unnamed.CopyAddress == null && unnamed.ActionName("Stop tracking…") == "Stop tracking…" && unnamed.ActionName("Check now") == "Check now" &&
                unnamed.Label("Aubergine", At) == "Aubergine · Added at 1000", "No identity is guessed from: " + raw);
        }
        That((Sent with { Recipient = "may.o'neil+mail@mail-1.client.example" }).CopyAddress == "may.o'neil+mail@mail-1.client.example", "Ordinary punctuation is fine");

        ImageEvent[] stored = [may, lee];
        object? answer = null;
        var asked = new ConcurrentQueue<string>();
        await using var mail = new Mail(new Script().On("tracking", r =>
        {
            if (Text(r, "action") == "events") return stored;
            asked.Enqueue(r.GetRawText());
            return answer is string code ? throw new MailException(code) : answer;
        }));
        var history = new ImageHistory(mail.Tracking(Work));
        That(history.Position(null) == -1, "Nothing to select in an empty list");
        await history.Load();
        That(history.Items.SequenceEqual(stored) && history.Position(null) == 0 && history.Position(lee) == 1, "The list opens at the first image and returns to a chosen one");

        stored = [Sent with { EventId = "newer", Recipient = May }, may, lee];
        await history.Load();
        That(history.Position(lee) == 2, "The choice follows its copy when the list moves");
        That(history.Position(group) == -1 && history.Position(lee with { Recipient = May }) == -1 &&
            history.Position(lee with { Origin = Other }) == -1, "A changed destination never inherits the selection");
        await Fails("imageChanged", () => history.Revoke(group));
        That(asked.IsEmpty && history.Current(lee) == lee && history.Current(group) == null && !history.Old(lee),
            "A changed recipient count stops an old confirmation before any service request");
        answer = lee with { FirstLoadAt = 2_000 };
        var latest = await history.Check(lee);
        That(latest.CopyAddress == Lee && history.Items[history.Position(lee)] == latest, "A check keeps the identity");
        answer = latest with { FirstLoadAt = null, State = "revoked" };
        await history.Revoke(latest);
        That(history.Items[history.Position(lee)] is { State: "revoked", CopyAddress: Lee } && history.Items[history.Position(may)] == may,
            "Only the chosen copy is deleted, and its row still says whose it was");
        await Fails("imageChanged", () => history.Revoke(latest));
        That(asked.Count == 2, "A stale button cannot try to stop an already deleted link");
        // A separate visit can find an active copy which has since expired at the service.
        await history.Load();
        (answer, stored) = ("unavailable", [may]);
        await Fails("imageGone", () => history.Check(latest));
        That(history.Items.SequenceEqual([may]) && history.Position(lee) == -1, "A copy that is gone never passes the selection to another one");
        string Request(string action) => $$"""{"op":"tracking","accountId":"w","action":"{{action}}","eventId":"lee","origin":"{{Service}}"}""";
        That(asked.SequenceEqual([Request("refresh"), Request("revoke"), Request("refresh")]), "Requests carry the image ID and service, never an address");
    }

    private static async Task LateCheck()
    {
        var may = Sent with { EventId = "may", Recipient = "may@paper.example", RecipientCount = 1 };
        var lee = Sent with { EventId = "lee", Recipient = "lee@paper.example", RecipientCount = 1 };
        var newer = Sent with { EventId = "newer" };
        ImageEvent[] stored = [may, lee];
        var revoked = new ConcurrentQueue<string>();
        await using var mail = new Mail(new Script().On("tracking", r =>
        {
            if (Text(r, "action") == "events") return stored;
            if (Text(r, "action") == "refresh")
            {
                stored = [newer, may, lee];
                throw new MailException("unavailable");
            }
            revoked.Enqueue(Text(r, "eventId")!);
            return lee with { State = "revoked" };
        }));
        var history = new ImageHistory(mail.Tracking(Work));
        await history.Load();
        var displayed = history.Items;
        var selected = displayed[1];
        int redraws = 0;
        void Refill() { displayed = history.Items; redraws++; }
        history.Changed += Refill;
        await Fails("imageGone", () => history.Check(may));
        That(redraws == 1 && displayed[1] == may && history.Position(selected) == 2,
            "A failed check refreshes the open list and follows the selected address past a new arrival");
        await history.Revoke(selected);
        That(redraws == 2 && displayed[2].State == "revoked" && displayed[1] == may &&
            revoked.SequenceEqual(["lee"]), "Only the displayed copy gets stopped, even after it moves");
        history.Changed -= Refill;
        await history.Load();
        That(redraws == 2, "The closed dialog no longer redraws");
    }

    private static async Task Results()
    {
        string[] states = ["active", "reserved", "unavailable", "missing", "removing", "revoked", "new"];
        string Of(string state, long? load = null) => (Sent with { State = state, FirstLoadAt = load }).Result(at => "at " + at);
        That(Of("active") == "No image load recorded" && Of("active", 2_000) == "First image load at 2000" && Of("new") == "No result", "What was recorded");
        That(states.Select(s => Of(s)).Distinct().Count() == states.Length, "One text for each state");
        That(states.All(s => Of(s, 2_000).StartsWith("First image load at 2000")), "An earlier load stays in view");
        That(states.SelectMany(s => new[] { Of(s), Of(s, 2_000) }).All(t => !Regex.IsMatch(t, @"\b(read|seen|opened|delivered|received)\b", RegexOptions.IgnoreCase)),
            "None claims more than a load");
        string When(Func<ImageEvent, bool> rule) => string.Join(' ', states.Where(s => rule(Sent with { State = s })));
        That(When(e => e.Checkable(8_999_999_999)) == "active missing" && When(e => e.Checkable(9_000_000_000)) == "", "Can be checked until it expires");
        That(When(e => e.Live(8_999_999_999)) == "active reserved removing" && When(e => e.Live(9_000_000_000)) == "", "May record a load until then");
        That(When(e => e.Revocable) == "active reserved unavailable missing removing new", "Can be deleted until the service has confirmed that");
        That(!Sent.ToString().Contains("Aubergine"), "A subject doesn't get into logs");

        ImageEvent[] stored = [Sent with { EventId = "e2" }, Sent];
        object? answer = null;
        bool noted = false, unreadable = false;
        var asked = new ConcurrentQueue<string>();
        await using var mail = new Mail(new Script().On("tracking", r =>
        {
            var action = Text(r, "action")!;
            asked.Enqueue(action);
            // The engine notes a deletion before it asks the service.
            if (action == "revoke" && noted) stored = [stored[0], stored[1] with { State = "removing" }];
            if (action == "events") return unreadable ? throw new MailException("storage") : stored;
            return answer is string code ? throw new MailException(code) : answer;
        }));
        var history = new ImageHistory(mail.Tracking(Work));
        await history.Load();
        That(asked.SequenceEqual(["events"]) && history.Items.SequenceEqual(stored), "Opening the list asks no service");
        foreach (var (engine, shown) in new[] { ("offline", "imageService"), ("invalid", "imageService"), ("conflict", "trackingBusy"), ("storage", "storage") })
        {
            answer = engine;
            await Fails(shown, () => history.Check(Sent));
            That(history.Items.SequenceEqual(stored) && history.Old(Sent) && !history.Old(stored[0]), "A failed check keeps the earlier result and marks it");
        }
        answer = Sent with { EventId = "e2" };
        await Fails("internal", () => history.Check(Sent));
        That(history.Items.SequenceEqual(stored), "An answer about another image changes nothing");
        answer = Sent with { RecipientCount = 3 };
        await Fails("internal", () => history.Check(Sent));
        That(history.Items.SequenceEqual(stored), "A response for a different audience cannot replace the chosen row");
        var loaded = Sent with { FirstLoadAt = 2_000 };
        answer = loaded;
        That(await history.Check(Sent) == loaded && history.Items.SequenceEqual([stored[0], loaded]) && !history.Old(loaded), "Another attempt updates that image");
        answer = loaded with { State = "missing" };
        That(await history.Check(loaded) is { FirstLoadAt: 2_000 } gone && history.Items[1] == gone && !history.Old(gone), "Not found is an answer and keeps the earlier load");

        stored = [stored[0], loaded];
        answer = "offline";
        unreadable = true;
        await Fails("imageKept", () => history.Revoke(loaded));
        That(history.Items[1].State == "missing" && history.Old(history.Items[1]), "Without the list the earlier result stays and counts as old");
        (unreadable, noted) = (false, true);
        await Fails("imageKept", () => history.Revoke(loaded));
        var pending = history.Items[1];
        That(pending is { State: "removing", FirstLoadAt: 2_000, Revocable: true } && !pending.Checkable(1_000) && !history.Old(pending), "An unconfirmed deletion is listed as that");
        answer = "conflict";
        await Fails("trackingBusy", () => history.Revoke(pending));
        That(history.Items[1] == pending, "And stays until another attempt succeeds");
        answer = loaded with { FirstLoadAt = null, State = "revoked" };
        await history.Revoke(pending);
        That(history.Items[1] is { State: "revoked", FirstLoadAt: null } && !history.Old(loaded), "A confirmed one also deletes the earlier result");
        (answer, stored) = ("unavailable", [Sent]);
        await Fails("imageGone", () => history.Check(history.Items[0]));
        That(history.Items.SequenceEqual([Sent]), "An expired image leaves the list");

        asked.Clear();
        var sample = mail.Tracking(Work with { Sample = true });
        await Fails("imageSample", () => sample.Check(Sent));
        await Fails("imageSample", () => sample.Revoke(Sent));
        That(asked.IsEmpty, "Sample mail doesn't even ask the engine");
    }

    private static async Task Pages()
    {
        List<ImageEvent> Images(int count) => [.. Enumerable.Range(0, count).Select(i => Sent with { EventId = "e" + i })];
        var stored = Images(250);
        var asked = new ConcurrentQueue<string>();
        bool paged = true;
        string? refusal = null;
        Action? read = null;
        await using var mail = new Mail(new Script().On("tracking", r =>
        {
            if (Text(r, "eventId") is string id)
            {
                int at = stored.FindIndex(e => e.EventId == id);
                stored[at] = Text(r, "action") == "revoke" ? stored[at] with { State = "removing" } : stored[at] with { FirstLoadAt = 2_000 };
                return stored[at].State == "removing" ? throw new MailException("offline") : stored[at];
            }
            asked.Enqueue(r.GetRawText());
            int offset = paged && r.TryGetProperty("offset", out var start) ? start.GetInt32() : 0;
            if (offset > 0 && refusal != null) throw new MailException(refusal);
            var page = stored.Skip(offset).Take(100).ToArray();
            read?.Invoke();
            return page;
        }));
        var client = mail.Tracking(Work);
        var history = new ImageHistory(client);
        await history.Load();
        That(history.Items.SequenceEqual(stored.Take(100)) && history.More, "The newest page, and there are more");
        refusal = "storage";
        await Fails("storage", () => history.LoadMore());
        That(history.Items.SequenceEqual(stored.Take(100)) && history.More, "A page that fails changes nothing");
        refusal = null;
        asked.Clear();

        // A message sent after the first page was read moves the others down by one.
        read = () => { read = null; stored.Insert(0, Sent with { EventId = "new" }); };
        await history.LoadMore();
        That(asked.SequenceEqual(["""{"op":"tracking","accountId":"w","action":"events"}""",
            """{"op":"tracking","accountId":"w","action":"events","offset":100}"""]), "Pages as documented");
        That(history.Items.SequenceEqual(stored.Skip(1).Take(199)) && history.More, "None twice and none left out");
        while (history.More) await history.LoadMore();
        That(history.Items.SequenceEqual(stored) && (await client.Events(int.MaxValue)).Items.SequenceEqual(stored), "All of them");

        // The list is read while a check answers. What was read before that is out of date.
        using var entered = new SemaphoreSlim(0);
        using var release = new ManualResetEventSlim();
        void HoldPage()
        {
            read = null;
            entered.Release();
            That(release.Wait(TimeSpan.FromSeconds(20)), "Released");
        }
        read = HoldPage;
        var loading = history.Load();
        await entered.WaitAsync();
        await history.Check(history.Items[0]);
        release.Set();
        await loading;
        That(history.Items[0].FirstLoadAt == 2_000, "The answer isn't overwritten");
        await Fails("imageKept", () => history.Revoke(history.Items[240]));
        That(history.Items.Length == 251 && history.Items[240].State == "removing", "The list keeps its length and shows the unconfirmed deletion");

        // The sender is confirming Stop on row 100 when a check reloads the list.
        stored = Images(250);
        history = new(client);
        await history.Load();
        var last = history.Items[^1];
        history.Selected = history.Items[0];
        stored.Insert(0, Sent with { EventId = "new" });
        release.Reset();
        read = HoldPage;
        asked.Clear();
        loading = history.Load();
        await entered.WaitAsync();
        history.Selected = last;
        release.Set();
        await loading;
        That(asked.Count == 3 && history.Position(last) == 100 && history.Items.Length == 200,
            "A selection made during the read follows its copy to the next page");
        var tail = history.Items[^1];
        stored.Insert(0, Sent with { EventId = "newer" });
        release.Reset();
        read = HoldPage;
        loading = history.LoadMore();
        await entered.WaitAsync();
        var picked = history.Selected = history.Items[12];
        release.Set();
        await loading;
        That(!history.ContinueAfter(last, tail) && history.Selected == picked && history.Position(picked) == 13,
            "A selection made during Load more takes priority");
        history.Selected = last;
        That(history.ContinueAfter(last, tail) && history.Selected?.EventId == "e199",
            "Load more goes to the first older image, skipping new arrivals");

        history.Selected = last;
        var previousTail = history.Items[^2];
        stored.Remove(last);
        await history.Load();
        That(!history.ContinueAfter(last, previousTail) && history.Position(history.Selected) == -1,
            "A vanished selection never transfers to another recipient");

        stored = Images(200);
        asked.Clear();
        var newer = last with { EventId = "gone", CreatedAt = last.CreatedAt + 1 };
        var past = await client.Events(selection: newer);
        That(asked.Count == 1 && past.More && past.Items.Length == 100,
            "A missing selection never fetches pages older than that copy");
        history = new(client);
        await history.Load();
        await history.LoadMore();
        That(history.Items.Length == 200 && history.More, "A full page may be the last one");
        await history.LoadMore();
        That(history.Items.Length == 200 && !history.More, "Then the next one is empty");
        paged = false;
        history = new(client);
        await history.Load();
        await history.LoadMore();
        That(history.Items.Length == 100 && !history.More, "An engine without pages ends it as well");
    }

    private static async Task Turns()
    {
        int running = 0;
        bool overlapped = false;
        var order = new ConcurrentQueue<string>();
        using var entered = new SemaphoreSlim(0);
        using var release = new SemaphoreSlim(0);
        object? Hold(string name, object? answer)
        {
            overlapped |= Interlocked.Increment(ref running) > 1;
            order.Enqueue(name);
            entered.Release();
            That(release.Wait(TimeSpan.FromSeconds(20)), "Released");
            Interlocked.Decrement(ref running);
            return answer;
        }
        await using var mail = new Mail(new Script().On("sync", _ => Hold("sync", new SyncPage(false, 0))).On("save", r => Field<Draft>(r, "draft"))
            .On("tracking", r => Text(r, "action") == "configure" ? Hold("configure", On) : Hold("check", Sent with { FirstLoadAt = 2_000 })));
        var client = mail.Tracking(Work);
        var hasty = new Mail.MailboxTracking(mail, Work) { Patience = TimeSpan.FromMilliseconds(100) };

        var sync = mail.Sync("w", "token");
        await entered.WaitAsync();
        await Fails("trackingBusy", () => hasty.Check(Sent));
        await Fails("trackingBusy", () => hasty.Configure(On, confirmed: true));
        using var closed = new CancellationTokenSource();
        var given = client.Check(Sent, closed.Token);
        closed.Cancel();
        await Canceled(given);
        That(order.SequenceEqual(["sync"]), "Giving up while mail syncs asks nobody");
        var check = client.Check(Sent);
        await mail.Save(Letter).WaitAsync(TimeSpan.FromSeconds(5));
        release.Release();
        await sync;
        await entered.WaitAsync();
        var next = mail.Sync("w", "token");
        await mail.Save(Letter).WaitAsync(TimeSpan.FromSeconds(5));
        release.Release();
        That((await check).FirstLoadAt == 2_000, "The check follows the sync");
        await entered.WaitAsync();
        release.Release();
        await next;
        That(!overlapped && order.SequenceEqual(["sync", "check", "sync"]), "One at a time, while text is saved as usual");

        // The engine has asked the service already. What it stored is reported although the dialog has closed.
        using var late = new CancellationTokenSource();
        check = client.Check(Sent, late.Token);
        await entered.WaitAsync();
        late.Cancel();
        release.Release();
        That((await check).FirstLoadAt == 2_000, "A stored result isn't lost");
    }

    private static Task<Draft> Reply(Mail mail) => mail.Compose("work", ComposeMode.Reply, "quote");

    // The real engine with sample mail.
    public static async Task Native()
    {
        await using var store = await Store.Sample();
        var client = store.Mail.Tracking(store.Work);
        var nothing = new TrackingSettings("work", true, null, false, false);
        That(await client.Status() == nothing && (await client.Events()).Items.Length == 0, "No service, no receipts and no images to begin with");
        That(Wire.Decode<ImageEvent[]>(store.Engine.Call(1UL << 40, Wire.Encode(new { op = "tracking", accountId = "work", action = "events", offset = 100 }))).Length == 0,
            "The engine takes an offset");
        await Fails("denied", () => client.Configure(nothing.Change(Service, true, false), confirmed: false));
        // The client accepts nothing that the engine would store differently.
        foreach (var typed in new[] { Service, "HTTPS://Images.Example.ORG:443/", "images.example.org", Service + ":8443/" })
        {
            var next = nothing.Change(typed, true, true);
            That(await client.Configure(next, confirmed: true) == next, typed);
        }
        TrackingSettings Raw(string origin) => Wire.Decode<TrackingSettings>(store.Engine.Call(1UL << 40,
            Wire.Encode(new { op = "tracking", accountId = "work", action = "configure", origin, pixel = true, receipt = false, spokeFooter = true, confirmed = true })));
        foreach (var typed in Unusable) await Fails("invalid", () => Task.Run(() => Raw(typed)));
        foreach (var typed in new[] { "https://images.local", "https://mail.test", "https://-a.example.org", "https://a..example.org" })
            await Fails("trackingAddress", () => client.Configure(nothing.Change(typed, true, false), confirmed: true));
        That((await client.Status()).Origin == Service + ":8443", "A refused address changes nothing");

        var selection = new TrackingSelection(await client.Status());
        selection.EditAddress(Service);
        var receipts = await client.Configure(selection.Settings(Service, true), confirmed: true);
        That(receipts == nothing with { Origin = Service, Receipt = true }, "Replacing a service keeps only the receipt request");
        selection.ChooseImage(true);
        var on = await client.Configure(selection.Settings(Service, false), confirmed: true);
        That(on == nothing with { Origin = Service, Pixel = true }, "Explicitly enabled images with receipts off");
        That(await store.Mail.Tracking(store.Accounts.Single(a => a.Id == "personal")).Status() is { Origin: null, Pixel: false }, "The other mailbox has none");

        var form = await Form.Open(store.Mail, await Reply(store.Mail));
        await form.Session.Tracking.Load();
        That(form.Session.Tracking.Current == on, "An unsaved draft follows the mailbox");
        var quiet = on with { Pixel = false, Receipt = true };
        await form.Session.Tracking.Choose(pixel: false, receipt: true);
        await form.Type(form.Body, "Hello");
        var draft = form.Session.Current;
        await store.Restart();
        (client, form) = (store.Mail.Tracking(store.Work), await Form.Open(store.Mail, await store.Mail.OpenDraft("work", draft.Id)));
        var tracking = form.Session.Tracking;
        That(await tracking.Settle() == quiet && await client.Status() == on, "The choice survives a restart and stays with its draft");
        await tracking.Choose(footer: false);
        That(await store.Mail.TrackingStatus("work", draft.Id) == quiet with { SpokeFooter = false } && await client.Status() == on,
            "A draft turns off only its own footer");
        await tracking.Choose(footer: true);
        var plain = on with { SpokeFooter = false };
        That(await client.Configure(plain, confirmed: true) == plain && await client.Status() == plain &&
            await store.Mail.TrackingStatus("work", draft.Id) == quiet, "The mailbox turns off only its footer, and the draft keeps its choices");
        await client.Configure(on, confirmed: true);

        await tracking.Choose(pixel: true);
        var both = on with { Receipt = true };
        var job = await form.Session.Queue(form.Session.Current, both);
        That(await store.Mail.TrackingStatus("work", draft.Id) == both, "The queued message captured both choices");
        var replacement = new TrackingSelection(on);
        replacement.EditAddress(Other);
        replacement.ChooseImage(true);
        await client.Configure(replacement.Settings(Other, false), confirmed: true);
        That(await store.Mail.TrackingStatus("work", draft.Id) == quiet with { Origin = Other },
            "The Outbox keeps its receipt and never switches to the replacement image service");
        await client.Configure(on, confirmed: true);
        That(await store.Mail.TrackingStatus("work", draft.Id) == quiet, "Reconnecting the original service cannot restore a queued image");
        var queued = new DraftTracking(store.Mail, "work", draft.Id);
        await queued.Load();
        await Fails("trackingUnsaved", () => queued.Choose(pixel: true));
        form = await Form.Open(store.Mail, await store.Mail.CancelSend(job));
        tracking = form.Session.Tracking;
        That(await tracking.Settle() == quiet, "A queued message can't change. Taken back, it keeps its choice");

        // Edited somewhere else at the same time.
        var concurrent = form.Session.Current;
        await store.Mail.Save(concurrent with { Revision = concurrent.Revision + 1, Body = "Theirs" }, concurrent.Revision);
        await form.Type(form.Body, "Mine");
        That(form.Copies == 1 && form.Session.Current.Id != draft.Id && await tracking.Settle() == quiet &&
            await store.Mail.TrackingStatus("work", form.Session.Current.Id) == quiet, "A copy keeps the choice");
        var (lost, asks) = (form.Session.Current, tracking.Current);
        var parent = await store.Mail.ReplySource(new("work", "quote"), lost.Id);
        await form.Session.Discard();
        var undo = new DiscardUndo(store.Mail);
        undo.Remember(lost, form.Session.Sender, asks);
        var back = await undo.Restore() ?? throw new InvalidOperationException("Missing draft");
        That(!undo.Detached && back is { ThreadId: "quote", Revision: 1, SendAt: null, RemindAt: null } &&
            (await store.Mail.ReplySource(new("work", "quote"), back.Id)).Message.Id == parent.Message.Id,
            "Undo restores an unscheduled reply to the same message");
        That(undo.KeptTracking && await DraftTracking.Read(store.Mail, back) == quiet,
            "Undo restores the original choice");
        var request = store.Engine.Calls.Last(c => c.Op == "recoverDraft").Request;
        That(request.GetProperty("undoDiscard").GetBoolean() && Field<TrackingSettings>(request, "restoreDelivery") == quiet,
            "Undo includes the original delivery choices");

        var own = new DraftTracking(store.Mail, "work", back.Id);
        await own.Load();
        await own.Choose(pixel: true, receipt: false);
        var replay = Wire.Decode<Draft>(store.Engine.Call(1UL << 40, request.GetRawText()));
        That(replay.Matches(back) && await DraftTracking.Read(store.Mail, back) == on,
            "Replaying the original Undo keeps the later choice and leaves the receipt off");

        // Another service gets no draft that had chosen the first one.
        var other = await client.Configure(on with { Origin = Other }, confirmed: true);
        await Fails("trackingChanged", () => own.Choose(receipt: true));
        That(own.Current == other with { Pixel = false, Receipt = true }, "The image stays off until somebody chooses it again");
        await own.Choose(pixel: true);
        That(await store.Mail.TrackingStatus("work", back.Id) == other with { Receipt = true }, "Chosen for the new service");
        var none = await client.Configure(other.Change("", true, true), confirmed: true);
        That(none == nothing with { Receipt = true } && await store.Mail.TrackingStatus("work", back.Id) == none, "Removing the service leaves the receipt");

        await client.Configure(on with { Receipt = true }, confirmed: true);
        await store.Mail.Discard(back.AccountId, back.Id, back.Revision);
        var detached = await DraftSession.Recreate(store.Mail, back, form.Session.Sender);
        That(await DraftTracking.Read(store.Mail, detached) == on with { Pixel = false, Receipt = false },
            "Ordinary recovery starts with both requests off even when both mailbox defaults are on");

        int calls = store.Engine.Count("tracking");
        await Fails("imageSample", () => client.Check(Sent));
        await Fails("imageSample", () => client.Revoke(Sent));
        That(store.Engine.Count("tracking") == calls, "Sample mail asks no service");
    }

    // Goes through the whole sending path of sample mail with both options on.
    public static async Task NativeSend()
    {
        await using var store = await Store.Sample();
        var client = store.Mail.Tracking(store.Work);
        await client.Configure((await client.Status()).Change(Service, true, true), confirmed: true);
        var form = await Form.Open(store.Mail, await Reply(store.Mail));
        await form.Type(form.Body, "Sent with both: tangerine");
        var asks = await form.Session.Tracking.Settle();
        That(asks is { Pixel: true, Receipt: true, Sample: true }, "Both are on");
        var sent = await form.Session.Queue(form.Session.Current, asks);
        for (int i = 0; i < 300 && (await store.Mail.Outbox()).Any(o => o.DraftId == sent.DraftId); i++)
        {
            await store.Mail.Tick();
            await Task.Delay(100);
        }
        That((await store.Mail.Outbox()).Length == 0, "It left");
        var copies = (await store.Mail.Thread(new("work", "quote"))).Where(m => m.Body.Contains("tangerine")).ToArray();
        That(copies is [var copy] && !copy.Body.Contains("images.example.org"), "Without an image address in the text");
        That((await client.Events()).Items.Length == 0, "And no image was registered");
    }
}
