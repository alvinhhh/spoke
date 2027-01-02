#if SPOKE_BENCHMARK
using System.Diagnostics;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.Win32;
using Windows.Foundation;
using Windows.Graphics;
using Windows.System;
using TextRun = Microsoft.UI.Xaml.Documents.Run;

namespace Spoke.Desktop;

// What benchmark.ps1 asked for. Only a name comes in, so this build cannot be pointed at a folder with real mail.
internal sealed record BenchmarkRun(string Root, string Scenario, bool Smoke, bool CompactProfile, string Build, long Requested)
{
    public const string Marker = "synthetic.json";
    public static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    // Main began.
    public static long Entered { get; set; }
    public static BenchmarkRun Current { get; private set; } = null!;
    public static string Fixture => typeof(BenchmarkRun).Assembly.GetCustomAttributes<AssemblyMetadataAttribute>()
        .FirstOrDefault(a => a.Key == "SpokeFixture")?.Value ?? "";

    private static string Folder(string name) => name.Length is > 0 and <= 60 && name.All(c => char.IsAsciiLetterOrDigit(c) || c == '-')
        ? Path.Combine(Path.GetTempPath(), "SpokeBenchmark", name) : throw new BenchmarkStop("Invalid name.");

    // True if the window should open. Without the arguments of the script nothing happens at all.
    public static bool Read(string[] args)
    {
        Environment.ExitCode = 2;
        if (args is ["seed", var mailbox, "full" or "smoke"])
        {
            var root = Folder(mailbox);
            if (Directory.Exists(root)) return false;
            Directory.CreateDirectory(root);
            try { Task.Run(() => Seed(root, args[2] == "smoke")).GetAwaiter().GetResult(); }
            catch (Exception e)
            {
                File.WriteAllText(Path.Combine(root, "failure.txt"), Describe(e));
                return false;
            }
            Environment.ExitCode = 0;
            return false;
        }
        if (args is not ["run", var name, "idle" or "sync" or "start", "full" or "smoke" or "compact", var build, var requested]) return false;
        Current = new(Folder(name), args[2], args[3] == "smoke", args[3] == "compact", build, BenchmarkClock.At(long.Parse(requested)));
        return File.Exists(Path.Combine(Current.Root, Marker));
    }

    private static async Task Seed(string root, bool smoke)
    {
        BenchmarkChecks.Run();
        var vault = new Vault(root, (data, purpose) => ProtectedData.Protect(data, purpose, DataProtectionScope.CurrentUser),
            (data, purpose) => ProtectedData.Unprotect(data, purpose, DataProtectionScope.CurrentUser));
        int perAccount = smoke ? BenchmarkFixture.SmokePerAccount : BenchmarkFixture.PerAccount;
        await using (var mail = await vault.Open(true))
        {
            var seed = await mail.Seed(perAccount);
            if (seed.DebugAssertions || seed.Messages != 2 * perAccount)
                throw new BenchmarkStop("Build the engine in release mode, from the same source.");
        }
        // Written last. A mailbox without it is incomplete and never measured.
        File.WriteAllText(Path.Combine(root, Marker), JsonSerializer.Serialize(new { messages = 2 * perAccount, fixture = Fixture }, Json));
    }

    // An exception in a WinUI callback may end the process before the receipt.
    // Keep only the fault code and method names, without messages, paths or arguments.
    public static void Fault(string source, Exception? error)
    {
        try
        {
            using var file = new FileStream(Path.Combine(Current.Root, "fault.txt"), FileMode.CreateNew, FileAccess.Write);
            using var writer = new StreamWriter(file);
            writer.WriteLine(source);
            if (error == null) return;
            writer.WriteLine($"{error.GetType().Name} 0x{error.HResult:X8}");
            foreach (var frame in new StackTrace(error, false).GetFrames().Take(32))
                if (frame.GetMethod() is { DeclaringType: { } owner } method && owner.Assembly == typeof(BenchmarkRun).Assembly)
                    writer.WriteLine($"{owner.Name}.{method.Name}");
        }
        catch (Exception) { } // Preserve the first failure, including a failure to write.
    }

    // Messages of other exceptions can name folders, so only their type and place go into a receipt.
    public static string Describe(Exception e) => e switch
    {
        BenchmarkStop => e.Message,
        MailException mail => $"{e.GetType().Name} {mail.Code} {e.StackTrace}",
        _ => $"{e.GetType().Name} {e.StackTrace}"
    };
}

internal sealed partial class Workspace
{
    private readonly Benchmark benchmark;

    // Drives the ordinary window from outside: keys, and the screen. The code of the window only tells it which page fills the list.
    private sealed partial class Benchmark
    {
        // Times are absolute on the performance counter except engine, lock and DwmFlush durations.
        private sealed record Step(string Op, int? Limit, long IssuedNs, long StartedNs, long EncodedNs, long ReturnedNs, long DecodedNs,
            long EngineNs, long CommandWaitNs, BenchmarkReader? Reader);
        private sealed record Sample(string Name, int Serial, int Trial, string Target, long StartNs, long ReceivedNs, long DrawnNs, long HiddenNs,
            long HiddenEndNs, long VisibleStartNs, long VisibleNs, long SettledNs, long RestoredNs, long ConfirmedNs,
            long ReadyNs, long FirstCopyStartNs, long FirstCopyEndNs, int FirstMatchIndex, long DwmFlushNs,
            long FinalCopyStartNs, long FinalCopyEndNs,
            int Copies, int Ink, double Alike, bool Returned, Step[] Calls, LayoutTrace? Layout);

        // Diagnostic only. Neither the frame predicate nor the clock depends on this.
        private sealed class LayoutTrace(bool noticeOpen, double listHeight)
        {
            public bool NoticeOpen { get; } = noticeOpen;
            public double ListHeight { get; } = listHeight;
            public double DrawnHeight { get; set; }
            public long NoticeNs { get; set; }
            public long MergeStartNs { get; set; }
            public long MergeEndNs { get; set; }
        }
        private LayoutTrace? layout;
        public void NoticeShown()
        {
            if (layout is { NoticeNs: 0 }) layout.NoticeNs = BenchmarkClock.Now;
        }
        public void MergingPage()
        {
            if (layout is { MergeStartNs: 0 }) layout.MergeStartNs = BenchmarkClock.Now;
        }

        private const double Width = 1100, CompactWidth = 960, Height = 640, Column = 360, Slide = 12;
        private const int Warm = 10, Rounds = 120, SmokeWarm = 2, SmokeRounds = 3, Start = -100;
        private readonly Workspace app;
        private readonly BenchmarkRun run = BenchmarkRun.Current;
        private readonly BenchmarkScreen screen;
        private readonly Microsoft.UI.Dispatching.DispatcherQueue queue;
        // Fixed seeds repeat the pauses.
        private readonly Random pauses = new(1_458_988), gaps = new(360_494);
        private readonly List<Sample> samples = [];
        private readonly List<BenchmarkFill> fills = [];
        private readonly List<object> memory = [];
        private readonly HashSet<string> pictured = [];
        private readonly long made = BenchmarkClock.Now;
        private long loaded, opened;
        private BenchmarkTrial? trial;
        private (string Query, MailPage Page)? filled;
        // An archived conversation, which must stay away until Undo.
        private (string Account, string Id)? gone;
        private Func<bool>? undoMatches;
        private long restored;
        private int round = Start;
        private bool drawn, returned, filling, ended;
        private string? failed;

        public Benchmark(Workspace app)
        {
            this.app = app;
            queue = app.DispatcherQueue;
            screen = new(WinRT.Interop.WindowNative.GetWindowHandle(app));
            var area = DisplayArea.Primary.WorkArea;
            app.AppWindow.Move(new PointInt32(area.X, area.Y));
            double scale = screen.Scale;
            // A compact profile exercises all 50,000 messages on a 1024 px virtual desktop.
            // Keep the standard benchmark at its original width.
            bool compact = run.CompactProfile || (run.Smoke && area.Width < (Width + 40) * scale);
            double width = compact ? CompactWidth : Width;
            app.AppWindow.ResizeClient(new SizeInt32((int)(width * scale), (int)(Height * scale)));
            if (area.Width < (width + 40) * scale || area.Height < Height * scale)
                failed = $"The screen has no room for a window of {width} by {Height}.";
            BenchmarkScreen.MovePointer(area.X + area.Width - 1, area.Y + area.Height - 1);
            app.root.Loaded += (_, _) => loaded = BenchmarkClock.Now;
            app.root.PreviewKeyDown += (_, e) =>
            {
                if (trial is not { Start: > 0, Received: 0 } current || e.Key != current.Key) return;
                current.Received = BenchmarkClock.Now;
                if (current.Name is "archive" or "archive.paged" or "undo" or "undo.paged" ||
                    current.Name.StartsWith("thread.", StringComparison.Ordinal))
                    layout = new(app.notice.IsOpen, app.list.ActualHeight);
            };
            // Raised on this thread right after a frame has gone to the compositor. What the controls hold then is what that frame shows.
            CompositionTarget.Rendered += Drawn;
            trial = new("start", () => Listed(BenchmarkFixture.Inbox))
                { Start = run.Requested, Received = BenchmarkRun.Entered, Expected = BenchmarkFixture.Inbox };
            _ = Go();
        }

        // From Run: something the person would see as an error.
        public void Failed(Exception e) => failed ??= "The app reported an error. " + BenchmarkRun.Describe(e);

        // From Load: this page now fills the list.
        public void Filled(string query, MailPage? page)
        {
            if (layout is { MergeStartNs: > 0, MergeEndNs: 0 }) layout.MergeEndNs = BenchmarkClock.Now;
            filled = page == null ? null : (query, page);
            if (trial is { Expected: not null, Received: > 0, Drawn: 0 } current)
            {
                current.Fills++;
                current.FramesSinceFill = 0;
            }
            CheckRestored();
            if (drawn && gone != null && app.Rows.Any(r => r.Key == gone)) returned = true;
        }

