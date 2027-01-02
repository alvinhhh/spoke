using System.Net.NetworkInformation;
using System.Security.Cryptography;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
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
    private readonly OutboxEdits outboxEdits = new();
    private readonly UISettings display = new();
    private readonly Microsoft.UI.Dispatching.DispatcherQueue dispatcher;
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
    // Fictional mail, only in the test programs and fixed when they are built. Nothing in the window leads there or back.
    private readonly bool sample;
    // A close can still be canceled until the draft and Outbox checks finish.
    private bool closing, closeAccepted, closed, polling;
    private long? noticeEnds;
    private long version;

    private static long Now => DateTimeOffset.UtcNow.ToUnixTimeSeconds();
    private Account Owner(string id) => accounts.Single(a => a.Id == id);

    public Workspace(Vault vault, IAlertPort? alertPort, bool sample)
    {
        this.vault = vault;
        this.sample = sample;
        this.alertPort = alertPort;
        dispatcher = DispatcherQueue;
        if (alertPort != null) alertPort.Clicked += click => dispatcher.TryEnqueue(() => AlertClicked(click));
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
            if (closeAccepted || mail != null || !opening.IsCompleted) return;
#if !SPOKE_BENCHMARK
            SizeMailWindow();
#endif
            await Start();
            if (closeAccepted) return;
            StartUpdates();
            var pending = launchClicks;
            launchClicks = null;
            if (pending != null && accounts.Length > 0)
                foreach (var click in pending) alerts?.QueueClick(click);
            VisitAlerts();
        };
        display.TextScaleFactorChanged += TextScaleChanged;
        timer.Tick += (_, _) =>
        {
            if (closing) return;
            if (accounts.Length == 0)
            {
                if (alerts?.NeedsCleanup != true) timer.Stop();
                else if (alerts.Done.IsCompleted) CheckAlerts();
                return;
            }
            VisitAlerts();
            // Recheck cached deadlines even while another mailbox is still syncing.
            RefreshOpenChoices();
            if (!MailShown) refreshMailboxSettings?.Invoke(null);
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
        string? action = null, Func<Task>? run = null, long? until = null) =>
        ShowNotice(message, severity, action == null ? null : Action(action, run!, quiet: true), until);

    private void ShowNotice(string message, InfoBarSeverity severity, Button? action, long? until)
    {
        if (notice.IsOpen && action == null && notice.ActionButton == null && notice.Message == message) return;
        if (notice.IsOpen && notice.Message == DueNow && message != DueNow) alerts?.NoticeReplaced();
        // Plain confirmations leave on their own. Problems and running work stay until they are dealt with.
        noticeEnds = until ?? (action == null && severity == InfoBarSeverity.Informational ? Now + 8 : null);
        Say(notice, message, severity, action);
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

    private async Task<ContentDialogResult> Show(ContentDialog next, bool setup = false)
    {
        if (dialog != null) return ContentDialogResult.None;
        dialog = next;
        try
        {
            next.Style = Theme.Get<Style>("DefaultContentDialogStyle");
            // On first launch each step replaces the provider choices. When adding
            // another account, keep the mailbox or settings visible behind the form.
            if (setup && accounts.Length == 0 && stage.Children.Count == 1 && stage.Children[0] is ScrollViewer welcome)
            {
                var clear = new SolidColorBrush(Colors.Transparent);
                next.Background = clear;
                next.BorderThickness = new(0);
                next.Resources["ContentDialogTopOverlay"] = clear;
                next.Resources["ContentDialogSmokeFill"] = clear;
                next.Resources["ContentDialogSeparatorThickness"] = new Thickness(0);
                next.Resources["ContentDialogPadding"] = new Thickness(20, 12, 20, 12);
                // The default height leaves a gap below a single field.
                next.Resources["ContentDialogMinHeight"] = 0d;
                next.SecondaryButtonStyle = next.CloseButtonStyle = Theme.Get<Style>(Theme.Subtle);
                // WinUI adds the shadow outside its template. Remove it at the first layout, and again if opening restores it.
                void Flatten() { if (TemplatePart(next, "BackgroundElement") is { } surface) surface.Shadow = null; }
                next.SizeChanged += (_, _) => Flatten();
                next.Opened += (_, _) => Flatten();
                welcome.Visibility = Visibility.Collapsed;
                try
                {
                    stage.Children.Add(next);
                    return await next.ShowAsync(ContentDialogPlacement.InPlace);
                }
                finally
                {
                    stage.Children.Remove(next);
                    welcome.Visibility = Visibility.Visible;
                }
            }
            next.XamlRoot = root.XamlRoot;
            return await next.ShowAsync();
        }
        finally
        {
            dialog = null;
            if (!closing && readerPane.Visibility == Visibility.Visible) ResumeVisibleLoads();
        }
    }

    private static FrameworkElement? TemplatePart(DependencyObject parent, string name)
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            if (VisualTreeHelper.GetChild(parent, i) is not FrameworkElement child) continue;
            if (child.Name == name) return child;
            if (TemplatePart(child, name) is { } found) return found;
        }
        return null;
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
#if SPOKE_BENCHMARK
            // The timings compare reading alone. A write and refresh after each open would be other work and change the fixture.
            look = look with { MarkReadWhenOpened = false };
