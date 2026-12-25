using System.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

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

    private static string ModelError(Exception problem) => problem is MailException e ? e.Code switch
    {
        "unauthorized" => "Check the API key for this model endpoint in Settings.",
        "invalid" => "Check the model, API base and text length. A model can also return unusable text.",
        "conflict" or "changed" => "The draft, conversation or endpoint changed, or the review expired. Start a new preview.",
        "denied" => "Check the model permissions and sample mailbox settings.",
        "offline" => "Couldn’t reach the model endpoint. Check its address and connection.",
        "rateLimited" => "The model provider has reached its request limit. Try again later.",
        _ => "The model request couldn’t finish. Check the endpoint and model in Settings."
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
            : "This server can process text in the cloud and charge for requests."));
        return content;
    }

    // Each dialog starts unchecked, including for loopback. Only a deliberate primary action grants approval.
    private async Task<ModelApproval?> ApproveModel(string title, string action, StackPanel content)
    {
        var cloud = new CheckBox { Content = Theme.Text("Allow possible cloud processing") };
        var billing = new CheckBox { Content = Theme.Text("Accept possible charges") };
        content.Children.Add(cloud);
        content.Children.Add(billing);
        var form = new ContentDialog
        {
            Title = title, Content = ModelPage(content), PrimaryButtonText = action, IsPrimaryButtonEnabled = false,
            CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
        };
        cloud.Click += Change;
        billing.Click += Change;
        void Change(object sender, RoutedEventArgs args) => form.IsPrimaryButtonEnabled = cloud.IsChecked == true && billing.IsChecked == true;
        if (await Show(form) != ContentDialogResult.Primary || closing) return null;
        return new(cloud.IsChecked == true, billing.IsChecked == true);
    }

    private async Task<Grid> EndpointSetting(Account account)
    {
        var client = mail.Models(account, vault);
        var summary = "Off";
        try
        {
            if ((await client.Status()).Endpoint is ModelEndpoint endpoint)
                summary = $"{ProviderName(endpoint)} · {endpoint.Model}\n{endpoint.BaseUrl}";
        }
        catch (MailException) { summary = "Unavailable"; }
        return Setting("Model endpoint", summary, Action("Manage", "Manage model endpoint for " + account.Email,
            async () =>
            {
                try { await ConfigureModel(account, client); }
                catch (Exception problem) when (problem is not (OperationCanceledException or ObjectDisposedException))
                { Notify(ModelError(problem), InfoBarSeverity.Error); }
                if (!closing && !MailShown && sample && accounts.Contains(account)) await ShowSettings();
            }));
    }

    private Task modelChange = Task.CompletedTask;
    private async Task ConfigureModel(Account account, Mail.Endpoints client)
    {
        var saved = await client.Status();
        var selected = saved.Endpoint;
        while (!closing && !MailShown && sample && accounts.Contains(account))
        {
            var provider = new ComboBox
            {
                Header = "Provider", ItemsSource = ModelProviders.Select(p => p.Label).ToArray(),
                SelectedIndex = selected == null ? 0 : Array.FindIndex(ModelProviders, p => p.Id == selected.Provider),
                HorizontalAlignment = HorizontalAlignment.Stretch
            };
            var url = Input("API base URL");
            var model = Input("Model ID");
            var note = DialogNote();
            model.IsSpellCheckEnabled = url.IsSpellCheckEnabled = false;
            string ProviderId() => ModelProviders[provider.SelectedIndex].Id;
            bool Custom() => ProviderId() is "openaiCompatible" or "anthropicCompatible";
            url.Visibility = Shown(Custom());
            if (Custom()) url.Text = selected!.BaseUrl ?? "";
            model.Text = selected?.Model ?? "";
            provider.SelectionChanged += (_, _) =>
            {
                url.Visibility = Shown(Custom());
                model.Text = url.Text = "";
            };
            var content = Column(10, Theme.Text(account.Email), Theme.Text("Sample mail only. Use fictional text. Enter API keys only in the key field on the next screen."),
                provider, url, model, note);
            var form = new ContentDialog
            {
                Title = "Model endpoint", Content = ModelPage(content), PrimaryButtonText = "Review setup",
                SecondaryButtonText = "List models…", CloseButtonText = "Cancel"
            };
            bool disconnect = false;
            if (saved.Enabled) content.Children.Add(Action("Disconnect…", Do(() => { disconnect = true; form.Hide(); })));
            EndpointStatus? target = null;
            // Inspect only the destination when requesting the list. Nothing typed here selects a provider yet.
            async Task Inspect(bool list)
            {
                if (!list && string.IsNullOrWhiteSpace(model.Text)) { Say(note, "Enter a model ID or choose List models.", InfoBarSeverity.Warning); return; }
                var candidate = new ModelEndpoint(ProviderId(), Custom() ? url.Text.Trim() : null, list ? "" : model.Text.Trim());
                try { target = await client.Inspect(candidate); }
                catch (Exception e) { Say(note, e is MailException ? "Check the model ID and API base. Remote servers require HTTPS." : Explain(e), InfoBarSeverity.Error); }
            }
            form.PrimaryButtonClick += async (_, e) =>
            {
                var wait = e.GetDeferral();
                try { await Inspect(false); e.Cancel = target == null; }
                finally { wait.Complete(); }
            };
            form.SecondaryButtonClick += async (_, e) =>
            {
                var wait = e.GetDeferral();
                try { await Inspect(true); e.Cancel = target == null; }
                finally { wait.Complete(); }
            };
            var result = await Show(form);
            if (closing || MailShown || !sample || !accounts.Contains(account)) return;
            if (disconnect)
            {
                if (await Ask("Disconnect model endpoint?", $"Remove {ProviderName(saved.Endpoint!)} and its saved key for {account.Email}?",
                    "Disconnect", safe: false)) await (modelChange = client.Disconnect(saved));
                return;
            }
            if (result == ContentDialogResult.None || target?.Endpoint == null) return;
            bool listing = result == ContentDialogResult.Secondary;
            var review = Destination(account, target.Endpoint, target.Loopback);
            review.Children.Add(Theme.Text(listing
                ? "Request the model list once, without mail. The list doesn’t guarantee model access. A new key here is used only for this request."
                : "Save this endpoint and key for sample mail. Each request needs separate approval."));
            var same = saved.Enabled && saved.EndpointId == target.EndpointId;
            var password = new PasswordBox { Header = same ? "New API key (blank keeps the saved key)" :
                target.Loopback ? "API key (optional)" : "API key" };
            review.Children.Add(password);
            var clear = new CheckBox { Content = "Remove saved key" };
            clear.Click += (_, _) => password.IsEnabled = clear.IsChecked != true;
            if (same && target.Loopback && !listing) review.Children.Add(clear);
            byte[]? key;
            ModelApproval? approval;
            try
            {
                approval = await ApproveModel(listing ? "Request model list?" : "Save model endpoint?", listing ? "List models" : "Save", review);
                if (approval == null) return;
                key = clear.IsChecked == true ? [] : password.Password is { Length: > 0 } value ? Encoding.UTF8.GetBytes(value) : null;
            }
            finally { password.Password = ""; }
            if (!listing)
            {
                await (modelChange = client.Setup(saved, target, key, approval.Value));
                return;
            }
            using var cancel = new CancellationTokenSource();
            var progress = new ContentDialog
            {
                Title = "Requesting model list", CloseButtonText = "Cancel",
                Content = Theme.Text("Canceling can’t undo a request or charges.")
            };
            Task<string[]>? request = null;
            bool finished = false;
            progress.Closing += (_, _) => { if (!finished) cancel.Cancel(); };
            progress.Opened += async (_, _) =>
            {
                request = client.Discover(target, key, approval.Value, cancel.Token);
                try { await request; } catch (Exception) { } // Handled after the dialog closes.
                if (cancel.IsCancellationRequested) return;
                finished = true;
                progress.Hide();
            };
            try
            {
                await Show(progress);
                if (request == null || !finished || closing) { cancel.Cancel(); return; }
                var models = await request;
                if (models.Length == 0) { Notify("The server listed no models."); return; }
                var choice = await Pick("Choose a model", models, m => m, "Continue");
                if (choice == null) return;
                selected = target.Endpoint with { Model = choice };
            }
            finally
            {
                if (request == null && key != null) System.Security.Cryptography.CryptographicOperations.ZeroMemory(key);
            }
        }
    }
}
