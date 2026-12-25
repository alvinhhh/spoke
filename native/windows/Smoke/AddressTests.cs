using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class AddressTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("address change in the mailbox status", Status),
        ("address change belongs to one listed mailbox", Ownership),
        ("address confirmation returns the exact offer", Confirmation),
        ("address confirmation refuses stale and foreign answers", Refusals),
        ("sign-in with a new address stores nothing", SignIn)
    ];
    private const long Now = 1_800_000_000;
    private static readonly Account Work = new("work", "gmail", "old@example.invalid", "Me", [], "", false);
    private static readonly AddressChange Offer = new(Work.Id, Work.Email, "Néw+\"mail\"@example.invalid", "c/+=\\é", Now + 900);

    private static Task Status()
    {
        var status = Wire.Decode<MailStatus>("""
            {"ok":true,"data":{"failed":0,"incomplete":false,"localAI":false,"offline":false,"pending":0,"retryAfter":null,"addressChange":
            {"accountId":"work","previousAddress":"old@example.invalid","newAddress":"new@example.invalid","challenge":"c","expiresAt":1800000900}}}
            """);
        That(status.AddressChange == new AddressChange("work", "old@example.invalid", "new@example.invalid", "c", Now + 900), "Every field");
        foreach (var rest in new[] { "", ",\"addressChange\":null" })
            That(Wire.Decode<MailStatus>("{\"ok\":true,\"data\":{\"failed\":0,\"incomplete\":false,\"localAI\":false,\"offline\":false,\"pending\":0" +
                rest + "}}").AddressChange == null, "Optional");
        return Task.CompletedTask;
    }

    private static Task Ownership()
    {
        That(Offer.Fits(Work, Now) && Offer.Fits(Work with { Provider = "graph" }, Now), "Google and Microsoft");
        foreach (var provider in new[] { "imap", "pop3", "other" }) That(!Offer.Fits(Work with { Provider = provider }, Now), provider);
        That(!Offer.Fits(Work with { Sample = true }, Now), "Sample");
        That(!Offer.Fits(Work with { Id = "home" }, Now), "Another mailbox");
        That(!Offer.Fits(Work with { Email = "OLD@example.invalid" }, Now), "Exact previous address");
        That(!Offer.Fits(Work, Offer.ExpiresAt), "Expired");
        foreach (var broken in new[] { Offer with { NewAddress = Work.Email }, Offer with { NewAddress = " " }, Offer with { Challenge = "" }, Offer with { Challenge = null! } })
            That(!broken.Fits(Work, Now), "Incomplete");
        return Task.CompletedTask;
    }

    private static async Task Confirmation()
    {
        var engine = new Recorder(new Script().On("confirmAddress", _ => Work with { Email = Offer.NewAddress }));
        await using var mail = new Mail(engine);
        That((await mail.ConfirmAddress(Work, Offer, new Clock(Now))).Email == Offer.NewAddress, "Updated account");
        var request = engine.Calls.Single().Request;
        That(request.EnumerateObject().Select(p => p.Name).Order().SequenceEqual(["accountId", "challenge", "newAddress", "op", "previousAddress"]), "Fields");
        string? Sent(string name) => request.GetProperty(name).GetString();
        That((Sent("accountId"), Sent("previousAddress"), Sent("newAddress"), Sent("challenge")) ==
            (Offer.AccountId, Offer.PreviousAddress, Offer.NewAddress, Offer.Challenge), "Unchanged strings");
    }

    private static async Task Refusals()
    {
        Func<JsonElement, object?> reply = _ => Work with { Email = Offer.NewAddress };
        var engine = new Recorder(new Script().On("confirmAddress", r => reply(r)));
        await using var mail = new Mail(engine);
        await Fails("addressStale", () => mail.ConfirmAddress(Work, Offer, new Clock(Offer.ExpiresAt)));
        await Fails("addressStale", () => mail.ConfirmAddress(Work with { Email = "newer@example.invalid" }, Offer, new Clock(Now)));
        That(engine.Calls.Length == 0, "A stale offer never reaches the engine");
        foreach (var answer in new[] { Work, Work with { Id = "home", Email = Offer.NewAddress }, Work with { Provider = "graph", Email = Offer.NewAddress },
            Work with { Sample = true, Email = Offer.NewAddress } })
        {
            reply = _ => answer;
            await Fails("wrongAccount", () => mail.ConfirmAddress(Work, Offer, new Clock(Now)));
        }
        foreach (var (code, shown) in new[] { ("conflict", "addressStale"), ("changed", "addressStale"), ("storage", "storage") })
        {
            reply = _ => throw new MailException(code);
            await Fails(shown, () => mail.ConfirmAddress(Work, Offer, new Clock(Now)));
        }
        reply = _ => Work with { Email = Offer.NewAddress };
        await mail.ConfirmAddress(Work, Offer, new Clock(Now));
    }

    private static async Task SignIn()
    {
        var engine = new Recorder(new Script().On("accounts", _ => new[] { Work }).On("connect", _ => throw new MailException("addressChanged")));
        await using var mail = new Mail(engine);
        int saved = 0;
        foreach (var expected in new[] { Work.Id, null })
            await Fails("addressChanged", () => Connection.Commit(mail, Provider.Gmail, "synthetic", expected, _ => saved++, default));
        That(saved == 0 && engine.Count("remove") == 0 && engine.Count("confirmAddress") == 0, "No credential, removal or approval");
    }
}
