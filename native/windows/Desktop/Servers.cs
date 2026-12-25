using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Spoke.Desktop;

// Connecting an address that is not at Google or Microsoft. It signs in at its own two servers with an app password.
internal sealed partial class Workspace
{
    // The address decides what comes next: the browser, the servers, or the reason why Spoke cannot connect to its provider.
    private async Task ConnectOther()
    {
        if (sample) throw new MailException("unavailable");
        if (Removing()) return;
        var address = Input("Email address");
        address.IsSpellCheckEnabled = false;
        address.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.EmailSmtpAddress) } };
        var note = DialogNote();
        var content = Column(12, address, note);
        content.MinWidth = DialogWidth;
        var form = new ContentDialog
        {
            Title = "Connect another provider", Content = content, PrimaryButtonText = "Continue", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        (string Email, MailSettings Found)? known = null;
        Accept(form, async () =>
        {
            var email = address.Text.Trim();
            var found = await MailSettings.Find(mail, email);
            if (found.Browser && !Accounts.Configured(found.Provider!.Value)) throw new MailException("unregistered");
            known = (email, found);
        }, problem => Say(note, Explain(problem), InfoBarSeverity.Error));
        if (await Show(form) != ContentDialogResult.Primary || known is not var (typed, provider)) return;
        if (provider.Browser) await SignIn(provider.Provider!.Value, email: typed);
        else await ConnectServers(provider.Settings ?? MailServerSettings.Blank(typed));
    }

    // Google and Microsoft open the browser. The servers of any other mailbox are shown again first.
    private async Task SignInAgain(Account account)
    {
        if (!account.Standard) await SignIn(account.Kind ?? throw new MailException("unavailable"), account);
        else if (!Removing()) await ConnectServers(await Connection.Servers(mail, account), account);
    }

    // Incomplete servers are filled in first. Connecting starts only from the dialog that shows both of them.
    private async Task ConnectServers(MailServerSettings settings, Account? expected = null)
    {
        var password = "";
        bool edit = settings.Problem != null;
        while (!closing)
        {
            if (edit)
            {
                if (await EditServers(settings) is not MailServerSettings edited) return;
                settings = edited;
            }
            (var account, edit, password) = await ConfirmServers(settings, password, expected);
            if (account != null) { await Connected(account); return; }
            if (!edit) return;
        }
    }

    private async Task<MailServerSettings?> EditServers(MailServerSettings settings)
    {
        static ComboBox Options(string name, bool second, string one, string two) => new()
        {
            Header = name, ItemsSource = new[] { one, two }, SelectedIndex = second ? 1 : 0, HorizontalAlignment = HorizontalAlignment.Stretch
        };
        static TextBox Field(string name, string text)
        {
            var box = Input(name);
            (box.Text, box.IsSpellCheckEnabled) = (text, false);
            return box;
        }
        var type = Options("Incoming mail", settings.Provider == Provider.Pop3,
            $"IMAP, port {settings.Incoming(Provider.Imap).IncomingPort}, TLS", $"POP3, port {settings.Incoming(Provider.Pop3).IncomingPort}, TLS");
        var security = Options("Outgoing mail", settings.StartTls,
            $"SMTP, port {settings.Outgoing(false).SmtpPort}, TLS", $"SMTP, port {settings.Outgoing(true).SmtpPort}, STARTTLS");
        TextBox incoming = Field("Incoming server", settings.IncomingHost), user = Field("User name", settings.Username),
            outgoing = Field("Outgoing server", settings.SmtpHost), sender = Field("User name for outgoing mail", settings.SmtpUsername);
        var note = DialogNote();
        var content = Column(12, Theme.Text("Your provider lists these as its IMAP or POP3 and SMTP settings.", Theme.Secondary),
            type, incoming, user, security, outgoing, sender, note);
        content.MinWidth = DialogWidth;
        var form = new ContentDialog
        {
            Title = "Servers for " + settings.Email, Content = content, PrimaryButtonText = "Continue", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        MailServerSettings? edited = null;
        Accept(form, () =>
        {
            var next = settings.Incoming(type.SelectedIndex == 1 ? Provider.Pop3 : Provider.Imap).Outgoing(security.SelectedIndex == 1) with
            {
                IncomingHost = incoming.Text.Trim(), Username = user.Text.Trim(), SmtpHost = outgoing.Text.Trim(), SmtpUsername = sender.Text.Trim()
            };
            if (next.Problem is string problem) throw new MailException(problem);
            edited = next;
            return Task.CompletedTask;
        }, problem =>
        {
            Say(note, Explain(problem), InfoBarSeverity.Error);
            note.StartBringIntoView();
        });
        return await Show(form) == ContentDialogResult.Primary ? edited : null;
    }

    // Shows where the app password goes and connects only when told to. Problems leave the dialog open, with the password still in it.
    private async Task<(Account? Account, bool Edit, string Password)> ConfirmServers(MailServerSettings settings, string typed, Account? expected)
    {
        string incoming = "Incoming mail: " + settings.IncomingText, outgoing = "Outgoing mail: " + settings.OutgoingText;
        var password = new PasswordBox { Header = "App password", Password = typed };
        // The focus starts in this field, so a screen reader names both servers there.
        AutomationProperties.SetHelpText(password, $"{incoming}. {outgoing}.");
        var note = DialogNote();
        var content = Column(12, Theme.Text("Spoke signs in at these two servers. Check that both belong to your provider."),
            Column(0, Theme.Text(incoming), Theme.Text(outgoing)), password,
            Theme.Text("Create an app password in your provider’s security settings. Don’t use your main password.", Theme.Secondary),
            Theme.Text(settings.Provider == Provider.Pop3 ? "Drafts, and changes such as archiving, stay on this device."
                : "Changes such as archiving also reach the provider. Drafts stay on this device.", Theme.Secondary), note);
        content.MinWidth = DialogWidth;
        var window = new ContentDialog
        {
            Title = (expected == null ? "Connect " : "Sign in to ") + settings.Email, Content = content, PrimaryButtonText = "Connect",
            // A mailbox belongs to its servers, so signing in again keeps them.
            SecondaryButtonText = expected == null ? "Edit servers" : "", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        Task<Account>? attempt = null;
        bool busy = false;
        window.PrimaryButtonClick += async (_, e) =>
        {
            // The dialog stays until both servers have accepted. Its other buttons work meanwhile and end the attempt.
            e.Cancel = true;
            if (busy) return;
            busy = true;
            var source = login.Start();
            try
            {
                Say(note, "Signing in at both servers…");
                online.Cancel();
                try { await signing; } catch (Exception) { }
                source.Token.ThrowIfCancellationRequested();
                signing = attempt = auth.Connect(settings, password.Password.Trim(), expected, source.Token);
                await attempt;
                window.Hide();
            }
            catch (OperationCanceledException) { Say(note, "Sign-in canceled."); }
            catch (Exception problem) { Say(note, Explain(problem), InfoBarSeverity.Error); }
            finally
            {
                login.Finish(source);
                busy = false;
            }
        };
        var result = await Show(window);
        // One that already reached the engine takes its account out again.
        if (busy) login.Cancel();
        return (attempt is { IsCompletedSuccessfully: true } ? attempt.Result : null, result == ContentDialogResult.Secondary, password.Password);
    }
}