        // Merge can restore from memory. Check through the last refresh,
        // even after a copy of the screen has already shown the right row.
        public void Restored()
        {
            if (restored != 0 || undoMatches == null || trial is not { Received: > 0, Drawn: 0 })
                failed ??= "A row was restored outside its Undo.";
            restored = BenchmarkClock.Now;
            CheckRestored();
        }

        private void CheckRestored()
        {
            if (restored != 0 && undoMatches?.Invoke() != true)
                failed ??= "Undo lost the selected row or the order of the inbox.";
        }

        private void Drawn(object? sender, object args)
        {
            CheckRestored();
            if (trial is not { Drawn: 0 } current) return;
            long now = BenchmarkClock.Now;
            if (current.Expected != null && current.Received > 0)
            {
                current.Frames++;
                if (current.Fills > 0) current.FramesSinceFill++;
            }
            try { if (!current.Goal()) return; }
            catch (Exception e) { Failed(e); return; }
            if (layout != null) layout.DrawnHeight = app.list.ActualHeight;
            current.Page = filled?.Page;
            if (current.Name.StartsWith("thread.", StringComparison.Ordinal))
                current.Newest = (app.reader.Children[^1] as Letter)?.Message;
            current.Place ??= Beside(app.list, 200);
            (current.Drawn, drawn) = (now, true);
            current.ReadyNs = BenchmarkClock.Now;
            current.Ready.Set();
        }

        private async Task Go()
        {
            string? failure = null;
            object? before = null, after = null;
            var self = Process.GetCurrentProcess();
            (long All, long Used) work = default;
            var busy = TimeSpan.Zero;
            try
            {
                var calls = await Observe(null, "inbox");
                opened = calls.Min(c => c.Issued);
                if (app.accounts.Length != 2 || !app.accounts.All(a => a.Sample && a.Id is "work" or "personal"))
                    throw new BenchmarkStop("This is not the synthetic mailbox.");
                Remember("start");
                before = Host();
                (work, busy) = (BenchmarkScreen.Processors(), self.TotalProcessorTime);
                if (run.Scenario != "start") await Exercise();
                Remember("end");
                after = Host();
                if (run.Smoke && run.Scenario == "idle")
                {
                    await CheckSearchPosition();
                    await CheckSavedSearches();
                    await CheckHistoryLink();
                    await CheckMailboxAddress();
                    await CheckMenuSelection();
                    CheckQuickActions();
                    await CheckReaderCommands();
                }
            }
            catch (Exception e)
            {
                failure = app.opening.IsFaulted ? "The mailbox did not open. " + BenchmarkRun.Describe(app.opening.Exception!.InnerException!)
                    : failed ?? BenchmarkRun.Describe(e);
                if (trial is { Expected: not null } current && !app.opening.IsFaulted)
                    failure += ListFailure(current);
                else if (trial is { Expected: null, Drawn: 0, LastFrame: not "none" } action)
                    failure += $" Last placement failure: {action.LastFrame}.";
            }
            ended = true;
            CompositionTarget.Rendered -= Drawn;
            trial = null;
            try
            {
                self.Refresh();
                var end = BenchmarkScreen.Processors();
                double all = end.All - work.All, others = end.Used - work.Used - (self.TotalProcessorTime - busy).Ticks;
                var receipt = new
                {
                    schema = 7, platform = "Windows", endpoint = "screenCopy", scenario = run.Scenario, smoke = run.Smoke,
                    messages = 2 * (run.Smoke ? BenchmarkFixture.SmokePerAccount : BenchmarkFixture.PerAccount),
                    warmups = run.Smoke ? SmokeWarm : Warm, rounds = run.Smoke ? SmokeRounds : Rounds,
                    build = run.Build, fixture = BenchmarkRun.Fixture, managedDebug = ManagedDebug,
                    requestedNs = run.Requested, enteredNs = BenchmarkRun.Entered, windowNs = made, loadedNs = loaded, openedNs = opened,
                    startHost = before, endHost = after,
                    otherWork = samples.Count > 1 && all > 0 ? Math.Round(Math.Max(0, others / all), 4) : (double?)null,
                    memory, samples, backfill = fills, failure
                };
                await File.WriteAllTextAsync(Path.Combine(run.Root, "receipt.json"), JsonSerializer.Serialize(receipt, BenchmarkRun.Json));
                Environment.ExitCode = failure == null ? 0 : 1;
            }
            catch (Exception e)
            {
                BenchmarkRun.Fault("receipt", e);
                Environment.ExitCode = 1;
            }
            finally { await app.Shut(); }
        }

        private async Task CheckSavedSearches()
        {
            const string name = "Travel plans";
            await app.mail.SaveSearch("work", name, BenchmarkFixture.Common.Query);
            await app.mail.SaveSearch("personal", name, "is:unread");
            await Do(app.LoadSearches);
            await Do(app.OpenSearch);
            app.search.Text = "Travel";
            await Settle();
            app.SuggestSearches();
            if (app.search.ItemsSource is not System.Collections.IEnumerable items)
                throw new BenchmarkStop("Saved searches were missing from suggestions.");
            var choices = items.OfType<TextBlock>().Select(item => item.Tag).OfType<SavedSearch>()
                .Where(row => row.Name == name).ToArray();
            if (choices.Length != 2 || choices.Select(row => row.Title).Distinct().Count() != 2)
                throw new BenchmarkStop("Same-name suggestions hid their mailbox.");
            var work = choices.Single(row => row.AccountId == "work");
            await Do(() => app.OpenSavedSearch(work));
            if (app.AccountId != "work" || app.Query != BenchmarkFixture.Common.Query ||
                !app.Rows.Any() || app.Rows.Any(row => row.Key.Account != "work") ||
                app.Scope.Any(owner => owner.Id != "work") || app.providerSearch != null)
                throw new BenchmarkStop("The saved search included another mailbox or started an online search.");
            var other = app.saved.SingleOrDefault(row => row.Name == name && row.AccountId == "personal");
            if (other == null) throw new BenchmarkStop("The other mailbox’s saved search disappeared.");
            await Do(() => app.OpenSavedSearch(other));
            if (app.AccountId != "personal" || app.Query != "is:unread" || app.providerSearch != null ||
                app.Rows.Any(row => row.Key.Account != "personal"))
                throw new BenchmarkStop("Choosing the second saved search kept the wrong mailbox.");
            await Do(() => app.Go(Inbox));
            if (app.AccountId != null || app.searching || app.place != Inbox)
                throw new BenchmarkStop("The Inbox button kept a saved search’s temporary mailbox.");
            await Do(() => app.OpenSavedSearch(app.saved.Single(row => row.Name == name && row.AccountId == "work")));
            await Do(app.ShowSettings);
            var signature = app.accounts.Single(a => a.Id == "work").Signature;
            await Do(() => app.SaveSignature(app.accounts.Single(a => a.Id == "work"), signature + " Updated"));
            if (!app.saved.Any(row => row.Name == name && row.Current(app.accounts, app.SavedSearchAccount)))
                throw new BenchmarkStop("Editing a signature left Settings with an outdated search.");
            await Do(app.CloseSettings);
            await Do(app.CloseSearch);
            if (app.AccountId != null || app.searching || app.accountSwitcher.Label.Text != "All accounts")
                throw new BenchmarkStop("Closing a saved search did not restore All accounts.");
            await Do(() => app.OpenSavedSearch(work));
            if (app.searching) throw new BenchmarkStop("An old suggestion could reopen a closed search.");
            await CheckTemporaryMailbox(name);
            await Do(app.ShowSettings);
            await Do(() => app.SaveSignature(app.accounts.Single(a => a.Id == "work"), signature));
            var personal = app.saved.Single(item => item.Name == name && item.AccountId == "personal");
            await Do(() => app.RemoveSavedSearch(personal));
            await Do(app.CloseSettings);
            if (app.saved.Single(item => item.Name == name).AccountId != "work")
                throw new BenchmarkStop("Removing a saved search also changed another mailbox.");
            await app.mail.SaveSearch("work", name, null);
            await Do(app.LoadSearches);
            await Top();
            Expect(BenchmarkFixture.Inbox);
        }

        // The shown text may leave out the middle of the address, but never lose an end to the control's own trimming.
        private void CheckAddress(TextBlock label, string address)
        {
            app.root.UpdateLayout();
            var ends = label.Text.Split('…');
            bool matches = label.Text == address ||
                ends is [{ Length: > 0 } head, var tail] && address.StartsWith(head, StringComparison.Ordinal) &&
                address.EndsWith(tail, StringComparison.Ordinal);
            if (!matches || label.IsTextTrimmed || AutomationProperties.GetName(label) != address)
                throw new BenchmarkStop("A mailbox label did not show its address.");
        }

