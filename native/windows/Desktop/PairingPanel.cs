using System.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.Windows.AI;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    // Everything about paired phones happens while this dialog is open. The host stops listening when it ends.
    private Task pairingWindow = Task.CompletedTask;
    // Only the download of the Windows model goes on without it. It involves no mail and no phone.
    private Task? modelInstall;

    private Task ShowPairing() => pairingWindow.IsCompleted ? pairingWindow = OpenPairing() : pairingWindow;

    private async Task OpenPairing()
    {
        if (closing || mail == null || dialog != null || !opening.IsCompleted) return;
        try
        {
            bool stopped;
            await using (var host = new PairingHost(this, mail)) stopped = await new PairingPanel(this, host).Show();
            if (stopped && !closing) Notify("Pairing closed. Open it again to continue.");
        }
        catch (Exception)
        {
            if (!closing) Notify(PairingPanel.Unsure);
        }
    }

    // The controls stay the same between polls. Only a different request replaces those of the decision on top.
    // Nothing here logs, stores or repeats what a phone sent, and no message shows the text of an exception.
    private sealed class PairingPanel
    {
        internal const string Unsure = "Spoke couldn’t confirm that it stopped listening. Close Spoke to be sure.";
        private const string ExpiredCode = "Code expired. Select “Pair a phone” for a new code.";
        private const double CodeSize = 264;

        private readonly Workspace owner;
        private readonly PairingHost host;
        private readonly ContentDialog form;
        private readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(1) };
        private readonly InfoBar note = DialogNote();
        private readonly Grid layout = new() { RowSpacing = 8 };
        private readonly ScrollViewer view;

        private readonly StackPanel decision = Column(10), problem, off, start, listening, code, phones = Column(8), devices = Column(8);
        private readonly TextBlock opening = Theme.Text("Opening…"), problemText = Theme.Text(""), noNetwork, where = ModelText(""),
            scan = Theme.Text(""),
            remaining = Theme.Text("", Theme.Secondary), noPhones = Theme.Text("No paired phones", Theme.Secondary);
        private readonly ComboBox networks = new()
        {
            Header = "Network address", PlaceholderText = "Choose an address", HorizontalAlignment = HorizontalAlignment.Stretch
        };
        private readonly CheckBox trust = new() { Content = Theme.Text("I trust this network and the devices on it") };
        private readonly Image picture = new() { Stretch = Stretch.Fill, HorizontalAlignment = HorizontalAlignment.Left };
        private readonly Button again, install, retry, enable, listen, stop, invite, turnOff;

        // The decision on screen. Its controls belong to one request.
        private PairPrompt? shown;
        private bool settled;
        private PasswordBox? digits;
        private Button? accept, refuse;
        private StackPanel? wait;
        private TextBlock? waitText, more;

        private PairStatus? status;
        private AIFeatureReadyState? model;
        private PairInvitation? invitation;
        private bool cancelingCode, phoneWaiting;
        private long codeEnds;
        private (double Room, double Scale) drawn;
        private PairNetwork[] addresses = [];
        private (string, string, long)[] listed = [];
        private readonly Dictionary<string, TextBlock> dates = [];
        // The request that is being answered.
        private PairPrompt? working;
        private bool stoppedDuringReturn;
        private readonly HashSet<string> declined = [];
        private Flyout? question;
        private bool busy, starting, checking, asking, installing, ended, stopped;
        // One goes up when listening starts or ends, the other with every decision. An answer from before that is ignored.
        private int epoch, decisions, missed;

        private bool Live => !ended && !stopped && !owner.closing && !host.Stopped;
        private bool Ready => WindowsWriter.Packaged && model == AIFeatureReadyState.Ready;
        private string? Chosen => networks.SelectedIndex is >= 0 and var i && i < addresses.Length ? addresses[i].Address : null;
        private bool CanInvite => timer.IsEnabled && invitation == null && !cancelingCode && !phoneWaiting &&
            working == null && shown?.Kind != "phone";
        private string Typed => digits?.Password is { Length: 6 } typed && typed.All(char.IsAsciiDigit) ? typed : "";

        internal PairingPanel(Workspace owner, PairingHost host)
        {
            (this.owner, this.host) = (owner, host);

            again = owner.Action("Check again", Check);
            install = Confirm("Install…", "Install the Windows language model", "Install the Windows language model?",
                "Windows may download several gigabytes to this PC. No mail is needed for installation.", "Install", Install);
            problem = Column(8, problemText, Line(install, again));
            retry = owner.Action("Try again", Load);

            enable = owner.Action("Turn on pairing", Enable);
            off = Column(12, Theme.Text("Your phone can ask this PC to draft a reply. The Windows language model writes it here " +
                "from the text you approve on the phone. You approve each phone and each request on this PC, then review the reply on the phone."),
                Theme.Text("Works with Outlook, IMAP and POP3 mailboxes on the phone. Mailboxes on this PC aren’t used.", Theme.Secondary),
                enable);

            noNetwork = Theme.Text("Connect this PC to a private network, such as your Wi-Fi at home.");
            listen = owner.Action("Start listening", Listen);
            networks.SelectionChanged += (_, _) =>
            {
                // Trust belongs to the address it was given for.
                trust.IsChecked = false;
                Render();
            };
            trust.Checked += (_, _) => Render();
            trust.Unchecked += (_, _) => Render();
            start = Column(12, Theme.Text("Listening", Theme.Strong), noNetwork, networks, trust,
                Line(listen, owner.Action("Refresh addresses", Check, quiet: true)),
                Theme.Text("Other devices on this network can reach Spoke while this window is open and in use. Only phones that you pair can ask for text.",
                    Theme.Secondary),
                Theme.Text("If Windows asks about network access, allow private networks only, then open Paired phones again.", Theme.Secondary));

            AutomationProperties.SetName(picture, "Pairing code to scan with your phone");
            code = Column(8, picture, scan, remaining, owner.Action("Cancel code", CancelCode));
            invite = owner.Action("Pair a phone", Invite);
            stop = owner.Action("Stop listening", () => Stop());
            listening = Column(12, Theme.Text("Listening", Theme.Strong), where, code, Line(invite, stop),
                Theme.Text("Keep this window open. Requests from your phone appear here.", Theme.Secondary));

            phones.Children.Add(Theme.Text("Phones", Theme.Strong));
            phones.Children.Add(noPhones);
            phones.Children.Add(devices);
            turnOff = Confirm("Turn off pairing…", "Turn off pairing", "Turn off pairing?", "This removes every phone and ends open requests.", "Turn off", TurnOff);

            view = owner.ModelPage(Column(24, problem, decision, opening, retry, off, start, listening, phones, turnOff));
            view.IsTabStop = true;
            AutomationProperties.SetName(view, "Paired phones");
            layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
            layout.RowDefinitions.Add(new());
            Place(layout, note, 0);
            Place(layout, view, 1);
            note.SizeChanged += (_, _) => Fit();
            view.SizeChanged += (_, _) => Fit();
            form = new()
            {
                Title = "Paired phones", Content = layout, CloseButtonText = "Close", DefaultButton = ContentDialogButton.None
            };
            timer.Tick += async (_, _) => await Look();
            Render();
        }

        // Returns whether the host ended it.
        internal async Task<bool> Show()
        {
            void HostStopping()
            {
                stopped = true;
                Wipe();
                form.Hide();
            }
            void Resized(object sender, SizeChangedEventArgs e) => Fit();
            void Rescaled(XamlRoot sender, XamlRootChangedEventArgs e) => Fit();
            form.Closing += (_, _) =>
            {
                ended = true;
                host.ClosePanel();
                Wipe();
            };
            form.Opened += async (_, _) =>
            {
                if (!Live)
                {
                    form.Hide();
                    return;
                }
                await Load();
                await Installed();
            };
            var window = owner.root.XamlRoot;
            host.Stopping += HostStopping;
            owner.root.SizeChanged += Resized;
            window.Changed += Rescaled;
            try
            {
                if (Live) await owner.Show(form);
                return stopped;
            }
            finally
            {
                ended = true;
                Wipe();
                host.Stopping -= HostStopping;
                owner.root.SizeChanged -= Resized;
                window.Changed -= Rescaled;
            }
        }

        // Takes the code and everything a phone sent off the screen.
        private void Wipe()
        {
            timer.Stop();
            question?.Hide();
            ForgetCode();
            Present(null);
        }

        // Ends whatever belongs to the current listener.
        private void End()
        {
            epoch++;
            decisions++;
            missed = 0;
            working = null;
            cancelingCode = phoneWaiting = false;
            declined.Clear();
            trust.IsChecked = false;
            Wipe();
        }

        private void Tell(string message, InfoBarSeverity severity = InfoBarSeverity.Informational)
        {
            if (message.Length == 0 && !note.IsOpen) return;
            Say(note, message, severity);
            Fit();
        }

        // Opening, turning on, listening and making a code go one at a time. Stopping, removing and turning off never wait for them.
        private async Task Step(Func<Exception, string> explain, Func<Task> run)
        {
            if (busy || !Live) return;
            busy = true;
            int mine = epoch;
            Tell("");
            Render();
            try { await run(); }
            catch (Exception e) { if (Live && mine == epoch) Tell(explain(e), InfoBarSeverity.Error); }
            finally
            {
                busy = false;
                Render();
            }
        }

        // Opening, turning on and off

        private async Task Load()
        {
            await Step(e => Code(e) == "locked" ? "Pairing is locked. Unlock this PC and try again."
                : "Couldn’t open pairing. Try again, or turn it off and pair again.", async () =>
            {
                int mine = epoch;
                var found = await host.Client.Status(host.Token);
                // Only a click on this page starts a listener. This one was left behind.
                if (found.Address != null)
                {
                    await host.StopListening();
                    found = await host.Client.Status(host.Token);
                }
                if (Live && mine == epoch) status = found;
            });
            await Check();
        }

        private async Task Check()
        {
            if (checking || !Live || !WindowsWriter.Packaged) return;
            checking = true;
            try
            {
                var state = await WindowsWriter.State(host.Token);
                var found = await PairingHost.Networks();
                if (!Live) return;
                model = state;
                if (found.SequenceEqual(addresses)) return;
                var chosen = Chosen;
                addresses = found;
                networks.ItemsSource = found.Select(n => $"{n.Adapter} · {n.Address}").ToArray();
                networks.SelectedIndex = Array.FindIndex(found, n => n.Address == chosen);
            }
            catch (Exception) { if (Live) Tell("Couldn’t check the network and the language model. Try again.", InfoBarSeverity.Error); }
            finally
            {
                checking = false;
                Render();
            }
        }

        // Asks again right before each use, because Windows can change it at any time. The page then says what is wrong.
        private async Task<bool> ModelReady()
        {
            var state = await WindowsWriter.State(host.Token);
            if (!Live) return false;
            model = state;
            return Ready;
        }

        // Switching to another window closes this page but not the download. Opening the page again shows how it stands.
        private Task Install()
        {
            if (!Live || !WindowsWriter.Packaged) return Task.CompletedTask;
            Tell("");
            owner.modelInstall ??= WindowsWriter.Install(CancellationToken.None);
            return Installed();
        }

        private async Task Installed()
        {
            if (!Live || installing || owner.modelInstall is not { } download) return;
            installing = true;
            Render();
            bool done = false;
            try
            {
                await download;
                // Windows can also end this without an error and without a model.
                if (Live) done = await ModelReady();
            }
            catch (Exception) { }
            installing = false;
            if (!Live) return;
            if (ReferenceEquals(owner.modelInstall, download)) owner.modelInstall = null;
            if (!done) Tell("Couldn’t install the Windows language model. Check the connection and Windows Update, then try again.", InfoBarSeverity.Error);
            Render();
        }

        private Task Enable() => Step(e => Code(e) == "locked" ? "Pairing is locked. Unlock this PC and try again."
            : "Couldn’t turn on pairing. Try again.", async () =>
        {
            int mine = epoch;
            if (!await ModelReady() || mine != epoch) return;
            var next = await host.Client.Enable(host.Token);
            if (Live && mine == epoch) status = next;
        });

        private async Task TurnOff()
        {
            End();
            Tell("");
            bool done = true;
            // Erasing comes first. It also ends the listener, and the host then lets go of its side.
            try { await host.Client.Disable(host.Token); }
            catch (Exception) { done = false; }
            try { await host.StopListening(); }
            catch (Exception) { }
            if (!Live) return;
            if (done) status = new(false, [], null);
            else await Refresh();
            if (!Live) return;
            Tell(done ? "Pairing is off. All phones were removed." : "Spoke couldn’t confirm that pairing is off. Try again.",
                done ? InfoBarSeverity.Informational : InfoBarSeverity.Error);
            Render();
        }

        // Pausing closes the stored pairings, and asking for the status opens them again. It never starts a listener.
        private async Task<bool> Refresh()
        {
            int mine = epoch;
            try
            {
                var next = await host.Client.Status(host.Token);
                if (!Live || mine != epoch) return false;
                status = next;
                return true;
            }
            catch (Exception) { return false; } // The page keeps what it knew.
        }

        // Listening

        private Task Listen() => Step(e => Code(e) switch
        {
            "offline" => "This address is in use or gone. Check the network and try again.",
            "address" => "Spoke listens only on a private network.",
            "session" => "Windows couldn’t report when this PC locks. Reopen pairing and try again.",
            _ => "Couldn’t start listening. Check the network and try again."
        }, async () =>
        {
            if (!WindowsWriter.Packaged || Chosen is not { } ip || trust.IsChecked != true || status is not { Enabled: true, Address: null }) return;
            int mine = epoch;
            if (!await ModelReady() || mine != epoch || Chosen != ip || trust.IsChecked != true) return;
            starting = true;
            Render();
            try
            {
                var next = await host.Start(ip, true);
                if (!Live) return;
                // Stopped in the meantime, perhaps too early to reach this listener.
                if (mine != epoch)
                {
                    await host.StopListening();
                    await Refresh();
                    return;
                }
                if (next.Address == null) throw new MailException("offline");
                epoch++;
                status = next;
                missed = 0;
                timer.Start();
            }
            catch (Exception)
            {
                // It may have started anyway.
                if (Live)
                {
                    try { await host.StopListening(); } catch (Exception) { }
                    await Refresh();
                }
                throw;
            }
            finally { starting = false; }
            Render();
            invite.Focus(FocusState.Programmatic);
        });

        private async Task Stop(string reason = "")
        {
            End();
            Tell("");
            Render();
            try { await host.StopListening(); }
            catch (Exception)
            {
                // The address stays on screen, and so does the button.
                if (Live) Tell(Unsure, InfoBarSeverity.Error);
                return;
            }
            if (!Live) return;
            if (status != null) status = new(status.Enabled, status.Devices, null);
            Render();
            Tell(reason, InfoBarSeverity.Warning);
            await Refresh();
            if (Live) Render();
        }

        private Task Invite() => Step(e => Code(e) == "expired" ? ExpiredCode
            : "Couldn’t make a code. Try again.", async () =>
        {
            // A new code would end a pairing that waits for an answer.
            if (!CanInvite) return;
            int mine = epoch;
            decisions++;
            long asked = Environment.TickCount64;
            var next = await host.Client.Invite(host.Token);
            if (!Live || mine != epoch) return;
            if (!PairingCode.Valid(next.Rows))
            {
                await host.Client.CancelInvite(host.Token);
                throw new MailException("invalid");
            }
            // Cap the lifetime even if the clock changes. ExpiresAt already accounts for time spent waiting.
            invitation = next;
            codeEnds = Math.Min(asked + 300_000, Environment.TickCount64 + (next.ExpiresAt - Now) * 1000);
            Count();
            if (invitation == null) return;
            Render();
            view.UpdateLayout();
            if (picture.Visibility == Visibility.Visible) picture.StartBringIntoView();
            else scan.StartBringIntoView();
        });

        private async Task CancelCode()
        {
            if (!Live || invitation == null) return;
            int mine = epoch;
            cancelingCode = true;
            decisions++;
            ForgetCode();
            Render();
            try { await host.Client.CancelInvite(host.Token); }
            catch (Exception)
            {
                if (Live && mine == epoch) Tell("Spoke couldn’t cancel the code. Stop listening to end it.", InfoBarSeverity.Error);
            }
            if (!Live || mine != epoch) return;
            cancelingCode = false;
            Render();
        }

        private void ForgetCode()
        {
            invitation = null;
            picture.Source = null;
            drawn = default;
        }

        private void Count()
        {
            if (invitation == null) return;
            long seconds = Math.Min(invitation.ExpiresAt - Now, (codeEnds - Environment.TickCount64 + 999) / 1000);
            if (seconds <= 0)
            {
                ForgetCode();
                Tell(ExpiredCode);
                Render();
                return;
            }
            remaining.Text = $"Expires in {seconds / 60}:{seconds % 60:00}";
        }

        // Once a second. The code goes on time even if an answer is late.
        private async Task Look()
        {
            if (!Live) return;
            Count();
            if (asking || busy || cancelingCode) return;
            asking = true;
            var (mine, before) = (epoch, decisions);
            try
            {
                var poll = await host.Client.Poll(host.Token);
                if (!Live || mine != epoch) return;
                missed = 0;
                if (before != decisions) return;
                // Anything but the listener that the user agreed to has to end.
                if (!poll.Enabled || poll.Address == null || poll.Address != status?.Address)
                    await Stop("Connection lost. Start listening again to reconnect.");
                else Apply(poll);
            }
            catch (Exception)
            {
                if (Live && mine == epoch && ++missed >= 3) await Stop("Couldn’t check for requests. Start listening again.");
            }
            finally { asking = false; }
        }

        private void Apply(PairPoll poll)
        {
            host.Observe(poll);
            declined.RemoveWhere(id => working?.PromptId != id && !poll.Prompts.Any(p => p.PromptId == id));
            status = new(poll.Enabled, poll.Devices, poll.Address);
            var waiting = poll.Prompts.Where(p => !declined.Contains(p.PromptId) &&
                (p is { Kind: "phone", Name: not null } or { Kind: "draft", Device: not null, Brief: not null })).ToArray();
            // A scan consumes the code even when a draft is ahead of the phone in the queue.
            phoneWaiting = poll.Prompts.Any(p => p.Kind == "phone");
            if (phoneWaiting) ForgetCode();
            // The request on screen stays until it ends, whatever else arrives.
            var next = working ?? waiting.FirstOrDefault(p => p.PromptId == shown?.PromptId) ??
                waiting.FirstOrDefault(p => p.Kind == "phone") ?? waiting.FirstOrDefault();
            if (SameRequest(shown, next)) settled = shown != null;
            else
            {
                bool gone = shown != null;
                Present(next);
                if (next != null) Tell(next.Kind == "phone" ? "A phone wants to pair." : "A phone asks for a reply.");
                else if (gone) Tell("The request ended.");
            }
            int others = waiting.Count(p => p.PromptId != shown?.PromptId);
            if (more != null) SetNote(more, others == 0 ? "" : others == 1 ? "1 more request is waiting." : $"{others} more requests are waiting.");
            Render();
            if (next == null || settled || question != null || networks.IsDropDownOpen) return;
            // Nothing is typed anywhere else on this page. For a request to write, the text gets the focus and not a button.
            view.UpdateLayout();
            view.ChangeView(null, 0, null, true);
            Control target = digits != null ? digits : view;
            target.Focus(FocusState.Programmatic);
        }

        // Keep the controls bound to the exact request the user reviewed. Last contact can change on every poll.
        private static bool SameRequest(PairPrompt? a, PairPrompt? b)
        {
            if (ReferenceEquals(a, b)) return true;
            if (a == null || b == null || a.PromptId != b.PromptId || a.Kind != b.Kind) return false;
            if (a.Kind == "phone") return a.Name == b.Name && SameDevice(a.Replaces, b.Replaces);
            return a.Writing == b.Writing && SameDevice(a.Device, b.Device) &&
                a.Brief is { } first && b.Brief is { } second && first.Instruction == second.Instruction &&
                first.Excerpts.SequenceEqual(second.Excerpts);

            static bool SameDevice(PairDevice? x, PairDevice? y) =>
                x?.Id == y?.Id && x?.Name == y?.Name && x?.PairedAt == y?.PairedAt;
        }

        // Phones

        private async Task Remove(PairDevice device)
        {
            decisions++;
            int mine = epoch;
            Tell("");
            try
            {
                var next = await host.Client.Remove(device.Id, host.Token);
                if (!Live) return;
                if (mine == epoch) status = next;
                else await Refresh();
                Tell($"Removed {Name(device)}.");
            }
            catch (Exception)
            {
                if (!Live) return;
                await Refresh();
                if (Live) Tell($"Spoke couldn’t confirm that {Name(device)} was removed. Check the list and try again.", InfoBarSeverity.Error);
            }
            decisions++;
            Render();
        }

        private void List(PairDevice[] all)
        {
            var next = all.Select(d => (d.Id, d.Name, d.PairedAt)).ToArray();
            if (!next.SequenceEqual(listed))
            {
                question?.Hide();
                if (Holds(devices)) view.Focus(FocusState.Programmatic);
                listed = next;
                dates.Clear();
                devices.Children.Clear();
                foreach (var device in all)
                {
                    var date = Theme.Text("", Theme.Secondary);
                    dates[device.Id] = date;
                    var row = new Grid { ColumnSpacing = 12 };
                    row.ColumnDefinitions.Add(new());
                    row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                    Place(row, Column(0, ModelText(Name(device)), date), 0);
                    var remove = Confirm("Remove…", "Remove " + Name(device), $"Remove {Name(device)}?",
                        "This stops open requests. To reconnect, pair the phone again.", "Remove phone", () => Remove(device));
                    remove.VerticalAlignment = VerticalAlignment.Center;
                    Place(row, remove, 0, 1);
                    devices.Children.Add(row);
                }
            }
            foreach (var device in all)
                Set(dates[device.Id], "Paired " + When(device.PairedAt) + (device.LastSeen is long seen ? " · Last seen " + When(seen) : ""));
        }

        // Only one dialog can be open, so the question is attached to its button.
        private Button Confirm(string label, string spoken, string title, string detail, string yes, Func<Task> run)
        {
            var flyout = new Flyout();
            var cancel = new Button { Content = "Cancel" };
            cancel.Click += (_, _) => flyout.Hide();
            var content = Column(12, ModelText(title), Theme.Text(detail), Line(owner.Action(yes, async () =>
            {
                flyout.Hide();
                if (Live) await run();
            }), cancel));
            content.MaxWidth = 300;
            flyout.Content = content;
            flyout.Opened += (_, _) =>
            {
                question = flyout;
                cancel.Focus(FocusState.Programmatic);
            };
            flyout.Closed += (_, _) => { if (question == flyout) question = null; };
            var button = new Button { Content = label, Flyout = flyout };
            AutomationProperties.SetName(button, spoken);
            return button;
        }

        // Decisions

        private void Present(PairPrompt? prompt)
        {
            if (Holds(decision)) view.Focus(FocusState.Programmatic);
            if (digits != null) digits.Password = "";
            decision.Children.Clear();
            (shown, settled) = (prompt, false);
            (digits, accept, refuse, wait, waitText, more) = (null, null, null, null, null, null);
            if (prompt == null) return;

            if (prompt.Kind == "phone")
            {
                decision.Children.Add(Theme.Text("Pair this phone?", Theme.Strong));
                decision.Children.Add(Fact("Name", Plain(prompt.Name!)));
                if (prompt.Replaces is { } old)
                    decision.Children.Add(Fact("Replaces", $"{Name(old)}, paired {When(old.PairedAt)}. This is the same phone. Pairing again replaces that entry."));
                decision.Children.Add(Theme.Text("Decline if your phone doesn’t show a six-digit code."));
                digits = new()
                {
                    Header = "Code on phone", MaxLength = 6, Width = 180, HorizontalAlignment = HorizontalAlignment.Left,
                    InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.NumericPin) } }
                };
                digits.PasswordChanged += (_, _) => Render();
                digits.PreviewKeyDown += async (_, e) =>
                {
                    if (e.Key != Windows.System.VirtualKey.Enter) return;
                    e.Handled = true;
                    if (e.KeyStatus.WasKeyDown || !ReferenceEquals(shown, prompt)) return;
                    if (Typed.Length == 0) Tell("Enter all six digits from your phone.", InfoBarSeverity.Warning);
                    else await Approve(prompt);
                };
                decision.Children.Add(digits);
                accept = owner.Action("Pair", () => Approve(prompt));
            }
            else
            {
                var (device, brief) = (prompt.Device!, prompt.Brief!);
                decision.Children.Add(Theme.Text("Write a reply for this phone?", Theme.Strong));
                decision.Children.Add(Fact("Phone", Plain(device.Name)));
                decision.Children.Add(Fact("Device ID", Plain(device.Id)));
                decision.Children.Add(Fact("Instruction", brief.Instruction.Length > 0 ? Plain(brief.Instruction) : "None"));
                foreach (var excerpt in brief.Excerpts)
                    decision.Children.Add(Fact(excerpt.Mine ? "Written by the phone’s user" : "Written by someone else", Plain(excerpt.Text)));
                decision.Children.Add(Theme.Text("The Windows language model writes the reply on this PC from the text above. " +
                    "The reply goes to this phone for review. Spoke doesn’t send mail."));
                accept = owner.Action("Generate and return", () => Generate(prompt));
            }
            accept.Style = Theme.Get<Style>("AccentButtonStyle");
            refuse = owner.Action("Decline", () => Decline(prompt));
            // Focus moves here on approval. A held Enter must not immediately cancel it.
            refuse.PreviewKeyDown += (_, e) =>
            {
                if (e.Key == Windows.System.VirtualKey.Enter && e.KeyStatus.WasKeyDown) e.Handled = true;
            };
            waitText = Theme.Text("");
            var ring = new ProgressRing { Width = 20, Height = 20 };
            AutomationProperties.SetAccessibilityView(ring, Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
            wait = Column(0, Line(ring, waitText));
            AutomationProperties.SetLiveSetting(waitText, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
            more = Theme.Text("", Theme.Secondary);
            more.Visibility = Visibility.Collapsed;
            decision.Children.Add(wait);
            decision.Children.Add(Line(accept, refuse));
            decision.Children.Add(more);
        }

        private void Begin(PairPrompt prompt)
        {
            decisions++;
            working = prompt;
            stoppedDuringReturn = false;
            Tell("");
            refuse?.Focus(FocusState.Programmatic);
            Render();
        }

        // The request is over, whatever came of it.
        private void Finish(PairPrompt prompt)
        {
            decisions++;
            working = null;
            // Stale polls are rejected by decisions. A subsequent live poll must
            // offer Decline again if the engine failed to close this request.
            declined.Remove(prompt.PromptId);
            Present(null);
        }

        private async Task Approve(PairPrompt prompt)
        {
            var typed = Typed;
            if (!Live || working != null || typed.Length == 0 || !ReferenceEquals(shown, prompt)) return;
            int mine = epoch;
            var before = status?.Devices ?? [];
            digits!.Password = "";
            Begin(prompt);
            PairDevice? device = null;
            Exception? failure = null;
            try { device = await host.Client.ApprovePhone(prompt.PromptId, typed, host.Token); }
            catch (Exception e) { failure = e; }
            if (!Live) return;
            // Listening ended, but the phone may have been saved just before.
            if (mine != epoch)
            {
                await Refresh();
                Render();
                return;
            }
            if (phoneWaiting && !declined.Contains(prompt.PromptId) && Code(failure) is "code" or "invalid")
            {
                // It still waits for the right digits.
                decisions++;
                working = null;
                Render();
                Tell("Those digits don’t match. Check the phone and try again.", InfoBarSeverity.Error);
                digits?.Focus(FocusState.Programmatic);
                return;
            }
            bool refreshed = await Refresh();
            if (!Live || mine != epoch) return;
            // Cancel is still available while checking whether the phone was saved.
            bool refused = declined.Contains(prompt.PromptId);
            if (refreshed) device ??= status?.Devices.FirstOrDefault(d => !before.Any(b => b.Id == d.Id && b.PairedAt == d.PairedAt));
            Finish(prompt);
            if (device != null && failure == null && !refused) Tell($"Paired with {Name(device)}.");
            else if (device != null) Tell($"{Name(device)} was paired anyway. " +
                (refreshed ? "Remove it below if needed." : "Reopen Paired phones to remove it."), InfoBarSeverity.Warning);
            else if (!refreshed) Tell("Couldn’t confirm pairing. Reopen Paired phones to check the list.", InfoBarSeverity.Warning);
            else if (refused) Tell("Canceled. The phone was not paired.");
            else Tell(Code(failure) switch
            {
                "declined" => "Not paired. The phone declined, or the digits were wrong three times.",
                "expired" => "Not paired. Two minutes passed. Show a new code.",
                "busy" => "Not paired. This PC already has eight phones. Remove one first.",
                "unsupported" => "Not paired. The phone has a different version of Spoke. Update both.",
                _ => "Not paired. The connection ended. Show a new code."
            }, InfoBarSeverity.Error);
            Render();
        }

        private async Task Generate(PairPrompt prompt)
        {
            // A click meant for something else can’t approve a request that has only just appeared.
            if (!Live || working != null || !settled || prompt.Writing || !ReferenceEquals(shown, prompt)) return;
            int mine = epoch;
            Begin(prompt);
            Exception? failure = null;
            try
            {
                // A request can be started only once, so this comes first.
                if (!await ModelReady())
                {
                    if (!Live || mine != epoch) return;
                    decisions++;
                    working = null;
                    if (declined.Contains(prompt.PromptId)) Present(null);
                    Render();
                    return;
                }
                if (mine != epoch) return;
                if (declined.Contains(prompt.PromptId)) failure = new OperationCanceledException();
                else await host.Generate(prompt);
            }
            catch (Exception e) { failure = e; }
            if (!Live || mine != epoch) return;
            bool refused = declined.Contains(prompt.PromptId);
            var phone = Name(prompt.Device!);
            Finish(prompt);
            if (failure == null) Tell(refused ? $"The text had already gone to {phone}." : $"Returned the text to {phone}.");
            else if (refused && stoppedDuringReturn) Tell($"Stopped while returning the text. Check {phone} before asking again.");
            else if (refused) Tell("Writing stopped.");
            else Tell(Code(failure) switch
            {
                "notPaired" => "This phone is no longer paired.",
                "expired" => "Request expired. Try again on the phone.",
                "modelLength" => "The request is too long for the Windows language model.",
                "modelBlocked" => "Windows declined this request.",
                "modelLanguage" => "The Windows language model couldn’t use that language.",
                "modelBusy" => "Windows needs more resources for this request. Try again later.",
                "tooLarge" or "failed" => "The model wrote nothing that can be returned.",
                _ => "Spoke couldn’t confirm that the text was returned. Ask again on the phone."
            }, InfoBarSeverity.Error);
            Render();
        }

        // Also stops an answer that is on its way. That one then ends the request itself.
        private async Task Decline(PairPrompt prompt)
        {
            if (!Live || !ReferenceEquals(shown, prompt) || !declined.Add(prompt.PromptId)) return;
            decisions++;
            int mine = epoch;
            if (working == null)
            {
                Present(null);
                Tell("");
            }
            Render();
            stoppedDuringReturn |= host.CancelWriting(prompt.PromptId);
            try { await host.Client.Decline(prompt.PromptId, host.Token); }
            catch (Exception)
            {
                // If it is still open, the next poll shows it again. It may also just have expired.
                if (!Live || mine != epoch) return;
                declined.Remove(prompt.PromptId);
                if (working?.PromptId == prompt.PromptId) Tell("Couldn’t stop this request. Try again, or stop listening.", InfoBarSeverity.Error);
                Render();
            }
        }

        // What is on screen

        private void Render()
        {
            if (!Live) return;
            var focused = Focused();
            bool inside = Within(focused, layout), on = status?.Enabled == true, open = status?.Address != null;

            Show(problem, !WindowsWriter.Packaged || model != null && !Ready);
            if (!WindowsWriter.Packaged)
                Set(problemText, "You can remove paired phones here. To draft replies for a phone, install the MSIX version of Spoke.");
            else if (model is { } state && !Ready) Set(problemText, installing ? "Installing the Windows language model… This can take a while." : WindowsWriter.Unavailable(state));
            Show(install, WindowsWriter.Packaged && model == AIFeatureReadyState.NotReady && !installing);
            Show(again, WindowsWriter.Packaged && !installing);
            Show(opening, status == null && busy);
            Show(retry, status == null && !busy);
            Show(off, WindowsWriter.Packaged && status is { Enabled: false });
            enable.IsEnabled = Ready;

            Show(start, WindowsWriter.Packaged && on && !open && !starting);
            Show(noNetwork, addresses.Length == 0 && !checking);
            Show(networks, addresses.Length > 0);
            Show(trust, addresses.Length > 0);
            Show(listen, addresses.Length > 0);
            trust.IsEnabled = Chosen != null;
            listen.IsEnabled = Ready && Chosen != null && trust.IsChecked == true;

            Show(listening, WindowsWriter.Packaged && on && (open || starting));
            Set(where, status?.Address ?? "Starting…");
            Show(code, invitation != null);
            Show(invite, invitation == null && open);
            invite.IsEnabled = CanInvite;

            // These work whatever the model, the network or a request is doing.
            Show(phones, on);
            List(status?.Devices ?? []);
            Show(noPhones, listed.Length == 0);
            Show(turnOff, on || status == null && !busy);

            Show(decision, shown != null);
            if (shown != null && accept != null && refuse != null && wait != null && waitText != null)
            {
                bool phone = shown.Kind == "phone", mine = working != null, ending = declined.Contains(shown.PromptId);
                accept.IsEnabled = !mine && (phone ? Typed.Length == 6 : Ready && settled && !shown.Writing);
                refuse.IsEnabled = !ending;
                if (digits != null) digits.IsEnabled = !mine;
                Show(accept, !mine);
                Show(wait, mine);
                if (wait.Children[0] is Panel line && line.Children[0] is ProgressRing ring) ring.IsActive = mine;
                Set(waitText, !mine ? "" : ending ? "Stopping…" : phone ? "Now confirm on the phone." : "Writing and returning the text…");
                var label = !mine ? "Decline" : phone ? "Cancel" : "Stop";
                if (refuse.Content as string != label) refuse.Content = label;
            }
            Fit();
            if (!inside) return;
            layout.UpdateLayout();
            // The control with the focus is gone. The page itself takes it, so that Enter does nothing.
            if (!Within(focused, layout)) view.Focus(FocusState.Programmatic);
        }

        // The text scrolls. The message above it and the button below stay in sight, also in a small window.
        private void Fit()
        {
            double said = note.IsOpen ? note.ActualHeight + layout.RowSpacing : 0;
            view.MaxHeight = Math.Clamp(owner.root.ActualHeight - 240 - said, 120, 560);
            view.MinWidth = Math.Min(owner.DialogWidth, Math.Max(0, owner.root.ActualWidth - 96));
            if (invitation == null || !Live) return;
            // Keep all four margins visible together, including in a short window.
            double height = view.ActualHeight > 0 ? Math.Min(view.ActualHeight, view.MaxHeight) : view.MaxHeight;
            var room = Math.Min(CodeSize, Math.Min(view.MinWidth - view.Padding.Right, height));
            var next = (room, owner.root.XamlRoot.RasterizationScale);
            if (next == drawn) return;
            drawn = next;
            bool fits = PairingCode.TryDraw(picture, invitation.Rows, drawn.Room, drawn.Scale);
            Show(picture, fits);
            Set(scan, fits ? "Scan with Spoke on your phone." : "Enlarge the window to show the pairing code.");
        }

        private static void Show(UIElement item, bool on)
        {
            var next = on ? Visibility.Visible : Visibility.Collapsed;
            if (item.Visibility != next) item.Visibility = next;
        }

        private static void Set(TextBlock block, string text) { if (block.Text != text) block.Text = text; }

        private DependencyObject? Focused() => layout.XamlRoot == null ? null : FocusManager.GetFocusedElement(layout.XamlRoot) as DependencyObject;

        private bool Holds(DependencyObject part) => Within(Focused(), part);

        private static bool Within(DependencyObject? item, DependencyObject top)
        {
            for (; item != null; item = VisualTreeHelper.GetParent(item))
            {
                if (item is UIElement { Visibility: Visibility.Collapsed } or Control { IsEnabled: false }) return false;
                if (item == top) return true;
            }
            return false;
        }

        private static string? Code(Exception? e) => (e as MailException)?.Code;

        // The other side chose the name, and names can repeat, so the end of the ID always goes with it.
        // The marks around it keep right-to-left letters from moving the rest.
        private static string Name(PairDevice device) =>
            $"“\u2068{Plain(device.Name)}\u2069” ({Plain(device.Id.Length > 6 ? device.Id[^6..] : device.Id)})";

        // Shows characters that would hide or reorder text, so what is approved is what the model gets.
        private static string Plain(string text)
        {
            var result = new StringBuilder(text.Length);
            foreach (var rune in text.ReplaceLineEndings("\n").EnumerateRunes())
                if (Rune.IsControl(rune) && rune.Value is not ('\n' or '\t') ||
                    rune.Value is (>= 0x202A and <= 0x202E) or (>= 0x2066 and <= 0x2069) or (>= 0xE0000 and <= 0xE007F))
                    result.Append($"⟨U+{rune.Value:X4}⟩");
                else result.Append(rune.ToString());
            return result.ToString();
        }
    }
}
