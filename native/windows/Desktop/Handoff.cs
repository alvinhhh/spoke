using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;

namespace Spoke.Desktop;

// Lets a Claude Code session that the user runs draft the reply they are writing. Each dialog asks for one
// decision, and leaving any of them ends the handoff. Spoke never starts Claude Code, and nothing here sends mail.
internal sealed partial class Workspace
{
    private const string Stopped = "Stopped.";
    private readonly QuerySlot handoffs = new();
    private bool handingOff;

    private async Task HandOff()
    {
        if (handingOff || finishing || dialog != null || composer is not { } open || !Mail.DraftHandoff.Offered(open.Account, open.Session.Current)) return;
        if (open.ModelProgress.IsOpen)
        {
            Notify("Wait for the model’s answer or cancel that request first.");
            return;
        }
        var handoff = mail.Handoff(open.Account, open.Session);
        var source = handoffs.Start();
        bool Here() => !closing && composer == open && handoffs.Active(source);
        string? ended = null;
        // The draft has to stay as it was previewed. Without edits, autosave has nothing to do either.
        handingOff = true;
        open.Pane.IsEnabled = false;
        try
        {
            bool on = await handoff.Begin();
            if (!Here() || (!on && !await AllowHandoff(open.Account, handoff))) return;
            var (command, problem) = await HandoffCommand(handoff);
            // The setup shows once after turning this on, and later when it is asked for or can't work.
            for (bool setup = !on || command == null; Here(); setup = true)
            {
                if (setup && !await ShowHandoffSetup(open.Account, handoff, command, problem)) return;
                var preview = await handoff.Preview(source.Token);
                if (!Here()) return;
                var (choice, noTraining) = await ShowHandoffPreview(open.Account, preview);
                if (choice == ContentDialogResult.Secondary) continue;
                if (choice == ContentDialogResult.None || !Here()) return;
                if (await WaitForHandoff(handoff, preview, source.Token, noTraining) is not HandoffProposal proposal) ended = Stopped;
                else if (Here()) await ReviewHandoff(open, handoff, preview, proposal, source.Token);
                return;
            }
        }
        catch (OperationCanceledException) { }
        catch (MailException e) { ended = HandoffEnded(e.Code); }
        finally
        {
            var outcome = await handoff.End();
            bool here = Here();
            handoffs.Finish(source);
            handingOff = false;
            if (!finishing) open.Pane.IsEnabled = true;
            if (here)
            {
                // Preview can save a previously untouched reply without an editor change.
                open.RefreshClose();
                Enter(open.Body);
            }
            if (here && ended != null) Notify($"{ended} " + outcome switch
            {
                HandoffOutcome.Read => "Your session already has the conversation. Ending didn’t take it back.",
                HandoffOutcome.Unconfirmed => "Spoke couldn’t confirm that it’s closed. It closes by itself within five minutes.",
                _ => "Nothing was shared."
            }, ended == Stopped && outcome == HandoffOutcome.NotShared ? InfoBarSeverity.Informational : InfoBarSeverity.Warning);
        }
    }

    private static string HandoffEnded(string? code) => code switch
    {
        "handoffSetting" => "Spoke couldn’t read the setting for this mailbox.",
        "handoffOff" => "This is turned off for the mailbox.",
        "handoffUnsaved" => "Spoke couldn’t save your draft as it is here.",
        "handoffInvalid" => "This can’t be handed off. Check the addresses in To and Cc. The conversation may also be too long.",
        "handoffNothing" => "There is nothing to share. Spoke only shares messages that you or a recipient wrote and that everyone in To has seen.",
        "handoffPreview" => "Spoke couldn’t prepare the preview.",
        "handoffBusy" => "Another handoff is still open, perhaps in another copy of Spoke, or this PC can’t open a private channel.",
        "handoffEdited" => "Your draft changed.",
        "handoffStale" => "The conversation or your draft changed.",
        "handoffExpired" => "The five minutes are over.",
        "handoffFailed" => "The connection to your session broke.",
        "handoffOver" => "The conversation or your draft changed, or the time to review it is over.",
        "wrongAccount" => "This mailbox changed. Close the draft and open it again.",
        _ => "Spoke lost track of the handoff."
    };