        // The sample accounts don't import mail. Exercise the real status
        // control with a caption, then retire it as a completed check would.
        private async Task CheckHistoryLink()
        {
            const string caption = "Older mail in 2 accounts";
            var button = app.historyLink;
            app.SetHistoryLink(caption, detail: "985 on device");
            try
            {
                button.UpdateLayout();
                if (!button.Focus(FocusState.Keyboard) || AutomationProperties.GetName(button) != caption ||
                    button.Flyout is not MenuFlyout menu)
                    throw new BenchmarkStop("The mail history caption was not keyboard accessible.");
                const string count = "1,225 on device";
                app.SetHistoryLink(caption, detail: count);
                button.UpdateLayout();
                if (app.historyCount.Text != count || app.historyCount.ActualHeight <= 0 || app.historyCount.IsTextTrimmed ||
                    AutomationProperties.GetItemStatus(button) != count || AutomationProperties.GetName(button) != caption ||
                    AutomationProperties.GetLiveSetting(app.historyNote) != AutomationLiveSetting.Polite ||
                    AutomationProperties.GetLiveSetting(button) != AutomationLiveSetting.Off || !app.HasFocus(button))
                    throw new BenchmarkStop("Mail history did not update its count independently of the caption.");
                var peer = FrameworkElementAutomationPeer.FromElement(button) ??
                    FrameworkElementAutomationPeer.CreatePeerForElement(button);
                if (peer?.GetPattern(PatternInterface.Invoke) is not IInvokeProvider show)
                    throw new BenchmarkStop("The mail history caption was missing its action.");
                show.Invoke();
                await Settle(() => menu.IsOpen, "opening account status");
                var choices = menu.Items.OfType<RadioMenuFlyoutItem>().ToArray();
                if (choices.Length != 3 || !choices[0].IsChecked || app.AccountId != null ||
                    app.accounts.Any(a => !choices.Any(item => item.Text.StartsWith(a.Email, StringComparison.Ordinal))))
                    throw new BenchmarkStop("Opening mail history changed the scope or omitted a mailbox.");
                app.SetHistoryLink("");
                if (!menu.IsOpen || button.Visibility != Visibility.Visible)
                    throw new BenchmarkStop("Finishing mail history interrupted the open account menu.");
                if (app.historyCount.Visibility != Visibility.Collapsed || AutomationProperties.GetItemStatus(button) != "")
                    throw new BenchmarkStop("Finishing mail history left a stale count in the open menu.");
                menu.Hide();
                await Settle(() => !menu.IsOpen && button.Visibility == Visibility.Collapsed, "closing account status");
            }
            finally { app.SetHistoryLink("", reset: true); }
            if (app.HasFocus(button) || app.AccountId != null)
                throw new BenchmarkStop("Completed mail history left a stale account action.");
        }

        // The top of the sidebar names the mailbox by its address, never by the short label of a message row.
        private async Task CheckMailboxAddress()
        {
            var both = app.accounts;
            var work = both.Single(a => a.Id == "work");
            var button = app.accountSwitcher.Button;
            var label = app.accountSwitcher.Label;
            if (!app.MailboxInline) throw new BenchmarkStop("Expected the mailbox sidebar beside the inbox.");

            string Shows(string address)
            {
                app.UpdateMailboxScope();
                CheckAddress(label, address);
                if (AutomationProperties.GetName(button) != address ||
                    ToolTipService.GetToolTip(button) as string != $"Switch account · {address}")
                    throw new BenchmarkStop("The account switcher did not name the whole address.");
                return label.Text;
            }

            if (Shows("All accounts") != "All accounts") throw new BenchmarkStop("The combined view lost its name.");
            await Do(() => app.ShowMailbox("work"));
            Shows(work.Email);
            if (app.mailboxNote.Text != "Work · Sample mail" || app.compactLabels["work"] != "Work")
                throw new BenchmarkStop("The address replaced the sample notice or the short label in message rows.");
            await Do(() => app.ShowMailbox(null));

            button.Focus(FocusState.Programmatic);
            try
            {
                // One connected mailbox leaves the selection empty.
                app.ReplaceAccounts([work]);
                if (app.AccountId != null) throw new BenchmarkStop("A single mailbox needed a selection.");
                Shows(work.Email);

                // Too long for any sidebar, and alike at both ends.
                const string books = "brightwater-accounts-team@example.org", bills = "brightwater-billing-team@example.org";
                app.ReplaceAccounts([.. both.Select(a => a with { Email = a.Id == "work" ? books : bills })]);
                Shows("All accounts");
                app.chosen = "work";
                string first = Shows(books);
                app.chosen = "personal";
                if (first == Shows(bills)) throw new BenchmarkStop("Two mailboxes looked the same in the sidebar.");
                if (!app.HasFocus(button)) throw new BenchmarkStop("Changing the address moved the keyboard focus.");
            }
            finally
            {
                app.chosen = null;
                app.ReplaceAccounts(both);
                app.UpdateMailboxScope();
            }
            await Top();
            Expect(BenchmarkFixture.Inbox);
        }

        private async Task CheckTemporaryMailbox(string name)
        {
            async Task OpenWork()
            {
                await Do(app.LoadSearches);
                await Do(() => app.OpenSavedSearch(app.saved.Single(row => row.Name == name && row.AccountId == "work")));
                if (!app.searching || !app.FromAllAccounts || app.AccountId != "work")
                    throw new BenchmarkStop("The saved search failed to select Work.");
                CheckAddress(app.chooserScope, app.Owner("work").Email);
                CheckAddress(app.accountSwitcher.Label, app.Owner("work").Email);
            }

            await OpenWork();
            await Do(() => app.OpenSendingOutbox(app.mail, "work"));
            if (app.searching || app.AccountId != null || app.place.Kind != Kind.Outbox)
                throw new BenchmarkStop("Open Outbox kept the temporary search account.");
            await Do(() => app.Go(Inbox));

            await OpenWork();
            await Do(() => app.PickMailbox("work"));
            await Do(() => app.Go(Inbox));
            if (app.AccountId != "work")
                throw new BenchmarkStop("Picking Work while searching did not keep Work selected.");
            await Do(() => app.PickMailbox(null));
            await Do(() => app.ShowMailbox("removed"));
            if (app.AccountId != null) throw new BenchmarkStop("The switcher selected a removed mailbox.");

            // Simulate the snapshots returned by Reload without deleting fixture mail.
            var both = app.accounts;
            try
            {
                await OpenWork();
                app.ReplaceAccounts([both.Single(a => a.Id == "work")]);
                if (!app.searching) throw new BenchmarkStop("Losing Personal closed a Work-only search.");
                await Do(app.CloseSearch);
                app.ReplaceAccounts(both);
                if (app.AccountId != null)
                    throw new BenchmarkStop("Adding a mailbox brought back a temporary choice.");

                await OpenWork();
                app.ReplaceAccounts([both.Single(a => a.Id == "personal")]);
                if (app.searching || app.Query.Length != 0 || app.chosen != null)
                    throw new BenchmarkStop("Removing Work left its search on Personal.");
            }
            finally { app.ReplaceAccounts(both); }
            await Do(() => app.Go(Inbox));
        }

