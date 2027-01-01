using System.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private static readonly (string Id, string Label)[] ModelProviders =
    [
        ("openai", "OpenAI"), ("anthropic", "Anthropic"), ("gemini", "Gemini"), ("mistral", "Mistral"),
        ("xai", "xAI"), ("deepseek", "DeepSeek"), ("ollama", "Ollama"), ("lmStudio", "LM Studio"),
        ("openaiCompatible", "OpenAI-compatible"), ("anthropicCompatible", "Anthropic-compatible")
    ];

    private static string ProviderName(ModelEndpoint endpoint) => ModelProviders.Single(p => p.Id == endpoint.Provider).Label;

    // The service that the user approves. A compatible server has only its address for a name.
    private static string ServiceName(ModelEndpoint endpoint) => endpoint.Provider is "openaiCompatible" or "anthropicCompatible"
        ? new Uri(endpoint.BaseUrl!).Authority : ProviderName(endpoint);

    private static string ModelServer(Account account) => "Model provider";
    private static string AskModelLabel(Account account) => "Ask a model";

    private static string ModelError(Exception problem, Account account) => problem is MailException e ? e.Code switch
    {
        "cloudModel" => "This is a cloud model. Choose one that runs on this PC.",
        "denied" when !account.Sample => "The model request was refused. Check the provider and API key in Settings.",
        "unauthorized" => "Check the provider’s API key in Settings.",
        "invalid" => "Check the model, API base and text length. A model can also return unusable text.",
        "conflict" or "changed" => "The draft, conversation or model provider changed, or the review expired. Start a new preview.",
        "denied" => "Check the model permissions and sample mailbox settings.",
        "offline" => "Couldn’t reach the model provider. Check its address and connection.",
        "rateLimited" => "The model provider has reached its request limit. Try again later.",
        _ => "The model request couldn’t finish. Check the provider and model in Settings."
    } : Explain(problem);

    private static TextBlock ModelText(string text)
    {
        var block = Theme.Text(text);
        block.TextWrapping = TextWrapping.Wrap;
        block.IsTextSelectionEnabled = true;
        block.TextTrimming = TextTrimming.None;
        return block;
    }

    private ScrollViewer ModelPage(StackPanel content) => new()
    {
        Content = content, Padding = new(0, 0, 12, 0), MinWidth = DialogWidth,
        MaxHeight = Math.Clamp(root.ActualHeight - 260, 160, 540)
    };

    private static StackPanel Destination(Account account, ModelEndpoint endpoint, bool loopback)
    {
        var content = Column(8, ModelText(account.Email), Theme.Text(ProviderName(endpoint), Theme.Strong), ModelText(endpoint.BaseUrl!));
        if (endpoint.Model.Length > 0) content.Children.Add(ModelText("Model · " + endpoint.Model));
        content.Children.Add(Theme.Text(loopback
            ? "The first connection is to this PC. The server can forward text to the cloud and incur charges."
            : account.Sample ? "This server can process text in the cloud and charge for requests."
            : "Text you approve leaves this PC. The service can keep it and charge for requests."));
        return content;
    }

    private async Task<ContentDialogResult> ShowModelDialog(ContentDialog form, CancellationToken session)
    {
        session.ThrowIfCancellationRequested();
        using var registration = session.Register(() => { if (dialog == form) form.Hide(); });
        return await Show(form);
    }

    // Each dialog starts unchecked, including for loopback. Only a deliberate primary action grants approval.
    // Share says what a server outside this PC receives from a connected mailbox.
    private async Task<ModelApproval?> ApproveModel(Account account, bool loopback, string share, string title, string action,
        StackPanel content, CancellationToken session = default, string charges = "Accept possible charges", string? gmailNotice = null)
    {
        var permission = Theme.Text(account.Sample ? "Allow possible cloud processing"
            : loopback ? "The model runs on this PC with cloud forwarding off" : share);
        permission.TextWrapping = TextWrapping.Wrap;
        var cloud = new CheckBox { Content = permission };
        var cost = Theme.Text(charges);
        cost.TextWrapping = TextWrapping.Wrap;
        var billing = new CheckBox { Content = cost };
        content.Children.Add(cloud);
        content.Children.Add(billing);
        CheckBox? noTraining = null;
        if (gmailNotice != null && !loopback && ModelEndpoint.GmailDirectOnly(account))
        {
            noTraining = TrainingConfirmation();
            content.Children.Add(Theme.Text(gmailNotice));
            content.Children.Add(noTraining);
        }
        var form = new ContentDialog
        {
            Title = title, Content = ModelPage(content), PrimaryButtonText = action, IsPrimaryButtonEnabled = false,
            CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
        };
        cloud.Click += Change;
        billing.Click += Change;
        if (noTraining != null) noTraining.Click += Change;
        void Change(object sender, RoutedEventArgs args) => form.IsPrimaryButtonEnabled =
            cloud.IsChecked == true && billing.IsChecked == true && (noTraining == null || noTraining.IsChecked == true);
        if (await ShowModelDialog(form, session) != ContentDialogResult.Primary || closing || session.IsCancellationRequested) return null;
        return new(cloud.IsChecked == true, billing.IsChecked == true, noTraining?.IsChecked == true);
    }

    private static CheckBox TrainingConfirmation()
    {
        var label = Theme.Text("This account keeps Gmail text out of training");
        label.TextWrapping = TextWrapping.Wrap;
        return new CheckBox { Content = label };
    }

    private readonly QuerySlot endpointSettings = new();
    private async Task<Grid> EndpointSetting(Account account)
    {
        var owner = mail;
        var client = owner.Models(account, vault);
        bool gmail = ModelEndpoint.GmailDirectOnly(account);
        var summary = account.Sample ? "Off" : gmail ? "Off. Use OpenAI, Anthropic or a model on this PC."
            : "Off. Write with a cloud service or a server on this PC.";
        var title = ModelServer(account);
        try
        {
            var saved = await client.Status();
            if (!saved.Eligible) summary = "Set up this provider again or disconnect it.";
            else if (saved.Endpoint is ModelEndpoint endpoint)
                summary = $"{ProviderName(endpoint)} · {endpoint.Model}\n{endpoint.BaseUrl}";
        }
        catch (MailException) { summary = "Unavailable"; }
        return Setting(title, summary, Action("Manage", $"Manage {title.ToLowerInvariant()} for {account.Email}", Manage));

        async Task Manage()
        {
            if (dialog != null || settings.Content is not FrameworkElement page || !modelChange.IsCompleted || owner != mail) return;
            var scope = AccountId;
            // Another mailbox can be opened while the first status read is still pending.
            var session = endpointSettings.Start();
            bool Current() => endpointSettings.Active(session) && !closing && !MailShown &&
                owner == mail && ReferenceEquals(settings.Content, page) && AccountId == scope && accounts.Contains(account);
            void Left(object sender, RoutedEventArgs args) => session.Cancel();
            page.Unloaded += Left;
            try
            {
                using var storeChanged = work.Token.Register(session.Cancel);
                if (!Current() || !await ConfigureModel(account, client, Current, session.Token) || !Current()) return;
            }
            catch (Exception problem) when (problem is not (OperationCanceledException or ObjectDisposedException))
            {
                if (!Current()) return;
                Notify(ModelError(problem, account), InfoBarSeverity.Error);
            }
            finally
            {
                page.Unloaded -= Left;
                endpointSettings.Finish(session);
            }
            await ShowSettings();
        }
    }

    private Task modelChange = Task.CompletedTask;
    private async Task<bool> ConfigureModel(Account account, Mail.Endpoints client, Func<bool> current, CancellationToken session)
    {
        var saved = await client.Status(session);
        var selected = saved.Enabled ? saved.Endpoint : null;
        var title = ModelServer(account);
        bool gmail = ModelEndpoint.GmailDirectOnly(account);
        var allowed = ModelEndpoint.ProvidersFor(account);
        (string Id, string Label)[] providers = [.. ModelProviders.Where(p => allowed.Contains(p.Id))];
        // Start with a server on this PC for real mail.
        var first = account.Sample ? providers[0].Id : "ollama";
        while (current())
        {
            var provider = new ComboBox
            {
                Header = "Provider", ItemsSource = providers.Select(p => p.Label).ToArray(),
                SelectedIndex = Array.FindIndex(providers, p => p.Id == (selected?.Provider ?? first)),
                HorizontalAlignment = HorizontalAlignment.Stretch
            };
            var url = Input("API base URL");
            if (!account.Sample) url.PlaceholderText = gmail ? "http://127.0.0.1:8080/v1" : "https://models.example.com/v1";
            var model = Input("Model ID");
            var note = DialogNote();
            model.IsSpellCheckEnabled = url.IsSpellCheckEnabled = false;
            string ProviderId() => providers[provider.SelectedIndex].Id;
            bool Custom() => ProviderId() is "openaiCompatible" or "anthropicCompatible";
            url.Visibility = Shown(Custom());
            if (Custom()) url.Text = selected!.BaseUrl ?? "";
            model.Text = selected?.Model ?? "";
            url.TextChanging += (_, _) => model.Text = "";
            provider.SelectionChanged += (_, _) =>
            {
                url.Visibility = Shown(Custom());
                model.Text = url.Text = "";
                note.IsOpen = false;
            };
            var content = Column(10, Theme.Text(account.Email), Theme.Text(account.Sample
                ? "Use fictional sample mail only. Enter API keys on the next screen."
                : gmail ? "Use OpenAI or Anthropic with training off. Custom servers must run on this PC with forwarding off."
                : "Cloud services receive the mail text you approve. For a server on this PC, turn off cloud forwarding. Spoke can’t check this."),
                provider, url, model, note);
            var form = new ContentDialog
            {
                Title = title, Content = ModelPage(content), PrimaryButtonText = "Review setup",
                SecondaryButtonText = "List models…", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
            };
            form.Opened += (_, _) =>
            {
                if (selected == null) provider.Focus(FocusState.Programmatic);
                else { model.Focus(FocusState.Programmatic); model.SelectAll(); }
            };
            bool disconnect = false;
            if (saved.Endpoint != null) content.Children.Add(Action("Disconnect…", Do(() => { disconnect = true; form.Hide(); })));
            EndpointStatus? target = null;
            // Inspect only the destination when requesting the list. Nothing typed here selects a provider yet.
            async Task Inspect(bool list)
            {
                target = null;
                if (Custom() && string.IsNullOrWhiteSpace(url.Text))
                {
                    Say(note, "Enter the API base URL.", InfoBarSeverity.Warning);
                    url.Focus(FocusState.Programmatic);
                    return;
                }
                if (!list && string.IsNullOrWhiteSpace(model.Text))
                {
                    Say(note, "Enter a model ID or choose List models.", InfoBarSeverity.Warning);
                    model.Focus(FocusState.Programmatic);
                    return;
                }
                var candidate = new ModelEndpoint(ProviderId(), Custom() ? url.Text.Trim() : null, list ? "" : model.Text.Trim());
                try { target = await client.Inspect(candidate, session); }
                catch (Exception e)
                {
                    if (!current()) return;
                    Say(note, e is not MailException problem ? Explain(e) : problem.Code == "cloudModel" ? ModelError(problem, account)
                        : !gmail ? Custom() ? "Check the model ID and API base. Remote servers require HTTPS." : "Check the model ID."
                        : Custom() ? "Check the model ID and API base. Use a server on this PC, such as http://127.0.0.1:8080/v1."
                        : "Check the model ID.", InfoBarSeverity.Error);
                    (Custom() ? url : model).Focus(FocusState.Programmatic);
                }
            }
            form.PrimaryButtonClick += async (_, e) =>
            {
                var wait = e.GetDeferral();
                try { await Inspect(false); e.Cancel = current() && target == null; }
                finally { wait.Complete(); }
            };
            form.SecondaryButtonClick += async (_, e) =>
            {
                var wait = e.GetDeferral();
                try { await Inspect(true); e.Cancel = current() && target == null; }
                finally { wait.Complete(); }
            };
            var result = await ShowModelDialog(form, session);
            if (!current()) return false;
            if (disconnect)
            {
                var confirm = new ContentDialog
                {
                    Title = $"Disconnect {title.ToLowerInvariant()}?", PrimaryButtonText = "Disconnect", CloseButtonText = "Cancel",
                    DefaultButton = ContentDialogButton.Close, Content = Column(8, ModelAddress(account, saved.Endpoint!),
                        Theme.Text("Remove this provider and its saved key from this mailbox?"))
                };
                if (await ShowModelDialog(confirm, session) != ContentDialogResult.Primary || !current()) return false;
                await (modelChange = client.Disconnect(saved));
                return true;
            }
            if (result == ContentDialogResult.None || target?.Endpoint == null) return false;
            bool listing = result == ContentDialogResult.Secondary;
            var review = Destination(account, target.Endpoint, target.Loopback);
            review.Children.Add(Theme.Text(listing
                ? "Request model names once. No mail is sent. A key entered here is used only for this request."
                : account.Sample ? "Save this provider and key for sample mail. Each request needs separate approval."
                : "Save this provider for this mailbox only. Each request needs separate approval."));
            var same = saved.Enabled && saved.EndpointId == target.EndpointId;
            var password = new PasswordBox { Header = same ? "API key (blank uses the saved key, if any)" :
                target.Loopback ? "API key (optional)" : "API key" };
            review.Children.Add(password);
            var clear = new CheckBox { Content = "Remove saved key" };
            clear.Click += (_, _) =>
            {
                password.IsEnabled = clear.IsChecked != true;
                if (!password.IsEnabled) password.Password = "";
            };
            if (same && target.Loopback && !listing) review.Children.Add(clear);
            byte[]? key;
            ModelApproval? approval;
            try
            {
                var service = ServiceName(target.Endpoint);
                approval = await ApproveModel(account, target.Loopback,
                    listing ? $"Request model names from {service}" : $"Allow {service} to process mail text I approve",
                    listing ? "Request model list?" : $"Save {title.ToLowerInvariant()}?", listing ? "List models" : "Save", review, session);
                if (approval == null || !current()) return false;
                key = clear.IsChecked == true ? [] : password.Password is { Length: > 0 } value ? Encoding.UTF8.GetBytes(value) : null;
            }
            finally { password.Password = ""; }
            if (!listing)
            {
                await (modelChange = client.Setup(saved, target, key, approval.Value));
                return true;
            }
            var models = await RequestModels(account, client, target, key, approval.Value, current, session);
            if (models == null || !current()) return false;
            if (models.Length == 0) { Notify("The server listed no models."); return false; }
            var choice = await ChooseEndpointModel(account, target.Endpoint, models, session);
            if (choice == null || !current()) return false;
            selected = target.Endpoint with { Model = choice };
        }
        return false;
    }

    private static TextBlock ModelAddress(Account account, ModelEndpoint endpoint) =>
        ModelText($"{account.Email} · {ProviderName(endpoint)}\n{endpoint.BaseUrl}");

    private async Task<string[]?> RequestModels(Account account, Mail.Endpoints client, EndpointStatus target, byte[]? key,
        ModelApproval approval, Func<bool> current, CancellationToken session)
    {
        CancellationTokenSource? pending = null;
        Task<string[]>? request = null;
        bool dismissed = false, finished = false;
        try
        {
            var progress = new ContentDialog
            {
                Title = "Requesting model list", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close,
                Content = Column(8, ModelAddress(account, target.Endpoint!), new ProgressBar { IsIndeterminate = true },
                    Theme.Text("Canceling can’t undo a request or charges."))
            };
            progress.Closing += (_, _) =>
            {
                dismissed = true;
                pending?.Cancel();
            };
            progress.Opened += async (_, _) =>
            {
                if (dismissed || dialog != progress) return;
                if (!current()) { progress.Hide(); return; }
                // The request can outlive the dialog. Keep its token source alive until the binding returns.
                using var cancel = CancellationTokenSource.CreateLinkedTokenSource(session);
                pending = cancel;
                request = client.Discover(target, key, approval, cancel.Token);
                try { await request; } catch (Exception) { } // Handled after the dialog closes.
                finally { pending = null; }
                if (dismissed || cancel.IsCancellationRequested || dialog != progress) return;
                finished = true;
                progress.Hide();
            };
            await ShowModelDialog(progress, session);
            if (!finished || request == null || !current()) return null;
            return await request;
        }
        finally
        {
            pending?.Cancel();
            // Discover takes ownership of the key only when the dialog opens.
            if (request == null && key != null) System.Security.Cryptography.CryptographicOperations.ZeroMemory(key);
        }
    }

    private async Task<string?> ChooseEndpointModel(Account account, ModelEndpoint endpoint, string[] models, CancellationToken session)
    {
        var filter = Input("Filter models");
        filter.IsSpellCheckEnabled = false;
        var list = new ListView { MaxHeight = 260, ItemsSource = models, SelectedIndex = 0 };
        AutomationProperties.SetName(list, "Available models");
        var empty = Theme.Text("No matching models.");
        empty.Visibility = Visibility.Collapsed;
        var form = new ContentDialog
        {
            Title = "Choose a model", DefaultButton = ContentDialogButton.Primary,
            PrimaryButtonText = "Use model ID", CloseButtonText = "Cancel",
            Content = ModelPage(Column(8, ModelAddress(account, endpoint), filter, list, empty,
                Theme.Text("Listed models may require additional access.")))
        };
        form.Opened += (_, _) => filter.Focus(FocusState.Programmatic);
        filter.TextChanging += (_, _) =>
        {
            var query = filter.Text.Trim();
            var matches = query.Length == 0 ? models : models.Where(m => m.Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();
            list.ItemsSource = matches;
            list.SelectedIndex = matches.Length == 0 ? -1 : 0;
            empty.Visibility = Shown(matches.Length == 0);
            form.IsPrimaryButtonEnabled = matches.Length > 0;
            if (matches.Length > 0) list.ScrollIntoView(matches[0]);
        };
        filter.KeyDown += (_, e) =>
        {
            if (e.Key != VirtualKey.Down || list.SelectedIndex < 0) return;
            list.UpdateLayout();
            if (list.ContainerFromIndex(list.SelectedIndex) is ListViewItem item) e.Handled = item.Focus(FocusState.Keyboard);
        };
        return await ShowModelDialog(form, session) == ContentDialogResult.Primary ? list.SelectedItem as string : null;
    }
}