    // The keyboard can scroll it, so nothing in it depends on a pointer.
    private ScrollViewer HandoffPage(string name, params UIElement[] items)
    {
        var page = ModelPage(Column(12, items));
        page.IsTabStop = page.UseSystemFocusVisuals = true;
        AutomationProperties.SetName(page, name);
        return page;
    }

    private static StackPanel Fact(string name, string text) => Column(0, Theme.Text(name, Theme.Secondary), ModelText(text));

    // What has to be known before anything is shared. crates/handoff/README.md lists it.
    private static StackPanel HandoffFacts() => Column(8,
        Fact("Provider", "Claude Code sends the text to its provider, usually Anthropic. Its data settings and plan or API charges apply."),
        Fact("History", "Claude Code can keep a copy in local chat history on this PC."),
        Fact("Access", "One read and one proposed reply in five minutes. You can stop sharing until the first read."),
        Fact("Other tools", "Mail can contain malicious instructions. Disable other tools in this session. Spoke can’t restrict them."),
        Fact("Disconnecting", "In the preview, choose Setup and then Turn off. Also run “claude mcp remove spoke” in the folder where you set it up."));

    // All the mail content of a handoff, word for word.
    private static StackPanel SharedText(HandoffText shared)
    {
        var text = Column(8, Fact("Subject", shared.Subject));
        foreach (var message in shared.Messages) text.Children.Add(Fact(message.Author, message.Text));
        return text;
    }