        // Replay the late movement of a grouped list after its first frame,
        // then a deliberate scroll. Neither belongs to a timing sample.
        private async Task CheckSearchPosition()
        {
            app.timer.Stop();
            await Do(() => app.Find(BenchmarkFixture.Common.Query));
            if (ListScroller(app.list) is not ScrollViewer viewer || viewer.ScrollableHeight < 56)
                throw new BenchmarkStop("The search has no space to scroll.");
            await Task.Delay(70);
            if (app.endPositioning == null) throw new BenchmarkStop("The first results lost their layout guard.");
            bool moved = false;
            void Changed(object? sender, ScrollViewerViewChangedEventArgs e) => moved |= viewer.VerticalOffset > 0.5;
            viewer.ViewChanged += Changed;
            try
            {
                viewer.ChangeView(null, 28, null, true);
                await Settle(() => moved && viewer.VerticalOffset < 0.5);
            }
            finally { viewer.ViewChanged -= Changed; }

            // Use the same input version as a wheel or touch on the list.
            app.listInput++;
            viewer.ChangeView(null, 56, null, true);
            await Settle(() => viewer.VerticalOffset > 28);
            await Task.Delay(550);
            if (viewer.VerticalOffset <= 28)
                throw new BenchmarkStop("Initial layout overrode a later scroll.");
            await Do(app.CloseSearch);
            Expect(BenchmarkFixture.Inbox);

            // A result on a later page should survive the trip through Search.
            await Do(app.Older);
            var original = app.Rows.ElementAt(54);
            app.Choose(original);
            app.FocusList(original);
            bool AtOriginal() => app.Selected?.Key == original.Key && app.FocusedRow?.Key == original.Key;
            await Settle(() => AtOriginal() && app.RowTop(original, visible: true) != null,
                "selecting an older conversation");
            async Task ReturnToInbox(bool interrupt = false, bool atStart = false)
            {
                // Simulate mail that arrives between leaving the Inbox and returning to it.
                var head = (Row)app.Rows.First().Source;
                app.arrivals.Reset();
                app.arrivals.Update(app.AccountId, new[] { head with { At = head.At - 1 } }, atTop: true);
                await Do(() => app.Find(BenchmarkFixture.Common.Query));
                Expect(BenchmarkFixture.Common);
                await Do(async () =>
                {
                    var returning = app.CloseSearch();
                    // A resize requests another page while the first one is still loading.
                    await Task.WhenAll(returning, app.Load(reread: true));
                    if (interrupt) app.windowInput++;
                });
                if (atStart)
                {
                    await Settle(() => app.FocusedRow?.Key == app.Rows.First().Key &&
                        app.listScroller is { VerticalOffset: < 1 } && app.newMail.Visibility == Visibility.Collapsed &&
                        app.Selected?.Key == original.Key, "keeping the newest message in view after a resize");
                    return;
                }
                await Settle(() => AtOriginal() && app.newMail.Visibility == Visibility.Visible &&
                    app.Selected is Entry selected && app.RowTop(selected, visible: true) != null,
                    "returning to an older conversation with new mail above it");
                await Do(app.ShowArrivals);
                await Settle(() => app.listScroller is { VerticalOffset: < 1 } && app.newMail.Visibility == Visibility.Collapsed &&
                    app.Selected?.Key == original.Key,
                    "showing new mail after search");
            }
            await ReturnToInbox();
            // The jump moves focus to the newest message without selecting it.
            if (app.SelectedPosition(app.AccountId) is not { Top: null, Inbox: not null, AtStart: true })
                throw new BenchmarkStop("The offscreen selection lost its Inbox position.");
            await ReturnToInbox(atStart: true);

            // Scroll back to the selection before interrupting its restoration.
            app.listInput++;
            var previous = app.Rows.Single(e => e.Key == original.Key);
            app.list.ScrollIntoView(previous);
            app.FocusList(previous);
            await Settle(() => AtOriginal() && app.RowTop(previous, visible: true) != null,
                "returning to the older row before an interrupted resize");
            await ReturnToInbox(interrupt: true);

            // Messages in two accounts can arrive several screens apart.
            // Reach both without opening either or moving the selection.
            var entries = app.Rows.Where(e => !e.OutsidePage).ToArray();
            var selectedRow = entries.Single(e => e.Key == original.Key);
            var target = entries.Skip(24).First(e => e.Source is Row { Folder: "inbox" } &&
                e.Key.Account != entries[0].Key.Account);
            app.list.ScrollIntoView(selectedRow);
            app.FocusList(selectedRow);
            await Settle(() => AtOriginal() && app.RowTop(selectedRow, visible: true) != null &&
                app.RowTop(target, visible: true) == null, "selecting a message below the new mail");
            var seen = app.arrivals.Capture() ?? throw new BenchmarkStop("Missing Inbox history.");
            var pending = new InboxArrivals.Arrival(((Row)target.Source).Key, ((Row)target.Source).At,
                Array.IndexOf(entries, target));
            var newest = (Row)entries[0].Source;
            var first = new InboxArrivals.Arrival(newest.Key, newest.At, 0);
            app.UpdateArrivals(entries, seen with { Waiting = new[] { first, pending } });
            if (app.newMail.Visibility != Visibility.Visible || app.NewMailTarget()?.Key != target.Thread)
                throw new BenchmarkStop("The second mailbox lost its pending message.");
            await Settle(() => app.newMail.IsLoaded && app.newMail.ActualHeight > 0, "showing New mail");
            if (!app.newMail.Focus(FocusState.Keyboard)) throw new BenchmarkStop("Could not focus New mail.");
            var peer = FrameworkElementAutomationPeer.FromElement(app.newMail) ??
                FrameworkElementAutomationPeer.CreatePeerForElement(app.newMail);
            if (peer?.GetPattern(PatternInterface.Invoke) is not IInvokeProvider jump)
                throw new BenchmarkStop("New mail is missing its action.");
            bool Uncovered() => app.RowTop(target, visible: true) is double y &&
                app.list.ContainerFromItem(target) is ListViewItem item &&
                y + item.ActualHeight <= app.newMail.TransformToVisual(app.list).TransformPoint(default).Y;
            jump.Invoke();
            await Settle(() => app.HasFocus(app.newMail) && Uncovered() &&
                app.listScroller is { VerticalOffset: >= 1 } && app.newMail.Visibility == Visibility.Visible &&
                app.NewMailTarget()?.Key == first.Key && app.Selected?.Key == original.Key,
                "showing the other mailbox’s new message with focus still on New mail");

            // A search with no matches discards every list container. Coming
            // back should show the same message and keep the second jump.
            await Do(() => app.Find("spokeabsentmail"));
            if (app.Rows.Any()) throw new BenchmarkStop("Expected no search hits.");
            await Do(app.CloseSearch);
            target = app.Rows.Single(e => e.Thread == pending.Key);
            await Settle(() => app.HasFocus(app.newMail) && Uncovered() &&
                app.NewMailTarget()?.Key == first.Key && app.Selected?.Key == original.Key,
                "returning to the first arrival without selecting it");
            jump.Invoke();
            await Settle(() => app.FocusedRow?.Key == entries[0].Key && app.listScroller is { VerticalOffset: < 1 } &&
                app.newMail.Visibility == Visibility.Collapsed && app.Selected?.Key == original.Key,
                "showing the newest message on the second jump");
            await Do(() => app.Find("spokeabsentmail"));
            await Do(app.CloseSearch);
            await Settle(() => app.FocusedRow?.Key == entries[0].Key && app.listScroller is { VerticalOffset: < 1 } &&
                app.newMail.Visibility == Visibility.Collapsed && app.Selected?.Key == original.Key,
                "returning to the newest message after the last jump");

            // Changing mailbox can retain a matching conversation, never one from the other account.
            await Do(() => app.Find(BenchmarkFixture.Common.Query));
            var hit = app.Rows.ElementAt(6);
            app.Choose(hit);
            await Do(() => app.ShowMailbox(hit.Key.Account));
            await Settle(() => app.Selected?.Key == hit.Key, "narrowing the search");
            var other = hit.Key.Account == "personal" ? "work" : "personal";
            await Do(() => app.ShowMailbox(other));
            if (!app.Rows.Any() || app.Rows.Any(row => row.Key.Account != other) ||
                (app.Selected is Entry selected && selected.Key.Account != other))
                throw new BenchmarkStop("Switching mailboxes kept another account’s result.");
            await Do(app.CloseSearch);
            await Do(() => app.ShowMailbox(null));
            await Top();
            Expect(BenchmarkFixture.Inbox);
        }

        // Outside the timed run, change both flags before the list hears
        // about them. The command names must describe what a click will do.
        private async Task CheckReaderCommands()
        {
            app.timer.Stop();
            await Settle();
            await CheckFlags(app.Rows.First());
            app.Quietly(app.list.SelectedItems.Clear);
            app.UpdateCommands();
            app.look = app.look with { ReadingPane = true };
            app.Arrange();
            // Arrange refreshes the newly visible toolbar before the asynchronous
            // page reload can select a conversation and repair stale commands.
            if (!app.panes || app.Targets.Length != 0 || app.replyButton.IsEnabled ||
                (app.ActiveReplies is { } bar && (bar.Reply.IsEnabled || bar.ReplyAll != null || bar.Forward.IsEnabled)) ||
                app.replyButton.Visibility != Visibility.Collapsed)
                throw new BenchmarkStop("A reader with no selection retained the previous reply command.");
            await Settle(() => app.Selected?.Thread != null && app.shown?.Thread == app.Selected.Thread);
            if (app.Targets is not [{ Thread: not null }] || !app.replyButton.IsEnabled ||
                app.replyButton.Visibility != Visibility.Visible || app.replyButton.Label != app.ReplyLabel(app.Targets))
                throw new BenchmarkStop("A hidden reader did not refresh its commands after changing panes.");
            await CheckFlags(app.Rows.First(row => row.Key != app.shown?.Key));

            await Do(() => app.Find(BenchmarkFixture.Common.Query));
            var hit = app.Rows.ElementAt(39);
            app.Choose(hit);
            app.FocusList(hit);
            await Settle(() => app.RowTop(hit, visible: true) != null && app.shown?.Key == hit.Key,
                "selecting a search result in the reading pane");
            await Do(() => app.ShowMailbox(hit.Key.Account));
            await Settle(() => app.Selected is Entry selected && selected.Key == hit.Key &&
                app.shown?.Key == hit.Key && app.RowTop(selected, visible: true) != null,
                "keeping the open result visible after narrowing the search");
            await Do(app.CloseSearch);
            await Do(() => app.ShowMailbox(null));
        }

        private async Task CheckFlags(Entry row)
        {
            if (row.Thread is not ThreadKey key)
                throw new BenchmarkStop("Expected a conversation in the inbox.");
            var star = await app.mail.Mutate([key], Mutation.Star(!row.Starred));
            var read = await app.mail.Mutate([key], Mutation.Read(row.Unread));
            await app.OpenEntry(row);
            CheckTarget("The reader commands used stale list flags.");
            CheckInlineReplies();
            if (app.ActiveReplies?.ReplyAll is { } originalAll) await CheckReplyResize(originalAll);
            // Exercise a recipient change on the same open letter, outside the timed trials.
            var original = app.replyAllThread;
            try
            {
                app.replyAllThread = original == key ? null : key;
                app.UpdateCommands();
                CheckInlineReplies();
                var button = app.ActiveReplies?.ReplyAll;
                app.UpdateCommands();
                if (button != app.ActiveReplies?.ReplyAll) throw new BenchmarkStop("Reply all was replaced during a refresh.");
                if (button != null) await CheckReplyResize(button);
            }
            finally
            {
                app.replyAllThread = original;
                app.UpdateCommands();
            }
            CheckInlineReplies();
            await CheckReplyResize(app.ActiveReplies!.Forward);
            app.Return();
            // Esc and then U, before the list refreshes.
            CheckTarget("Returning to the list brought back its stale flags.");
            await app.mail.Undo(read.ReceiptId);
            await app.mail.Undo(star.ReceiptId);

            void CheckTarget(string problem)
            {
                if (app.Targets is not [var target] || target.Thread != key || target.Starred == row.Starred ||
                    target.Unread == row.Unread || app.star.Label != StarLabel([target]) || app.unread.Label != ReadLabel([target]))
                    throw new BenchmarkStop(problem);
            }
        }

        private async Task CheckReplyResize(Button button)
        {
            var view = app.reading;
            bool Visible()
            {
                if (button.FocusState != FocusState.Keyboard || !button.IsLoaded || button.ActualHeight <= 0) return false;
                double top = button.TransformToVisual(view).TransformPoint(default).Y;
                return top >= -1 && top + button.ActualHeight <= view.ActualHeight + 1;
            }

            string name = AutomationProperties.GetAutomationId(button);
            await Settle(() => button.IsLoaded && button.ActualHeight > 0, "showing " + name);
            if (!button.Focus(FocusState.Keyboard)) throw new BenchmarkStop("Could not focus " + name);
            await Settle(Visible, "focusing " + name);
            var (width, height) = (view.Width, view.Height);
            var originalSize = view.ActualSize;
            try
            {
                // Reflow only this viewport. Focus must survive without another Tab.
                view.Width = 232;
                view.Height = 156;
                await Settle(() => view.ActualWidth <= 233 && view.ActualHeight <= 157 && Visible(),
                    "keeping " + name + " in view after reflow");
            }
            finally
            {
                view.Width = width;
                view.Height = height;
            }
            await Settle(() => view.ActualSize == originalSize && Visible(), "restoring " + name);
        }

