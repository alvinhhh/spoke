using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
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
        const string label = "Email address";
        var address = new TextBox { IsSpellCheckEnabled = false };
        AutomationProperties.SetName(address, label);
        address.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.EmailSmtpAddress) } };
        var note = DialogNote();
        var content = Column(12, address, note);
        content.MinWidth = Math.Min(DialogWidth, 360);
        var form = new ContentDialog
        {
            Title = label, Content = content, PrimaryButtonText = "Continue", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary, IsPrimaryButtonEnabled = false
        };
        form.Opened += (_, _) => address.Focus(FocusState.Programmatic);
        string? rejectedAddress = null;
        address.TextChanged += (_, _) =>
        {
            if (address.Text != rejectedAddress) note.IsOpen = false;
            form.IsPrimaryButtonEnabled = !string.IsNullOrWhiteSpace(address.Text);
        };
        (string Email, MailSettings Found)? known = null;
        Accept(form, async () =>
        {
            var email = address.Text.Trim();
            if (email.Length == 0) throw new MailException("address");
            // Keep the visible address in sync with the lookup until the dialog closes or the user can retry.
            address.IsReadOnly = true;
            var found = await MailSettings.Find(owner, email);
            if (!CanConnect(owner)) return;
            if (found.Browser && !Accounts.Configured(found.Provider!.Value)) throw new MailException("unregistered");
            known = (email, found);
        }, problem =>
        {
            rejectedAddress = address.Text;
            address.IsReadOnly = false;
            ServerError(form, note, address, Explain(problem));
        });
        if (await Show(form, setup: true) != ContentDialogResult.Primary || !CanConnect(owner) || known is not var (typed, provider)) return;
        if (provider.Browser) await SignIn(provider.Provider!.Value, email: typed);
        else await ConnectServers(owner, provider.Settings ?? MailServerSettings.Blank(typed), pop3: provider.Pop3Settings);
    }

    private void ServerError(ContentDialog form, InfoBar note, TextBox field, string message, Button? action = null, bool selectValue = false)
    {
        if (closing || dialog != form) return;
        Say(note, message, InfoBarSeverity.Error, action);
        // Wait for the primary button's deferral before returning focus to the field.
        form.DispatcherQueue.TryEnqueue(() =>
        {
            if (closing || dialog != form || !note.IsOpen) return;
            note.UpdateLayout();
            if (field.Focus(FocusState.Programmatic) && selectValue)
            {
                field.SelectAll();
                // The error can shrink the viewport even when focus never left the field.
                field.StartBringIntoView();
            }
        });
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
        if (!CanConnect(owner)) return;
        bool preferSeparate = expected != null && await auth.PreferSeparatePasswords(expected, work.Token);
        var servers = new ServerForm(settings, pop3);
        bool edit = settings.Problem != null;
        while (CanConnect(owner) && !Removing())
        {
            if (edit)
            {
                if (await EditServers(servers) is not MailServerSettings edited || !CanConnect(owner)) return;
                settings = edited;
            }
            (var account, edit, preferSeparate) = await ConfirmServers(owner, settings, expected, preferSeparate);
            if (account != null) { await Connected(owner, account); return; }
            if (!edit) return;
        }
    }

    private static TextBlock ServerText(string text, string style = Theme.Body)
    {
        var block = Theme.Text(text, style);
        block.TextWrapping = TextWrapping.Wrap;
        return block;
    }

    // Scroll the address with the fields so even a long title leaves room for the buttons.
    private async Task<ContentDialogResult> ShowServerDialog(ContentDialog form, string title, FrameworkElement content, InfoBar note)
    {
        AutomationProperties.SetName(form, title);
        var view = new ScrollViewer
        {
            Content = Column(12, ServerText(title, Theme.Heading), content),
            HorizontalContentAlignment = HorizontalAlignment.Stretch, IsTabStop = false,
            // The scroll bar sits in the dialog's own padding, so the fields end in line with the buttons.
            Padding = new(0, 0, 12, 0), Margin = new(0, 0, -12, 0)
        };
        // A validation error or a failed sign-in must remain visible even
        // if the password field regains focus and scrolls back into view.
        var body = Column(0, view, note);
        form.Content = body;
        void Fit()
        {
            view.MinWidth = DialogWidth + view.Padding.Right;
            // The dialog is centered. Reserve the caption buttons' height on both sides, plus padding and the command row.
            double margins = 2 * (titleBar.Height + 8);
            double chrome = 132 + 32 * (display.TextScaleFactor - 1);
            body.Spacing = note.IsOpen ? 12 : 0;
            double feedback = note.IsOpen ? note.ActualHeight + body.Spacing : 0;
            view.MaxHeight = Math.Max(96, root.ActualHeight - margins - chrome - feedback);
        }
        void Resized(object sender, SizeChangedEventArgs e) => Fit();
        // On first launch the dialog is part of the page. WinUI can restore its shadow after opening, so keep every step flat.
        void Flatten(object? sender, object e)
        {
            if (stage.Children.Contains(form) && TemplatePart(form, "BackgroundElement") is { Shadow: not null } surface) surface.Shadow = null;
        }
        Fit();
        form.LayoutUpdated += Flatten;
        root.SizeChanged += Resized;
        note.SizeChanged += Resized;
        try { return await Show(form, setup: true); }
        finally
        {
            form.LayoutUpdated -= Flatten;
            root.SizeChanged -= Resized;
            note.SizeChanged -= Resized;
        }
    }

    // Keep the same controls and tab order when a pair needs two rows.
    private Grid ServerPair(FrameworkElement first, FrameworkElement second, double gap, double minimum, double ratio = 1)
    {
        var grid = new Grid { ColumnSpacing = gap, RowSpacing = gap };
        grid.ColumnDefinitions.Add(new() { Width = new(ratio, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Place(grid, first, 0, 0, 2);
        Place(grid, second, 1, 0, 2);
        grid.SizeChanged += (_, e) =>
        {
            bool across = e.NewSize.Width >= minimum * display.TextScaleFactor;
            if (across == (Grid.GetColumn(second) == 1)) return;
            Grid.SetColumnSpan(first, across ? 1 : 2);
            Grid.SetColumnSpan(second, across ? 1 : 2);
            Grid.SetColumn(second, across ? 1 : 0);
            Grid.SetRow(second, across ? 0 : 1);
            grid.RowSpacing = across ? 0 : gap;
        };
        return grid;
    }

    private async Task<MailServerSettings?> EditServers(ServerForm servers)
    {
        static ComboBox Options(string name, string? label, bool second, params string[] choices)
        {
            var box = new ComboBox
            {
                Header = label, ItemsSource = choices, SelectedIndex = second ? 1 : 0, HorizontalAlignment = HorizontalAlignment.Stretch
            };
            AutomationProperties.SetName(box, name);
            return box;
        }
        static TextBox Field(string name, string label, string text)
        {
            var box = Input(label);
            (box.Text, box.IsSpellCheckEnabled) = (text, false);
            AutomationProperties.SetName(box, name);
            return box;
        }
        static TextBox Port(string name, string text)
        {
            var box = Field(name, "Port", text);
            box.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.Number) } };
            return box;
        }
        ServerEntry receive = servers.Incoming, send = servers.Outgoing;
        ComboBox type = Options("Incoming mail", null, servers.Provider == Provider.Pop3, "IMAP", "POP3"),
            security = Options("Incoming encryption", "Encryption", receive.StartTls, "TLS", "STARTTLS"),
            sendSecurity = Options("Outgoing encryption", "Encryption", send.StartTls, "TLS", "STARTTLS");
        TextBox host = Field("Incoming server", "Server", receive.Host), port = Port("Incoming port", receive.Port),
            user = Field("User name for incoming mail", "User name", receive.Username),
            sendHost = Field("Outgoing server", "Server", send.Host), sendPort = Port("Outgoing port", send.Port),
            sendUser = Field("User name for outgoing mail", "User name", send.Username);
        var note = DialogNote();
        TextBox? invalid = null;
        string? rejected = null;
        ComboBox? mismatch = null;
        void ClearProblem()
        {
            if (invalid == null) return;
            if (invalid.Header is TextBlock label) invalid.Header = label.Text;
            AutomationProperties.SetHelpText(invalid, "");
            if (mismatch?.Header is TextBlock mode) mismatch.Header = mode.Text;
            invalid = null;
            rejected = null;
            mismatch = null;
            note.IsOpen = false;
        }
        // Enter can validate the final keystroke before WinUI delivers its TextChanged event.
        foreach (var field in new[] { host, port, user, sendHost, sendPort, sendUser })
            field.TextChanged += (_, _) => { if (field == invalid && field.Text != rejected) ClearProblem(); };
        // A port never changes the encryption by itself. This button does, and names the mode it selects.
        static Button ModeButton(ComboBox encryption, string mail)
        {
            int other = 1 - encryption.SelectedIndex;
            var label = other == 1 ? "Use STARTTLS" : "Use TLS";
            var button = new Button { Content = label };
            AutomationProperties.SetName(button, $"{label} for {mail} mail");
            button.Click += (_, _) =>
            {
                // The change closes the error with this button in it. Move the focus first.
                encryption.Focus(FocusState.Programmatic);
                encryption.SelectedIndex = other;
            };
            return button;
        }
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
            // A protocol change can fix the encryption even if both ports read 995.
            if (mismatch == security && !entry.StartTls) ClearProblem();
        };
        security.SelectionChanged += (_, _) =>
        {
            if (security.SelectedIndex < 0 || security.SelectedIndex == 1 == servers.Incoming.StartTls) return;
            Keep();
            servers.EncryptIncoming(security.SelectedIndex == 1);
            if (port.Text != servers.Incoming.Port) port.Text = servers.Incoming.Port;
            if (mismatch == security) ClearProblem();
        };
        sendSecurity.SelectionChanged += (_, _) =>
        {
            if (sendSecurity.SelectedIndex < 0 || sendSecurity.SelectedIndex == 1 == servers.Outgoing.StartTls) return;
            Keep();
            servers.EncryptOutgoing(sendSecurity.SelectedIndex == 1);
            if (sendPort.Text != servers.Outgoing.Port) sendPort.Text = servers.Outgoing.Port;
            if (mismatch == sendSecurity) ClearProblem();
        };
        StackPanel Section(string name, FrameworkElement protocol, TextBox server, ComboBox encryption, TextBox number, TextBox username)
        {
            var heading = Theme.Text(name, Theme.Strong);
            heading.VerticalAlignment = protocol.VerticalAlignment = VerticalAlignment.Center;
            var line = Line(heading, protocol);
            line.VerticalAlignment = VerticalAlignment.Center;
            var header = new Grid { MinHeight = 32, Children = { line } };
            return Column(8, header, server, ServerPair(encryption, number, 10, 224, 1.4), username);
        }
        var incoming = Section("Incoming mail", type, host, security, port, user);
        var outgoing = Section("Outgoing mail", Theme.Text("SMTP", Theme.Secondary), sendHost, sendSecurity, sendPort, sendUser);
        var content = ServerPair(incoming, outgoing, 24, 472);
        var form = new ContentDialog
        {
            PrimaryButtonText = "Continue", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        form.Opened += (_, _) => host.Focus(FocusState.Programmatic);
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
            var next = servers.Settings;
            ClearProblem();
            // ServerEntry maps invalid numbers to zero. PortProblem reports these before encryption mismatches.
            var code = (problem as MailException)?.Code;
            invalid = code switch
            {
                "serverInvalid" when next.IncomingPort == 0 => port,
                "serverInvalid" when next.SmtpPort == 0 => sendPort,
                "serverInvalid" => next.IncomingStartTls && next.IncomingPort is 993 or 995 ? port : sendPort,
                "serverUsers" => string.IsNullOrWhiteSpace(next.Username) ? user : sendUser,
                "serverNames" => Uri.CheckHostName(next.IncomingHost) == UriHostNameType.Unknown ? host : sendHost,
                _ => host
            };
            var message = code switch
            {
                "serverNames" => invalid == host
                    ? "Enter the incoming server name without a URL prefix or port."
                    : "Enter the outgoing server name without a URL prefix or port.",
                "serverInvalid" => next.PortProblem ?? Explain(problem),
                _ => Explain(problem)
            };
            rejected = invalid.Text;
            if (invalid.Header is string label) invalid.Header = ServerText(label, "InvalidFieldLabel");
            if (code == "serverInvalid" && next.IncomingPort != 0 && next.SmtpPort != 0 && next.PortProblem != null)
            {
                mismatch = invalid == port ? security : sendSecurity;
                if (mismatch.Header is string mode) mismatch.Header = ServerText(mode, "InvalidFieldLabel");
            }
            AutomationProperties.SetHelpText(invalid, message);
            ServerError(form, note, invalid, message,
                mismatch == null ? null : ModeButton(mismatch, mismatch == security ? "incoming" : "outgoing"),
                selectValue: true);
        });
        var result = await ShowServerDialog(form, "Servers for " + servers.Settings.Email, content, note);
        return result == ContentDialogResult.Primary ? edited : null;
    }

    // Shows where each app password goes and connects only when told to. Credentials are cleared after every attempt or edit.
    private async Task<(Account? Account, bool Edit, bool Separate)> ConfirmServers(Mail owner, MailServerSettings settings, Account? expected, bool preferSeparate)
    {
        var servers = settings.Destinations;
        var sharedUser = settings.Username == settings.SmtpUsername;
        StackPanel Destination(string direction, string endpoint, string user)
        {
            var label = ServerText(direction, Theme.Secondary);
            AutomationProperties.SetHeadingLevel(label, AutomationHeadingLevel.Level2);
            var address = ServerText(endpoint);
            address.FontWeight = FontWeights.SemiBold;
            var row = Column(2, label, address);
            if (!sharedUser) row.Children.Add(ServerText(user, Theme.Secondary));
            return row;
        }
        var places = Column(10,
            Destination("Incoming mail", settings.IncomingText, servers[0].User),
            Destination("Outgoing mail", settings.OutgoingText, servers[1].User));
        if (sharedUser) places.Children.Add(ServerText("User name for both servers: " + settings.Username, Theme.Secondary));
        // A mailbox belongs to its servers, so signing in again keeps them.
        var edit = expected == null ? new Button { Content = "Edit servers", VerticalAlignment = VerticalAlignment.Top } : null;
        FrameworkElement summary = places;
        if (edit != null)
        {
            var pair = ServerPair(places, edit, 12, 440, 3);
            pair.SizeChanged += (_, _) =>
                edit.HorizontalAlignment = Grid.GetColumn(edit) == 1 ? HorizontalAlignment.Right : HorizontalAlignment.Left;
            summary = pair;
        }
        var password = new PasswordBox();
        var separatePassword = new CheckBox
        {
            Content = ServerText("Use a different password for SMTP"), MinHeight = 32, Padding = new(8, 4, 0, 4), IsChecked = preferSeparate
        };
        AutomationProperties.SetName(separatePassword, "Use a different password for SMTP");
        var outgoingPassword = new PasswordBox { Header = "SMTP app password" };
        AutomationProperties.SetName(outgoingPassword, "SMTP app password");
        // The focus starts in this field, so a screen reader names both servers and user names there.
        var destinations = string.Join(" ", servers.Select(s => $"{s.Server}. {s.User}."));
        var guidance = ServerText("", Theme.Secondary);
        var note = DialogNote();
        var content = Column(16, summary, Column(8, separatePassword, password, outgoingPassword, guidance),
            ServerText(settings.Provider == Provider.Pop3 ? "Drafts and mailbox changes stay on this device."
                : "Mailbox changes sync with the server. Drafts stay on this device.", Theme.Secondary));
        var title = (expected == null ? "Connect " : "Sign in to ") + settings.Email;
        var window = new ContentDialog
        {
            PrimaryButtonText = "Connect", IsPrimaryButtonEnabled = false, CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        Task? submission = null;
        CancellationTokenSource? active = null;
        Account? connected = null;
        bool dismissed = false, editing = false;
        void ClearPasswords()
        {
            password.Password = "";
            outgoingPassword.Password = "";
        }
        void Dismiss()
        {
            if (connected != null || dismissed) return;
            dismissed = true;
            active?.Cancel();
            ClearPasswords();
            UpdateConnect();
        }
        void UpdateConnect() => window.IsPrimaryButtonEnabled = !dismissed && active == null
            && connected == null && !string.IsNullOrWhiteSpace(password.Password)
            && (separatePassword.IsChecked != true || !string.IsNullOrWhiteSpace(outgoingPassword.Password));
        password.PasswordChanged += (_, _) => UpdateConnect();
        outgoingPassword.PasswordChanged += (_, _) => UpdateConnect();
        void ShowPasswordMode()
        {
            bool separate = separatePassword.IsChecked == true;
            var routing = separate ? "Each server receives only its own password." : "Both servers receive the same password.";
            guidance.Text = routing + " Create an app password in your provider’s security settings.";
            var label = !separate ? "App password" : settings.Provider == Provider.Pop3 ? "POP3 app password" : "IMAP app password";
            password.Header = label;
            AutomationProperties.SetName(password, label);
            AutomationProperties.SetHelpText(password, routing + " " + destinations);
            AutomationProperties.SetHelpText(outgoingPassword, routing + " " + destinations);
            outgoingPassword.Visibility = separate ? Visibility.Visible : Visibility.Collapsed;
            outgoingPassword.IsEnabled = separate && !dismissed && active == null;
            UpdateConnect();
        }
        ShowPasswordMode();
        void ChangePasswordMode(object sender, RoutedEventArgs e)
        {
            active?.Cancel();
            ClearPasswords();
            ShowPasswordMode();
        }
        separatePassword.Checked += ChangePasswordMode;
        separatePassword.Unchecked += ChangePasswordMode;
        if (edit != null) edit.Click += (_, _) =>
        {
            if (dismissed || active != null || connected != null) return;
            editing = true;
            // Clears both passwords before the dialog starts to close.
            Dismiss();
            window.Hide();
        };
        window.Opened += (_, _) => password.Focus(FocusState.Programmatic);
        // Cancel before the closing animation. Hide on success has already set connected.
        window.Closing += (_, _) => Dismiss();
        window.PrimaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            if (dismissed || active != null || !window.IsPrimaryButtonEnabled || !CanConnect(owner)) return;
            submission = Submit(password.Password.Trim(), separatePassword.IsChecked == true ? outgoingPassword.Password.Trim() : null);
        };

        async Task Submit(string secret, string? outgoingSecret)
        {
            var source = active = login.Start();
            password.IsEnabled = outgoingPassword.IsEnabled = separatePassword.IsEnabled = false;
            if (edit != null) edit.IsEnabled = false;
            ClearPasswords();
            UpdateConnect();
            try
            {
                Say(note, "Signing in at both servers…");
                online.Cancel();
                try { await signing; } catch (Exception) { }
                source.Token.ThrowIfCancellationRequested();
                if (dismissed || !CanConnect(owner)) return;
                var attempt = auth.Connect(settings, secret, expected, source.Token, outgoingSecret);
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
                secret = "";
                outgoingSecret = null;
                ClearPasswords();
                active = null;
                login.Finish(source);
                if (!dismissed && connected == null && dialog == window)
                {
                    password.IsEnabled = separatePassword.IsEnabled = true;
                    if (edit != null) edit.IsEnabled = true;
                    outgoingPassword.IsEnabled = separatePassword.IsChecked == true;
                    UpdateConnect();
                    password.Focus(FocusState.Programmatic);
                }
            }
        }

        try { await ShowServerDialog(window, title, content, note); }
        finally
        {
            Dismiss();
            ClearPasswords();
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
        return (connected, editing, separatePassword.IsChecked == true);
    }
}