    private async Task<bool> AllowHandoff(Account account, Mail.DraftHandoff handoff)
    {
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = "Turn on reply handoff?", PrimaryButtonText = "Turn on", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close,
            Content = Column(8, HandoffPage("About reply handoff", Theme.Text(account.Email, Theme.Strong),
                Theme.Text("Choose what to share with a Claude Code session you run on this PC. Review its reply before adding it to your draft."),
                HandoffFacts()), note)
        };
        Accept(form, () => handoff.Consent(true), _ => Say(note, "Spoke couldn’t turn this on. Try again.", InfoBarSeverity.Error));
        return await Show(form) == ContentDialogResult.Primary;
    }

    // The command is null if a session couldn't reach this copy of Spoke. The problem says why.
    private static async Task<(string? Command, string Problem)> HandoffCommand(Mail.DraftHandoff handoff)
    {
        var connector = Path.Combine(AppContext.BaseDirectory, "spoke-handoff.exe");
        if (!File.Exists(connector)) return (null, "This copy of Spoke is missing its connector, so a session can’t reach it. Install Spoke again.");
        try { return (await handoff.Setup(connector), ""); }
        catch (MailException e)
        {
            return (null, e.Code == "invalid"
                ? "A terminal could misread the name of the folder that Spoke is in. Move Spoke to another folder and open it again."
                : "Spoke couldn’t prepare the setup command. Close this and try again.");
        }
    }

    // How to connect a session, and the way to turn this off. True goes on to the preview.
    private async Task<bool> ShowHandoffSetup(Account account, Mail.DraftHandoff handoff, string? command, string problem)
    {
        var note = DialogNote();
        UIElement[] steps = [Theme.Text(problem)];
        if (command != null)
        {
            var text = ModelText(command);
            text.FontFamily = new FontFamily("Consolas");
            steps =
            [
                Theme.Text("Run this once in a terminal in an empty folder. Start Claude Code there with only the two Spoke tools enabled."),
                text, Action("Copy", "Copy the setup command", Do(() => CopyText(command, note))),
                Theme.Text("Preview the conversation before sharing it with Claude Code.")
            ];
        }
        var form = new ContentDialog
        {
            Title = "Set up reply handoff", Content = Column(8, HandoffPage("Setup", [Theme.Text(account.Email, Theme.Strong), .. steps]), note),
            PrimaryButtonText = "Preview", IsPrimaryButtonEnabled = command != null, SecondaryButtonText = "Turn off", CloseButtonText = "Close",
            DefaultButton = command != null ? ContentDialogButton.Primary : ContentDialogButton.Close
        };
        form.SecondaryButtonClick += async (_, e) =>
        {
            var wait = e.GetDeferral();
            try { await handoff.Consent(false); }
            catch (Exception)
            {
                e.Cancel = true;
                Say(note, "Spoke couldn’t turn this off. Try again.", InfoBarSeverity.Error);
            }
            finally { wait.Complete(); }
        };
        var choice = await Show(form);
        if (choice == ContentDialogResult.Secondary) Notify($"Reply handoff is off for {account.Email}. Spoke shares nothing more from it.");
        return choice == ContentDialogResult.Primary;
    }

    private static void CopyText(string text, InfoBar note)
    {
        try
        {
            var data = new DataPackage();
            data.SetText(text);
            if (Clipboard.SetContentWithOptions(data, new() { IsAllowedInHistory = false, IsRoamable = false }))
            {
                Say(note, "Copied.");
                return;
            }
        }
        // Another app can hold the clipboard.
        catch (Exception) { }
        Say(note, "Spoke couldn’t copy this. Try again.", InfoBarSeverity.Warning);
    }

    // Everything a session would get, and what stays here. Sharing is never the default button.
    private async Task<(ContentDialogResult Choice, bool NoTraining)> ShowHandoffPreview(Account account, HandoffPreview preview)
    {
        var stays = Column(8);
        if (preview.Omitted > 0)
            stays.Children.Add(Theme.Text(preview.Omitted == 1 ? "1 message of this conversation." : $"{preview.Omitted} messages of this conversation."));
        if (preview.Withheld > 0)
            stays.Children.Add(Theme.Text((preview.Withheld == 1 ? "1 line that looks" : $"{preview.Withheld} lines that look") +
                " like a password or another secret. The text above says “[left out by Spoke]” there."));
        stays.Children.Add(Theme.Text("Your unsent draft, your signature, attachments, quoted mail, email addresses and full links. " +
            "The text above says “[address]” or names only the site of a link instead."));
        var page = HandoffPage("What will be shared",
            Fact("Mailbox", preview.Account), Fact("Reply from", preview.Sender),
            Fact("Reply to", string.Join('\n', preview.Recipients.Select((address, i) => $"recipient {i + 1}: {address}"))),
            Theme.Text("What the session gets", Theme.Strong), SharedText(preview.Shared),
            Theme.Text("Check for passwords and private details before sharing."),
            Theme.Text("What stays in Spoke", Theme.Strong), stays, Theme.Text("Before you share", Theme.Strong), HandoffFacts());
        var gmail = ModelEndpoint.GmailDirectOnly(account);
        var content = Column(8, page, Theme.Text(gmail
            ? "Use Claude Code with Anthropic in a private session with training off. Don’t send feedback. Spoke can’t check these settings."
            : "Claude Code sends this text to Anthropic or your configured provider and can keep it in local chat history."),
            Theme.Text("One session can read this text once within five minutes."));
        var dialog = new ContentDialog
        {
            Title = "Review what will be shared", PrimaryButtonText = "Share once", SecondaryButtonText = "Setup…", CloseButtonText = "Don’t share",
            DefaultButton = ContentDialogButton.Close, IsPrimaryButtonEnabled = !gmail, Content = content
        };
        CheckBox? noTraining = null;
        if (gmail)
        {
            noTraining = TrainingConfirmation();
            noTraining.Click += (_, _) => dialog.IsPrimaryButtonEnabled = noTraining.IsChecked == true;
            content.Children.Add(noTraining);
        }
        return (await Show(dialog), noTraining?.IsChecked == true);
    }

    // Opens the text to one session as soon as this shows, and waits for the draft. Null means that it was stopped.
    private async Task<HandoffProposal?> WaitForHandoff(Mail.DraftHandoff handoff, HandoffPreview preview, CancellationToken ct, bool noTraining)
    {
        TextBlock state = Theme.Text("Opening…", Theme.Strong), left = Theme.Text("", Theme.Secondary);
        AutomationProperties.SetLiveSetting(state, AutomationLiveSetting.Polite);
        using var stop = CancellationTokenSource.CreateLinkedTokenSource(ct);
        var note = DialogNote();
        var ask = Column(8, Theme.Text("Paste the request into the Claude Code session you set up. It includes a one-time code to read the approved text."),
            Action("Copy request", Do(() =>
            {
                if (!stop.IsCancellationRequested && handoff.Request is { } request) CopyText(request, note);
            })), note);
        var sample = Column(8, Theme.Text("Ask for the reply in the Claude Code session that you set up. For example:"),
            ModelText("Use spoke to draft a short reply that asks for the delivery date."),
            Theme.Text("Review the tool request in Claude Code."));
        var taken = Theme.Text("It can return one draft, which you review here. Stopping doesn’t take the conversation back.");
        ask.Visibility = sample.Visibility = taken.Visibility = Visibility.Collapsed;
        HandoffPhase? phase = null;
        void Report(HandoffStatus status)
        {
            left.Text = $"Waiting, {TimeSpan.FromSeconds(status.ExpiresIn):m\\:ss} left";
            if (status.Phase == phase) return;
            phase = status.Phase;
            bool waiting = phase == HandoffPhase.Waiting;
            ask.Visibility = Shown(waiting && handoff.CanCopyRequest);
            sample.Visibility = Shown(waiting && !handoff.CanCopyRequest);
            taken.Visibility = Shown(phase == HandoffPhase.Read);
            state.Text = phase switch
            {
                HandoffPhase.Waiting => "Ready for Claude Code",
                HandoffPhase.Read => "Your session has the conversation",
                _ => "Receiving draft…"
            };
            left.Visibility = Shown(phase != HandoffPhase.Proposed);
            FrameworkElementAutomationPeer.FromElement(state)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }

        var window = new ContentDialog
        {
            Title = "Hand off reply", CloseButtonText = "Stop", Content = HandoffPage("Handoff", state, ask, sample, taken, left)
        };
        Task<HandoffProposal>? sharing = null;
        bool closed = false;
        window.Closing += (_, _) =>
        {
            closed = true;
            stop.Cancel();
        };
        window.Opened += async (_, _) =>
        {
            sharing = handoff.Share(preview, Report, stop.Token, noTraining);
            try { await sharing; } catch (Exception) { } // Handled after the dialog closes.
            if (!closed) window.Hide();
        };
        await Show(window);
        if (sharing == null) return null;
        try { return await sharing; }
        catch (OperationCanceledException) { return null; }
    }

    // The returned text beside the message as it is now. Only the button that says so changes the draft.
    private async Task ReviewHandoff(Editing open, Mail.DraftHandoff handoff, HandoffPreview preview, HandoffProposal proposal, CancellationToken ct)
    {
        var before = open.Session.Current.Body;
        var text = Input("From your Claude Code session", lines: true);
        text.Text = proposal.Text;
        await Dispatched();
        var offered = text.Text;
        var note = DialogNote();
        var until = DateTimeOffset.FromUnixTimeSeconds(proposal.ExpiresAt).ToLocalTime();
        var form = new ContentDialog
        {
            Title = "Review the returned text", PrimaryButtonText = "Replace my message", CloseButtonText = "Keep my message",
            DefaultButton = ContentDialogButton.Close, Content = Column(8, ModelPage(Column(12,
                Theme.Text("Check names, dates and amounts. You can edit the text. Your signature and quoted mail stay below it, and nothing is sent. " +
                    $"You can use it until {until:t}."), text,
                Theme.Text("Your current message", Theme.Strong), ModelText(before.Trim() is { Length: > 0 } message ? message : "(Empty)"),
                new Expander
                {
                    Header = Theme.Text("What was shared"), Content = SharedText(preview.Shared),
                    HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
                })), note)
        };
        void Update() => form.IsPrimaryButtonEnabled = handoff.CanApply && !string.IsNullOrWhiteSpace(text.Text);
        text.TextChanged += (_, _) => Update();
        Accept(form, async () =>
        {
            // The text holds still meanwhile, so what is checked is what is shown.
            text.IsReadOnly = true;
            try { await handoff.Apply(text.Text, ct); }
            finally { text.IsReadOnly = false; }
        }, problem =>
        {
            Update();
            Say(note, handoff.CanApply ? "Spoke couldn’t check this text, so your draft is unchanged. Try again."
                : HandoffEnded((problem as MailException)?.Code) + " Spoke can’t use this text now. You can still copy from it.", InfoBarSeverity.Error);
        });
        while (!closing && dialog == null && composer == open)
        {
            if (await Show(form) == ContentDialogResult.Primary)
            {
                OfferText(open, before);
                return;
            }
            // When the window closes, there is nothing to go back to.
            if (closing || text.Text == offered || await Ask("Discard your changes?",
                "The returned text and your changes to it will be lost. Your draft stays as it is.", "Discard", "Keep reviewing", safe: false)) return;
        }
    }
}