        private void CheckInlineReplies()
        {
            if (app.ActiveReplies is not { } bar || bar.Panel.Parent is not Letter last || app.reader.Children[^1] != last ||
                app.reader.Children.OfType<Letter>().Count(l => l.Actions != null) != 1 ||
                last.Children[^1] != bar.Panel ||
                bar.Reply.Content as string != ReplyAction(app.Targets) ||
                AutomationProperties.GetName(bar.Reply) != app.ReplyLabel(app.Targets, compact: false) ||
                !bar.Reply.IsEnabled || !bar.Reply.IsTabStop || !bar.Forward.IsTabStop ||
                AutomationProperties.GetAutomationId(bar.Forward) != "ConversationForward" ||
                !bar.Forward.IsEnabled ||
                (bar.ReplyAll != null) != (app.Conversation == app.replyAllThread) ||
                bar.Panel.Children.Count != (bar.ReplyAll == null ? 2 : 3) ||
                bar.Panel.Children[0] != bar.Reply || bar.Panel.Children[^1] != bar.Forward ||
                bar.ReplyAll is { } all && (bar.Panel.Children[1] != all || !all.IsEnabled || !all.IsTabStop ||
                    all.Visibility != Visibility.Visible || AutomationProperties.GetAutomationId(all) != "ConversationReplyAll"))
                throw new BenchmarkStop("The conversation lost its direct, keyboard-accessible reply actions.");
            // Reply stays reachable when the conversation footer is offscreen.
            // Reply all belongs in the footer and overflow, never on the toolbar.
            if (!app.commands.PrimaryCommands.Contains(app.replyButton) ||
                app.commands.SecondaryCommands.Contains(app.replyButton) ||
                AutomationProperties.GetAutomationId(app.replyButton) != "ReaderToolbarReply" ||
                app.commands.PrimaryCommands.Contains(app.replyAll) ||
                !app.commands.SecondaryCommands.Contains(app.replyAll))
                throw new BenchmarkStop("The reader must keep Reply on the toolbar and Reply all in the menu.");
            try
            {
                bar.Panel.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
                var actions = bar.Panel.Children.OfType<Button>().Where(button => button.Visibility == Visibility.Visible).ToArray();
                double width = actions.Max(button => button.DesiredSize.Width), height = actions.Max(button => button.DesiredSize.Height);
                bar.Panel.Measure(new Size(width, double.PositiveInfinity));
                if (bar.Panel.DesiredSize.Width > width + 1 || bar.Panel.DesiredSize.Height <= height)
                    throw new BenchmarkStop("Reply actions did not wrap within a narrow conversation.");
            }
            finally { bar.Panel.InvalidateMeasure(); }
        }

        // A row button must keep its own account and flags even inside a
        // combined inbox selection. Simulate a thread refresh during a press.
        private void CheckQuickActions()
        {
            var row = app.Rows.First();
            var other = app.Rows.First(r => r.Key.Account != row.Key.Account);
            var selection = app.Selected;
            if (app.list.ContainerFromItem(row) is not ListViewItem item ||
                app.list.ContainerFromItem(app.Rows.ElementAt(1)) is not ListViewItem neighbor)
                throw new BenchmarkStop("Expected two visible inbox rows.");
            var previous = app.shown;
            if (item.ContentTemplateRoot is not Grid cell || !app.rowParts.TryGetValue(cell, out var parts) ||
                parts.Done.Visibility != Visibility.Visible || !parts.Done.IsTabStop || !parts.Done.UseSystemFocusVisuals ||
                AutomationProperties.GetName(parts.Done) != "Done" || ToolTipService.GetToolTip(parts.Done) as string != "Done")
                throw new BenchmarkStop("The inbox row lost its named, keyboard-accessible Done checkmark.");
            app.Quietly(() =>
            {
                app.Choose(row);
                app.list.SelectedItems.Add(other);
            });
            try
            {
                app.shown = row with { Starred = false, Unread = true };
                app.Reveal(item);
                var pressed = app.hover;
                var done = app.RowDoneRows(cell);
                if (done() is not [{ Starred: false, Unread: true }])
                    throw new BenchmarkStop("Done missed its row's current conversation flags.");
                if (app.QuickRows(pressed) is not [{ Starred: false, Unread: true }] ||
                    AutomationProperties.GetName(app.quickStar) != "Star" ||
                    AutomationProperties.GetName(app.quickRead) != "Mark as read")
                    throw new BenchmarkStop("Row actions missed the latest conversation flags.");

                app.shown = row with { Starred = true, Unread = false };
                if (app.QuickRows(pressed).Length != 0 ||
                    app.QuickRows(app.hover) is not [var target] || target.Thread != row.Thread ||
                    !target.Starred || target.Unread || AutomationProperties.GetName(app.quickStar) != "Remove star" ||
                    AutomationProperties.GetName(app.quickRead) != "Mark as unread" ||
                    app.Targets.Length != 2 || !app.Targets.Contains(other))
                    throw new BenchmarkStop("A row action changed direction or followed the selection.");
                if (done() is not [var finished] || finished.Thread != row.Thread || !finished.Starred || finished.Unread ||
                    app.Targets.Length != 2 || !app.Targets.Contains(other))
                    throw new BenchmarkStop("Done followed a different selection or stale flags.");

                pressed = app.hover;
                var scope = app.chosen;
                try
                {
                    app.chosen = other.Key.Account;
                    if (app.QuickRows(pressed).Length != 0)
                        throw new BenchmarkStop("A row action survived a mailbox switch.");
                    if (done().Length != 0)
                        throw new BenchmarkStop("A Done press survived a mailbox switch.");
                }
                finally { app.chosen = scope; }

                app.Reveal(neighbor);
                if (app.QuickRows(pressed).Length != 0 || app.QuickRows(app.hover).Length != 1)
                    throw new BenchmarkStop("A press followed the buttons to another conversation.");
                if (done() is not [var own] || own.Key != row.Key)
                    throw new BenchmarkStop("Done followed the hover strip to another conversation.");

                // A new message blocks Done in the reader. Row updates can still
                // rebind a disabled checkmark before Back reveals the inbox.
                app.Reveal(null);
                if (app.panes || app.detail || !parts.Done.IsEnabled)
                    throw new BenchmarkStop("Expected an enabled Done button in the full inbox.");
                var hadNewMessage = app.readerHasNewMessage;
                try
                {
                    app.detail = true;
                    app.PlacePanes();
                    app.readerHasNewMessage = true;
                    app.RefreshDoneActions();
                    if (app.CanFinish([row]) || !parts.Done.IsEnabled)
                        throw new BenchmarkStop("The reader and hidden list shared a Done update.");
                    app.Fill(item, row);
                    if (parts.Done.IsEnabled)
                        throw new BenchmarkStop("A rebound row ignored the newer message.");
                }
                finally
                {
                    app.readerHasNewMessage = hadNewMessage;
                    app.detail = false;
                    app.PlacePanes();
                }
                if (!parts.Done.IsEnabled)
                    throw new BenchmarkStop("Returning to the inbox left Done disabled.");
            }
            finally
            {
                app.Reveal(null);
                app.shown = previous;
                app.Quietly(() => app.Choose(selection ?? row));
            }
        }

        // A sync can replace the selection while the person is choosing
        // a snooze time. Exercise the same guard the menus and chooser use.
        private async Task CheckMenuSelection()
        {
            var rows = app.Rows.Take(2).ToArray();
            if (rows.Length != 2) throw new BenchmarkStop("The sample inbox needs two rows.");
            app.Choose(rows[0]);
            var check = app.CheckSelection(app.Targets);
            if (!check()) throw new BenchmarkStop("A menu rejected its own selection.");
            // Simulate a refresh between showing the label and invoking it.
            // Capture the planned change without writing to the benchmark mailbox.
            Entry[]? applied = null;
            Task Capture(Entry[] targets) { applied = targets; return Task.CompletedTask; }
            foreach (bool multiple in new[] { false, true })
            {
                if (multiple) app.Quietly(() => app.list.SelectedItems.Add(rows[1]));
                var current = app.Targets;
                if (current.Length != (multiple ? 2 : 1)) throw new BenchmarkStop("Unexpected menu selection.");
                bool unread = !current.Any(r => r.Unread);
                bool starred = !current.All(r => r.Starred);
                var original = current.Select(r => r with { Unread = unread, Starred = starred }).ToArray();
                applied = null;
                await app.OnMenuRows(original, Capture)();
                if (applied == null || ReadLabel(applied) != ReadLabel(original) || StarLabel(applied) != StarLabel(original))
                    throw new BenchmarkStop("A menu reversed the displayed read or star action.");
                var source = (Row)original[0].Source;
                foreach (var previous in new[] { source with { At = source.At - 1 }, source with { Count = source.Count - 1 } })
                {
                    original[0] = original[0] with { Source = previous };
                    applied = null;
                    await app.OnMenuRows(original, Capture)();
                    if (applied != null || !app.notice.IsOpen)
                        throw new BenchmarkStop("A menu change included a new reply.");
                    app.notice.IsOpen = false;
                }
            }
            app.Choose(rows[1]);
            if (check()) throw new BenchmarkStop("A menu followed a different selection.");
            app.notice.IsOpen = false;
        }

        private static bool ManagedDebug =>
#if DEBUG
            true;
#else
            false;
#endif

        private async Task Exercise()
        {
            if (run.Scenario == "sync") _ = Fill();
            var searches = BenchmarkFixture.Searches(run.Smoke);
            int warm = run.Smoke ? SmokeWarm : Warm, rounds = run.Smoke ? SmokeRounds : Rounds;
            await Settle();
            for (round = -warm; round < rounds; round++)
            {
                if (round == 0) Remember("warm");
                int i = round < 0 ? round + warm : round;
                await Open(i % 2 == 0 ? "work" : "personal", (i + 1) % BenchmarkFixture.Lengths.Length);
                await Search(searches[i % searches.Length]);
                await TypeSearch();
                if (!run.Smoke)
                {
                    while (app.Rows.Count() < BenchmarkFixture.LongInbox.Rows)
                    {
                        int count = app.Rows.Count();
                        await Do(app.Older);
                        if (app.Rows.Count() == count) throw new BenchmarkStop("The list did not get longer.");
                    }
                    Expect(BenchmarkFixture.LongInbox);
                    await Act(".paged");
                }
                await Do(() => app.ShowMailbox("personal"));
                Expect(BenchmarkFixture.PersonalInbox);
                await Act("");
                await Do(() => app.ShowMailbox(null));
                Expect(BenchmarkFixture.Inbox);
            }
        }

