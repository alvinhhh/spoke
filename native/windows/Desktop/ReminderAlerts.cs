using System.Runtime.InteropServices;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.AppLifecycle;
using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;

namespace Spoke.Desktop;

// Register only for delivery, cleanup or a notification launch.
// An installed package also needs the activator in installer/AppxManifest.xml.
internal sealed class WindowsAlerts(string folder) : IAlertPort
{
    private static readonly TimeSpan Pause = TimeSpan.FromMinutes(5);
    // One request at a time, however long Windows takes.
    private Task<AlertAccess> opening = Task.FromResult(AlertAccess.Unsupported);
    private volatile bool registered;
    private long failed = long.MinValue;

    public event Action<ReminderClick>? Clicked;

    // Written before the first notification of a store, so a later start knows whether some can be left. It is empty.
    private string Marker(string store) => Path.Combine(folder, "follow-up-alerts-" + store);
    // This port outlives store switches. Reuse a pending post for the same ID.
    private readonly Dictionary<(string Store, string Id), Task<bool>> posting = [];
    private readonly Dictionary<string, Task> clearing = [];

    public bool Posting(string store)
    {
        foreach (var (key, result) in posting.Where(entry => entry.Value.IsCompleted).ToArray())
            posting.Remove(key);
        return posting.Keys.Any(key => key.Store == store);
    }

    public Task<bool> MayHold(string store) => Task.Run(() => File.Exists(Marker(store)));

    public Task Forget(string store)
    {
        if (clearing.TryGetValue(store, out var old) && !old.IsCompleted) return old;
        return clearing[store] = Task.Run(() => File.Delete(Marker(store)));
    }

    public Task<AlertAccess> Open() => opening.IsCompleted ? opening = Task.Run(() => Register()) : opening;

    private AlertAccess Register()
    {
        // Windows drops notifications of an elevated app without an error.
        if (Environment.IsPrivilegedProcess) return AlertAccess.Elevated;
        if (!registered && failed != long.MinValue && Environment.TickCount64 - failed < Pause.TotalMilliseconds) return AlertAccess.Unsupported;
        try
        {
            if (!AppNotificationManager.IsSupported()) return AlertAccess.Unsupported;
            var manager = AppNotificationManager.Default;
            if (!registered)
            {
                // The handler comes first. Otherwise a click would start another process.
                manager.NotificationInvoked += Invoked;
                try { manager.Register(); }
                catch
                {
                    manager.NotificationInvoked -= Invoked;
                    throw;
                }
                registered = true;
            }
            return manager.Setting switch
            {
                AppNotificationSetting.Enabled => AlertAccess.Ready,
                AppNotificationSetting.Unsupported => AlertAccess.Unsupported,
                _ => AlertAccess.Blocked
            };
        }
        // A missing component, package identity or service. Mail works without it.
        catch (Exception)
        {
            failed = Environment.TickCount64;
            return AlertAccess.Unsupported;
        }
    }

    private void Invoked(AppNotificationManager sender, AppNotificationActivatedEventArgs args) => Receive(args);

    private void Receive(AppNotificationActivatedEventArgs args)
    {
        try
        {
            if (ReminderClick.Parse(args.Argument) is { } click) Clicked?.Invoke(click);
        }
        catch (Exception) { } // Windows can call back as the window is closing.
    }

    // The SDK can deliver a cold activation through AppInstance instead of the
    // event. Subscribe and register first. Both routes share the same deduplication.
    public async Task ReadLaunch()
    {
        try
        {
            await Open();
            if (!registered) return;
            await Task.Run(() =>
            {
                if (AppInstance.GetCurrent().GetActivatedEventArgs() is
                    { Kind: ExtendedActivationKind.AppNotification, Data: AppNotificationActivatedEventArgs args })
                    Receive(args);
            });
        }
        catch (Exception) { } // A missing activation must not prevent normal startup.
    }

    public Task<string[]> Current(string store)
    {
        return Task.Run(async () =>
            (await AppNotificationManager.Default.GetAllAsync()).Where(n => n.Group == store).Select(n => n.Tag).ToArray());
    }

    public Task<bool> Show(string store, string id, CancellationToken validity)
    {
        if (posting.TryGetValue((store, id), out var active) && !active.IsCompleted) return active;
        var prior = clearing.GetValueOrDefault(store, Task.CompletedTask);
        return posting[(store, id)] = Task.Run(async () =>
        {
            // Wait for deletion to finish. Deliver rewrites the marker even if deletion failed.
            await prior.ConfigureAwait(ConfigureAwaitOptions.SuppressThrowing);
            try { return !validity.IsCancellationRequested && Deliver(store, id, validity); }
            catch (Exception) { return false; }
        });
    }

