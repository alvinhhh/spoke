using System.Net.NetworkInformation;
using System.Security.Cryptography;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.UI.ViewManagement;

namespace Spoke.Desktop;

internal sealed partial class Workspace : Window
{
    private readonly Vault vault;
    private readonly Grid root = new(), stage = new(), titleBar = new() { Height = 32, Background = new SolidColorBrush(Colors.Transparent) };
    private readonly InfoBar notice = new() { IsOpen = false, MaxWidth = 640, VerticalAlignment = VerticalAlignment.Center };
    private readonly Grid footerGuide = new();
    private readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(5) };
    private readonly QuerySlot login = new();
    private readonly UISettings display = new();
    private Mail mail = null!;
    private Accounts auth = null!;
    private SyncPump pump = null!;
    // Canceled when the open store closes, so its sign-in refreshes and sync pages end with it.
    private CancellationTokenSource work = new();
    private Account[] accounts = [];
    private Task opening = Task.CompletedTask, shutdown = Task.CompletedTask;
    private Task signing = Task.CompletedTask, removing = Task.CompletedTask;
    private ContentDialog? dialog;
    private DateTimeOffset left = DateTimeOffset.MaxValue;
    private bool sample, closing, closed, polling;
    private long? noticeEnds;
    private long version;

    private static long Now => DateTimeOffset.UtcNow.ToUnixTimeSeconds();
    private Account Owner(string id) => accounts.Single(a => a.Id == id);

    public Workspace(Vault vault, IAlertPort? alertPort)
    {
        this.vault = vault;
        this.alertPort = alertPort;
        if (alertPort != null)
        {
            var dispatcher = DispatcherQueue;
            alertPort.Clicked += click => dispatcher.TryEnqueue(() => AlertClicked(click));
        }
        Title = "Spoke";
        Content = root;
        root.Style = Theme.Get<Style>("WindowStyle");
        foreach (var height in new[] { GridLength.Auto, new GridLength(1, GridUnitType.Star), GridLength.Auto })
            root.RowDefinitions.Add(new() { Height = height });
        Place(root, titleBar, 0);
        Place(root, stage, 1);
        Place(root, new Footer(notice, footerGuide), 2);
        // The canvas reaches the top of the window. The empty strip drags it and leaves room for the window buttons.
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(titleBar);
        if (AppWindowTitleBar.IsCustomizationSupported())
        {
            AppWindow.TitleBar.ButtonBackgroundColor = Colors.Transparent;
            AppWindow.TitleBar.ButtonInactiveBackgroundColor = Colors.Transparent;
        }
#if SPOKE_BENCHMARK
        // Before the line below, so it sees a key first.
        benchmark = new(this);
#endif
        root.PreviewKeyDown += Key;
        root.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler(MouseBack), true);
        root.SizeChanged += (_, _) => Arrange();
        root.Loaded += async (_, _) =>
        {
            if (mail != null || !opening.IsCompleted) return;
#if !SPOKE_BENCHMARK
            SizeMailWindow();
#endif
            await Start();
            var pending = launchClicks;
            launchClicks = null;
            if (pending != null && accounts.Length > 0)
                foreach (var click in pending) alerts?.QueueClick(click);
            VisitAlerts();
        };
        display.TextScaleFactorChanged += (_, _) => DispatcherQueue.TryEnqueue(() => { Arrange(); Redraw(); });
        timer.Tick += (_, _) =>
        {
            if (accounts.Length == 0)
            {
                if (alerts?.NeedsCleanup != true) timer.Stop();
                else if (alerts.Done.IsCompleted) CheckAlerts();
                return;
            }
            VisitAlerts();
            _ = Run(Poll);
            _ = Run(Sync);
            CheckAlerts();
        };
        NetworkChange.NetworkAvailabilityChanged += Reconnected;
        Activated += (_, e) => Focused(e.WindowActivationState != WindowActivationState.Deactivated);
        AppWindow.Closing += async (_, e) =>
        {
            if (closed) return;
            e.Cancel = true;
            if (shutdown.IsCompleted) await (shutdown = Shut());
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

    // Give short confirmations room beside the shortcut keys without moving the list.
    // Measure the keys first. A longer notice gets its own line at the full window width.
    private sealed partial class Footer : Panel
    {
        private const double Edge = 12, GuideHeight = 56, MinNoticeWidth = 280;
        private readonly InfoBar bar;
        private readonly Grid keys;
        private double beside, keyHeight;

        public Footer(InfoBar bar, Grid keys)
        {
            this.bar = bar;
            this.keys = keys;
            Children.Add(bar);
            Children.Add(keys);
        }

        protected override Size MeasureOverride(Size available)
        {
            keys.Measure(new(available.Width, double.PositiveInfinity));
            keyHeight = keys.DesiredSize.Height > 0 ? Math.Max(GuideHeight, keys.DesiredSize.Height) : 0;
            double width = Math.Max(0, available.Width - 2 * Edge);
            double room = Math.Min(bar.MaxWidth, width - keys.DesiredSize.Width);
            beside = 0;
            if (keyHeight > 0 && bar.IsOpen && room >= MinNoticeWidth)
            {
                bar.Measure(new(room, double.PositiveInfinity));
                if (bar.DesiredSize.Height <= keyHeight) beside = room;
            }
            if (beside == 0) bar.Measure(new(width, double.PositiveInfinity));
            double below = beside == 0 && bar.IsOpen ? bar.DesiredSize.Height + Edge : 0;
            double wanted = beside > 0 ? keys.DesiredSize.Width + beside + 2 * Edge
                : Math.Max(keys.DesiredSize.Width, bar.IsOpen ? bar.DesiredSize.Width + 2 * Edge : 0);
            return new(wanted, keyHeight + below);
        }

        protected override Size ArrangeOverride(Size final)
        {
            double start = beside > 0 ? beside + 2 * Edge : 0;
            keys.Arrange(new(start, 0, Math.Max(0, final.Width - start), keyHeight));
            bar.Arrange(beside > 0
                ? new Rect(Edge, 0, beside, keyHeight)
                : new Rect(Edge, keyHeight, Math.Max(0, final.Width - 2 * Edge), bar.DesiredSize.Height));
            return final;
        }
    }

    private static StackPanel Column(double spacing, params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = spacing };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static Flow Line(params UIElement[] items)
    {
        var line = new Flow();
        foreach (var item in items) line.Children.Add(item);
        return line;
    }

    // Items side by side. In a narrow window or with large text, those that do not fit go to the next line.
    private sealed partial class Flow : Panel
    {
        private const double Gap = 8;

        protected override Size MeasureOverride(Size available)
        {
            foreach (var item in Children) item.Measure(new(available.Width, double.PositiveInfinity));
            return Lay(available.Width, (_, _) => { });
        }

        protected override Size ArrangeOverride(Size final)
        {
            Lay(final.Width, (item, place) => item.Arrange(place));
            return final;
        }

        private Size Lay(double width, Action<UIElement, Rect> put)
        {
            double top = 0, widest = 0;
            for (int next = 0; next < Children.Count;)
            {
                double end = 0, height = 0;
                var line = new List<(UIElement Item, double Left, double Width)>();
                // Sizes come back rounded, so an exact fit gets a pixel of tolerance.
                while (next < Children.Count && (line.Count == 0 || end + Children[next].DesiredSize.Width <= width + 1))
                {
                    var (item, size) = (Children[next], Children[next].DesiredSize);
                    line.Add((item, end, size.Width));
                    end += size.Width + Gap;
                    height = Math.Max(height, size.Height);
                    next++;
                }
                foreach (var (item, left, wide) in line) put(item, new(left, top, wide, height));
                widest = Math.Max(widest, end - Gap);
                top += height + Gap;
            }
            return new(widest, Math.Max(0, top - Gap));
        }
    }

    private static TextBox Input(string name, bool lines = false)
    {
        var box = new TextBox { Header = name };
        if (lines) (box.AcceptsReturn, box.TextWrapping, box.MinHeight) = (true, TextWrapping.Wrap, 120);
        return box;
    }

    // The button stays enabled while it works, because disabling it would drop keyboard focus.
    private Button Action(string label, Func<Task> run, bool quiet = false)
    {
        var button = new Button { Content = label };
        if (quiet) button.Style = Theme.Get<Style>(Theme.Subtle);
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

    private static string When(long at) => Timeline.Local(at, System.Globalization.CultureInfo.CurrentCulture)?.ToString("g") ?? "Unknown date";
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
        catch (Exception e)
        {
#if SPOKE_BENCHMARK
            benchmark.Failed(e);
#endif
            Notify(Explain(e), InfoBarSeverity.Error);
        }
    }

    private void Notify(string message, InfoBarSeverity severity = InfoBarSeverity.Informational,
        string? action = null, Func<Task>? run = null, long? until = null)
    {
        if (notice.IsOpen && action == null && notice.ActionButton == null && notice.Message == message) return;
        if (notice.IsOpen && notice.Message == DueNow && message != DueNow) alerts?.NoticeReplaced();
        // Plain confirmations leave on their own. Problems and running work stay until they are dealt with.
        noticeEnds = until ?? (action == null && severity == InfoBarSeverity.Informational ? Now + 8 : null);
        Say(notice, message, severity, action == null ? null : Action(action, run!, quiet: true));
#if SPOKE_BENCHMARK
        benchmark.NoticeShown();
#endif
    }

    private const string Undone = "Undone.", DraftSaved = "Draft saved.";

    private void LeaveConfirmation()
    {
        if (notice.IsOpen && notice.Message is (Undone or DraftSaved) && notice.ActionButton == null &&
            notice.Severity == InfoBarSeverity.Informational && !HasFocus(notice)) notice.IsOpen = false;
    }

    private static void Say(InfoBar bar, string message, InfoBarSeverity severity = InfoBarSeverity.Informational, Button? action = null)
    {
        // Closing first makes Narrator read the new message.
        bar.IsOpen = false;
        (bar.Message, bar.Severity, bar.IsIconVisible, bar.ActionButton) = (message, severity, severity != InfoBarSeverity.Informational, action);
        bar.IsOpen = message.Length > 0;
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

    // Does the work of a dialog when it is accepted. If that fails, the dialog stays open with everything in it.
    private static void Accept(ContentDialog form, Func<Task> work, Action<Exception> refused) => form.PrimaryButtonClick += async (_, e) =>
    {
        // Until this completes, the dialog ignores its buttons and Esc.
        var wait = e.GetDeferral();
        try { await work(); }
        catch (Exception problem)
        {
            e.Cancel = true;
            refused(problem);
        }
        finally { wait.Complete(); }
    };

    private async Task<T?> Pick<T>(string title, IReadOnlyList<T> choices, Func<T, string> name, string accept) where T : class
    {
        var box = new ListView { ItemsSource = choices.Select(name).ToArray(), MaxHeight = 400, SelectedIndex = 0 };
        AutomationProperties.SetName(box, title);
        return await Ask(title, box, accept) && box.SelectedIndex >= 0 ? choices[box.SelectedIndex] : null;
    }

    private async Task Start()
    {
        try
        {
            look = await Task.Run(vault.LoadAppearance);
            await Open(vault.UsingSample);
        }
        catch (Exception e) when (e is OperationCanceledException or ObjectDisposedException) { }
        catch (Exception e) { if (!closing) Recover(e); }
    }

    private Task Open(bool useSample) => Removing() ? Task.CompletedTask : opening.IsCompleted ? opening = Switch(useSample) : opening;

    // The next store opens completely first. If that fails, the current one keeps working.
    private async Task Switch(bool useSample)
    {
        var next = await Session.Open(vault, useSample);
        // A draft can have been opened while that took its time. It is saved to its own store before that one closes, or everything stays.
        while (composer != null || changes.Busy)
        {
            if (changes.Busy) { await changes.WhenIdle; continue; }
            if (await Leave()) continue;
            await next.Mail.DisposeAsync();
            await Task.Run(() => vault.UseSample(sample));
            return;
        }
        var previous = mail;
        var previousAlerts = alerts;
        Stop();
        work = new();
        (mail, accounts, sample) = (next.Mail, next.Accounts, next.Sample);
        if (sample) sampleSidebars = new();
        auth = new(mail, vault);
        pump = new(mail, auth.Secret);
        StartAlerts();
        (last, version) = (null, 0);
        notice.IsOpen = false;
        if (previous != null)
        {
            // A cancelled sign-in may still be removing the account from the old store.
            await EndSignIn();
            if (previousAlerts != null) await previousAlerts.DrainWrites();
            await previous.DisposeAsync();
        }
        await Home();
    }

    private void Stop()
    {
        timer.Stop();
        ResetInboxCounts();
        RefreshContextSidebar(false);
        pendingByAccount.Clear();
        alerts?.Stop();
        pages.Cancel(); threads.Cancel(); draftReads.Cancel(); online.Cancel(); suggestions.Cancel(); login.Cancel();
        work.Cancel();
    }

    private void StartPage(StackPanel page)
    {
        timer.Stop();
        page.MaxWidth = 440;
        page.Margin = new(24);
        page.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLandmarkType(page, AutomationLandmarkType.Main);
        stage.Children.Clear();
        UpdateSidebarButtons();
        RefreshContextSidebar(false);
        PlaceGuide();
        stage.Children.Add(new ScrollViewer { Content = page });
        Title = "Spoke";
    }

    private void Recover(Exception problem) => StartPage(Column(12, Theme.Text("Couldn’t open mail on this device", Theme.Heading),
        Theme.Text(Explain(problem)), Action("Try again", Start),
        vault.UsingSample ? Action("Open connected mail", () => Open(false), quiet: true) : Action("Try sample inbox", () => Open(true), quiet: true)));

    private static async Task ShowMark(Image image)
    {
        // The mark is part of the executable. First launch never downloads artwork.
        try
        {
            using var icon = typeof(Workspace).Assembly.GetManifestResourceStream("Spoke.icon.svg");
            if (icon == null) return;
            using var stream = icon.AsRandomAccessStream();
            var source = new SvgImageSource();
            if (await source.SetSourceAsync(stream) == SvgImageSourceLoadStatus.Success)
                image.Source = source;
        }
        catch (Exception) { image.Visibility = Visibility.Collapsed; }
    }

    private void Welcome()
    {
        var icon = new Image { Width = 32, Height = 32 };
        AutomationProperties.SetAccessibilityView(icon, AccessibilityView.Raw);
        var name = Theme.Text("Spoke", Theme.Body);
        name.FontSize = 22;
        name.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        name.VerticalAlignment = VerticalAlignment.Center;
        var brand = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10, Children = { icon, name } };

        Button WelcomeAction(string label, string glyph, Func<Task> run, bool primary = false, string? detail = null)
        {
            var button = Action(label, run);
            if (primary) button.Style = Theme.Get<Style>("AccentButtonStyle");
            button.HorizontalAlignment = HorizontalAlignment.Stretch;
            button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            button.VerticalContentAlignment = VerticalAlignment.Center;
            button.MinHeight = 52;
            button.Padding = new(16, 14, 16, 14);
            button.CornerRadius = new(8);
            AutomationProperties.SetName(button, label);

            var symbol = Theme.Icon(glyph);
            var arrow = Theme.Icon("\uE76C");
            arrow.FontSize = 12;
            AutomationProperties.SetAccessibilityView(symbol, AccessibilityView.Raw);
            AutomationProperties.SetAccessibilityView(arrow, AccessibilityView.Raw);
            var title = new TextBlock
            {
                Text = label, TextWrapping = TextWrapping.Wrap,
                FontWeight = Microsoft.UI.Text.FontWeights.SemiBold
            };
            var copy = Column(4, title);
            if (detail != null)
            {
                var note = Theme.Text(detail, Theme.Secondary);
                note.TextWrapping = TextWrapping.Wrap;
                copy.Children.Add(note);
                AutomationProperties.SetHelpText(button, detail);
            }
            var content = new Grid { ColumnSpacing = 12 };
            content.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            content.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            content.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            Place(content, symbol, 0);
            Place(content, copy, 0, 1);
            Place(content, arrow, 0, 2);
            button.Content = content;
            return button;
        }

        bool google = Accounts.Configured(Provider.Gmail), microsoft = Accounts.Configured(Provider.Graph);
        var connect = Column(10);
        if (google) connect.Children.Add(WelcomeAction("Connect Google", "\uE77B", () => SignIn(Provider.Gmail), primary: true));
        if (microsoft) connect.Children.Add(WelcomeAction("Connect Microsoft", "\uE77B", () => SignIn(Provider.Graph), primary: !google));
        connect.Children.Add(WelcomeAction("Connect by email address", "\uE8F2", ConnectOther, primary: !google && !microsoft));

        string availability = (google, microsoft) switch
        {
            (true, true) => "IMAP or POP: connect by email address.",
            (true, false) => "Microsoft sign-in is unavailable in this build. Use IMAP or POP for other mailboxes.",
            (false, true) => "Google sign-in is unavailable in this build. Use IMAP or POP for other mailboxes.",
            _ => "IMAP or POP. Google and Microsoft sign-in are unavailable in this build."
        };
        var availabilityNote = Theme.Text(availability, Theme.Secondary);
        availabilityNote.TextWrapping = TextWrapping.Wrap;
        availabilityNote.Margin = new(2, 2, 2, 0);
        connect.Children.Add(availabilityNote);
        var sampleButton = WelcomeAction("Try sample inbox", "\uE8A5", () => Open(true),
            detail: "Fictional mail. Sending is disabled.");
        var heading = Theme.Text("Connect a mailbox", Theme.Heading);
        heading.FontSize = 30;
        heading.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        heading.TextWrapping = TextWrapping.Wrap;
        var description = Theme.Text("Mail is kept on this device.", Theme.Secondary);
        description.FontSize = 14;
        description.TextWrapping = TextWrapping.Wrap;
        var divider = new Microsoft.UI.Xaml.Shapes.Rectangle { Style = Theme.Get<Style>("LineStyle") };
        StartPage(Column(24, brand, Column(8, heading, description), connect, divider, sampleButton, HelpLinks()));
        _ = ShowMark(icon);
    }

    private async Task Home()
    {
        if (accounts.Length == 0)
        {
            Welcome();
            // Welcome stops the mail timer. Retry a failed withdrawal or late post until the store is clear.
            CheckAlerts();
            if (!closing && alerts?.NeedsCleanup == true) timer.Start();
            return;
        }
        if (!stage.Children.Contains(desk))
        {
            stage.Children.Clear();
            stage.Children.Add(desk);
        }
        ResetInbox();
        timer.Start();
        _ = Run(Sync);
        await Load(reset: true, focus: true);
        await CountOutbox();
    }

    // Local due work and changes. Mail for connected accounts moves in Sync, which must not hold this up.
    private async Task Poll()
    {
        if (polling || acting || mail == null) return;
        polling = true;
        try
        {
            if (noticeEnds <= Now && !HasFocus(notice)) notice.IsOpen = false;
            if (last is Reversal { Until: long deadline } && deadline <= Now)
            {
                last = null;
                UpdateCommands();
            }
            var open = mail;
            await open.Tick();
            var changes = await open.Changes(version);
            if (open != mail) return;
            RenewPrepared(changes);
            // A history preview is outside the reader. A move to Trash or
            // a new revision must retire even a preview that's still loading.
            if (contactPreview is { } preview && changes.AffectsMessages(preview.Key)) CloseContactPreview();
            // At midnight the date headings move on.
            if ((changes.Reset || changes.Keys.Length > 0 || place.Kind == Kind.Outbox || FollowUpBecameDue || today != DateTime.Today)
                && !await ReloadAfterSync(changes)) return;
            if (closing || open != mail) return;
            version = changes.Version;
            if (changes.Reset || (changes.Keys.Length > 0 && !changes.DraftMarkersOnly)) RefreshInboxCounts(changes.Version);
            // A different thread from the same sender can change contact history
            // without replacing the selected row.
            if (changes.Reset || changes.Keys.Length > 0) InvalidateContactContext();
            await CountOutbox();
            if (composer != null) await ShowTrouble(composer);
        }
        finally { polling = false; }
    }

    private Task<bool> ReloadAfterSync(Changes? changes = null)
    {
        var open = mail;
        return pages.RefreshWhenIdle(() => !closing && open != null && open == mail, () => Load(
            reread: changes != null && (changes.Reset || shown?.Thread is ThreadKey key && changes.AffectsMessages(key))));
    }

    private async Task Sync()
    {
        if (mail == null || sample || accounts.Length == 0) return;
        var current = pump;
        await current.Run(accounts, () => Run(async () => { CheckAlerts(); await ReloadAfterSync(); }), work.Token);
        if (current == pump && !current.Running) ShowSync();
    }

    private async Task Refresh()
    {
        pump.Request();
        if (!sample) mailboxNote.Text = "Updating…";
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
        if (closing || finishing || unsavedSnippet?.Invoke() == true) return;
        closing = true;
        endPositioning?.Invoke();
        var editor = composer;
        bool editable = editor?.Pane.IsEnabled == true;
        if (editor != null) editor.Pane.IsEnabled = false;
        timer.Stop();
        dialog?.Hide();
        while (dialog != null) await Task.Delay(15);
        bool leave;
        try
        {
            await changes.WhenIdle;
            leave = await ReadyToClose();
        }
        catch (Exception e)
        {
            Notify(Explain(e), InfoBarSeverity.Error);
            leave = false;
        }
        if (!leave)
        {
            closing = false;
            if (editor != null && composer == editor)
            {
                if (editor.Session.DiscardPending) RetryDiscard(editor);
                else if (editable)
                {
                    editor.Pane.IsEnabled = true;
                    editor.Body.Focus(FocusState.Programmatic);
                    if (editor.Session.RecoveryChanged) OfferSeparateCopy(editor.Session);
                }
            }
            if (stage.Children.Contains(desk) || (accounts.Length == 0 && alerts?.NeedsCleanup == true)) timer.Start();
            return;
        }
        root.IsHitTestVisible = false;
        NetworkChange.NetworkAvailabilityChanged -= Reconnected;
        Stop();
        // A sign-in that already reached the engine either finishes or removes its account first.
        foreach (var task in new[] { opening, signing, modelChange, pairingWindow, appearanceWrite })
            try { await task; } catch (Exception) { }
        // An in-flight switch may have installed another store while shutdown waited.
        alerts?.Stop();
        if (alerts != null) await alerts.DrainWrites();
        if (mail != null) await mail.DisposeAsync();
        // A mailbox that was just removed still has its stored sign-in to delete.
        try { await removing; } catch (Exception) { }
        await EndAlerts();
        closed = true;
        Close();
    }

    private async Task<bool> ReadyToClose()
    {
        if (composer is Editing open)
        {
            if (RefuseAttaching(open)) return false;
            try
            {
                if (open.Session.DiscardPending)
                {
                    if (!await Ask("Close before confirming discard?", "The draft may still appear in Drafts.",
                        "Close anyway", "Keep open", safe: false)) return false;
                }
                else if (!await open.Session.FlushForClose(() => composer == open && !finishing)) return false;
            }
            catch (Exception e) when (e is not ObjectDisposedException)
            {
                if (!await Ask("Close without saving?", "This draft couldn’t be saved. " + Explain(e), "Close without saving", "Keep open", safe: false))
                    return false;
            }
        }
        if (mail == null || sample) return true;
        int soon = (await mail.Outbox()).Count(o => o.State == "queued" && o.Due <= Now + 60);
        return soon == 0 || await Ask("Close before sending?", (soon == 1 ? "One message is" : $"{soon} messages are") +
            " about to send. If you close now, delivery continues the next time Spoke is open and online.", "Close", "Keep open", safe: false);
    }

    private async Task SignIn(Provider provider, Account? expected = null, string? email = null)
    {
        if (sample || !Accounts.Configured(provider)) throw new MailException("unavailable");
        var owner = mail;
        if (!CanConnect(owner) || Removing()) return;
        await EndSignIn();
        if (!CanConnect(owner)) return;
        online.Cancel();
        var source = login.Start();
        Notify("Finish signing in in your browser.", action: "Cancel", run: () => { login.Cancel(); return Task.CompletedTask; });
        Account account;
        try
        {
            var attempt = auth.SignIn(provider, expected, expected?.Email ?? email, source.Token);
            signing = attempt;
            account = await attempt;
        }
        catch (OperationCanceledException)
        {
            Notify(source.IsCancellationRequested ? "Sign-in canceled." : "Sign-in took too long. Try again.");
            return;
        }
        finally { login.Finish(source); }
        await Connected(owner, account);
    }

    private async Task Connected(Mail owner, Account account)
    {
        // The browser can finish while a store is opening or a close prompt is up.
        // If the user stays here, show the new account once that decision is settled.
        while (!opening.IsCompleted || !shutdown.IsCompleted)
        {
            try { await Task.WhenAll(opening, shutdown); }
            catch (Exception) { /* The open or close action reports its own error. */ }
        }
        if (!CanConnect(owner)) return;
        pump.Request();
        await Reload();
        if (!CanConnect(owner) || !accounts.Any(a => a.Id == account.Id)) return;
        _ = Run(Sync);
        Notify(account.Email + " is connected.");
    }

    // One that already reached the engine either finishes or takes its account out again first.
    private async Task EndSignIn()
    {
        login.Cancel();
        try { await signing; } catch (Exception) { }
    }

    private async Task Remove(Account account)
    {
        if (Removing()) return;
        var text = "This deletes mail, snippets and the saved sign-in from this device. Mail stays with your provider. ";
        text += account.Standard
            ? "Your app password may still work elsewhere. You can revoke it with your provider."
            : "Spoke’s permissions and sign-ins on other devices may remain active. Review access with your provider.";
        // Only this device can check or revoke them, so that has to come first.
        int? live = await LiveImages(account);
        if (live == null) text += "\n\nSpoke couldn’t check for tracked images that are still active. It can’t revoke them once the mailbox is removed.";
        else if (live > 0) text += $"\n\n{(live == 1 ? "One tracked image" : $"{live} tracked images")} may still record loads. " +
            "Once the mailbox is removed, Spoke can’t check or revoke that.";
        var answer = await Show(new()
        {
            Title = $"Remove {account.Email}?", Content = Theme.Text(text), PrimaryButtonText = "Remove", SecondaryButtonText = live > 0 ? "Tracked images…" : "",
            CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
        });
        if (answer == ContentDialogResult.Secondary) await OpenTool(ShowImages, account);
        else if (answer == ContentDialogResult.Primary) await (removing = Drop(account));
    }

    // Signing in, changing the store and removing another mailbox wait until this is over.
    private bool Removing()
    {
        if (removing.IsCompleted) return false;
        Notify("A mailbox is still being removed. Try again in a moment.");
        return true;
    }

    // The engine may first withdraw a sign-in at its provider, for as long as the network takes. Reading and writing go on meanwhile.
    private async Task Drop(Account account)
    {
        var store = mail;
        await EndSignIn();
        if (closing || store != mail || sample || !opening.IsCompleted || !accounts.Contains(account)) return;
        EndSync();
        Notify($"Removing {account.Email}…", until: long.MaxValue);
        // A refresh may have started during removal. Cancel it before forgetting the sign-in.
        void Removed() { EndSync(); last = null; }
        Task RefreshAccounts() => closing || store != mail ? Task.CompletedTask : Reload();
        try { await store.RemoveConnected(account, vault, Removed, RefreshAccounts); }
        catch (MailException e) when (e.Code == "unsent")
        {
            if (closing || !await Ask("Discard unsent mail?", $"Drafts and queued messages from {account.Email} exist only on this device.",
                "Discard and remove", safe: false))
            {
                Notify($"{account.Email} was not removed.");
                return;
            }
            await store.RemoveConnected(account, vault, Removed, RefreshAccounts, discardUnsent: true);
        }
        Notify($"{account.Email} was removed from this device.");
    }

    private void EndSync()
    {
        online.Cancel();
        work.Cancel();
        work = new();
    }

    // After a mailbox was added or removed. What is open in another one stays open.
    private async Task Reload()
    {
        var owner = mail;
        var updated = await owner.Accounts();
        if (owner != mail || closed) return;
        accounts = updated;
        ResetInboxCounts();
        RefreshContextSidebar(false);
        if (!closing) _ = alerts?.AccountsChanged();
        bool Gone(string? id) => id != null && accounts.All(a => a.Id != id);
        if (Gone(composer?.Account.Id)) CloseComposer();
        if (accounts.Length == 0 || !stage.Children.Contains(desk)) { await Home(); return; }
        if (Gone(shown?.Key.Account)) { shown = null; reader.Children.Clear(); }
        if (Gone(chosen)) chosen = null;
        if (detail && composer == null && shown == null) ShowDetail(false);
        RefreshLabels();
        RefreshMailboxSidebar();
        FillFolders();
        await LoadSearches();
        if (owner != mail || closed) return;
        await Load();
        if (owner != mail || closed) return;
        await CountOutbox();
        if (owner == mail && !closed && !MailShown) await ShowSettings();
    }
}