        private async Task Open(string account, int ordinal)
        {
            var key = (account, BenchmarkFixture.Thread(account, ordinal));
            app.notice.IsOpen = false;
            app.FocusList(app.Rows.FirstOrDefault(r => r.Key == key) ?? throw new BenchmarkStop("The conversation is not in the inbox."));
            await Settle();
            if (app.FocusedRow?.Key != key) throw new BenchmarkStop("The row did not take the focus.");
            var calls = await Measure("thread." + BenchmarkFixture.Conversations[ordinal], key.Item2,
                () => Reading(key, BenchmarkFixture.Lengths[ordinal]), Beside(app.list, app.list.ActualHeight), t => screen.Press(t, VirtualKey.Enter));
            if (calls[0].Data is not Message[] mail || !BenchmarkFixture.Holds(mail, account, ordinal))
                throw new BenchmarkStop("The cached thread did not match the fixture.");
            if (!BenchmarkFixture.Holds(Displayed(), account, ordinal))
                throw new BenchmarkStop("The window shows other messages.");
            if (Body(app.reader.Children[^1]) != Plain(mail[^1].Body))
                throw new BenchmarkStop("The visible body is not the latest message.");
            // Exercise the actual controls outside all timed operations, only in the short test.
            if (run.Smoke && run.Scenario == "idle" && round == SmokeRounds - 1)
                await ExerciseHistory(app.reader.Children.OfType<History>().Single(), mail[..^1]);
            app.Return();
            await Settle();
        }

        private async Task Search(BenchmarkPage page)
        {
            await Top();
            // What a saved search or the filter dialog does. A whole query cannot be typed at once.
            await MeasureList("search." + page.Name, page, t =>
            {
                t.Start = BenchmarkClock.Now;
                if (!queue.TryEnqueue(() =>
                {
                    t.Received = BenchmarkClock.Now;
                    _ = app.Run(() => app.Find(page.Query));
                })) throw new BenchmarkStop("Windows did not queue the search.");
            });
            if (round < 0 && page.Name == "rare") await RecyclePassage();
            await MeasureList("list.inbox", BenchmarkFixture.Inbox, t => screen.Press(t, VirtualKey.Escape));
            CheckPassages();
        }

        // Exercise one specific native template through both transitions.
        // Escaping to the inbox alone can replace all the containers.
        private async Task RecyclePassage()
        {
            var hit = app.Rows.First();
            if (hit.Match == null || app.list.ContainerFromItem(hit) is not ListViewItem { ContentTemplateRoot: Grid cell } item)
                throw new BenchmarkStop("Missing realized passage for recycling.");
            // Force the comparison even if the first hit is already the newest
            // message. The following two binds must not duplicate or leak it.
            var comparison = hit with { Preview = "Updated estimate for the print run" };
            app.Fill(item, comparison);
            app.list.UpdateLayout();
            if (PassageProblem(comparison, cell, out _) is string fault)
                throw new BenchmarkStop($"Comparison row: {fault}.");
            var ordinary = hit with { Match = null, Context = "" };
            app.rowParts.Clear();
            app.Fill(item, ordinary);
            if (PassageProblem(ordinary, cell, out var hidden) is string reason)
                throw new BenchmarkStop($"Recycled inbox row: {reason}.");
            if (hidden == null || app.lines && cell.Padding.Top != 0)
                throw new BenchmarkStop("Recycling lost the passage or retained its padding.");
            app.rowParts.Clear();
            app.Fill(item, hit);
            app.list.UpdateLayout();
            if (PassageProblem(hit, cell, out _) is string problem)
                throw new BenchmarkStop($"Recycled search row: {problem}.");
            await Settle();
            CheckPassages();
        }

        private void CheckPassages()
        {
            foreach (var row in app.Rows)
            {
                if (app.list.ContainerFromItem(row) is ListViewItem { ContentTemplateRoot: Grid cell } &&
                    PassageProblem(row, cell, out _) is string problem)
                    throw new BenchmarkStop($"Realized row: {problem}.");
            }
        }

        private async Task TypeSearch()
        {
            await Top();
            await Do(app.OpenSearch);
            if (!app.Typing()) throw new BenchmarkStop("The search field did not take the focus.");
            var page = BenchmarkFixture.Common;
            await MeasureList("typed.update", page, t => screen.Type(t, page.Query));
            await Do(app.CloseSearch);
            Expect(BenchmarkFixture.Inbox);
            CheckPassages();
        }

        // Archives a conversation and takes that back. The caller has checked the list.
        private async Task Act(string suffix)
        {
            var key = ("personal", BenchmarkFixture.Thread("personal", BenchmarkFixture.Archived));
            var rows = app.Rows.ToArray();
            var all = rows.Select(r => r.Key).ToArray();
            int at = Array.IndexOf(all, key);
            if (at < 2 || at + 2 >= all.Length) throw new BenchmarkStop("The conversation to archive is not in its place.");
            app.Choose(rows[at]);
            // Two rows stay above it, so the list has no reason to scroll when it leaves and returns.
            app.list.ScrollIntoView(rows[at - 2], ScrollIntoViewAlignment.Leading);
            app.list.UpdateLayout();
            app.FocusList(rows[at]);
            await Settle();
            // ScrollIntoView can complete before the focus scroll. Establish the
            // starting rows and space for Undo before accepting a timed input.
            if (ListScroller(app.list) is not ScrollViewer viewer || app.RowTop(rows[at - 2]) is not double start)
                throw new BenchmarkStop("The archive viewport has no starting row.");
            if (Listing.Offset(viewer.VerticalOffset, viewer.ScrollableHeight, start, 0) is double target)
                viewer.ChangeView(null, target, null, true);
            await Settle(() => app.FocusedRow?.Key == key && InPlace(rows, at, 2) &&
                app.RowTop(rows[at - 2]) is double above && above >= -1 &&
                app.list.ContainerFromItem(rows[at + 1]) is ListViewItem below &&
                Bounds(below).Bottom <= app.list.ActualHeight - 96, "archive");
            if (app.FocusedRow is not Entry focus || focus.Key != key || app.list.ContainerFromItem(focus) is not ListViewItem row)
                throw new BenchmarkStop("The row did not take the focus.");
            var place = Beside(row, 4 * row.ActualHeight);
            var successor = new BenchmarkAnchor(all[at + 1], all[at + 2], place.Y);
            var original = new BenchmarkAnchor(key, all[at + 1], place.Y);

            string? Position(Entry[] current, BenchmarkAnchor anchor)
            {
                if (current.Length <= at + 1) return "missing rows";
                if (app.list.ContainerFromItem(current[at]) is not ListViewItem { Visibility: Visibility.Visible } item ||
                    app.list.ItemFromContainer(item) is not Entry bound || bound.Key != current[at].Key)
                    return "missing or stale row container";
                var origin = item.TransformToVisual(null).TransformPoint(default);
                int top = screen.OnScreen(origin.X, origin.Y, item.ActualWidth, item.ActualHeight).Y;
                if (anchor.Problem(bound.Key, current[at + 1].Key, top) is string moved) return moved;
                var (index, reason) = Placement(current, at, 2);
                if (reason != "visibility" || app.list.ContainerFromItem(current[index]) is not ListViewItem clipped)
                    return reason;
                var bounds = Bounds(clipped);
                return $"visibility, row={index}, top={bounds.Top:F1}, bottom={bounds.Bottom:F1}, " +
                    $"height={app.list.ActualHeight:F1}, offset={viewer.VerticalOffset:F1}, notice={app.notice.IsOpen}";
            }

            bool Placed(Entry[] current, BenchmarkAnchor anchor)
            {
                var problem = Position(current, anchor);
                if (trial != null && problem != null) trial.LastFrame = problem;
                return problem == null;
            }

            var before = app.Rows.ToArray();
            if (!before.Select(r => r.Key).SequenceEqual(all)) throw new BenchmarkStop("The rows moved before archive.");
            if (Position(before, original) is string initial) throw new BenchmarkStop($"Before archive: {initial}.");
            gone = key;
            var archive = await Measure("archive" + suffix, key.Item2,
                () => app.Rows.ToArray() is var left && left.All(r => r.Key != key) && Placed(left, successor), place, t => screen.Press(t, VirtualKey.E));
            gone = null;
            if (archive[0].Data is not Receipt { Changed: 1 } || app.last == null || app.Rows.Any(r => r.Key == key))
                throw new BenchmarkStop("The conversation was not archived.");
            if (app.Selected?.Key != successor.First || app.FocusedRow?.Key != successor.First)
                throw new BenchmarkStop("Archive did not leave the next conversation selected and focused.");
            if (Position(app.Rows.ToArray(), successor) is string moved)
                throw new BenchmarkStop($"Archive settled out of place: {moved}.");
            undoMatches = () => app.Selected?.Key == key && app.Rows.Select(r => r.Key).SequenceEqual(all);
            await Measure("undo" + suffix, key.Item2, () => undoMatches() && Placed(app.Rows.ToArray(), original),
                place, t => screen.Press(t, VirtualKey.Z));
            if (app.last != null || !undoMatches()) throw new BenchmarkStop("The conversation did not come back.");
            if (app.FocusedRow?.Key != key) throw new BenchmarkStop("Undo did not return focus to the restored conversation.");
            if (Position(app.Rows.ToArray(), original) is string shifted)
                throw new BenchmarkStop($"Undo settled out of place: {shifted}.");
            undoMatches = null;
        }

        private Task<BenchmarkCall[]> MeasureList(string name, BenchmarkPage page, Action<BenchmarkTrial> input) =>
            Measure(name, page.Query == "" ? page.Name : page.Query, () => Listed(page), Beside(app.list, 200, search: page.Query.Length > 0), input, page);

