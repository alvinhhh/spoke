using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Spoke.Desktop;

// Connecting an address that is not at Google or Microsoft. It signs in at its own two servers with an app password.
internal sealed partial class Workspace
{
    private bool CanConnect(Mail owner) =>
        !closing && !sample && opening.IsCompleted && ReferenceEquals(mail, owner);

    // The address decides what comes next: the browser, the servers, or the reason why Spoke cannot connect to its provider.
    private async Task ConnectOther()
    {
        if (sample) throw new MailException("unavailable");
        var owner = mail;
        if (!CanConnect(owner) || Removing()) return;
        var address = Input("Email address");
        address.IsSpellCheckEnabled = false;
        AutomationProperties.SetName(address, "Email address");
        address.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.EmailSmtpAddress) } };
        var note = DialogNote();
        var content = Column(12, address, note);
        content.MinWidth = DialogWidth;
        var form = new ContentDialog
        {
            Title = "Connect by email address", Content = content, PrimaryButtonText = "Continue", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        (string Email, MailSettings Found)? known = null;
        Accept(form, async () =>
        {
            var email = address.Text.Trim();
            var found = await MailSettings.Find(owner, email);
            if (!CanConnect(owner)) return;
            if (found.Browser && !Accounts.Configured(found.Provider!.Value)) throw new MailException("unregistered");
            known = (email, found);
        }, problem => Say(note, Explain(problem), InfoBarSeverity.Error));
        if (await Show(form) != ContentDialogResult.Primary || !CanConnect(owner) || known is not var (typed, provider)) return;
        if (provider.Browser) await SignIn(provider.Provider!.Value, email: typed);
        else await ConnectServers(owner, provider.Settings ?? MailServerSettings.Blank(typed), pop3: provider.Pop3Settings);
    }

    // Google and Microsoft open the browser. The servers of any other mailbox are shown again first.
    private async Task SignInAgain(Account account)
    {
        var owner = mail;
        if (!CanConnect(owner)) return;
        if (!account.Standard) await SignIn(account.Kind ?? throw new MailException("unavailable"), account);
        else if (!Removing()) await ConnectServers(owner, await Connection.Servers(owner, account), account);
    }

    // Incomplete servers are filled in first. Connecting starts only from the dialog that shows both of them.
    private async Task ConnectServers(Mail owner, MailServerSettings settings, Account? expected = null, MailServerSettings? pop3 = null)
    {
        var servers = new ServerForm(settings, pop3);
        bool edit = settings.Problem != null;
        while (CanConnect(owner))
        {
            if (edit)
            {
                if (await EditServers(servers) is not MailServerSettings edited || !CanConnect(owner)) return;
                settings = edited;
            }
            (var account, edit) = await ConfirmServers(owner, settings, expected);
            if (account != null) { await Connected(owner, account); return; }
            if (!edit) return;
        }
    }

    private async Task<MailServerSettings?> EditServers(ServerForm servers)
    {
        static ComboBox Options(string name, bool second, params string[] choices) => new()
        {
            Header = name, ItemsSource = choices, SelectedIndex = second ? 1 : 0
        };
        static TextBox Field(string name, string text)
        {
            var box = Input(name);
            (box.Text, box.IsSpellCheckEnabled) = (text, false);
            AutomationProperties.SetName(box, name);
            return box;
        }
        static TextBox Port(string name, string text)
        {
            var box = Field(name, text);
            box.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.Number) } };
            return box;
        }
        ServerEntry receive = servers.Incoming, send = servers.Outgoing;
        ComboBox type = Options("Incoming mail", servers.Provider == Provider.Pop3, "IMAP", "POP3"),
            security = Options("Incoming encryption", receive.StartTls, "TLS", "STARTTLS"),
            sendSecurity = Options("Outgoing encryption", send.StartTls, "TLS", "STARTTLS");
        TextBox host = Field("Incoming server", receive.Host), port = Port("Incoming port", receive.Port),
            user = Field("User name for incoming mail", receive.Username),
            sendHost = Field("Outgoing server", send.Host), sendPort = Port("Outgoing port", send.Port),
            sendUser = Field("User name for outgoing mail", send.Username);
        // Encryption changes on its own, together with a usual port. Everything else is taken over from the fields here.
        void Keep()
        {
            servers.Incoming = servers.Incoming with { Host = host.Text, Username = user.Text, Port = port.Text };
            servers.Outgoing = servers.Outgoing with { Host = sendHost.Text, Username = sendUser.Text, Port = sendPort.Text };
        }
        type.SelectionChanged += (_, _) =>
        {
            var next = type.SelectedIndex == 1 ? Provider.Pop3 : Provider.Imap;
            if (type.SelectedIndex < 0 || next == servers.Provider) return;
            Keep();
            servers.Provider = next;
            var entry = servers.Incoming;
            (host.Text, user.Text, port.Text) = (entry.Host, entry.Username, entry.Port);
            security.SelectedIndex = entry.StartTls ? 1 : 0;
        };
        security.SelectionChanged += (_, _) =>
        {
            if (security.SelectedIndex < 0 || security.SelectedIndex == 1 == servers.Incoming.StartTls) return;
            Keep();
            servers.EncryptIncoming(security.SelectedIndex == 1);
            port.Text = servers.Incoming.Port;
        };
        sendSecurity.SelectionChanged += (_, _) =>
        {
            if (sendSecurity.SelectedIndex < 0 || sendSecurity.SelectedIndex == 1 == servers.Outgoing.StartTls) return;
            Keep();
            servers.EncryptOutgoing(sendSecurity.SelectedIndex == 1);
            sendPort.Text = servers.Outgoing.Port;
        };
        var note = DialogNote();
        var content = Column(12, Line(type, security, port), host, user, Line(sendSecurity, sendPort), sendHost, sendUser, note);
        content.MinWidth = DialogWidth;
        var form = new ContentDialog
        {
            Title = "Servers for " + servers.Settings.Email, Content = content, PrimaryButtonText = "Continue", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        MailServerSettings? edited = null;
        Accept(form, () =>
        {
            Keep();
            var next = servers.Settings;
            if (next.Problem is string problem) throw new MailException(problem);
            edited = next;
            return Task.CompletedTask;
        }, problem =>
        {
            Say(note, servers.Settings.PortProblem ?? Explain(problem), InfoBarSeverity.Error);
            note.StartBringIntoView();
        });
        return await Show(form) == ContentDialogResult.Primary ? edited : null;
    }

    // Shows where the app password goes and connects only when told to. Problems leave the dialog open, with the password still in it.
    // A different confirmation starts with an empty field, even after a minor edit.
    private async Task<(Account? Account, bool Edit)> ConfirmServers(Mail owner, MailServerSettings settings, Account? expected)
    {
        var servers = settings.Destinations;
        var places = Column(8, servers.Select(s => Column(0, Theme.Text(s.Server), Theme.Text(s.User, Theme.Secondary))).ToArray());
        var password = new PasswordBox { Header = "App password" };
        // The focus starts in this field, so a screen reader names both servers and user names there.
        AutomationProperties.SetHelpText(password, string.Join(" ", servers.Select(s => $"{s.Server}. {s.User}.")));
        var note = DialogNote();
        var content = Column(12, Theme.Text("Check both server names. Each receives the same app password."), places, password,
            Theme.Text("Create an app password in your provider’s security settings.", Theme.Secondary),
            Theme.Text(settings.Provider == Provider.Pop3 ? "Drafts and changes such as archiving stay on this device."
                : "Changes such as archiving also reach the provider. Drafts stay on this device.", Theme.Secondary), note);
        content.MinWidth = DialogWidth;
        var window = new ContentDialog
        {
            Title = (expected == null ? "Connect " : "Sign in to ") + settings.Email, Content = content, PrimaryButtonText = "Connect",
            IsPrimaryButtonEnabled = false,
            // A mailbox belongs to its servers, so signing in again keeps them.
            SecondaryButtonText = expected == null ? "Edit servers" : "", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        Task? submission = null;
        CancellationTokenSource? active = null;
        Account? connected = null;
        bool dismissed = false;
        void Dismiss()
        {
            if (connected != null || dismissed) return;
            dismissed = true;
            active?.Cancel();
        }
        void UpdateConnect() => window.IsPrimaryButtonEnabled = !dismissed && active == null
            && connected == null && !string.IsNullOrWhiteSpace(password.Password);
        password.PasswordChanged += (_, _) => UpdateConnect();
        // Cancel before the closing animation. Hide on success has already set connected.
        window.Closing += (_, _) => Dismiss();
        window.PrimaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            if (dismissed || active != null || !window.IsPrimaryButtonEnabled || !CanConnect(owner)) return;
            submission = Submit(password.Password.Trim());
        };

        async Task Submit(string secret)
        {
            bool typing = password.FocusState != FocusState.Unfocused;
            var source = active = login.Start();
            password.IsEnabled = window.IsSecondaryButtonEnabled = false;
            UpdateConnect();
            try
            {
                Say(note, "Signing in at both servers…");
                online.Cancel();
                try { await signing; } catch (Exception) { }
                source.Token.ThrowIfCancellationRequested();
                if (!CanConnect(owner)) return;
                var attempt = auth.Connect(settings, secret, expected, source.Token);
                signing = attempt;
                var account = await attempt;
                source.Token.ThrowIfCancellationRequested();
                if (dismissed || !ReferenceEquals(owner, mail)) return;
                connected = account;
                window.Hide();
            }
            catch (OperationCanceledException) { if (!dismissed) Say(note, "Sign-in canceled."); }
            catch (Exception problem) { if (!dismissed) Say(note, Explain(problem), InfoBarSeverity.Error); }
            finally
            {
                active = null;
                login.Finish(source);
                if (!dismissed && connected == null && dialog == window)
                {
                    password.IsEnabled = window.IsSecondaryButtonEnabled = true;
                    UpdateConnect();
                    if (typing) password.Focus(FocusState.Programmatic);
                }
            }
        }

        ContentDialogResult result;
        try { result = await Show(window); }
        finally
        {
            Dismiss();
            password.Password = "";
            // A late response may still need to remove a newly registered account.
            if (submission is { IsCompleted: false })
            {
                const string canceling = "Canceling sign-in…";
                if (CanConnect(owner)) Notify(canceling, until: long.MaxValue);
                try { await submission; }
                finally
                {
                    if (owner == mail && notice.Message == canceling) notice.IsOpen = false;
                }
            }
            else if (submission != null) await submission;
        }
        return (connected, result == ContentDialogResult.Secondary);
    }
}
