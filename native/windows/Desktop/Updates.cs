using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private static readonly string InstalledVersion = typeof(App).Assembly.GetName().Version!.ToString(3);
    private static readonly string LocalFolder = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
    private static readonly string UpdateFolder = Path.Combine(LocalFolder, "SpokeUpdates");
    private static readonly string UpdatePreferencesFile = Path.Combine(UpdateFolder, "preferences.json");
    private static readonly bool PortableUpdate = AppUpdates.Portable(AppContext.BaseDirectory, LocalFolder);
    private static bool DirectUpdates
    {
        get
        {
#if SPOKE_DIRECT_UPDATES && !SPOKE_BENCHMARK && !SPOKE_SAMPLE
            return !WindowsWriter.Packaged;
#else
            return false;
#endif
        }
    }

    private UpdatePreferences updatePreferences = new();
    private readonly DispatcherTimer updateTimer = new() { Interval = TimeSpan.FromMinutes(15) };
    private MailboxLink updateLink = null!;
    private AppBarButton updateCommand = null!;
    private UpdateReply? availableUpdate;
    private string? laterVersion, updateFile, updateIssue;
    private bool updating, downloadingUpdate;
    private System.Action? drawUpdates;

    private void StartUpdates()
    {
        if (!DirectUpdates || closing || sample || updateTimer.IsEnabled) return;
        try
        {
            if (File.Exists(UpdatePreferencesFile))
                updatePreferences = JsonSerializer.Deserialize<UpdatePreferences>(File.ReadAllText(UpdatePreferencesFile))
                    ?? new(Automatic: false);
        }
        catch (Exception) { updatePreferences = new(Automatic: false); }
        updatePreferences = updatePreferences.ForBuild(InstalledVersion, PortableUpdate);
        UpdateBadge();
        updateTimer.Tick += CheckIfDue;
        updateTimer.Start();
        CheckIfDue(null, null);
        _ = Task.Run(ClearOldDownloads);
    }

    private void StopUpdates()
    {
        updateTimer.Stop();
        updateTimer.Tick -= CheckIfDue;
    }

    private void CheckIfDue(object? sender, object? args)
    {
        if (!closing && updatePreferences.Automatic && AppUpdates.Due(DateTimeOffset.UtcNow, updatePreferences.Checked))
            _ = CheckForUpdates();
    }

    private static void ClearOldDownloads()
    {
        try
        {
            if (!Directory.Exists(UpdateFolder)) return;
            foreach (var entry in new DirectoryInfo(UpdateFolder).EnumerateDirectories())
            {
                if (!Guid.TryParseExact(entry.Name, "N", out _) || entry.LastWriteTimeUtc >= DateTime.UtcNow.AddDays(-1) ||
                    entry.Attributes.HasFlag(FileAttributes.ReparsePoint)) continue;
                foreach (var name in new[] { "download.part", AppUpdates.FileName(false), AppUpdates.FileName(true) })
                    File.Delete(Path.Combine(entry.FullName, name));
                if (!entry.EnumerateFileSystemInfos().Any()) entry.Delete();
            }
        }
        catch (Exception) { } // A busy installer can be removed on the next launch.
    }

    private bool SaveUpdatePreferences(UpdatePreferences next)
    {
        try
        {
            Directory.CreateDirectory(UpdateFolder);
            var path = UpdatePreferencesFile + ".tmp";
            File.WriteAllText(path, JsonSerializer.Serialize(next.ForStorage(availableUpdate != null)));
            File.Move(path, UpdatePreferencesFile, overwrite: true);
            updatePreferences = next;
            return true;
        }
        catch (Exception)
        {
            updateIssue = "Couldn’t save update settings. Check permissions for the SpokeUpdates folder.";
            return false;
        }
    }

    private void UpdateBadge()
    {
        if (closed) return;
        bool offer = availableUpdate != null && laterVersion != availableUpdate.Version;
        bool whatsNew = DirectUpdates && updatePreferences.Seen != InstalledVersion;
        var title = offer ? (updateFile == null ? "Update Spoke" : "Restart to update") : "What’s new";
        updateLink.Label.Text = updateCommand.Label = title;
        AutomationProperties.SetName(updateLink.Button, title);
        AutomationProperties.SetName(updateCommand, title);
        updateCommand.Visibility = updateLink.Button.Visibility = Shown(offer || whatsNew);
        drawUpdates?.Invoke();
    }

    private async Task CheckForUpdates()
    {
        if (!DirectUpdates || BusyUpdating()) return;
        updating = true;
        updateIssue = null;
        drawUpdates?.Invoke();
        try
        {
            var reply = await AppUpdates.Check(PortableUpdate, InstalledVersion);
            if (closing) return;
            bool offer = reply.Status == "available" && reply.Package?.Name == AppUpdates.FileName(PortableUpdate);
            if (!offer && reply.Status != "current") { updateIssue = reply.Explanation; return; }
            var pending = offer ? updatePreferences.Pending : null;
            var saved = pending == null ? null : await Task.Run(() => pending.Reopen(UpdateFolder, reply));
            if (closing) return;
            updateFile = saved;
            availableUpdate = offer ? reply : null;
            SaveUpdatePreferences(updatePreferences with
            {
                Checked = DateTimeOffset.UtcNow, Pending = saved == null ? null : pending
            });
        }
        catch (Exception) { updateIssue = "Couldn’t check for updates. Try again."; }
        finally { updating = false; UpdateBadge(); }
    }

    private async Task DownloadUpdate(UpdateReply offer)
    {
        if (!DirectUpdates || BusyUpdating() || offer != availableUpdate || offer.Package == null) return;
        updating = downloadingUpdate = true;
        updateIssue = null;
        drawUpdates?.Invoke();
        var id = Guid.NewGuid().ToString("N");
        var folder = Path.Combine(UpdateFolder, id);
        try
        {
            Directory.CreateDirectory(folder);
            var reply = await AppUpdates.Download(PortableUpdate, InstalledVersion, offer, folder);
            if (closing) return;
            if (reply.Status != "ready" || reply.Name != offer.Package.Name)
            {
                updateIssue = reply.Explanation;
                if (reply.Error == "changed")
                {
                    availableUpdate = null;
                    SaveUpdatePreferences(updatePreferences with { Checked = default, Pending = null });
                }
                return;
            }
            var path = Path.Combine(folder, reply.Name);
            await Task.Run(() =>
            {
                AppUpdates.MarkDownload(path);
                using var verified = AppUpdates.OpenVerified(path, offer.Package);
            });
            if (closing) return;
            updateFile = path;
            SaveUpdatePreferences(updatePreferences with { Pending = new(id, offer.Version!, offer.Package) });
        }
        catch (InvalidDataException) { updateIssue = "The update didn’t match the signed release. Download it again."; }
        catch (Exception) { updateIssue = "Couldn’t save the update. Check disk space and try again."; }
        finally { updating = downloadingUpdate = false; UpdateBadge(); }
    }

    private bool BusyUpdating() => updating || closing || sample;

    private async Task ShowUpdates()
    {
        if (closing || dialog != null) return;
        UpdateReply? notes;
        try { notes = await AppUpdates.History(); }
        catch (Exception) { notes = null; }
        if (closing || dialog != null) return;
        bool direct = DirectUpdates && !sample;
        var status = Theme.Text("");
        AutomationProperties.SetLiveSetting(status, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        var progress = new ProgressBar { IsIndeterminate = true };
        var offerPanel = Column(8);
        var page = Column(12, Theme.Text("Installed version " + InstalledVersion, Theme.Secondary));
        if (direct)
        {
            page.Children.Add(status);
            page.Children.Add(progress);
            page.Children.Add(offerPanel);
            page.Children.Add(Toggle("Check for updates automatically", updatePreferences.Automatic, on =>
            {
                if (!SaveUpdatePreferences(updatePreferences with { Automatic = on }))
                {
                    drawUpdates?.Invoke();
                    throw new IOException();
                }
                if (on) CheckIfDue(null, null);
                return Task.CompletedTask;
            }, "Spoke checks GitHub for stable releases."));
            page.Children.Add(Theme.Text("What’s new", Theme.Strong));
        }
        if (notes?.Releases is not { Length: > 0 }) page.Children.Add(Theme.Text("Release notes are unavailable."));
        foreach (var entry in notes?.Releases ?? [])
        {
            page.Children.Add(Theme.Text($"Spoke {entry.Version} · {entry.Date}", Theme.Strong));
            foreach (var line in entry.Changes) page.Children.Add(Theme.Text("•  " + line));
        }
        page.Children.Add(new HyperlinkButton { Content = "All releases on GitHub",
            NavigateUri = new("https://github.com/alvinhhh/spoke/releases") });
        var scroll = new ScrollViewer { Content = page, MaxHeight = Math.Max(120, Math.Min(480, root.ActualHeight - 216)) };
        var sheet = new ContentDialog
        {
            Title = direct ? "Spoke updates" : "What’s new",
            Content = scroll,
            CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close
        };
        UpdateReply? shown = null;
        string? approved = null;
        void Draw()
        {
            var offer = availableUpdate;
            bool ready = updateFile != null;
            if (shown != offer || ready)
            {
                shown = offer;
                offerPanel.Children.Clear();
                if (offer != null)
                {
                    if (PortableUpdate)
                        offerPanel.Children.Add(Theme.Text($"Spoke will open from a new Spoke-{offer.Version} folder beside this copy. Both copies use the same mail and drafts."));
                    else
                        offerPanel.Children.Add(Theme.Text("Setup will close and reopen Spoke. Accounts, mail and drafts stay in place."));
                    offerPanel.Children.Add(Theme.Text("Windows may show a publisher warning. Spoke verifies this download against the signed release."));
                    offerPanel.Children.Add(new HyperlinkButton { Content = "Microsoft component terms",
                        NavigateUri = new($"https://github.com/alvinhhh/spoke/blob/v{offer.Version}/notices/windows/ThirdPartyNotices.txt") });
                    if (!ready) offerPanel.Children.Add(Theme.Text($"Download · {offer.Package!.Size / 1048576.0:F1} MB", Theme.Secondary));
                    foreach (var line in offer.Changes ?? []) offerPanel.Children.Add(Theme.Text("•  " + line));
                }
            }
            status.Text = updateIssue ?? (updating ? (downloadingUpdate ? "Downloading and verifying…" : "Checking for updates…") :
                offer != null ? $"Spoke {offer.Version} is " + (ready ? "ready to install" : "available") :
                updatePreferences.Checked == default ? "Check GitHub for a newer version." :
                $"Up to date · Checked {updatePreferences.Checked.LocalDateTime:g}");
            progress.Visibility = Shown(updating);
            sheet.PrimaryButtonText = offer == null ? "Check for updates" : ready ? "Restart to update" : "Accept and download";
            sheet.IsPrimaryButtonEnabled = !updating;
            sheet.CloseButtonText = offer == null ? "Close" : "Later";
        }
        if (direct)
        {
            drawUpdates = Draw;
            Draw();
            sheet.PrimaryButtonClick += async (_, e) =>
            {
                if (updateFile != null && shown == availableUpdate && !updating)
                {
                    approved = updateFile;
                    return;
                }
                e.Cancel = true;
                scroll.ChangeView(null, 0, null, true);
                if (shown == null) await CheckForUpdates();
                else await DownloadUpdate(shown);
            };
            sheet.CloseButtonClick += (_, _) => { laterVersion = shown?.Version; };
        }
        try
        {
            if (direct && notes?.Releases?.Any(note => note.Version == InstalledVersion) == true) SaveUpdatePreferences(updatePreferences with { Seen = InstalledVersion });
            if (await Show(sheet) != ContentDialogResult.Primary || approved == null) return;
        }
        finally { drawUpdates = null; UpdateBadge(); }
        if (approved == updateFile && shown?.Package != null && shutdown.IsCompleted && !closing)
            await RestartWithUpdate(approved, shown);
    }

    private async Task RestartWithUpdate(string path, UpdateReply offer)
    {
        if (BusyUpdating() || !DirectUpdates) return;
        updating = true;
        FileStream? verified = null;
        try
        {
            verified = await Task.Run(() => AppUpdates.OpenVerified(path, offer.Package!));
            if (closing || !shutdown.IsCompleted) return;
            // Shut may be cancelled by an unsaved draft, a pending send, or the user.
            // Only the successful close transfers the read lock to the process-exit callback.
            await (shutdown = Shut(() => LaunchUpdate(verified, offer.Version!)));
        }
        catch (Exception e) when (e is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            updateFile = null;
            SaveUpdatePreferences(updatePreferences with { Pending = null });
            updateIssue = "Couldn’t verify the saved update. Download it again.";
            Notify(updateIssue, InfoBarSeverity.Warning, "Updates", ShowUpdates);
        }
        finally
        {
            if (!closed) verified?.Dispose();
            updating = false;
            UpdateBadge();
        }
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int MessageBoxW(nint window, string text, string title, uint flags);

    private static void LaunchUpdate(FileStream verified, string version)
    {
        using (verified)
        {
            try
            {
                string executable = PortableUpdate
                    ? AppUpdates.UnpackPortable(verified, AppContext.BaseDirectory, version) : verified.Name;
                using var child = Process.Start(new ProcessStartInfo(executable)
                {
                    UseShellExecute = true, WorkingDirectory = Path.GetDirectoryName(executable)!,
                    Arguments = PortableUpdate ? "" : "/REOPEN"
                });
                return;
            }
            catch (Exception)
            {
                MessageBoxW(0, PortableUpdate
                    ? $"Couldn’t open Spoke-{version}. Check for an existing folder with that name and available disk space. The previous copy is unchanged."
                    : "Setup didn’t start. You can reopen Spoke and try again.", "Spoke updates", 0x30);
            }
        }
    }
}