    private bool Deliver(string store, string id, CancellationToken validity)
    {
        File.WriteAllBytes(Marker(store), []);
        var alert = new AppNotificationBuilder()
            .AddArgument(ReminderClick.Key, ReminderClick.Value(store, id))
            .AddText("Follow-up due").AddText("Open Follow-ups to review.").BuildNotification();
        (alert.Group, alert.Tag) = (store, id);
        var manager = AppNotificationManager.Default;
        if (validity.IsCancellationRequested) return false;
        manager.Show(alert);
        return alert.Id != 0;
    }

    public Task Withdraw(string store, string id) => Task.Run(async () =>
        await AppNotificationManager.Default.RemoveByTagAndGroupAsync(id, store));

    // Notifications that are still shown stay. Clicking one then starts Spoke.
    public async Task Close()
    {
        await opening;
        if (!registered) return;
        registered = false;
        await Task.Run(() => AppNotificationManager.Default.Unregister());
    }
}

internal sealed partial class Workspace
{
    private const string DueNow = "Follow-up due. Open Follow-ups to review.";
    // Null in a benchmark, which has no alerts.
    private readonly IAlertPort? alertPort;
    private ReminderAlerts? alerts;

    [DllImport("user32")] private static extern bool SetForegroundWindow(nint window);

    private void CheckAlerts()
    {
        if (!closing) _ = alerts?.Reconcile();
    }

    private void StartAlerts() => alerts = alertPort == null ? null : new(mail, sample, alertPort, TellDue, UntellDue,
        replySnapshot: pump.ReplySnapshot, awaitReplies: pump.AwaitReplies);

    // Only until normal startup chooses the first store. Discard on startup failure.
    private List<ReminderClick>? launchClicks = [];

    private void AlertClicked(ReminderClick click)
    {
        if (closing) return;
        if (launchClicks is { } early)
        {
            if (early.Count < 16) early.Add(click);
            return;
        }
        if (accounts.Length > 0 && alerts?.QueueClick(click) == true) VisitAlerts();
    }

    private void VisitAlerts()
    {
        if (alerts is not { } current || closing) return;
        bool Ready() => !closing && current == alerts && opening.IsCompleted && signing.IsCompleted && removing.IsCompleted &&
            dialog == null && pairingWindow.IsCompleted && modelChange.IsCompleted && unsavedSnippet == null &&
            composer == null && !preparing && !finishing && !acting && stage.Children.Contains(desk);
        _ = Run(() => current.VisitClicks(Ready, OpenReminders));
    }

    // Only when nothing else is shown there. Otherwise the next tick tries again.
    private bool TellDue()
    {
        if (closing || notice.IsOpen) return false;
        Notify(DueNow, action: "Open Follow-ups", run: async () =>
        {
            if (!await Leave()) return;
            // The follow-up can be in any mailbox.
            chosen = null;
            await Go(Kind.Reminders);
            UntellDue();
        });
        return true;
    }

    private void UntellDue()
    {
        if (notice.IsOpen && notice.Message == DueNow) notice.IsOpen = false;
    }

    private void Raise()
    {
        if (closed) return;
        // Restoring the window must not request a provider refresh in Focused.
        left = DateTimeOffset.MaxValue;
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter) presenter.Restore();
        Activate();
        SetForegroundWindow(WinRT.Interop.WindowNative.GetWindowHandle(this));
    }

    private async Task EndAlerts()
    {
        if (alertPort == null) return;
        // Windows may not answer, and closing must not wait for that.
        var limit = TimeSpan.FromSeconds(3);
        try
        {
            if (alerts != null) await alerts.Done.WaitAsync(limit);
        }
        catch (Exception) { }
        try { await alertPort.Close().WaitAsync(limit); }
        catch (Exception) { }
    }

    private async Task<FrameworkElement> AlertSetting(ReminderAlerts current, Account account)
    {
        const string name = "Follow-up alerts";
        bool enabled;
        try { enabled = await current.Enabled(account.Id); }
        catch (MailException) { return Setting(name, "Unavailable"); }
        var note = Theme.Text("", Theme.Secondary);
        int revision = 0;
        async Task ShowAccess()
        {
            // Asking registers the app with Windows, so it waits until alerts are on.
            if (current != alerts || closing) return;
            var request = ++revision;
            var access = enabled ? await current.Access() : AlertAccess.Ready;
            if (request != revision || current != alerts || closing) return;
            SetNote(note, !enabled ? "" : access switch
            {
                AlertAccess.Blocked => "Notifications for Spoke are turned off in Windows. Due follow-ups show in this window instead.",
                AlertAccess.Elevated => "Windows shows no notifications while Spoke runs as administrator. Due follow-ups show in this window instead.",
                AlertAccess.Unsupported => "Windows notifications aren’t available to Spoke right now. Due follow-ups show in this window instead.",
                _ => ""
            });
        }
        var row = Toggle(name, current.Preference(account.Id, enabled),
            "A Windows notification when a follow-up is due, without mail details. Spoke must be open.", on =>
        {
            if (current != alerts || closing || enabled == on) return;
            enabled = on;
            _ = ShowAccess();
        });
        _ = ShowAccess();
        return Column(4, row, note);
    }
}