        private async Task<BenchmarkCall[]> Measure(string name, string target, Func<bool> goal, RectInt32 place,
            Action<BenchmarkTrial> input, BenchmarkPage? expected = null)
        {
            if (goal()) throw new BenchmarkStop($"{name}: the result was there before the input.");
            BenchmarkCall.Clear();
            (filled, drawn, returned) = (null, false, false);
            trial = new(name, goal) { Place = place, Expected = expected };
            return await Observe(input, target);
        }

        // Runs the trial that is set, waits for everything it started and keeps the times of the calls that the result needed.
        private async Task<BenchmarkCall[]> Observe(Action<BenchmarkTrial>? input, string target)
        {
            var current = trial!;
            bool keep = round is Start or >= 0 && pictured.Add(current.Name);
            long pause = (long)(-Math.Log(1 - pauses.NextDouble()) * 30_000_000);
            var view = await screen.Observe(current, pause, input, (int)(Slide * screen.Scale), keep);
            trial = null;
            await Settle();
            long confirmed = 0;
            if (restored != 0)
            {
                if (undoMatches?.Invoke() != true || filled is not ("", var page) ||
                    !page.Rows.Select(r => r.Key).SequenceEqual(app.Rows.Select(r => r.Thread)))
                    throw new BenchmarkStop("The inbox did not confirm the restored conversation.");
                current.Page = page;
                confirmed = BenchmarkClock.Now;
            }
            var calls = BenchmarkCall.All();
            BenchmarkCall Found(BenchmarkCall? call, string what) => call ?? throw new BenchmarkStop($"{current.Name}: there is no time for {what}.");
            BenchmarkCall Last(string op) => Found(calls.LastOrDefault(c => c.Op == op), op);
            BenchmarkCall Rows() => Found(calls.FirstOrDefault(c => c.Op == "list" && ReferenceEquals(c.Data, current.Page)), "its rows");
            BenchmarkCall[] needed = current.Name.Split('.')[0] switch
            {
                "thread" => [Found(BenchmarkCall.ForReader(calls, current.Newest), "the displayed message")],
                "archive" => [Last("mutate")], "undo" => [Last("undo"), Rows()], _ => [Rows()]
            };
            samples.Add(new(current.Name, samples.Count + 1, round, target, current.Start, current.Received, current.Drawn,
                view.Hidden, view.HiddenEnd, view.VisibleStart, view.Visible, view.Settled, restored, confirmed,
                current.ReadyNs, view.FirstCopyStart, view.FirstCopyEnd, view.FirstMatchIndex, view.DwmFlushNs,
                view.FinalCopyStart, view.FinalCopyEnd,
                view.Copies, view.Ink, Math.Round(view.Alike, 3), returned,
                [.. needed.Select(c => new Step(c.Op, c.Limit, c.Issued, c.Started, c.Encoded, c.Returned, c.Decoded, c.Engine, c.CommandWait, c.Reader))], layout));
            layout = null;
            restored = 0;
            if (view.Picture != null)
            {
                var folder = Directory.CreateDirectory(Path.Combine(run.Root, "pictures")).FullName;
                await File.WriteAllBytesAsync(Path.Combine(folder, current.Name + ".bmp"), view.Picture);
            }
            // The first page needs every call since the start, to tell when the store was open.
            return input == null ? calls : needed;
        }

        // Older mail arrives while a trial runs, page by page as from a sync, but with no network to wait for.
        private async Task Fill()
        {
            try
            {
                while (!ended)
                {
                    if (trial == null) { await Task.Delay(5); continue; }
                    filling = true;
                    var account = fills.Count % 2 == 0 ? "work" : "personal";
                    long start = BenchmarkClock.Now;
                    var page = await app.mail.Backfill(account);
                    fills.Add(page with { StartNs = start, EndNs = BenchmarkClock.Now });
                    if (page.AccountId != account || page.Messages != BenchmarkFixture.Fill || page.DebugAssertions)
                        throw new BenchmarkStop("The engine added other mail.");
                    // What the window does after each page of a real sync.
                    await app.Run(() => app.ReloadAfterSync());
                    filling = false;
                    await Task.Delay(50 + gaps.Next(101));
                }
            }
            catch (Exception e) { Failed(e); }
            finally { filling = false; }
        }

        private async Task Do(Func<Task> prepare)
        {
            await app.Run(prepare);
            await Settle();
        }

        // A notice that is still open would close by itself and move what is above it, so it goes before the next trial.
        private async Task Top()
        {
            app.notice.IsOpen = false;
            var first = app.Rows.First();
            app.Choose(first);
            // Aligning a grouped row at the leading edge can scroll its header
            // away. Don't queue a scroll that can follow the next query.
            if (ListScroller(app.list) is { VerticalOffset: > 0 } viewer)
                viewer.ChangeView(null, 0, null, true);
            app.FocusList(first);
            await Settle(() => app.FocusedRow?.Key == first.Key && InPlace(app.Rows.ToArray(), 0, 4));
        }

        // Follow-ups begin a moment after the call before them ended, so the app has to be quiet three times in a row.
        private async Task Settle(Func<bool>? ready = null, string operation = "search")
        {
            long limit = BenchmarkClock.Now + 20_000_000_000;
            for (int quiet = 0; quiet < 3;)
            {
                await Task.Delay(5);
                if (failed != null) throw new BenchmarkStop(failed);
                if (BenchmarkClock.Now > limit)
                    throw new BenchmarkStop(ready == null ? "The app did not come to rest." :
                        $"The inbox did not settle before {operation} in round {round}. " + RowState(app.Rows.ToArray()));
                quiet = app.acting || app.polling || filling || !app.mail.Idle || ready?.Invoke() == false ? 0 : quiet + 1;
            }
        }

        private void Expect(BenchmarkPage page)
        {
            if (!Listed(page, look: false)) throw new BenchmarkStop($"The {page.Name} list differs from the fixture.");
        }

        // The rows are those of the fixture, in order, and the ones on top have their text in place.
        private bool Listed(BenchmarkPage page, bool look = true)
        {
            string? problem = ListProblem(page, look);
            if (trial is { Expected: not null, Received: > 0 } current) current.LastFrame = problem ?? "ready";
            return problem == null;
        }

        private string? ListProblem(BenchmarkPage page, bool look)
        {
            if (filled is not (var query, var reply)) return "pending";
            if (query != page.Query) return "previous query";
            if (reply.More != page.More) return "more flag";
            var rows = app.Rows.ToArray();
            if (rows.Length != page.Rows) return "row count";
            if (!page.Fits(rows.Select(r => r.Key.Id).ToArray(), reply.More)) return "row order";
            if (!look) return null;
            if (ListScroller(app.list)?.VerticalOffset > 0.5) return "scroll offset";
            // Both reference terms occur only in bodies. A missing passage
            // must fail even when the result has the correct thread ID.
            if (page.Name is "rare" or "unique" && rows.Any(row => row.Match == null)) return "missing body match";
            if (trial is { Expected.Query.Length: > 0 } current) current.Lines = [];
            return Placement(rows, 0, 4).Problem;
        }

        // Inspect the UI only after failure. Counts start at input receipt so
        // a sync or partial edit during the pause cannot stand in for a result.
        private string ListFailure(BenchmarkTrial current)
        {
            string status = $" Scenario={run.Scenario}, trial={current.Name}, round={round} after {samples.LastOrDefault()?.Name ?? "start"}, " +
                $"received={current.Received > 0}, drawn={current.Drawn > 0}, frames={current.Frames}, " +
                $"fills={current.Fills}, frames since fill={current.FramesSinceFill}, last frame={current.LastFrame}.";
            try
            {
                var page = current.Expected!;
                int responses = BenchmarkCall.All().Count(c => current.Received > 0 && c.Issued >= current.Received && c.Op == "list");
                string data = ListProblem(page, look: false) ?? "ready";
                status += $" List responses={responses}, data={data}, expected rows={page.Rows}, " +
                    $"query matches={app.Query == page.Query}, searching={app.searching}, suggestions={app.search.IsSuggestionListOpen}. ";
                return status + RowState(app.Rows.ToArray());
            }
            catch (Exception e) { return status + $" Could not inspect the list ({e.GetType().Name})."; }
        }

        private string RowState(Entry[] rows)
        {
            var offset = ListScroller(app.list)?.VerticalOffset;
            bool first = rows.Length > 0 && app.FocusedRow?.Key == rows[0].Key;
            string status = $"Rows={rows.Length}, engine idle={app.mail?.Idle}, syncing={filling}, list focused={app.HasFocus(app.list)}, first focused={first}, " +
                $"offset={offset:F1}, height={app.list.ActualHeight:F1}.";
            if (app.Selected is Entry selected)
            {
                status += $" Selected index={Array.FindIndex(rows, row => row.Key == selected.Key)}, reader matches={app.shown?.Key == selected.Key}.";
                if (app.list.ContainerFromItem(selected) is ListViewItem container)
                {
                    var bounds = Bounds(container);
                    status += $" Selected top={bounds.Top:F1}, bottom={bounds.Bottom:F1}.";
                }
                else status += " Selection has no container.";
            }
            var (index, problem) = Placement(rows, 0, 4);
            if (problem != null) status += $" Row {index} failed on {problem}.";
            if (problem == "visibility" && app.list.ContainerFromItem(rows[index]) is ListViewItem item)
            {
                var bounds = Bounds(item);
                status += $" Top={bounds.Top:F1}, bottom={bounds.Bottom:F1}.";
            }
            return status;
        }

        private bool InPlace(Entry[] rows, int first, int count) => Placement(rows, first, count).Problem == null;

        private (int Index, string? Problem) Placement(Entry[] rows, int first, int count)
        {
            if (first >= rows.Length) return (first, "missing row");
            for (int i = first; i < Math.Min(first + count, rows.Length); i++)
                if (RowProblem(rows[i]) is string reason) return (i, reason);
            return (first, null);
        }