#endif
            await Open();
        }
        catch (Exception e) when (e is OperationCanceledException or ObjectDisposedException) { }
        catch (Exception e) { if (!closing) Recover(e); }
    }

    private Task Open() => closeAccepted || Removing() ? Task.CompletedTask : opening.IsCompleted ? opening = Switch() : opening;

    // The next store opens completely first. If that fails, the current one keeps working.
    private async Task Switch()
    {
        var next = await Session.Open(vault, sample);
        // A draft can have been opened while that took its time. It is saved to its own store before that one closes, or everything stays.
        while (!closeAccepted && (composer != null || changes.Busy || outboxEdits.Busy))
        {
            if (outboxEdits.Busy)
            {
                var result = await outboxEdits.Drain();
                if (result.Issue == null) continue;
                Notify(result.Message(), InfoBarSeverity.Warning);
                await next.Mail.DisposeAsync();
                return;
            }
            if (changes.Busy) { await changes.WhenIdle; continue; }
            if (await Leave()) continue;
            await next.Mail.DisposeAsync();
            return;
        }
        // Shut waits for this switch. A store that finished opening after the
        // close decision never needs to become the window's active store.
        if (closeAccepted)
        {
            await next.Mail.DisposeAsync();
            return;
        }
        var previous = mail;
        var previousAlerts = alerts;
        Stop();
        work = new();
        (mail, accounts) = (next.Mail, next.Accounts);
        if (sample) sampleSidebars = new();
        auth = new(mail, vault);
        pump = new(mail, auth.Secret);
        pump.SetActive(windowActive);
        if (previous == null && !sample) pump.RequestRefresh(accounts);
        StartAlerts();
        (last, version) = (null, 0);
        notice.IsOpen = false;
        if (previous != null)
        {
            // A cancelled sign-in may still be removing the account from the old store.
            await EndSignIn();
            if (previousAlerts != null) await previousAlerts.DrainWrites();
            await viewedWrite;
            await previous.DisposeAsync();
        }
        await Home();
    }

    private void Stop()
    {
        timer.Stop();
        ResetInboxCounts();
        RefreshContextSidebar(false);
        ResetOpenActivity();
        pendingByAccount.Clear();
        queuedReplies.Clear();
        alerts?.Stop();
        pages.Cancel(); threads.Cancel(); draftReads.Cancel(); online.Cancel(); suggestions.Cancel(); login.Cancel();
        work.Cancel();
    }

    private async Task Home()
    {
        if (closeAccepted) return;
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
        if (!closing) timer.Start();
        _ = Run(Sync);
        await Load(reset: true, focus: true);
        if (!closeAccepted) await CountOutbox();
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
            // A background count must not supersede the ticket check for a send being edited.
            if (await outboxReads.RefreshWhenIdle(() => !closing && open == mail, CountOutbox) && composer != null)
                await ShowTrouble(composer);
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
        if (mail == null || sample || accounts.Length == 0 || pump.Running) return;
        var current = pump;
        var before = current.Revision;
        var generation = results.Generation;
        bool? IncompleteStatus() => ShowingInboxCoverage && !Rows.Any() && coverageResult?.Page is { Incomplete: false } page
            ? current.InboxActivity(Scope.ToArray(), page, coverageRevision).Page.Incomplete : null;
        bool waiting = IncompleteStatus() == true;
        var token = work.Token;
        bool Current() => current == pump && !token.IsCancellationRequested && !closing;
        bool Visible(string id) => Scope.Any(account => account.Id == id);
        void Checking(string accountId)
        {
            if (!Current()) return;
            if (!Visible(accountId)) { RefreshOpenChoices(); return; }
            RefreshInboxCoverage();
            UpdateMailboxCaption();
            if (syncRow.Visibility == Visibility.Visible) ShowSync();
        }
        void Progress(string accountId)
        {
            if (!Current()) return;
            RefreshOpenChoices();
            if (!Visible(accountId)) return;
            RefreshInboxCoverage();
            ShowSync();
        }
        void Checked(string accountId)
        {
            if (!Current()) return;
            if (Visible(accountId))
            {
                if (shown?.Thread?.AccountId == accountId) ResumeHtml();
                UpdateMailboxCaption();
                // A slow second mailbox must not leave the previous Retry on screen.
                ShowSync();
                RefreshInboxCoverage(settled: true);
            }
            else RefreshOpenChoices();
            if (!MailShown) refreshMailboxSettings?.Invoke(accountId);
        }
        current.Started += Checking;
        current.InboxCheckSaved += Progress;
        current.MailboxChecked += Checked;
        try
        {
            await current.Run(accounts, () => Run(async () =>
            {
                if (!Current()) return;
                CheckAlerts();
                await ReloadAfterSync();
            }), token);
        }
        finally
        {
            current.Started -= Checking;
            current.InboxCheckSaved -= Progress;
            current.MailboxChecked -= Checked;
        }
        if (Current() && !current.Running)
        {
            // A signature edit can rebind a complete page to its status even on an idle tick.
            ShowSync();
            if (waiting && generation == results.Generation && IncompleteStatus() == false)
                RefreshInboxCoverage(settled: true);
            if (current.Revision == before) return;
            if (!MailShown) refreshMailboxSettings?.Invoke(null);
        }
    }

    private async Task Refresh()
    {
        pump.RequestRefresh(accounts, chosen);
        UpdateMailboxCaption();
        await Sync();
        await Load(reread: true);
    }

    private void ShowSync()
    {
        ShowHistoryProgress();
        var (text, action) = pump.InboxNotice(Scope.ToArray(), Accounts.Configured, out var folders);
        if (syncNote.Text != text) SetNote(syncNote, text);
        if (syncRow.Children.Count > 1 && syncRow.Children[1] is Button previous)
        {
            if (action?.Matches(previous.Tag as SyncPump.InboxAction) == true) return;
            if (previous is DropDownButton dropdown && folders.Length > 0)
            {
                ShowFolderIssues(dropdown, folders);
                return;
            }
            bool open = previous.Flyout?.IsOpen == true;
            bool focused = open || HasFocus(previous);
            if (open) previous.Flyout!.Hide();
            if (focused && MailShown && listPane.Visibility == Visibility.Visible) Enter(searching ? search : menu);
            syncRow.Children.Remove(previous);
        }
        syncRow.Visibility = Shown(text.Length > 0);
        if (folders.Length > 0)
        {
            var dropdown = new DropDownButton { Content = "Folder issues" };
            AutomationProperties.SetName(dropdown, "Accounts with folder sync issues");
            ShowFolderIssues(dropdown, folders);
            syncRow.Children.Add(dropdown);
            return;
        }
        if (action == null) return;
        var button = Action(action.Label, action.Name, () => RunInboxAction(action));
        button.Tag = action;
        syncRow.Children.Add(button);
    }

    private Task RunInboxAction(SyncPump.InboxAction action)
    {
        if (!MailShown || listPane.Visibility != Visibility.Visible || dialog != null || !CanConnect(mail))
            return Task.CompletedTask;
        return action.Run(pump, Scope.ToArray(), () =>
        {
            // A worker may still be checking another account.
            UpdateMailboxCaption();
            ShowSync();
            return Sync();
        }, target => FindAddress(() => SignInAgain(target)));
    }

    private void ShowFolderIssues(DropDownButton button, SyncPump.FolderIssue[] folders)
    {
        // A routine poll invalidates the old action twice, on start and finish.
        // Keep the same menu items and keyboard focus throughout the check.
        if (button.Flyout is not MenuFlyout flyout || button.Tag is not SyncPump.FolderIssue[] previous ||
            previous.Length != folders.Length ||
            !previous.Zip(folders).All(pair => ReferenceEquals(pair.First.Mailbox, pair.Second.Mailbox)))
        {
            bool open = button.Flyout?.IsOpen == true;
            if (open) button.Flyout!.Hide();
            flyout = new MenuFlyout();
            foreach (var _ in folders)
            {
                var item = new MenuFlyoutItem { Height = double.NaN, AllowFocusWhenDisabled = true };
                item.Click += async (_, _) =>
                {
                    if (button.IsLoaded && button.Flyout == flyout && item.Tag is SyncPump.InboxAction retry)
                        await Run(() => RunInboxAction(retry));
                };
                flyout.Items.Add(item);
            }
            button.Flyout = flyout;
            if (open && MailShown && listPane.Visibility == Visibility.Visible) Enter(button);
        }
        for (int i = 0; i < folders.Length; i++)
        {
            var folder = folders[i];
            var item = (MenuFlyoutItem)flyout.Items[i];
            item.Tag = folder.Retry;
            item.IsEnabled = folder.Retry != null;
            string label = $"{folder.Email}\n{folder.Detail ?? "Retry"}";
            if (item.Text == label) continue;
            item.Text = label;
            AutomationProperties.SetName(item, folder.Retry?.Name ?? folder.Email);
            AutomationProperties.SetHelpText(item, folder.Detail ?? "");
            ToolTipService.SetToolTip(item, item.Text);
        }
        button.Tag = folders;
    }

    private static void SetNote(TextBlock note, string text)
    {
        note.Text = text;
        note.Visibility = text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    // Mail keeps arriving in the background, only less often.
    private void Focused(bool active)
    {
        pump?.SetActive(active);
        if (active && pump != null && DateTimeOffset.UtcNow - left >= timer.Interval) _ = Run(Sync);
        left = active ? DateTimeOffset.MaxValue : DateTimeOffset.UtcNow;
    }

    private void TextScaleChanged(UISettings sender, object args) => dispatcher.TryEnqueue(() =>
    {
        if (closeAccepted) return;
        Arrange();
        Redraw();
    });

    private void Reconnected(object? sender, NetworkAvailabilityEventArgs e)
    {
        if (e.IsAvailable) dispatcher.TryEnqueue(() =>
        {
            if (closeAccepted) return;
            pump?.Request();
            _ = Run(Sync);
        });
    }

    private async Task Shut(System.Action? afterExit = null)
    {
        if (closing || finishing || unsavedSnippet?.Invoke() == true) return;
        closing = true;
        endPositioning?.Invoke();
        var editor = composer;
        var files = editor?.AddingFiles;
        bool editable = editor?.Pane.IsEnabled == true;
        if (editor != null) editor.Pane.IsEnabled = false;
        timer.Stop();
        async Task FinishEdits()
        {
            dialog?.Hide();
            while (dialog != null) await Task.Delay(15);
            await changes.WhenIdle;
        }
        bool leave;
        OutboxEdits.Receipt receipt = default;
        try
        {
            leave = await outboxEdits.CanClose(FinishEdits, () => ReadyToClose(editor, files), result => receipt = result);
        }
        catch (Exception e)
        {
            receipt = receipt with { Issue = Explain(e) };
            leave = false;
        }
        if (!leave)
        {
            closing = false;
            bool draftWarning = false;
            if (editor != null && composer == editor)
            {
                if (editor.Session.DiscardPending)
                {
                    RetryDiscard(editor, receipt);
                    draftWarning = true;
                }
                else if (editable)
                {
                    editor.Pane.IsEnabled = true;
                    editor.Body.Focus(FocusState.Programmatic);
                    if (editor.Session.RecoveryChanged)
                    {
                        OfferSeparateCopy(editor.Session, receipt);
                        draftWarning = true;
                    }
                }
            }
            if (composer is Editing current) RefuseAttaching(current);
            if (!draftWarning && receipt != default)
                Notify(receipt.Message(), receipt.Issue != null ? InfoBarSeverity.Warning : InfoBarSeverity.Informational);
            if (stage.Children.Contains(desk) || (accounts.Length == 0 && alerts?.NeedsCleanup == true)) timer.Start();
            // Startup can finish while a close confirmation is still open.
            if (mail != null && opening.IsCompleted) StartUpdates();
            if (receipt != default && MailShown) _ = Run(Poll);
            return;
        }
        closeAccepted = true;
        root.IsHitTestVisible = false;
        display.TextScaleFactorChanged -= TextScaleChanged;
        NetworkChange.NetworkAvailabilityChanged -= Reconnected;
        // A pending page may have installed a new layout timer during the close prompt.
        endPositioning?.Invoke();
        Stop();
        // A sign-in that already reached the engine either finishes or removes its account first.
        foreach (var task in new[] { opening, signing, modelChange, pairingWindow, appearanceWrite, viewedWrite })
            try { await task; } catch (Exception) { }
        // Drain the active store after any switch has finished.
        alerts?.Stop();
        if (alerts != null) await alerts.DrainWrites();
        if (mail != null) await mail.DisposeAsync();
        // A mailbox that was just removed still has its stored sign-in to delete.
        try { await removing; } catch (Exception) { }
        await EndAlerts();
        StopUpdates();
        App.AfterExit = afterExit;
        // An early close may have had nothing to await. Let the original
        // AppWindow.Closing handler return before closing the window again.
        await Task.Yield();
        closed = true;
        Close();
    }

    private async Task<bool> ReadyToClose(Editing? editor, Task<AddedFiles>? files)
    {
        if (composer is Editing open)
        {
            if (open.Session.Attaching) return false;
            try
            {
                if (open.Session.DiscardPending)
                {
                    if (!await Ask("Close before confirming discard?", "The draft may still appear in Drafts.",
                        "Close anyway", "Keep open", safe: false)) return false;
                }
                else if (!await open.Session.FlushForClose(() => composer == open && !finishing,
                    ReferenceEquals(open, editor) ? files : null)) return false;
            }
            catch (Exception e) when (e is not ObjectDisposedException)
            {
                if (!await Ask("Close without saving?", "This draft couldn’t be saved. " + Explain(e), "Close without saving", "Keep open", safe: false))
                    return false;
            }
        }
        if (mail == null || sample) return true;
        return await OutboxEdits.ConfirmExit(mail, AskToExit);
    }

    private async Task<bool> AskToExit(int count, long next)
    {
        var presenter = AppWindow.Presenter as OverlappedPresenter;
        // A close from the taskbar needs a visible window for the dialog.
        if (presenter?.State == OverlappedPresenterState.Minimized) Raise();
        var title = count == 1 ? "One message is waiting to send" : $"{count} messages are waiting to send";
        var text = (next > Now ? $"The next send is scheduled for {When(next)}. " : "") +
            "If you exit, delivery resumes when you reopen Spoke.";
        if (presenter is not { IsMinimizable: true }) return await Ask(title, text, "Exit", "Keep open", safe: false);
        var choice = await Show(new()
        {
            Title = title, Content = Theme.Text(text + "\n\nMinimize to the taskbar to keep sending while this PC is awake and online."),
            PrimaryButtonText = "Minimize",
            SecondaryButtonText = "Exit", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        });
        if (choice == ContentDialogResult.Primary) presenter.Minimize();
        return choice == ContentDialogResult.Secondary;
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
        Notify("Continue in your browser.", action: "Cancel", run: () => { login.Cancel(); return Task.CompletedTask; });
        Account account;
        try
        {
            var attempt = auth.SignIn(provider, expected, expected?.Email ?? email, source.Token);
            signing = attempt;
            account = await attempt;
        }
        catch (OperationCanceledException)
        {
            Notify("Sign-in canceled.");
            return;
        }
        catch (MailException e)
        {
            Notify(e.SignInMessage, InfoBarSeverity.Error);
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
        pump.Request(account.Id);
        // Reconnecting an existing mailbox needs a sync, not a new Settings page.
        // Leave the controls in place while the provider verifies the new sign-in.
        bool SameMailbox(Account a) => !a.Sample && a.Id == account.Id && a.Provider == account.Provider && a.Email == account.Email;
        if (MailShown || !accounts.Any(SameMailbox)) await Reload();
        if (!CanConnect(owner) || !accounts.Any(SameMailbox)) return;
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
        RefreshContextSidebar(false);
        ResetOpenActivity();
        online.Cancel();
        work.Cancel();
        work = new();
    }

    private void ReplaceAccounts(Account[] updated)
    {
        if (searching && !SearchSession.SameMailboxes(accounts, updated, AccountId))
        {
            // Removing the searched account can otherwise run its query in
            // every remaining inbox as soon as the user leaves Settings.
            RestoreSearchMailbox();
            Searching(false);
        }
        accounts = updated;
    }

    // After a mailbox was added or removed. What is open in another one stays open.
    private async Task Reload()
    {
        var owner = mail;
        var updated = await Mailboxes.ReadCurrent(() => owner == mail && !closed ? accounts : null, owner.Accounts);
        if (updated == null || owner != mail || closed) return;
        ReplaceAccounts(updated);
        ResetInboxCounts();
        RefreshContextSidebar(false);
        ResetOpenActivity();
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
