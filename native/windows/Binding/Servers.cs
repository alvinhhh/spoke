using System.Globalization;
using System.Net.Mail;
using System.Text.Json.Serialization;

namespace Spoke;

// Where an IMAP or POP3 mailbox is read and where it sends. The engine encrypts both connections and accepts nothing else.
public sealed record MailServerSettings(Provider Provider, string Email, string Username, string IncomingHost, int IncomingPort,
    string SmtpUsername, string SmtpHost, int SmtpPort, bool StartTls, bool IncomingStartTls = false)
{
    // For a provider that nobody knows. The names of its servers have to come from the user.
    public static MailServerSettings Blank(string email) => new(Provider.Imap, email, email, "", 993, email, "", 465, false);

    // The two places that receive the app password. Both are shown before anything connects.
    [JsonIgnore] public string IncomingText => $"{IncomingHost}, port {IncomingPort}, {(Provider == Provider.Pop3 ? "POP3" : "IMAP")}, {Mode(IncomingStartTls)}";
    [JsonIgnore] public string OutgoingText => $"{SmtpHost}, port {SmtpPort}, SMTP, {Mode(StartTls)}";
    [JsonIgnore] public (string Server, string User)[] Destinations =>
        [("Incoming mail: " + IncomingText, "User name: " + Username), ("Outgoing mail: " + OutgoingText, "User name: " + SmtpUsername)];
    private static string Mode(bool startTls) => startTls ? "STARTTLS" : "TLS";

    // The ports that stand for one kind of encryption do not allow the other. Every other port allows both.
    [JsonIgnore] public string? PortProblem =>
        IncomingPort is < 1 or > 65535 ? "Enter an incoming port from 1 to 65535."
            : SmtpPort is < 1 or > 65535 ? "Enter an outgoing port from 1 to 65535."
            : IncomingStartTls && IncomingPort is 993 or 995 ? $"Incoming port {IncomingPort} needs TLS. Choose TLS or another port."
            : SmtpPort == 465 && StartTls ? "Outgoing port 465 needs TLS. For STARTTLS, try port 587."
            : SmtpPort == 587 && !StartTls ? "Outgoing port 587 needs STARTTLS. For TLS, try port 465." : null;

    // Mirror the engine's full DNS names and OAuth-only hosts before requesting a password.
    public static string? HostProblem(string host)
    {
        if (host.Length is < 3 or > 253) return "serverNames";
        var labels = host.Split('.');
        if (labels.Length < 2 || !labels[^1].Any(char.IsAsciiLetter) ||
            labels.Any(label => label.Length is < 1 or > 63 || label[0] == '-' || label[^1] == '-' ||
                                label.Any(c => c != '-' && !char.IsAsciiLetterOrDigit(c))))
            return "serverNames";
        foreach (string domain in OAuthHosts)
            if (host.Equals(domain, StringComparison.OrdinalIgnoreCase) ||
                host.EndsWith("." + domain, StringComparison.OrdinalIgnoreCase))
                return "serverSignIn";
        return null;
    }

    private static readonly string[] OAuthHosts = ["gmail.com", "googlemail.com", "outlook.com",
        "office365.com", "microsoftonline.com", "google.com", "googleapis.com"];

    // What is missing before both servers can be shown. The engine checks everything again.
    [JsonIgnore] public string? Problem =>
        PortProblem != null ? "serverInvalid"
            : HostProblem(IncomingHost) ?? HostProblem(SmtpHost) ??
              (string.IsNullOrWhiteSpace(Username) || string.IsNullOrWhiteSpace(SmtpUsername) ? "serverUsers" : null);
}

// One server as typed. The port stays text, so that nothing typed gets lost before it is checked.
public sealed record ServerEntry(string Host, string Username, string Port, bool StartTls)
{
    // Zero if this is not a port.
    public int Number => ushort.TryParse(Port.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out var number) ? number : 0;
}

// The servers while somebody edits them. IMAP and POP3 each keep their own entry, so nothing typed for one becomes the other's server.
public sealed class ServerForm
{
    private readonly string email;
    private readonly Dictionary<Provider, ServerEntry> incoming = [];

    // POP3 servers are suggested only if the engine knows them for this same mailbox. Otherwise their name has to be entered.
    public ServerForm(MailServerSettings settings, MailServerSettings? pop3 = null)
    {
        email = settings.Email;
        incoming[Provider.Imap] = new("", email, "993", false);
        incoming[Provider.Pop3] = pop3 is { Provider: Provider.Pop3 } && pop3.Email == email
            ? Received(pop3) : new("", email, "995", false);
        incoming[settings.Provider] = Received(settings);
        Provider = settings.Provider;
        Outgoing = new(settings.SmtpHost, settings.SmtpUsername, Text(settings.SmtpPort), settings.StartTls);
    }