        private Rect Bounds(ListViewItem item) =>
            item.TransformToVisual(app.list).TransformBounds(new Rect(0, 0, item.ActualWidth, item.ActualHeight));

        // Verify the actual native children, independently of the binding cache.
        private static string? PassageProblem(Entry row, Grid cell, out TextBlock? passage)
        {
            passage = null;
            TextBlock? latest = null;
            foreach (var candidate in cell.Children.OfType<TextBlock>())
            {
                if (candidate.Name == RowParts.Latest)
                {
                    if (latest != null) return "duplicate latest preview";
                    latest = candidate;
                }
                if (candidate.Name != RowParts.Passage) continue;
                if (passage != null) return "duplicate match";
                passage = candidate;
            }
            if (row.Match != null && row.Preview.Length > 0)
            {
                if (latest is not { Visibility: Visibility.Visible, ActualWidth: > 0, ActualHeight: > 0, Style: not null })
                    return "hidden or unstyled latest preview";
                if (latest.Text != "Latest · " + row.Preview) return "latest preview text";
                if (passage == null || Grid.GetRow(latest) + 1 != Grid.GetRow(passage)) return "latest preview position";
            }
            else if (latest != null && (latest.Visibility != Visibility.Collapsed || latest.Text.Length != 0))
                return "stale latest preview";
            if (row.Match is not SearchMatch match)
            {
                if (passage == null) return null;
                return passage.Visibility != Visibility.Collapsed || passage.Inlines.OfType<TextRun>().Any(r => r.Text.Length != 0)
                    ? "stale match" : null;
            }
            if (passage is not { Visibility: Visibility.Visible, ActualWidth: > 0, ActualHeight: > 0 }) return "hidden match";
            var prefix = row.Context.Length == 0 ? "" : row.Context + "  ";
            var runs = passage.Inlines.OfType<TextRun>().Select(r => r.Text);
            return runs.SequenceEqual(new[] { prefix }.Concat(match.Pieces(passage.Inlines.Count / 2 - 1))) ? null : "match text";
        }

        private string? RowProblem(Entry row)
        {
            if (app.list.ContainerFromItem(row) is not ListViewItem { ContentTemplateRoot: Grid cell } item) return "container";
            if (cell.FindName("From") is not TextBlock sender || sender.Text != row.From) return "sender";
            if (cell.FindName("UnreadMark") is not UIElement mark || mark.Visibility != Shown(row.Unread))
                return "unread mark";
            if (cell.FindName("Subject") is not TextBlock subject) return "subject control";
            if (app.lines)
            {
                if (subject.Inlines.Count < 2 || (subject.Inlines[0] as TextRun)?.Text != row.Subject ||
                    (subject.Inlines[1] as TextRun)?.Text != row.CountSuffix + (row.Match == null && row.Preview.Length > 0 ? "  " + row.Preview : "")) return "inline text";
            }
            else if (subject.Text != row.Subject + row.CountSuffix) return "subject text";
            if (trial is { Lines: { } lines, Place: { } crop })
            {
                if (subject.Visibility != Visibility.Visible || subject.ActualHeight <= 0 || subject.ActualWidth <= 0) return "hidden subject";
                void Capture(TextBlock block)
                {
                    var origin = block.TransformToVisual(null).TransformPoint(default);
                    var area = screen.OnScreen(origin.X, origin.Y, block.ActualWidth, block.ActualHeight);
                    if (area.X < crop.X + crop.Width && area.X + area.Width > crop.X &&
                        area.Y < crop.Y + crop.Height && area.Y + area.Height > crop.Y)
                        lines.Add(new(area.Y - crop.Y, area.Y + area.Height - crop.Y));
                }
                Capture(subject);
                if (PassageProblem(row, cell, out var passage) is string problem) return problem;
                if (passage is { Visibility: Visibility.Visible }) Capture(passage);
                if (lines.Count == 0) return "text outside capture";
            }
            var place = Bounds(item);
            return place.Height > 0 && place.Top >= -1 && place.Bottom <= app.list.ActualHeight + 1 ? null : "visibility";
        }

        // A folded row must represent the complete, ordered history. The fixture
        // and latest body are checked again after the screen has settled.
        private Message[] Displayed()
        {
            var history = app.reader.Children.OfType<History>().SingleOrDefault();
            return [.. (history?.Earlier ?? []), .. app.reader.Children.OfType<Letter>().Select(row => row.Message)];
        }

        private bool Reading((string Account, string Id) key, int count)
        {
            if (!app.detail || app.shown?.Key != key || app.reader.Children.Count == 0 ||
                app.reader.Children[^1] is not Letter newest || newest.Message.AccountId != key.Account ||
                newest.Message.ThreadId != key.Id || BodyBlock(newest) is not TextBlock body || body.ActualHeight <= 0) return false;
            var history = app.reader.Children.OfType<History>().SingleOrDefault();
            if (count > 3)
            {
                if (history == null || history.Earlier.Length != count - 1 || history.Toggle.Expanded ||
                    history.Rows.Length != 0 || app.reader.Children.OfType<Letter>().Count() != 1) return false;
            }
            else if (history != null || app.reader.Children.OfType<Letter>().Count() != count) return false;
            double top = newest.TransformToVisual(app.reading).TransformPoint(default).Y;
            double text = body.TransformToVisual(app.reading).TransformPoint(default).Y;
            if (!(top > -2 && text >= top && text < app.reading.ActualHeight - 16)) return false;

            // A new sender and subject can paint ahead of the body. Only count
            // changed pixels in the visible part of the message text.
            if (trial is not { Place: { } crop } current || !current.Name.StartsWith("thread.", StringComparison.Ordinal))
                return true;
            var origin = body.TransformToVisual(null).TransformPoint(default);
            var area = screen.OnScreen(origin.X, origin.Y, body.ActualWidth,
                Math.Min(body.ActualHeight, app.reading.ActualHeight - text));
            int first = Math.Max(area.Y, crop.Y), last = Math.Min(area.Y + area.Height, crop.Y + crop.Height);
            if (last <= first || area.X >= crop.X + crop.Width || area.X + area.Width <= crop.X)
            {
                current.LastFrame = "body outside capture";
                return false;
            }
            current.Lines = [new(first - crop.Y, last - crop.Y)];
            return true;
        }

        // Sender and recipient text can also be selectable. Check the actual
        // body, and only while it belongs to the displayed message.
        private static TextBlock? BodyBlock(UIElement panel) =>
            panel is Letter { Body: TextBlock body } row && row.Children.Contains(body) ? body : null;

        private static string Body(UIElement panel) => BodyBlock(panel) is TextBlock text
            ? Plain(string.Concat(text.Inlines.OfType<TextRun>().Select(r => r.Text))) : "";
        // The control may keep line breaks in another form.
        private static string Plain(string text) => text.ReplaceLineEndings("\n");

        // Choose the strip before input. Search starts at the existing subject
        // column so even a single, short result lands inside the picture.
        private RectInt32 Beside(FrameworkElement element, double height, bool search = false)
        {
            double top = element.TransformToVisual(null).TransformPoint(default).Y;
            double end = app.list.TransformToVisual(null).TransformPoint(default).Y + app.list.ActualHeight;
            double left = app.root.ActualWidth / 2 - Column;
            if (search && app.Rows.FirstOrDefault() is Entry first &&
                app.list.ContainerFromItem(first) is ListViewItem { ContentTemplateRoot: Grid cell } &&
                cell.FindName("Subject") is TextBlock subject)
                left = Math.Clamp(subject.TransformToVisual(null).TransformPoint(default).X, 0, app.root.ActualWidth - Column);
            return screen.OnScreen(left, top, Column, Math.Min(height, end - top));
        }

        private void Remember(string at)
        {
            using var self = Process.GetCurrentProcess();
            memory.Add(new
            {
                at, workingSetBytes = self.WorkingSet64, peakWorkingSetBytes = self.PeakWorkingSet64, privateBytes = self.PrivateMemorySize64,
                managedBytes = GC.GetTotalMemory(false), instrumentBytes = screen.Bytes
            });
        }

        // The computer and the window, without the name of either the computer or the person.
        private object Host()
        {
            var conditions = BenchmarkScreen.Conditions();
            string Known(string key, string name) => Registry.LocalMachine.OpenSubKey(key)?.GetValue(name)?.ToString()?.Trim() ?? "unknown";
            const string bios = @"HARDWARE\DESCRIPTION\System\BIOS", windows = @"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
                displays = @"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
            using var adapters = Registry.LocalMachine.OpenSubKey(displays);
            return new
            {
                machine = Known(bios, "SystemManufacturer") + " " + Known(bios, "SystemProductName"),
                processor = Known(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString"),
                graphics = (adapters?.GetSubKeyNames() ?? []).Where(n => n.All(char.IsAsciiDigit))
                    .Select(n => Known(displays + "\\" + n, "DriverDesc")).Distinct().ToArray(),
                cores = Environment.ProcessorCount, memoryBytes = GC.GetGCMemoryInfo().TotalAvailableMemoryBytes,
                system = $"{Environment.OSVersion.Version.ToString(3)}.{Known(windows, "UBR")}",
                emulated = RuntimeInformation.OSArchitecture != RuntimeInformation.ProcessArchitecture, uptimeSeconds = Environment.TickCount64 / 1000,
                battery = conditions.Battery, saver = conditions.Saver, remote = conditions.Remote, refresh = conditions.Refresh,
                debugger = Debugger.IsAttached,
                animations = app.display.AnimationsEnabled, textScale = app.display.TextScaleFactor, dark = app.root.ActualTheme == ElementTheme.Dark,
                width = Math.Round(app.root.ActualWidth), height = Math.Round(app.root.ActualHeight), scale = screen.Scale,
                readingPane = app.panes, singleLine = app.lines, layout = app.layout.ToString(),
                mailboxes = app.MailboxInline, contact = app.contextView.IsPaneOpen, overlay = app.OverlayOpen,
                listWidth = Math.Round(app.listPane.ActualWidth)
            };
        }
    }
}
#endif
