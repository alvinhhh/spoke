using System.Net.Mail;
using System.Text.Json.Serialization;

namespace Spoke;

// Where an IMAP or POP3 mailbox is read and where it sends. The engine encrypts both connections and accepts nothing else.
public sealed record MailServerSettings(Provider Provider, string Email, string Username, string IncomingHost, int IncomingPort,
    string SmtpUsername, string SmtpHost, int SmtpPort, bool StartTls)
{
    // For a provider that nobody knows. The names of its servers have to come from the user.
    public static MailServerSettings Blank(string email) => new(Provider.Imap, email, email, "", 993, email, "", 465, false);

    // Every choice has a port of its own. A choice that stays the same keeps the port it came with.
    public MailServerSettings Incoming(Provider provider) =>
        provider == Provider ? this : this with { Provider = provider, IncomingPort = provider == Provider.Pop3 ? 995 : 993 };
    public MailServerSettings Outgoing(bool startTls) =>
        startTls == StartTls ? this : this with { StartTls = startTls, SmtpPort = startTls ? 587 : 465 };

    // The two places that receive the app password. Both are shown before anything connects.
    [JsonIgnore] public string IncomingText => $"{IncomingHost}, port {IncomingPort}, TLS";
    [JsonIgnore] public string OutgoingText => $"{SmtpHost}, port {SmtpPort}, {(StartTls ? "STARTTLS" : "TLS")}";

    // What is missing before both servers can be shown. The engine checks everything again.
    [JsonIgnore] public string? Problem =>
        Uri.CheckHostName(IncomingHost) == UriHostNameType.Unknown || Uri.CheckHostName(SmtpHost) == UriHostNameType.Unknown ? "serverNames"
            : string.IsNullOrWhiteSpace(Username) || string.IsNullOrWhiteSpace(SmtpUsername) ? "serverUsers" : null;
}

// How an address signs in, as far as the engine knows its provider.
public sealed record MailSettings(Provider? Provider, MailServerSettings? Settings, string? Restriction)
{
    // Google and Microsoft sign in through the browser, never with a password.
    [JsonIgnore] public bool Browser => Provider is Spoke.Provider.Gmail or Spoke.Provider.Graph;
    [JsonIgnore] public string? Refusal => Browser ? null : Restriction switch
    {
        null => null, "bridge" => "providerBridge", "closed" => "providerClosed", _ => "providerSignIn"
    };

    // Asks nobody but the engine. Fails with the reason if Spoke cannot connect to this provider.
    public static async Task<MailSettings> Find(Mail mail, string email)
    {
        if (!MailAddress.TryCreate(email, out var address) || address.Address != email) throw new MailException("address");
        MailSettings found;
        try { found = await mail.MailSettings(email); }
        catch (MailException e) when (e.Code == "invalid") { throw new MailException("address"); }
        return found.Refusal is string reason ? throw new MailException(reason) : found;
    }
}
