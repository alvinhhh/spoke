using System.Net.NetworkInformation;
using System.Security.Cryptography;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Windows.UI.ViewManagement;

namespace Spoke.Desktop;

internal sealed partial class Workspace : Window
{
    private readonly Vault vault;
    private readonly Grid root = new(), stage = new();
    private readonly InfoBar notice = new() { IsOpen = false };
    private readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(5) };
    private readonly QuerySlot login = new();
    private readonly UISettings display = new();
    private Mail mail = null!;
    private Accounts auth = null!;
    private SyncPump pump = null!;
    // Canceled when the open store closes, so its sign-in refreshes and sync pages end with it.
    private CancellationTokenSource work = new();
    private Account[] accounts = [];
    private Task opening = Task.CompletedTask, signing = Task.CompletedTask;
    private ContentDialog? dialog;
    private DateTimeOffset left = DateTimeOffset.MaxValue;
    private bool sample, closing, closed, polling;
    private long? noticeEnds;
    private long version;

    private static long Now => DateTimeOffset.UtcNow.ToUnixTimeSeconds();
    private Account Owner(string id) => accounts.Single(a => a.Id == id);

    public Workspace(Vault vault)
    {
        this.vault = vault;
        Title = "Spoke";
        Content = root;
        root.Style = Theme.Get<Style>("WindowStyle");
        root.RowDefinitions.Add(new());
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Place(root, stage, 0);
        Place(root, notice, 1);
        root.PreviewKeyDown += Key;
        root.SizeChanged += (_, _) => Arrange();
        root.Loaded += async (_, _) => { if (mail == null && opening.IsCompleted) await Start(); };
        display.TextScaleFactorChanged += (_, _) => DispatcherQueue.TryEnqueue(Arrange);
        timer.Tick += (_, _) => { _ = Run(Poll); _ = Run(Sync); };
        NetworkChange.NetworkAvailabilityChanged += Reconnected;
        Activated += (_, e) => Focused(e.WindowActivationState != WindowActivationState.Deactivated);
        AppWindow.Closing += async (_, e) =>
        {
            if (closed) return;
            e.Cancel = true;
            await Shut();
        };
        BuildInbox();
    }

    private static void Place(Grid grid, FrameworkElement item, int row, int column = 0, int columns = 1)
    {
        Grid.SetRow(item, row);
        Grid.SetColumn(item, column);
        Grid.SetColumnSpan(item, columns);
        grid.Children.Add(item);
    }

    private static StackPanel Column(double spacing, params UIElement[] items) => Stack(Orientation.Vertical, spacing, items);
    private static StackPanel Line(params UIElement[] items) => Stack(Orientation.Horizontal, 8, items);
    private static StackPanel Stack(Orientation orientation, double spacing, UIElement[] items)
    {
        var panel = new StackPanel { Orientation = orientation, Spacing = spacing };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static TextBox Input(string name, bool lines = false)
    {
        var box = new TextBox { Header = name };
        if (lines) (box.AcceptsReturn, box.TextWrapping, box.MinHeight) = (true, TextWrapping.Wrap, 120);
        return box;
    }

    // The button stays enabled while it works, because disabling it would drop keyboard focus.
    private Button Action(string label, Func<Task> run, bool primary = false)
    {
        var button = new Button { Content = label };
        if (primary) button.Style = Theme.Get<Style>("AccentButtonStyle");
        bool busy = false;
        button.Click += async (_, _) =>
        {
            if (busy) return;
            busy = true;
            try { await Run(run); }
            finally { busy = false; }
        };
        return button;
    }

    private static string When(long at) => DateTimeOffset.FromUnixTimeSeconds(at).ToLocalTime().ToString("g");
    private static string Explain(Exception e) => e switch
    {
        MailException => e.Message,
        IOException or UnauthorizedAccessException or CryptographicException => "Check access to local files and the current Windows profile.",
        _ => "Couldn’t finish this action. Try again."
    };

    // Work for a store that has closed ends here without a message.
    private async Task Run(Func<Task> operation)
    {
        if (closing) return;
        try { await operation(); }
        catch (Exception e) when (e is OperationCanceledException or ObjectDisposedException) { }
        catch (Exception e) { Notify(Explain(e), InfoBarSeverity.Error); }
    }

    private void Notify(string message, InfoBarSeverity severity = InfoBarSeverity.Informational,
        string? action = null, Func<Task>? run = null, long? until = null)
    {
        if (notice.IsOpen && action == null && notice.ActionButton == null && notice.Message == message) return;
        // Closing first makes Narrator read the new message.
        notice.IsOpen = false;
        notice.Message = message;
        notice.Severity = severity;
        notice.IsIconVisible = severity != InfoBarSeverity.Informational;
        notice.ActionButton = action == null ? null : Action(action, run!);
        noticeEnds = until;
        notice.IsOpen = true;
    }

    private async Task<ContentDialogResult> Show(ContentDialog next)
    {
        if (dialog != null) return ContentDialogResult.None;
        dialog = next;
        try
        {
            // Dialogs open outside the window's tree and do not find its styles on their own.
            next.XamlRoot = root.XamlRoot;
            next.Style = Theme.Get<Style>("DefaultContentDialogStyle");
            return await next.ShowAsync();
        }
        finally { dialog = null; }
    }

    private async Task<bool> Ask(string title, object content, string accept, string cancel = "Cancel", bool safe = true) =>
        await Show(new()
        {
            Title = title, Content = content is string text ? Theme.Text(text) : content, PrimaryButtonText = accept,
            CloseButtonText = cancel, DefaultButton = safe ? ContentDialogButton.Primary : ContentDialogButton.Close
        }) == ContentDialogResult.Primary;

    private async Task<T?> Pick<T>(string title, IReadOnlyList<T> choices, Func<T, string> name, string accept) where T : class
    {
        var box = new ListView { ItemsSource = choices.Select(name).ToArray(), MaxHeight = 400, SelectedIndex = 0 };
        AutomationProperties.SetName(box, title);
        return await Ask(title, box, accept) && box.SelectedIndex >= 0 ? choices[box.SelectedIndex] : null;
    }

    private async Task Start()
    {
        try { await Open(vault.UsingSample); }
        catch (Exception e) when (e is OperationCanceledException or ObjectDisposedException) { }
        catch (Exception e) { if (!closing) Recover(e); }
    }

    private Task Open(bool useSample) => opening.IsCompleted ? opening = Switch(useSample) : opening;

    // The next store opens completely first. If that fails, the current one keeps working.
    private async Task Switch(bool useSample)
    {
        var next = await Session.Open(vault, useSample);
        var previous = mail;
        Stop();
        work = new();
        (mail, accounts, sample) = (next.Mail, next.Accounts, next.Sample);
        auth = new(mail, vault);
        pump = new(mail, auth.Token);
        (last, version) = (null, 0);
        notice.IsOpen = false;
        if (previous != null) await previous.DisposeAsync();
        await Home();
    }

    private void Stop()
    {
        timer.Stop();
        pages.Cancel(); threads.Cancel(); online.Cancel(); suggestions.Cancel();
        work.Cancel();
    }

    private void Page(string title, string text, params Button[] actions)
    {
        timer.Stop();
        var page = Column(12, Theme.Text(title, Theme.Heading), Theme.Text(text));
        foreach (var action in actions)
        {
            action.HorizontalAlignment = HorizontalAlignment.Stretch;
            page.Children.Add(action);
        }
        page.MaxWidth = 360;
        page.Margin = new(24);
        page.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLandmarkType(page, AutomationLandmarkType.Main);
        stage.Children.Clear();
        stage.Children.Add(new ScrollViewer { Content = page });
        Title = "Spoke";
    }

    private void Recover(Exception problem)
    {
        bool wasSample = vault.UsingSample;
        Page("Couldn’t open mail on this device", Explain(problem), Action("Try again", Start, true),
            wasSample ? Action("Open connected mail", () => Open(false)) : Action("Open sample inbox", () => Open(true)));
    }

    private void Welcome()
    {
        var actions = new[] { (Provider.Gmail, "Connect Google"), (Provider.Graph, "Connect Microsoft") }
            .Where(p => Accounts.Configured(p.Item1)).Select((p, i) => Action(p.Item2, () => SignIn(p.Item1), i == 0)).ToList();
        actions.Add(Action("Open sample inbox", () => Open(true), actions.Count == 0));
        Page("Spoke", actions.Count > 1 ? "Connect a mailbox to read, organize and send mail."
            : "This build isn’t registered with Google or Microsoft, so it can’t connect a mailbox. The sample inbox works without an account.",
            [.. actions]);
    }

    private async Task Home()
    {
        if (accounts.Length == 0) { Welcome(); return; }
        if (!stage.Children.Contains(nav))
        {
            stage.Children.Clear();
            stage.Children.Add(nav);
        }
        ResetInbox();
        Arrange();
        timer.Start();
        _ = Run(Sync);
        await Load(reset: true);
        list.Focus(FocusState.Programmatic);
    }

    // Local due work and changes. Mail for connected accounts moves in Sync, which must not hold this up.
    private async Task Poll()
    {
        if (polling || acting || mail == null) return;
        polling = true;
        try
        {
            if (noticeEnds <= Now) notice.IsOpen = false;
            var open = mail;
            await open.Tick();
            var changes = await open.Changes(version);
            if (open != mail) return;
            version = changes.Version;
            if (changes.Reset || changes.Keys.Length > 0 || place.Kind == Kind.Outbox)
                await Load(reread: changes.Reset || shown is Entry entry && changes.Keys.Contains(entry.Thread));
            await CountOutbox();
        }
        finally { polling = false; }
    }

    private async Task Sync()
    {
        if (mail == null || sample || accounts.Length == 0) return;
        var current = pump;
        await current.Run(accounts, () => Run(() => Load()), work.Token);
        if (current == pump && !current.Running) ShowSync();
    }

    private async Task Refresh()
    {
        pump.Request();
        if (!sample) syncNote.Text = "Updating…";
        await Sync();
        await Load(reread: true);
    }

    private void ShowSync() => SetNote(syncNote, string.Join("\n", accounts.Select(account =>
        pump.PausedUntil(account.Id) is DateTimeOffset until
            ? $"{account.Email}: the provider asked Spoke to wait until {until.ToLocalTime():t}."
            : pump.Problem(account.Id) is string code ? $"{account.Email}: {new MailException(code).Message}" : null).OfType<string>()));

    private static void SetNote(TextBlock note, string text)
    {
        note.Text = text;
        note.Visibility = text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    // Mail keeps arriving in the background, only less often.
    private void Focused(bool active)
    {
        if (pump == null) return;
        pump.Interval = TimeSpan.FromMinutes(active ? 1 : 5);
        if (active && DateTimeOffset.UtcNow - left > TimeSpan.FromMinutes(1))
        {
            pump.Request();
            _ = Run(Sync);
        }
        left = active ? DateTimeOffset.MaxValue : DateTimeOffset.UtcNow;
    }

    private void Reconnected(object? sender, NetworkAvailabilityEventArgs e)
    {
        if (e.IsAvailable) DispatcherQueue.TryEnqueue(() =>
        {
            pump?.Request();
            _ = Run(Sync);
        });
    }

    private async Task Shut()
    {
        if (closing) return;
        closing = true;
        timer.Stop();
        dialog?.Hide();
        while (dialog != null) await Task.Delay(15);
        bool leave;
        try { leave = await ReadyToClose(); }
        catch (Exception e)
        {
            Notify(Explain(e), InfoBarSeverity.Error);
            leave = false;
        }
        if (!leave)
        {
            closing = false;
            if (stage.Children.Contains(nav)) timer.Start();
            return;
        }
        root.IsHitTestVisible = false;
        NetworkChange.NetworkAvailabilityChanged -= Reconnected;
        login.Cancel();
        Stop();
        // A sign-in that already reached the engine either finishes or removes its account first.
        foreach (var task in new[] { opening, signing })
            try { await task; } catch (Exception) { }
        if (mail != null) await mail.DisposeAsync();
        closed = true;
        Close();
    }

    private async Task<bool> ReadyToClose()
    {
        if (composer != null)
            try { await composer.Session.Flush(); }
            catch (Exception e) when (e is not ObjectDisposedException)
            {
                if (!await Ask("Close without saving?", "This draft couldn’t be saved. " + Explain(e), "Close without saving", "Keep open", safe: false))
                    return false;
            }
        if (mail == null || sample) return true;
        int soon = (await mail.Outbox()).Count(o => o.State == "queued" && o.Due <= Now + 60);
        return soon == 0 || await Ask("Close before sending?", (soon == 1 ? "One message is" : $"{soon} messages are") +
            " about to send. If you close now, delivery continues the next time Spoke is open and online.", "Close", "Keep open", safe: false);
    }

    private async Task SignIn(Provider provider, Account? expected = null)
    {
        if (!signing.IsCompleted) return;
        if (sample || !Accounts.Configured(provider)) throw new MailException("unavailable");
        online.Cancel();
        var source = login.Start();
        Notify("Finish signing in in your browser.", action: "Cancel", run: () => { login.Cancel(); return Task.CompletedTask; });
        try
        {
            var attempt = auth.SignIn(provider, expected, source.Token);
            signing = attempt;
            var account = await attempt;
            accounts = await mail.Accounts();
            notice.IsOpen = false;
            pump.Request();
            await Home();
            Notify(account.Email + " is connected.");
        }
        catch (OperationCanceledException)
        {
            Notify(source.IsCancellationRequested ? "Sign-in canceled." : "Sign-in took too long. Try again.");
        }
        finally { login.Finish(source); }
    }

    private async Task Remove(Account account)
    {
        if (!await Ask($"Remove {account.Email}?", "This deletes its mail and saved sign-in from this device. Mail at the provider stays.",
            "Remove", safe: false)) return;
        // End token refreshes first, so none can store this mailbox's sign-in again after it is deleted.
        online.Cancel();
        work.Cancel();
        work = new();
        try { await mail.Remove(account.Id); }
        catch (MailException e) when (e.Code == "unsent")
        {
            if (!await Ask("Discard unsent mail?", $"Drafts and queued messages from {account.Email} exist only on this device.",
                "Discard and remove", safe: false)) return;
            await mail.Remove(account.Id, true);
        }
        last = null;
        accounts = await mail.Accounts();
        try { await Task.Run(() => vault.Forget(account.Id)); }
        finally { await Home(); }
    }
}
