using System.Collections.Concurrent;
using System.Text;
using static Spoke.Smoke.Expect;
using static Spoke.Smoke.StandIn;

namespace Spoke.Smoke;

// IMAP and POP3 setup, sign-in and sync with a scripted engine. Nothing connects, and every name and password here is made up.
internal static class ServerTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("server requests", Requests), ("server encryption and ports", Encryption), ("servers of each protocol", Protocols), ("sign-in by address", Address), ("both servers before connecting", Destinations),
        ("email-first account setup", Setup), ("cancel account lookup", CancelLookup),
        ("app password stays with its account", Passwords), ("server sign-in canceled or refused", Refusals), ("signing in at the servers again", Again),
        ("resume after the password is saved", Resume), ("canceled or failed save keeps sync paused", StaysPaused), ("failed resume", FailedResume),
        ("separate SMTP password", SeparatePasswords), ("password mode on reconnect", ReconnectMode),
        ("invalid server credentials", InvalidPasswords),
        ("cancel while servers respond", LateReply), ("sync by provider", Sync),
        ("reconnect during paged sync", ReconnectDuringSync), ("cancel standard sync", CancelStandardSync)
    ];

    private const string Secret = "made-up app password", Email = "sam@mail.example";
    private static readonly MailServerSettings Servers = new(Provider.Imap, Email, "sam", "imap.mail.example", 993, Email, "smtp.mail.example", 587, true);
    private static readonly MailServerSettings PopServers = Servers with { Provider = Provider.Pop3, Username = "sam-pop", IncomingHost = "pop.mail.example", IncomingPort = 995 };
    private static readonly Account Imap = Named("imap-1", "imap"), Pop = Named("pop3-1", "pop3"), Google = Named("gmail-1", "gmail");
    private static Account Named(string id, string provider) => new(id, provider, Email, "Sam", [], "", false);

    private static async Task Requests()
    {
        var asked = new List<string>();
        Func<object?> answer = () => null;
        var script = new Script();
        foreach (var op in new[] { "mailSettings", "prepareStandard", "resumeStandard", "serverSettings", "syncStandard" })
            script.On(op, r => { asked.Add(r.GetRawText()); return answer(); });
        await using var mail = new Mail(script);
        answer = () => new { provider = "imap", settings = Servers, restriction = (string?)null };
        That(await mail.MailSettings(Email) is { Provider: Provider.Imap, Restriction: null } found && found.Settings == Servers && found.Pop3Settings == null,
            "Settings survive the way there and back, and POP3 servers are optional");
        answer = () => new { account = Imap, receipt = (string?)null };
        That(await mail.PrepareStandard(Servers, ServerPassword.Supplied(Secret), null, default) is { Account.Id: "imap-1", Receipt: null }, "A new mailbox has no receipt");
        answer = () => new { account = Pop, receipt = "receipt-1" };
        That(await mail.PrepareStandard(PopServers with { IncomingPort = 110, IncomingStartTls = true }, ServerPassword.Supplied(Secret), "pop3-1", default)
            is { Account.Id: "pop3-1", Receipt: "receipt-1" }, "A connected mailbox has one");
        answer = () => null;
        await mail.ResumeStandard("pop3-1", "receipt-1");
        answer = () => Servers;
        That(await mail.ServerSettings("imap-1") == Servers, "Stored servers");
        answer = () => new { more = true, changed = 2, incomplete = false };
        That(await mail.SyncStandard("imap-1", Secret) is { More: true, Changed: 2 }, "Same answer as sync");
        static string Rest(string user, string host, int port, string upgrade) =>
            "\"email\":\"sam@mail.example\",\"username\":\"" + user + "\",\"incomingHost\":\"" + host + "\",\"incomingPort\":" + port +
            ",\"smtpUsername\":\"sam@mail.example\",\"smtpHost\":\"smtp.mail.example\",\"smtpPort\":587,\"startTls\":true," +
            "\"incomingStartTls\":" + upgrade + "},\"appPassword\":\"made-up app password\"";
        That(asked.SequenceEqual([
            """{"op":"mailSettings","email":"sam@mail.example"}""",
            $$"""{"op":"prepareStandard","settings":{"provider":"imap",{{Rest("sam", "imap.mail.example", 993, "false")}}}""",
            $$"""{"op":"prepareStandard","settings":{"provider":"pop3",{{Rest("sam-pop", "pop.mail.example", 110, "true")}},"expectedId":"pop3-1"}""",
            """{"op":"resumeStandard","accountId":"pop3-1","receipt":"receipt-1"}""",
            """{"op":"serverSettings","accountId":"imap-1"}""",
            """{"op":"syncStandard","accountId":"imap-1","appPassword":"made-up app password","background":false}"""]), "Requests as agreed");
    }

    private static async Task Encryption()
    {
        var legacy = new
        {
            Servers.Provider, Servers.Email, Servers.Username, Servers.IncomingHost, IncomingPort = 143,
            Servers.SmtpUsername, Servers.SmtpHost, Servers.SmtpPort, Servers.StartTls
        };
        var upgraded = PopServers with { IncomingPort = 110, IncomingStartTls = true, SmtpPort = 465, StartTls = false };
        await using var mail = new Mail(new Script().On("serverSettings", r =>
            r.GetProperty("accountId").GetString() == "legacy" ? legacy : upgraded));
        var saved = await mail.ServerSettings("legacy");
        That(saved == Servers with { IncomingPort = 143 } && !saved.IncomingStartTls && saved.StartTls && new ServerForm(saved).Settings == saved,
            "Neither the old SMTP flag nor the incoming port opts in to STARTTLS");
        That(await mail.ServerSettings("pop3-1") == upgraded && new ServerForm(upgraded).Settings == upgraded && upgraded.Problem == null,
            "Incoming and outgoing encryption survive independently");

        foreach (var (settings, port) in new[] { (Servers, 143), (PopServers, 110) })
        {
            var form = new ServerForm(settings);
            form.EncryptIncoming(true);
            That(form.Settings == settings with { IncomingPort = port, IncomingStartTls = true } && form.Settings.Problem == null, "The usual port follows incoming encryption");
            form.EncryptIncoming(false);
            form.EncryptOutgoing(false);
            That(form.Settings == settings with { SmtpPort = 465, StartTls = false } && form.Settings.Problem == null, "The usual port follows outgoing encryption");
            form.EncryptOutgoing(true);
            That(form.Settings == settings, "And back");

            foreach (var entered in new[] { 993, 995 })
            {
                form = new(settings with { IncomingStartTls = true, IncomingPort = entered });
                That(form.Settings.PortProblem != null, "An implicit TLS port needs an explicit correction");
                form.EncryptIncoming(false);
                That(form.Settings == settings with { IncomingPort = entered } && form.Settings.PortProblem == null,
                    "Use TLS keeps the port from the form");
            }

            var custom = settings with { IncomingPort = 9993, SmtpPort = 2587 };
            form = new(custom);
            form.EncryptIncoming(true);
            form.EncryptOutgoing(false);
            That(form.Settings == custom with { IncomingStartTls = true, StartTls = false } && form.Settings.Problem == null, "Other ports allow both kinds of encryption");
            form.EncryptIncoming(false);
            form.EncryptOutgoing(true);
            That(form.Settings == custom, "And they stay in both directions");
        }

        ServerForm Typed(string incoming, string outgoing)
        {
            var form = new ServerForm(Servers);
            form.Incoming = form.Incoming with { Port = incoming };
            form.Outgoing = form.Outgoing with { Port = outgoing };
            return form;
        }
        foreach (var port in new[] { "1", "65535", " 2525 " })
            That(Typed(port, port).Settings is { Problem: null } typed && typed.IncomingPort == int.Parse(port) && typed.SmtpPort == typed.IncomingPort, $"“{port}” is a port");
        foreach (var wrong in new[] { "", " ", "0", "65536", "-1", "+25", "2,525", "25.0", "smtp" })
        {
            That(Typed(wrong, "587").Settings is { Problem: "serverInvalid", PortProblem: "Enter an incoming port from 1 to 65535." }, $"“{wrong}” is no incoming port");
            That(Typed("993", wrong).Settings is { Problem: "serverInvalid", PortProblem: "Enter an outgoing port from 1 to 65535." }, $"“{wrong}” is no outgoing port");
            var invalid = Typed("993", wrong);
            invalid.EncryptOutgoing(false);
            That(invalid.Outgoing.Port == wrong && invalid.Settings.Problem == "serverInvalid",
                "Changing encryption cannot repair an invalid outgoing port");
        }
        foreach (var settings in new[] { Servers, PopServers })
            foreach (var port in new[] { 993, 995 })
                That((settings with { IncomingPort = port, IncomingStartTls = true }).Problem == "serverInvalid" && (settings with { IncomingPort = port }).Problem == null,
                    $"Incoming port {port} only takes TLS");
        That((Servers with { SmtpPort = 465 }) is { Problem: "serverInvalid", PortProblem: "Outgoing port 465 needs TLS. For STARTTLS, try port 587." }
            && (Servers with { StartTls = false }) is { Problem: "serverInvalid", PortProblem: "Outgoing port 587 needs STARTTLS. For TLS, try port 465." },
            "An outgoing port mismatch suggests a port for the selected encryption");
    }

    private static Task Protocols()
    {
        // Nothing is known about POP3, so its server starts empty instead of with the name of the IMAP server.
        var custom = Servers with { IncomingPort = 9993, IncomingStartTls = true, SmtpUsername = "sender", SmtpPort = 2587 };
        var form = new ServerForm(custom);
        form.Provider = Provider.Pop3;
        That(form.Incoming == new ServerEntry("", Email, "995", false) && form.Settings.Problem == "serverNames", "POP3 starts without a server");
        That(form.Settings == custom with { Provider = Provider.Pop3, Username = Email, IncomingHost = "", IncomingPort = 995, IncomingStartTls = false },
            "Sending stays as it is");
        form.Incoming = new(" pop.mail.example ", " sam-pop ", "11", false);
        form.EncryptIncoming(true);
        form.Outgoing = form.Outgoing with { Host = "send.mail.example" };
        form.Provider = Provider.Imap;
        That(form.Settings == custom with { SmtpHost = "send.mail.example" }, "IMAP comes back as it was, and an outgoing change applies to both");
        form.Incoming = form.Incoming with { Port = "" };
        form.Provider = Provider.Pop3;
        That(form.Settings == custom with { Provider = Provider.Pop3, Username = "sam-pop", IncomingHost = "pop.mail.example", IncomingPort = 11, SmtpHost = "send.mail.example" },
            "So does POP3, without the spaces around it");
        form.Provider = Provider.Imap;
        That(form.Incoming is { Port: "", StartTls: true }, "What is unfinished also comes back");

        form = new(PopServers) { Provider = Provider.Imap };
        That(form.Incoming == new ServerEntry("", Email, "993", false), "IMAP starts without a server as well");

        form = new(Servers, PopServers);
        That(form.Settings == Servers, "Known POP3 servers do not replace IMAP");
        form.Provider = Provider.Pop3;
        That(form.Settings == PopServers, "They are there when POP3 is chosen");
        foreach (var other in new[] { PopServers with { Email = "kim@mail.example" }, PopServers with { Email = "Sam@mail.example" }, PopServers with { Provider = Provider.Imap } })
        {
            form = new(Servers, other) { Provider = Provider.Pop3 };
            That(form.Incoming == new ServerEntry("", Email, "995", false), "Servers of another mailbox or protocol are not suggested");
        }
        form = new(Servers, PopServers with { SmtpHost = "other.mail.example", SmtpUsername = "other", SmtpPort = 2525 }) { Provider = Provider.Pop3 };
        That(form.Settings == PopServers, "A suggestion for POP3 does not change sending");

        var review = new ServerForm(custom, PopServers);
        var edit = review.CopyForEditing();
        edit.Provider = Provider.Pop3;
        edit.Outgoing = edit.Outgoing with { Port = "2525" };
        That(review.Settings == custom, "Leaving the editor before Continue keeps the reviewed servers");
        review = edit;
        var reopened = review.CopyForEditing();
        That(reopened.Provider == Provider.Pop3 && reopened.Incoming.Host == PopServers.IncomingHost,
            "Returning to the same address keeps POP3");
        reopened.Provider = Provider.Imap;
        That(reopened.Settings == custom with { SmtpPort = 2525 }, "IMAP is still available with its edits after reviewing POP3");
        reopened.Incoming = reopened.Incoming with { Host = "" };
        That(review.Provider == Provider.Pop3 && review.Incoming.Host == PopServers.IncomingHost,
            "A cancelled edit cannot change the reviewed protocol");
        review.Provider = Provider.Imap;
        That(review.Settings == custom with { SmtpPort = 2525 }, "A cancelled edit cannot clear the previous IMAP host");
        return Task.CompletedTask;
    }

    private static async Task Address()
    {
        var asked = new List<string>();
        Func<object?> answer = () => throw new MailException("invalid");
        await using var mail = new Mail(new Script().On("mailSettings", r => { asked.Add(r.GetProperty("email").GetString()!); return answer(); }));
        foreach (var wrong in new[] { "", "sam", "sam@", "@mail.example", "Sam <sam@mail.example>", "sam@mail.example, kim@mail.example" })
            await Fails("address", () => MailSettings.Find(mail, wrong));
        That(asked.Count == 0, "Something else than one address is not looked up");
        await Fails("address", () => MailSettings.Find(mail, Email));

        async Task<MailSettings> Find(string? provider, MailServerSettings? settings = null, string? restriction = null)
        {
            answer = () => new { provider, settings, restriction };
            return await MailSettings.Find(mail, Email);
        }
        foreach (var restriction in new[] { null, "oauth" })
            That(await Find("gmail", null, restriction) is { Browser: true, Provider: Provider.Gmail } &&
                await Find("graph", null, restriction) is { Browser: true, Provider: Provider.Graph }, "Google and Microsoft sign in in the browser");
        await Fails("providerBridge", () => Find(null, null, "bridge"));
        await Fails("providerBridge", () => Find("imap", Servers, "bridge"));
        await Fails("providerClosed", () => Find(null, null, "closed"));
        await Fails("providerSignIn", () => Find("imap", Servers, "oauth"));
        await Fails("providerSignIn", () => Find(null, null, "something new"));
        That(await Find("imap", Servers) is { Browser: false, Settings.Problem: null }, "Known servers need no typing");
        answer = () => new { provider = "imap", settings = Servers, restriction = (string?)null, pop3Settings = PopServers };
        That(await MailSettings.Find(mail, Email) is { Pop3Settings: { } pop } both && both.Settings == Servers && pop == PopServers, "POP3 servers come beside the IMAP servers");
        That(await Find("imap", MailServerSettings.Blank(Email)) is { Browser: false, Settings.Problem: "serverNames" }, "Unknown servers have to be entered");
        That(await Find(null) is { Browser: false, Settings: null }, "Also when the engine knows nothing at all");
    }

    private static async Task Setup()
    {
        int dispatcher = Environment.CurrentManagedThreadId;
        var asked = new List<string>();
        MailSettings answer = new(null, null, null);
        await using var mail = new Mail(new Script().On("mailSettings", r =>
        {
            That(Environment.CurrentManagedThreadId != dispatcher, "Local provider lookup must run off the window dispatcher");
            asked.Add(r.GetProperty("email").GetString()!);
            return answer;
        }));
        Task<AccountSetup> Find(string email, bool google = true, bool microsoft = true) =>
            AccountSetup.Find(mail, email, p => p == Provider.Gmail ? google : microsoft, default);

        foreach (var invalid in new[] { "   ", "missing@", "name", "Sam <sam@mail.example>" })
            await Fails("address", () => Find(invalid));
        That(asked.Count == 0, "Invalid input stays in the address field");
        That(AccountSetup.SupportedMail(_ => false) == "iCloud, IMAP or POP3", "Server setup only");
        That(AccountSetup.SupportedMail(p => p == Provider.Gmail) == "Gmail, iCloud, IMAP or POP3", "Google and servers");
        That(AccountSetup.SupportedMail(p => p == Provider.Graph) == "Outlook, iCloud, IMAP or POP3", "Microsoft and servers");
        That(AccountSetup.SupportedMail(_ => true) == "Gmail, Outlook, iCloud, IMAP or POP3", "Both sign-ins and servers");
        foreach (var (provider, email, other) in new[]
        {
            (Provider.Gmail, "sam@gmail.com", Provider.Graph),
            (Provider.Graph, "sam@outlook.com", Provider.Gmail)
        })
        {
            answer = new(provider, null, "oauth");
            var route = await Find("  " + email + " ");
            That(asked.Last() == email && route.Email == email && route.Offers(provider) && !route.Offers(other),
                "Only the matching browser is suggested with the typed address");
            That(route.CanOverride && route.Offers(other, all: true) && !route.Manual && !route.ReviewServers,
                "Changing browser provider cannot expose a password form");
            await Fails("unregistered", () => Find(email, provider != Provider.Gmail, provider != Provider.Graph));
            await Fails("unregistered", () => Find(email, false, false));
        }
        foreach (var blank in new[] { null, MailServerSettings.Blank(Email) })
        {
            answer = new(null, blank, null);
            var route = await Find(Email);
            That(route.Email == Email && route.Manual && !route.ServersOnly && !route.ReviewServers && route.Offers(Provider.Gmail) && route.Offers(Provider.Graph),
                "A custom domain waits for an explicit choice even with an empty server template");
            var limited = await Find(Email, false);
            That(!limited.Offers(Provider.Gmail, true) && limited.Offers(Provider.Graph) && limited.Manual && !limited.ServersOnly, "Only registered browsers are offered");
            var manual = await Find(Email, false, false);
            That(!manual.Offers(Provider.Gmail) && !manual.Offers(Provider.Graph) && manual.ServersOnly && !manual.ReviewServers,
                "Skip the provider choice if the only option is a mail server");
        }
        answer = new(Provider.Imap, Servers, null, PopServers);
        var direct = await Find(Email, false, false);
        That(direct.ServersOnly && direct.ReviewServers, "Back from server review returns to the address when no browsers are configured");
        var known = await Find(Email);
        That(known.ReviewServers && known.Found.Settings == Servers && known.Found.Pop3Settings == PopServers &&
            known.Offers(Provider.Gmail) && known.Offers(Provider.Graph), "Review known servers first and allow provider choice on Back");
        answer = new(null, null, "bridge");
        await Fails("providerBridge", () => Find(Email));
        answer = new(null, null, "closed");
        await Fails("providerClosed", () => Find(Email));
        answer = new(Provider.Imap, Servers, "oauth");
        await Fails("providerSignIn", () => Find(Email));
    }

    private static async Task CancelLookup()
    {
        using var cancel = new CancellationTokenSource();
        await using var mail = new Mail(new Script().On("mailSettings", _ =>
        {
            cancel.Cancel();
            return new MailSettings(Provider.Imap, Servers, null);
        }));
        await Canceled(AccountSetup.Find(mail, Email, _ => true, cancel.Token));
    }

    private static Task Destinations()
    {
        var blank = MailServerSettings.Blank(Email);
        That(blank is { Provider: Provider.Imap, IncomingHost: "", SmtpHost: "", IncomingPort: 993, IncomingStartTls: false, SmtpPort: 465, StartTls: false, Username: Email, SmtpUsername: Email },
            "No server is guessed");
        That(Servers.Destinations is [
            ("Incoming mail: imap.mail.example, port 993, IMAP, TLS", "User name: sam"),
            ("Outgoing mail: smtp.mail.example, port 587, SMTP, STARTTLS", "User name: sam@mail.example")], "Both places are named with port, encryption and user name");
        That((PopServers with { IncomingPort = 110, IncomingStartTls = true, SmtpPort = 2525, StartTls = false }).Destinations is [
            ("Incoming mail: pop.mail.example, port 110, POP3, STARTTLS", "User name: sam-pop"),
            ("Outgoing mail: smtp.mail.example, port 2525, SMTP, TLS", "User name: sam@mail.example")], "Also for POP3 and other ports");
        That(Servers.Problem == null && PopServers.Problem == null, "Complete");
        foreach (var wrong in new[] { "", " ", "https://mail.example", "mail.example:993", "mail example", "mail.example/inbox", "sam@mail.example",
                                      "localhost", "mail..example", "-bad.example", "mail.123", "127.0.0.1", "mail.example." })
            That((Servers with { IncomingHost = wrong }).Problem == "serverNames" && (Servers with { SmtpHost = wrong }).Problem == "serverNames", $"“{wrong}” is no server name");
        foreach (var browser in new[] { "smtp.GMAIL.com", "outlook.office365.com", "google.com", "IMAP.outlook.COM" })
            That((Servers with { IncomingHost = browser }).Problem == "serverSignIn" &&
                (Servers with { SmtpHost = browser }).Problem == "serverSignIn", "Choose a browser before sending a password");
        That((Servers with { IncomingHost = "notgoogle.com" }).Problem == null, "Match whole domains only");
        That((Servers with { Username = " " }).Problem == "serverUsers" && (Servers with { SmtpUsername = "" }).Problem == "serverUsers", "Both servers need a user name");
        return Task.CompletedTask;
    }

    // An engine that stores accounts as agreed: only after both servers have accepted the sign-in.
    private sealed class Host
    {
        public readonly List<Account> Stored = [];
        public readonly List<string> Removed = [];
        public Func<Account> Connects = () => Imap;
        public Action AfterStoring = () => { }, Resuming = () => { };
        // A connected mailbox stays paused after a refused sign-in until its latest receipt comes back.
        public bool Paused;
        public bool OmitReceipt;
        private int receipts;
        private string? receipt;
        public readonly Recorder Engine;
        public readonly Mail Mail;

        public Host()
        {
            Engine = new(new Script()
                .On("accounts", _ => Stored.ToArray())
                .On("prepareStandard", _ =>
                {
                    var account = Connects();
                    if (Stored.Any(a => a.Id == account.Id)) receipt = account.Id + "/" + ++receipts;
                    else
                    {
                        Stored.Add(account);
                        receipt = null;
                    }
                    AfterStoring();
                    return new { account, receipt = OmitReceipt ? null : receipt };
                })
                .On("resumeStandard", r =>
                {
                    var given = r.GetProperty("receipt").GetString()!;
                    if (given != receipt || !given.StartsWith(r.GetProperty("accountId").GetString() + "/")) throw new MailException("conflict");
                    receipt = null;
                    Resuming();
                    Paused = false;
                    return null;
                })
                .On("serverSettings", _ => Servers)
                .On("syncStandard", _ => new SyncPage(false, 0))
                .On("checkReplies", _ => new SyncPage(false, 0))
                .On("loadMessage", _ => new SyncPage(false, 0))
                .On("status", _ => new { failed = 0, incomplete = false, localAI = false, offline = false, pending = 0, retryAfter = (long?)null })
                .On("remove", r =>
                {
                    Removed.Add(r.GetProperty("accountId").GetString()!);
                    Stored.RemoveAll(a => a.Id == Removed[^1]);
                    return null;
                }));
            Mail = new(Engine);
        }

        public Task<Account> SignIn(Vault vault, MailServerSettings? settings = null, string password = Secret, string? expected = null, CancellationToken ct = default) =>
            Connection.SignIn(Mail, vault, settings ?? Servers, password, expected, ct);
    }

    private static Task Passwords() => WithVault(async (root, vault) =>
    {
        var host = new Host();
        That((await host.SignIn(vault)).Id == "imap-1" && await Connection.AppPassword(vault, Imap, default) == Secret, "Stored under the ID of its account");
        var files = Directory.GetFiles(root);
        That(files.Length == 1 && File.ReadAllBytes(files[0]).AsSpan().IndexOf(Encoding.UTF8.GetBytes(Secret)) < 0, "Only encrypted");
        await Fails("unauthorized", () => Connection.AppPassword(vault, Pop, default));

        // Whatever is stored for another kind of account never becomes a password, and a password never becomes a token.
        vault.Save("gmail-1", Encoding.UTF8.GetBytes("made-up refresh token"), default);
        vault.Save("jmap-1", Encoding.UTF8.GetBytes("made-up"), default);
        foreach (var other in new[] { Google, Named("graph-1", "graph"), Named("jmap-1", "jmap"), Imap with { Sample = true } })
            await Fails("wrongAccount", () => Connection.AppPassword(vault, other, default));
        await Fails("unavailable", () => Connection.Commit(host.Mail, Provider.Imap, Secret, null, _ => { }, default));
        await Fails("unavailable", () => host.SignIn(vault, Servers with { Provider = Provider.Gmail }));
        That(!host.Engine.Calls.Any(c => c.Op is "connect" or "sync" or "remoteSearch"), "The browser providers are never asked");

        await new SyncPump(host.Mail, (account, ct) => Connection.AppPassword(vault, account, ct)).Run([Imap], () => Task.CompletedTask, default);
        await Connection.Servers(host.Mail, Imap);
        await host.Mail.Remove("imap-1");
        vault.Forget("imap-1");
        await Fails("unauthorized", () => Connection.AppPassword(vault, Imap, default));
        That(host.Engine.Calls.Where(c => c.Request.GetRawText().Contains(Secret)).Select(c => c.Op).SequenceEqual(["prepareStandard", "syncStandard"]) &&
            host.Engine.Count("serverSettings") == 1 && host.Engine.Count("remove") == 1, "Only signing in and syncing carry the password");
        That(!Directory.GetFiles(root).Any(f => File.ReadAllBytes(f).AsSpan().IndexOf(Encoding.UTF8.GetBytes(Secret)) >= 0), "Nothing on the disk shows it");
    });

    private static Task SeparatePasswords() => WithVault(async (root, vault) =>
    {
        const string incoming = " read \"λ\" ", outgoing = " send \\📫 ";
        foreach (var (account, settings) in new[] { (Imap, Servers), (Pop, PopServers) })
        {
            var host = new Host { Connects = () => account };
            await using var mail = host.Mail;
            await Connection.SignIn(mail, vault, settings, incoming, null, default, outgoing);
            var stored = await Connection.AppPassword(vault, account, default);
            That(stored == $"\n1\n{incoming}\n{outgoing}\n" && Directory.GetFiles(root).Length == 1, "One versioned vault entry");
            That(await ServerPasswordMode.PreferSeparate(vault, account, default), "Reconnect defaults to separate passwords for a pair");
            That(ServerPassword.Stored(stored).ToString() == "[redacted]" &&
                ServerPassword.Stored(stored, incomingOnly: true).ToString() == "[redacted]", "Formatting does not reveal passwords");

            await new SyncPump(mail, (a, ct) => Connection.AppPassword(vault, a, ct)).Run([account], () => Task.CompletedTask, default);
            await mail.SyncStandard(account.Id, stored, background: true);
            var requests = host.Engine.Calls.Where(c => c.Op is "prepareStandard" or "syncStandard").ToArray();
            That(requests.Select(c => c.Op).SequenceEqual(["prepareStandard", "syncStandard", "syncStandard"]) &&
                requests.All(c => c.Request.GetProperty("appPassword").GetRawText() == Wire.Encode(new { incoming, outgoing }) &&
                    c.Request.EnumerateObject().Count() == (c.Op == "prepareStandard" ? 3 : 4)) &&
                !requests[1].Request.GetProperty("background").GetBoolean() && requests[2].Request.GetProperty("background").GetBoolean(),
                "Sign-in and both sync modes send exactly the two supplied passwords");

            await mail.CheckReplies(account, stored);
            var message = new Message(account.Id, "m", "t", "", "", [], Email, "", [], [], "", "", "", 0, false, false,
                "inbox", ["spoke:body-unavailable"], [], "");
            await mail.LoadMessage(account, new(account.Id, "t"), message, stored);
            var reads = host.Engine.Calls.Where(c => c.Op is "checkReplies" or "loadMessage").ToArray();
            That(reads.Select(c => c.Op).SequenceEqual(["checkReplies", "loadMessage"]) &&
                reads.All(c => c.Request.GetProperty("appPassword").GetString() == incoming &&
                    c.Request.EnumerateObject().Count() == (c.Op == "checkReplies" ? 3 : 6)), "Read-only calls receive only the incoming password");

            var failing = new Vault(root, (_, _) => throw new IOException(), (_, _) => throw new InvalidOperationException());
            try
            {
                await Connection.SignIn(mail, failing, settings, "new incoming", account.Id, default, "new outgoing");
                throw new InvalidOperationException("Expected the vault write to fail");
            }
            catch (IOException) { }
            That(await Connection.AppPassword(vault, account, default) == stored && Directory.GetFiles(root).Length == 1 &&
                host.Removed.Count == 0, "A failed replacement keeps both previous passwords");
            const string literal = """{"incoming":"a","outgoing":"b"}""";
            await Connection.SignIn(mail, vault, settings, literal, account.Id, default);
            That(!await ServerPasswordMode.PreferSeparate(vault, account, default), "Replacing a pair with a shared password resets the mode");
            That(await Connection.AppPassword(vault, account, default) == literal &&
                host.Engine.Calls.Last(c => c.Op == "prepareStandard").Request.GetProperty("appPassword").GetString() == literal,
                "A shared password stays literal even when it looks like JSON");
            vault.Forget(account.Id);
            That(Directory.GetFiles(root).Length == 0, "No separate SMTP file remains");
        }
    });

    private static Task ReconnectMode() => WithVault(async (root, vault) =>
    {
        That(await ServerPasswordMode.PreferSeparate(vault, Imap, default), "Missing credentials do not assume sharing");
        foreach (var other in new[] { Google, Imap with { Sample = true } })
            await Fails("wrongAccount", () => ServerPasswordMode.PreferSeparate(vault, other, default));

        vault.Save(Imap.Id, Encoding.UTF8.GetBytes(Secret), default);
        var unreadable = new Vault(root, Mask, (_, _) => throw new System.Security.Cryptography.CryptographicException());
        That(await ServerPasswordMode.PreferSeparate(unreadable, Imap, default), "An unreadable record does not assume sharing");
        await Canceled(ServerPasswordMode.PreferSeparate(vault, Imap, new CancellationToken(canceled: true)));

        async Task CheckMode(byte[] bytes, bool separate)
        {
            var probe = new Vault(root, Mask, (_, _) =>
            {
                That(Thread.CurrentThread.IsThreadPoolThread && SynchronizationContext.Current == null, "Mode lookup runs off the dispatcher");
                return bytes;
            });
            That(await ServerPasswordMode.PreferSeparate(probe, Imap, default) == separate, "Only a valid shared record defaults to sharing");
            That(bytes.All(b => b == 0), "Mode lookup clears the decrypted buffer");
        }
        await CheckMode([0x0a, 0xff], separate: true);
        await CheckMode([0xff], separate: true);
        await CheckMode(Encoding.UTF8.GetBytes(" read λ 📫 "), separate: false);
    });

    private static Task InvalidPasswords() => WithVault(async (_, vault) =>
    {
        var host = new Host();
        await using var mail = host.Mail;
        foreach (var bad in new[] { "", " ", "a\0b", "\u0085test", "a\rb", "\n1\nread\nsend\n", "\ud800", new string('é', 513) })
        {
            await Fails("serverPassword", () => Connection.SignIn(mail, vault, Servers, bad, null, default, Secret));
            await Fails("serverPassword", () => Connection.SignIn(mail, vault, Servers, Secret, null, default, bad));
        }
        foreach (var bad in new[] { "", " ", "x\ty", "\n", "\n2\na\nb\n", "\n1\na\nb", "\n1\na\n \n", "\n1\na\nb\nc\n", "\n1\na\nb\0\n" })
        {
            vault.Save(Imap.Id, Encoding.UTF8.GetBytes(bad), default);
            That(await ServerPasswordMode.PreferSeparate(vault, Imap, default), "Damaged credentials do not assume sharing");
            await Fails("unauthorized", () => Connection.AppPassword(vault, Imap, default));
            await Fails("unauthorized", () => mail.SyncStandard(Imap.Id, bad, background: true));
            await Fails("unauthorized", () => mail.CheckReplies(Imap, bad));
        }
        vault.Save(Imap.Id, [0xff], default);
        await Fails("unauthorized", () => Connection.AppPassword(vault, Imap, default));
        That(host.Engine.Calls.Length == 0, "Malformed input or storage never reaches a server");
    });

    private static Task Refusals() => WithVault(async (root, vault) =>
    {
        var host = new Host();
        await Fails("serverNames", () => host.SignIn(vault, MailServerSettings.Blank(Email)));
        await Fails("serverUsers", () => host.SignIn(vault, Servers with { Username = "" }));
        await Fails("serverInvalid", () => host.SignIn(vault, Servers with { IncomingStartTls = true }));
        await Fails("serverInvalid", () => host.SignIn(vault, PopServers with { IncomingStartTls = true }));
        await Fails("serverPassword", () => host.SignIn(vault, password: " "));
        That(host.Engine.Calls.Length == 0, "Nothing connects before both servers and the password are there");

        foreach (var (engine, shown) in new[] { ("offline", "serverOffline"), ("unauthorized", "serverRefused"), ("denied", "serverDenied"), ("invalid", "serverInvalid"),
            ("unavailable", "serverUnsupported"), ("wrongAccount", "addressInUse"), ("certificate", "certificate"), ("rateLimited", "rateLimited"),
            ("storage", "storage") })
        {
            host.Connects = () => throw new MailException(engine);
            try { await host.SignIn(vault); throw new InvalidOperationException("Connected in spite of " + engine); }
            catch (MailException e)
            {
                That(e.Code == shown && e.Message != new MailException("internal").Message, $"{engine} has its own words here");
                That(!e.ToString().Contains(Secret) && !e.Message.Contains("suggestion", StringComparison.OrdinalIgnoreCase), "Problems never show the password");
            }
            That(host.Stored.Count == 0 && Directory.GetFiles(root).Length == 0, "Nothing is stored after " + engine);
        }

        host.Connects = () => Imap;
        using var stop = new CancellationTokenSource();
        host.AfterStoring = stop.Cancel;
        await Canceled(host.SignIn(vault, ct: stop.Token));
        That(host.Removed is ["imap-1"] && host.Stored.Count == 0 && Directory.GetFiles(root).Length == 0, "Canceling at the last moment leaves neither account nor password");

        // Another kind of mailbox than the one that was asked for is never kept.
        host.AfterStoring = () => { };
        host.Connects = () => Google;
        await Fails("wrongAccount", () => host.SignIn(vault));
        That(host.Stored.Count == 0 && Directory.GetFiles(root).Length == 0, "An answer about another provider is taken back");
    });

    private static Task LateReply() => WithVault(async (root, vault) =>
    {
        foreach (var (op, existing) in new[] { ("accounts", false), ("prepareStandard", false), ("prepareStandard", true) })
        {
            var host = new Host();
            if (existing) await host.SignIn(vault);
            host.Engine.Clear();
            using var stop = new CancellationTokenSource();
            using var release = new ManualResetEventSlim();
            var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            host.Engine.Before = action =>
            {
                if (action != op) return;
                entered.TrySetResult();
                That(release.Wait(TimeSpan.FromSeconds(20)), "Delayed sign-in released");
            };
            var request = host.SignIn(vault, password: "replacement", expected: existing ? Imap.Id : null, ct: stop.Token);
            try
            {
                await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
                stop.Cancel();
                That(!request.IsCompleted, "Dismissal waits for the in-flight operation");
            }
            finally { release.Set(); }
            await Canceled(request);
            if (op == "accounts") That(host.Engine.Count("prepareStandard") == 0, "Canceled before sending the password");
            if (existing)
            {
                That(host.Removed.Count == 0 && host.Stored.Count == 1 && await Connection.AppPassword(vault, Imap, default) == Secret,
                    "A late response cannot replace an existing password");
                vault.Forget(Imap.Id);
            }
            else That(host.Stored.Count == 0 && Directory.GetFiles(root).Length == 0, "No account or password left after dismissal");
        }
    });

    private static Task Again() => WithVault(async (root, vault) =>
    {
        var host = new Host();
        await host.SignIn(vault);
        That(await Connection.Servers(host.Mail, Imap) == Servers, "The same servers are offered again");
        await Fails("wrongAccount", () => Connection.Servers(host.Mail, Pop));
        await Fails("wrongAccount", () => Connection.Servers(host.Mail, Imap with { Email = "kim@mail.example" }));
        host.Engine.Clear();
        await Fails("unavailable", () => Connection.Servers(host.Mail, Google));
        That(host.Engine.Calls.Length == 0, "Google and Microsoft accounts have no servers to show");

        async Task Kept(string scenario) =>
            That(host.Stored is [{ Id: "imap-1" }] && host.Removed.Count == 0 && await Connection.AppPassword(vault, Imap, default) == Secret, scenario);
        host.Connects = () => throw new MailException("unauthorized");
        await Fails("serverRefused", () => host.SignIn(vault, password: "mistyped", expected: "imap-1"));
        await Kept("A mistyped password does not replace the stored one");
        host.Connects = () => throw new MailException("wrongAccount");
        await Fails("wrongAccount", () => host.SignIn(vault, Servers with { SmtpHost = "other.mail.example" }, expected: "imap-1"));
        await Kept("Other servers would be another mailbox");
        host.Connects = () => Imap;
        using var stop = new CancellationTokenSource();
        host.AfterStoring = stop.Cancel;
        await Canceled(host.SignIn(vault, password: "newer", expected: "imap-1", ct: stop.Token));
        await Kept("Canceling keeps the mailbox and its password");
        host.AfterStoring = () => { };
        await host.SignIn(vault, password: "newer", expected: "imap-1");
        That(await Connection.AppPassword(vault, Imap, default) == "newer" && host.Stored.Count == 1, "A new password replaces the old one");

        host.Connects = () => Pop;
        await Fails("wrongAccount", () => host.SignIn(vault, PopServers, "newer", "imap-1"));
        That(host.Removed is ["pop3-1"] && host.Stored is [{ Id: "imap-1" }] && await Connection.AppPassword(vault, Imap, default) == "newer" &&
            Directory.GetFiles(root).Length == 1, "Another mailbox does not take its place");
    });

    // An address that is already connected can also be added again, without an expected account.
    private static readonly string?[] Expected = ["imap-1", null];

    private static async Task<Host> Refused(Vault vault)
    {
        var host = new Host();
        await host.SignIn(vault);
        That(host.Engine.Count("resumeStandard") == 0, "A new mailbox has nothing to resume");
        host.Paused = true;
        host.Engine.Clear();
        return host;
    }

    private static Task Resume() => WithVault(async (root, vault) =>
    {
        foreach (var expected in Expected)
        {
            var host = await Refused(vault);
            await using var mail = host.Mail;
            string? saved = null;
            bool locked = false;
            host.Resuming = () =>
            {
                locked = mail.accountChanges.CurrentCount == 0;
                saved = Encoding.UTF8.GetString(vault.Load(Imap.Id));
            };
            That((await host.SignIn(vault, password: "newer", expected: expected)).Id == Imap.Id && saved == "newer" && locked && !host.Paused,
                "Sync resumes once the new password is stored, within the same account change");
            That(host.Engine.Calls.Select(c => c.Op).SequenceEqual(["accounts", "prepareStandard", "resumeStandard"]) && mail.accountChanges.CurrentCount == 1,
                "One sign-in and one resume");

            // Neither the vault write nor the resume after it can be canceled halfway.
            foreach (var duringSave in new[] { true, false })
            {
                host.Paused = true;
                using var stop = new CancellationTokenSource();
                host.Resuming = duringSave ? () => { } : stop.Cancel;
                var late = new Vault(root, (bytes, purpose) =>
                {
                    if (duringSave) stop.Cancel();
                    return Mask(bytes, purpose);
                }, (_, _) => throw new InvalidOperationException());
                var password = duringSave ? "during save" : "during resume";
                await host.SignIn(late, password: password, expected: expected, ct: stop.Token);
                That(stop.IsCancellationRequested && !host.Paused && await Connection.AppPassword(vault, Imap, default) == password,
                    "Canceling " + password + " is too late");
            }
            That(host.Removed.Count == 0 && host.Stored is [{ Id: "imap-1" }], "Still the same mailbox");
            vault.Forget(Imap.Id);
        }
    });

    private static Task StaysPaused() => WithVault(async (root, vault) =>
    {
        foreach (var expected in Expected)
        {
            var host = await Refused(vault);
            await using var mail = host.Mail;
            async Task Kept(string scenario) =>
                That(host.Paused && host.Engine.Count("resumeStandard") == 0 && host.Removed.Count == 0 && host.Stored is [{ Id: "imap-1" }] &&
                    await Connection.AppPassword(vault, Imap, default) == Secret && Directory.GetFiles(root).Length == 1 &&
                    mail.accountChanges.CurrentCount == 1, scenario);

            using var stop = new CancellationTokenSource();
            host.AfterStoring = stop.Cancel;
            await Canceled(host.SignIn(vault, password: "newer", expected: expected, ct: stop.Token));
            await Kept("Canceling before the save changes nothing");
            host.AfterStoring = () => { };
            host.OmitReceipt = true;
            await Fails("conflict", () => host.SignIn(vault, password: "newer", expected: expected));
            await Kept("The password stays in place when the existing mailbox has no confirmation receipt");
            host.OmitReceipt = false;

            var failing = new Vault(root, (_, _) => throw new IOException(), (_, _) => throw new InvalidOperationException());
            try
            {
                await host.SignIn(failing, password: "newer", expected: expected);
                throw new InvalidOperationException("Expected the vault write to fail");
            }
            catch (IOException) { }
            await Kept("A failed save changes nothing");
            vault.Forget(Imap.Id);
        }
    });

    private static Task FailedResume() => WithVault(async (_, vault) =>
    {
        foreach (var expected in Expected)
        {
            var host = await Refused(vault);
            await using var mail = host.Mail;
            host.Resuming = () => throw new MailException("storage");
            await Fails("storage", () => host.SignIn(vault, password: "newer", expected: expected));
            That(host.Paused && host.Removed.Count == 0 && host.Stored is [{ Id: "imap-1" }] && mail.accountChanges.CurrentCount == 1 &&
                await Connection.AppPassword(vault, Imap, default) == "newer", "A failed resume keeps the mailbox and its new password");
            host.Resuming = () => { };
            await host.SignIn(vault, password: "newer", expected: expected);
            That(!host.Paused && host.Removed.Count == 0, "Signing in again resumes with a new receipt");
            vault.Forget(Imap.Id);
        }
    });

    private static Task ReconnectDuringSync() => WithVault(async (_, vault) =>
    {
        foreach (var (account, settings) in new[] { (Imap, Servers), (Pop, PopServers) })
        {
            int pages = 0;
            var engine = new Recorder(new Script()
                .On("accounts", _ => new[] { account })
                .On("prepareStandard", _ => new { account, receipt = "receipt" })
                .On("resumeStandard", _ => null)
                .On("syncStandard", _ => new SyncPage(++pages < 3, 1)));
            await using var mail = new Mail(engine);
            Task<Account> SignIn(string password) => Connection.SignIn(mail, vault, settings, password, account.Id, default);
            await SignIn(Secret);
            engine.Clear();

            bool lockedDuringRead = true, lockedDuringSync = true;
            engine.Before = op =>
            {
                if (op == "syncStandard") lockedDuringSync &= mail.accountChanges.CurrentCount == 0;
            };
            Task reconnect = Task.CompletedTask;
            var pump = new SyncPump(mail, async (owner, ct) =>
            {
                lockedDuringRead &= mail.accountChanges.CurrentCount == 0;
                var password = await Connection.AppPassword(vault, owner, ct);
                // Queue a reconnect after the read, before the pump submits the page.
                if (pages < 2) reconnect = SignIn(pages == 0 ? "second" : "third");
                return password;
            });
            // The change callback must be free to wait for sign-in before the next page.
            await pump.Run([account], () => reconnect, default).WaitAsync(TimeSpan.FromSeconds(10));
            That(lockedDuringRead && lockedDuringSync, "Each read and sync holds the sign-in lock");
            That(pump.Problem(account.Id) == null && engine.Calls.Where(c => c.Op is "syncStandard" or "prepareStandard")
                .Select(c => (c.Op, c.Request.GetProperty("appPassword").GetString())).SequenceEqual([
                    ("syncStandard", Secret), ("prepareStandard", "second"), ("syncStandard", "second"),
                    ("prepareStandard", "third"), ("syncStandard", "third")]),
                "A reconnect waits for the current page and the next page uses its replacement password");
        }
    });

    private static async Task CancelStandardSync()
    {
        var engine = new Recorder(new Script().On("syncStandard", _ => new SyncPage(false, 0)));
        await using var mail = new Mail(engine);
        using var stop = new CancellationTokenSource();
        int reads = 0;
        var pump = new SyncPump(mail, (_, _) => { reads++; stop.Cancel(); return Task.FromResult(Secret); });
        Task Run(CancellationToken ct) => pump.Run([Imap], () => Task.CompletedTask, ct);
        using var waiting = new CancellationTokenSource();
        await mail.accountChanges.WaitAsync();
        try
        {
            var run = Run(waiting.Token);
            waiting.Cancel();
            await Canceled(run.WaitAsync(TimeSpan.FromSeconds(10)));
            That(reads == 0 && mail.accountChanges.CurrentCount == 0, "A canceled waiter neither reads nor releases the sign-in lock");
        }
        finally { mail.accountChanges.Release(); }
        await Canceled(Run(stop.Token));
        That(reads == 1 && engine.Count("syncStandard") == 0 && mail.accountChanges.CurrentCount == 1 && !pump.Running,
            "Canceling during the read releases the lock without submitting a page");
    }

    private static async Task Sync()
    {
        Account graph = Named("graph-1", "graph"), other = Named("jmap-1", "jmap"), sample = Imap with { Id = "sample", Sample = true };
        That(Imap is { Kind: Provider.Imap, Standard: true, SearchesOnline: false } && Pop is { Kind: Provider.Pop3, Standard: true, SearchesOnline: false } &&
            Google is { Kind: Provider.Gmail, Standard: false, SearchesOnline: true } && graph is { Kind: Provider.Graph, Standard: false, SearchesOnline: true } &&
            other is { Kind: null, Standard: false, SearchesOnline: false } && sample.SearchesOnline == false && (Google with { Sample = true }).SearchesOnline == false,
            "Only Google and Microsoft are searched online, and an unknown provider is not taken for either");

        var calls = new ConcurrentQueue<string>();
        await using var mail = new Mail(new Script()
            .On("sync", r => { calls.Enqueue("sync " + r.GetRawText()); return new SyncPage(false, 0); })
            .On("syncStandard", r => { calls.Enqueue("syncStandard " + r.GetRawText()); return new SyncPage(false, 0); })
            .On("status", _ => new { failed = 0, incomplete = false, localAI = false, offline = false, pending = 0, retryAfter = (long?)null }));
        var pump = new SyncPump(mail, (account, _) => account.Kind == null ? throw new MailException("unavailable") : Task.FromResult("secret of " + account.Id));
        await pump.Run([Google, graph, Imap, Pop, other, sample], () => Task.CompletedTask, default);
        That(calls.SequenceEqual([
            """sync {"op":"sync","accountId":"gmail-1","token":"secret of gmail-1"}""",
            """sync {"op":"sync","accountId":"graph-1","token":"secret of graph-1"}""",
            """syncStandard {"op":"syncStandard","accountId":"imap-1","appPassword":"secret of imap-1","background":false}""",
            """syncStandard {"op":"syncStandard","accountId":"pop3-1","appPassword":"secret of pop3-1","background":false}"""]), "Every mailbox uses its own call and its own secret");
        That(pump.Problem("jmap-1") == "unavailable" && pump.Problem("imap-1") == null, "An unknown provider is reported and gets no request");

        // After a refused app password the engine answers "unauthorized" without asking the server, until somebody signs in again.
        bool refused = true;
        await using var paused = new Mail(new Script().On("syncStandard", _ => refused ? throw new MailException("unauthorized") : new SyncPage(false, 0)));
        var waiting = new SyncPump(paused, (_, _) => Task.FromResult(Secret));
        await waiting.Run([Imap], () => Task.CompletedTask, default);
        That(waiting.Problem("imap-1") == "unauthorized", "The mailbox asks for a new sign-in");
        refused = false;
        await waiting.Run([Imap], () => Task.CompletedTask, default);
        That(waiting.Problem("imap-1") == "unauthorized", "It is not asked again right away");
        waiting.Request();
        await waiting.Run([Imap], () => Task.CompletedTask, default);
        That(waiting.Problem("imap-1") == null, "Signing in again continues at once");
    }
}