    // Edits become the next review only after Continue. Preserve both protocols,
    // including unfinished entries that aren't in the active server settings.
    public ServerForm CopyForEditing()
    {
        var copy = new ServerForm(Settings) { Outgoing = Outgoing };
        foreach (var (protocol, entry) in incoming) copy.incoming[protocol] = entry;
        return copy;
    }

    private static ServerEntry Received(MailServerSettings settings) =>
        new(settings.IncomingHost, settings.Username, Text(settings.IncomingPort), settings.IncomingStartTls);
    private static string Text(int port) => port.ToString(CultureInfo.InvariantCulture);

    // Choosing the other protocol brings back what was entered for it. Sending stays as it is.
    public Provider Provider { get; set; }
    public ServerEntry Incoming { get => incoming[Provider]; set => incoming[Provider] = value; }
    public ServerEntry Outgoing { get; set; }

    // Only a usual port follows the encryption. A port never chooses the encryption on its own.
    public void EncryptIncoming(bool startTls)
    {
        if (startTls == Incoming.StartTls) return;
        int usual = Provider == Provider.Pop3 ? (startTls ? 110 : 995) : (startTls ? 143 : 993);
        // A port typed for the requested mode is already explicit, even if it
        // happens to be the other incoming protocol's default.
        bool switchPort = startTls ? Incoming.Number is 993 or 995 : Incoming.Number is 143 or 110;
        Incoming = Incoming with { StartTls = startTls, Port = switchPort ? Text(usual) : Incoming.Port };
    }

    public void EncryptOutgoing(bool startTls)
    {
        if (startTls == Outgoing.StartTls) return;
        Outgoing = Outgoing with { StartTls = startTls, Port = Outgoing.Number is 465 or 587 ? (startTls ? "587" : "465") : Outgoing.Port };
    }

    public MailServerSettings Settings => new(Provider, email, Incoming.Username.Trim(), Incoming.Host.Trim(), Incoming.Number,
        Outgoing.Username.Trim(), Outgoing.Host.Trim(), Outgoing.Number, Outgoing.StartTls, Incoming.StartTls);
}

// How an address signs in, as far as the engine knows its provider. The POP3 servers are there only if the provider documents them.
public sealed record MailSettings(Provider? Provider, MailServerSettings? Settings, string? Restriction, MailServerSettings? Pop3Settings = null)
{
    // Google and Microsoft sign in through the browser, never with a password.
    [JsonIgnore] public bool Browser => Provider is Spoke.Provider.Gmail or Spoke.Provider.Graph;
    [JsonIgnore] public string? Refusal => Browser ? null : Restriction switch
    {
        null => null, "bridge" => "providerBridge", "closed" => "providerClosed", _ => "providerSignIn"
    };

    // Asks nobody but the engine. Fails with the reason if Spoke cannot connect to this provider.
    public static async Task<MailSettings> Find(Mail mail, string email, CancellationToken ct = default)
    {
        if (!MailAddress.TryCreate(email, out var address) || address.Address != email) throw new MailException("address");
        MailSettings found;
        try { found = await mail.MailSettings(email, ct); }
        catch (MailException e) when (e.Code == "invalid") { throw new MailException("address"); }
        return found.Refusal is string reason ? throw new MailException(reason) : found;
    }
}

// Continue only resolves the address. A browser provider still needs an explicit button press.
public sealed record AccountSetup(string Email, MailSettings Found, bool Google, bool Microsoft)
{
    public bool Manual => !Found.Browser && Found.Restriction == null;
    // Unknown domains also come back with settings, but their server names are empty.
    public bool ServersOnly => Manual && !Google && !Microsoft;

    public static string SupportedMail(Func<Provider, bool> configured) =>
        (configured(Provider.Gmail) ? "Gmail, " : "") +
        (configured(Provider.Graph) ? "Outlook, " : "") +
        "iCloud, IMAP or POP3";

    public bool ReviewServers => Manual && Found is { Provider: Provider.Imap or Provider.Pop3, Settings.Problem: null };
    public bool CanOverride => Found.Browser && Google && Microsoft;

    public bool Offers(Provider browser, bool all = false) =>
        (!Found.Browser || all || Found.Provider == browser) &&
        (browser == Provider.Gmail ? Google : browser == Provider.Graph && Microsoft);

    public static async Task<AccountSetup> Find(Mail mail, string input, Func<Provider, bool> configured, CancellationToken ct)
    {
        var email = input.Trim();
        var found = await MailSettings.Find(mail, email, ct);
        ct.ThrowIfCancellationRequested();
        if (found.Browser && !configured(found.Provider!.Value)) throw new MailException("unregistered");
        return new(email, found, configured(Provider.Gmail), configured(Provider.Graph));
    }
}
