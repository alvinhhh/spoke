using System.ComponentModel;
using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace Spoke.Desktop;

// The user's own ChatGPT plan: its connection, models and limits. No mail, draft or typed text ever gets here. A sample mailbox also
// tries built-in examples. A connected one writes from the composer instead. ChatGptPage decides what is allowed, and this shows it.
internal sealed partial class Workspace
{
    private static readonly string[] ChatGptExamples = ["Venue booking", "Invoice question", "Suspicious request"],
        ChatGptGoals = ["Agree", "Decline", "Ask for details"];

    // Reads nothing. The engine hears about ChatGPT only once the page is open.
    private Grid ChatGptSetting(Account account) => Setting("ChatGPT", account.Sample
            ? "Draft replies to built-in examples with your own ChatGPT plan." : "Write with your own ChatGPT plan. You approve every request.",
        Action("Open", "Open ChatGPT for " + account.Email, () => OpenTool(ShowChatGpt, account)));

    // Only for pages that ChatGptClient.Site has let through.
    private static bool Browse(Uri page)
    {
        try
        {
            using var started = Process.Start(new ProcessStartInfo(page.AbsoluteUri) { UseShellExecute = true });
            return true;
        }
        catch (Exception e) when (e is Win32Exception or InvalidOperationException or IOException) { return false; }
    }

    private static string ChatGptTime(long at) => When(Math.Clamp(at, 0, 253_402_214_400));
    private static string ChatGptWait(string text, long? until) => until is long at && at > Now
        ? $"{text} Try again {(at - Now < 60 ? "in a moment" : "after " + ChatGptTime(at))}." : text;

    // Everything about the account. The tag tells apart two workspaces that share an address.
    private static string ChatGptAccount(ChatGptIdentity identity) => string.Join(", ", new[]
    {
        identity.Label, identity.Name == identity.Label ? null : identity.Name, identity.Email == identity.Label ? null : identity.Email,
        identity.Email == null || identity.EmailVerified ? null : "address not verified", "connection " + identity.Tag
    }.Where(part => !string.IsNullOrEmpty(part)));

    private static string ChatGptAbout(ChatGptState state, bool sample) => state.Status switch
    {
        ChatGptStatus.NotConnected => sample ? "ChatGPT can draft replies to Spoke’s built-in examples, using your own plan."
            : "",
        ChatGptStatus.PlanAccessMissing => "Allow plan access to draft replies.",
        ChatGptStatus.Ready when !sample && state.Tested.Length == 0 => "Test a model once each time you open Spoke.",
        ChatGptStatus.Ready when !sample => "Choose Ask ChatGPT in the composer’s More menu.",
        ChatGptStatus.Locked => state.Error?.Message ?? "The device credential store is locked.",
        ChatGptStatus.Unreadable => state.Error?.Message ?? "The saved ChatGPT sign-in can’t be read. Remove it, then sign in again.",
        ChatGptStatus.Unavailable => state.Unavailable?.Reason == "unsupportedPlatform"
            ? "Spoke has no protected place to keep a ChatGPT sign-in on this computer." : "ChatGPT isn’t available for this mailbox.",
        _ => ""
    };

    // What has to be known before a connected mailbox signs in.
    private static StackPanel ChatGptPrivacy() => Column(8, Theme.Text("Before you connect", Theme.Strong),
        Theme.Text("Review the draft, instructions and conversation excerpts before sharing them with OpenAI. Don’t include children’s personal data."),
        Theme.Text("OpenAI handles the text under your account’s terms and data settings. Requests use your ChatGPT plan and may use paid credits."),
        Line(new HyperlinkButton { Content = "OpenAI privacy policy", NavigateUri = new Uri("https://openai.com/policies/privacy-policy/") },
            new HyperlinkButton { Content = "Spoke privacy", NavigateUri = new Uri("https://github.com/alvinhhh/spoke/blob/main/docs/privacy.md") }));

    private static string ChatGptHeld(ChatGptUsageState? why, long? until) => why switch
    {
        ChatGptUsageState.Paused => "ChatGPT requests are paused.",
        ChatGptUsageState.CapReached => "Spoke reached your request limit. Raise the limit to send more.",
        ChatGptUsageState.LimitReached => "ChatGPT usage limit reached.",
        ChatGptUsageState.NotEligible => "ChatGPT plan use is not available for this account.",
        ChatGptUsageState.WaitUntil => ChatGptWait("ChatGPT asked Spoke to wait.", until),
        _ => ""
    };

    // Everything in one built-in example, word for word.
    private static StackPanel ChatGptRequest(ChatGptPreview preview, ChatGptState state)
    {
        var name = state.Models?.FirstOrDefault(m => m.Slug == preview.Model)?.Name;
        return Column(8, Fact("To", preview.Destination), Fact("Account", state.Identity is ChatGptIdentity who ? ChatGptAccount(who) : "Unknown"),
            Fact("Model", string.IsNullOrEmpty(name) || name == preview.Model ? preview.Model : $"{name} ({preview.Model})"),
            Fact("Cost", preview.Cost.Summary), Fact("Instructions", preview.Instructions), Fact("Content", preview.Input));
    }

    private async Task ShowChatGpt(MailboxTool tool)
    {
        var page = new ChatGptPage(tool.Store.ChatGpt(tool.Account), Browse);
        ContentDialog form = null!;
        bool removing = false, filling = false;

        // Every control stays for as long as the dialog does, so an update takes neither the focus nor typed text away.
        InfoBar connectionNote = DialogNote(), modelNote = DialogNote(), exampleNote = DialogNote(), limitNote = DialogNote(),
            held = DialogNote(), welcome = DialogNote(), unconfirmed = DialogNote();
        var said = new Dictionary<InfoBar, string>();
        void Tell(InfoBar bar, string text, InfoBarSeverity severity = InfoBarSeverity.Warning, Button? action = null)
        {
            var next = text + "\n" + action?.Content;
            if (said.GetValueOrDefault(bar, "\n") == next) return;
            said[bar] = next;
            Say(bar, text, severity, action);
        }
        // A Flow leaves room for hidden buttons, so a line holds only those that show.
        static void Fill(Panel line, params (bool Show, UIElement Item)[] items)
        {
            var next = items.Where(i => i.Show).Select(i => i.Item).ToArray();
            if (!line.Children.SequenceEqual(next))
            {
                line.Children.Clear();
                foreach (var item in next) line.Children.Add(item);
            }
            line.Visibility = Shown(next.Length > 0);
        }
        Button Accent(string label, Func<Task> run)
        {
            var button = Action(label, run);
            button.Style = Theme.Get<Style>("AccentButtonStyle");
            return button;
        }

        TextBlock about = Theme.Text(""), who = ModelText("");
        Button connect = Accent("Continue with ChatGPT", page.Connect), again = Action("Open the sign-in page again", page.Connect),
            unlock = Action("Unlock", page.Unlock), signOut = Action("Sign out", page.SignOut),
            remove = Action("Remove connection…", Do(() => { removing = true; form.Hide(); })), greeted = Action("Got it", page.CancelSignIn),
            reload = Action("Try again", page.Load);
        Flow connectionLine = Line();
        var privacy = ChatGptPrivacy();
        privacy.Visibility = Visibility.Collapsed;
        var connection = Column(8, who, about, privacy, unconfirmed, welcome, connectionLine, connectionNote);

        void Manage()
        {
            if (page.State?.Usage?.ManagePage is Uri link && !Browse(link))
                Tell(limitNote, "Spoke couldn’t open your browser. Try again.", InfoBarSeverity.Error);
        }
        Button manage = Action("Manage usage", Do(Manage), quiet: true), manageNow = Accent("Manage usage", Do(Manage)),
            allow = Action("Allow requests again", page.Resume);
        Task Pause(bool on) => page.State?.Usage is ChatGptUsage now ? page.SetLimits(on, now.MaxRequests) : Task.CompletedTask;
        Button resume = Action("Resume requests", () => Pause(false)), hold = Action("Pause requests", () => Pause(true));
        Flow heldLine = Line();
        var block = Column(8, held, heldLine);

        var models = new ComboBox { Header = "Model", HorizontalAlignment = HorizontalAlignment.Stretch };
        var modelText = Theme.Text("", Theme.Secondary);
        Button list = Action("Show models", page.ListModels), verify = Action("Send test message", page.Verify);
        string[] slugs = [];
        Flow modelLine = Line();
        var model = Column(8, Theme.Text("Model", Theme.Strong), models, modelText, modelLine, modelNote);
        models.SelectionChanged += (_, _) =>
        {
            if (!filling && models.SelectedIndex >= 0 && models.SelectedIndex < slugs.Length) page.Choose(slugs[models.SelectedIndex]);
        };

        static ComboBox Choices(string name, string[] items) =>
            new() { Header = name, ItemsSource = items, SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
        ComboBox example = Choices("Message", ChatGptExamples), goal = Choices("Reply", ChatGptGoals);
        void Choose()
        {
            if (!filling && example.SelectedIndex >= 0 && goal.SelectedIndex >= 0)
                page.Choose((ChatGptExample)example.SelectedIndex, (ChatGptGoal)goal.SelectedIndex);
        }
        example.SelectionChanged += (_, _) => Choose();
        goal.SelectionChanged += (_, _) => Choose();
        Button preview = Action("Preview", page.Preview);
        // Only this button approves, and only the text above it. It is never the default button of the dialog.
        ChatGptPreview? shown = null;
        Button send = Accent("Send to OpenAI", () => shown == null ? Task.CompletedTask : page.Approve(shown)),
            decline = Action("Don’t send", Do(page.CloseReview));
        var request = new Border();
        var validity = Theme.Text("", Theme.Secondary);
        Flow exampleLine = Line(), reviewLine = Line();
        var review = Column(8, Theme.Text("Spoke will send exactly this, once", Theme.Strong), request, validity, reviewLine);
        var writing = Theme.Text("");
        var unfinished = Column(4, Theme.Text("Unfinished reply", Theme.Secondary), writing);

        var edited = Input("Suggested reply", lines: true);
        ChatGptSuggestion? offered = null;
        var sent = new Expander
        {
            Header = Theme.Text("What was sent"), HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Left
        };
        AutomationProperties.SetName(sent, "What was sent");
        Button discard = Action("Discard", page.DropDraft);
        var result = Column(8, edited, Theme.Text("You can edit it here. Spoke doesn’t save it, add it to a draft or send it.", Theme.Secondary),
            Line(discard), sent);
        bool Edited() => offered != null && edited.Text.ReplaceLineEndings("\n") != offered.Text.ReplaceLineEndings("\n");
        var drafting = Column(8, Theme.Text("Example reply", Theme.Strong), Theme.Text("Using ChatGPT plan", Theme.Secondary),
            example, goal, exampleLine, review, unfinished, result, exampleNote);

        var most = new NumberBox
        {
            Header = "Stop after this many requests", Minimum = 1, Maximum = 100,
            SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact, HorizontalAlignment = HorizontalAlignment.Left, MinWidth = 220
        };
        int? limit = null;
        var used = Theme.Text("", Theme.Secondary);
        Button save = Action("Save limit", async () =>
        {
            if (page.State?.Usage is not ChatGptUsage now) return;
            if (double.IsFinite(most.Value)) await page.SetLimits(now.Paused, (int)Math.Clamp(Math.Round(most.Value), 1, 100));
            else Tell(limitNote, "Enter a number from 1 to 100.");
        });
        Flow limitLine = Line();
        var limits = Column(8, Theme.Text("Limits", Theme.Strong), most, limitLine, used, limitNote);

        // This stays in view below the page. Stop is one button, because only one thing waits at a time.
        var ring = new ProgressRing { IsActive = false, Width = 18, Height = 18 };
        var status = Theme.Text("", Theme.Secondary);
        status.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        var stop = Action("Stop", () =>
        {
            if (page.CanStop) page.Stop();
            else if (page.Unfinished != null) return page.DropDraft();
            else if (page.SigningIn) return page.CancelSignIn();
            return Task.CompletedTask;
        });
        Flow footer = Line();
        // The built-in examples aren't part of a connected mailbox's page at all.
        var email = Theme.Text(tool.Email, Theme.Secondary);
        var view = page.Sample ? HandoffPage("ChatGPT", email, connection, block, model, drafting, limits)
            : HandoffPage("ChatGPT", email, connection, block, model, limits);
        view.MaxHeight = Math.Clamp(root.ActualHeight - 300, 160, 540);
        var content = Column(8, view, footer);

        void Notes(ChatGptState? state)
        {
            string About(ChatGptPlace place) => page.Trouble is not ChatGptTrouble trouble || trouble.Place != place ? ""
                : ChatGptWait(trouble.Message, trouble.RetryAt) +
                    (trouble.Next == ChatGptRecovery.Report ? " If this keeps happening, open Support in Settings." : "");
            // In any other state the connection shows this button itself.
            bool renew = state?.Status == ChatGptStatus.Ready && page.Trouble?.Next is ChatGptRecovery.SignIn or ChatGptRecovery.EnablePlanUsage;
            foreach (var (bar, place) in new[] { (connectionNote, ChatGptPlace.Connection), (modelNote, ChatGptPlace.Model),
                (exampleNote, ChatGptPlace.Example), (limitNote, ChatGptPlace.Limits) })
                Tell(bar, About(place));
            Tell(unconfirmed, state?.Revocation == "unconfirmed" ? "The sign-in is gone from this PC, but OpenAI didn’t confirm that it ended. " +
                "Check the connected apps in ChatGPT’s settings." : "");
            Tell(welcome, state?.SignIn is { Phase: ChatGptSignInPhase.Completed, ShowPlanWelcome: true } ? "You’re using your ChatGPT plan" : "",
                InfoBarSeverity.Success, greeted);

            var why = state?.Status == ChatGptStatus.Ready ? page.Block : null;
            bool link = state?.Usage?.ManagePage != null;
            Tell(held, ChatGptHeld(why, state?.Usage?.WaitUntil));
            Fill(heldLine, (why == ChatGptUsageState.LimitReached && link, manageNow), (why == ChatGptUsageState.LimitReached, allow),
                (why == ChatGptUsageState.Paused, resume));
            block.Visibility = Shown(why != null);

            var step = page.Step;
            bool open = !page.SigningIn || step == ChatGptStep.Connecting;
            bool offer = open && (renew || state?.Status is ChatGptStatus.NotConnected or ChatGptStatus.SignedOut or
                ChatGptStatus.PlanAccessMissing);
            // Always on screen with the button that connects, and until the sign-in ends.
            privacy.Visibility = Shown(!page.Sample && (offer || !open));
            Fill(connectionLine, (offer, connect),
                (!open, again), (state?.Status == ChatGptStatus.Locked, unlock),
                (state == null && step == null, reload),
                (open && state?.Status is ChatGptStatus.Ready or ChatGptStatus.PlanAccessMissing, signOut),
                (open && (state?.Identity != null || state?.Status == ChatGptStatus.Unreadable), remove));
        }

        void Progress()
        {
            string text = page.Step switch
            {
                ChatGptStep.Loading when page.State == null => "Reading your ChatGPT sign-in…",
                ChatGptStep.Unlocking => "Reading your ChatGPT sign-in…",
                ChatGptStep.Connecting => "Opening your browser…",
                ChatGptStep.Listing => "Getting the list…",
                ChatGptStep.Checking => "Waiting for an answer…",
                ChatGptStep.Leaving => "Signing out…",
                _ when page.Unfinished != null => "Writing. This isn’t finished yet.",
                _ when page.SigningIn => "Finish in your browser. This page updates by itself.",
                _ => ""
            };
            bool busy = text.Length > 0;
            if (!busy && page.Suggestion != null) text = "Suggested reply ready.";
            ring.IsActive = busy;
            bool idle = page.Step is null or ChatGptStep.Loading or ChatGptStep.Saving;
            Fill(footer, (busy, ring), (text.Length > 0, status), (page.CanStop || idle && (page.Unfinished != null || page.SigningIn), stop));
            if (status.Text == text) return;
            status.Text = text;
            FrameworkElementAutomationPeer.FromElement(status)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }

        void Fields(ChatGptState? state)
        {
            bool ready = state?.Status == ChatGptStatus.Ready;
            who.Text = state?.Identity is ChatGptIdentity identity ? ChatGptAccount(identity) : "";
            who.Visibility = Shown(state?.Identity != null);
            about.Text = state == null ? "" : ChatGptAbout(state, page.Sample);
            about.Visibility = Shown(about.Text.Length > 0);

            model.Visibility = limits.Visibility = Shown(ready);
            var known = state?.Models ?? [];
            // The box is filled again only when the list differs. The selection always follows the page, which may refuse a choice.
            if (!slugs.SequenceEqual(known.Select(m => m.Slug)))
            {
                slugs = [.. known.Select(m => m.Slug)];
                models.ItemsSource = known.Select(m => m.Name.Length > 0 ? m.Name : m.Slug).ToArray();
            }
            models.SelectedIndex = Array.IndexOf(slugs, page.Model);
            models.Visibility = Shown(known.Length > 0);
            (example.SelectedIndex, goal.SelectedIndex) = ((int)page.Example, (int)page.Goal);
            models.IsEnabled = example.IsEnabled = goal.IsEnabled = page.CanChoose;
            var choice = page.Choice;
            if (state?.Models == null) modelText.Text = "Listing models doesn’t use your plan.";
            else if (known.Length == 0) modelText.Text = "Your plan lists no models.";
            else modelText.Text = choice switch
            {
                { Verified: true, ServedModel: string served } when served != choice.Slug => $"Works with your plan. OpenAI answered with {served}.",
                { Verified: true } => "Works with your plan.",
                _ => "The test sends no mail content. It uses one ChatGPT plan request and may use credits " +
                    "if your personal or workspace settings allow it."
            };
            list.Content = state?.Models == null ? "Show models" : "Refresh list";
            Fill(modelLine, (choice?.Verified == false, verify), (true, list));

            drafting.Visibility = Shown(page.Sample && ready && (choice?.Verified == true || page.Unfinished != null || page.Suggestion != null));
            bool other = page.Review != shown;
            if (other) request.Child = (shown = page.Review) == null ? null : ChatGptRequest(shown, state!);
            review.Visibility = Shown(shown != null);
            bool over = shown != null && page.Expired(shown);
            validity.Text = shown == null ? "" : over ? "This preview has expired. Preview it again."
                : $"Valid until {ChatGptTime(shown.ExpiresAt)}. Stopping later can’t take the text back." +
                    (page.Suggestion == null ? "" : " Sending it replaces the suggested reply below.");
            preview.Content = shown == null ? "Preview" : "Preview again";
            Fill(exampleLine, (page.Unfinished == null, preview), (page.Sample && state?.Usage?.ManagePage != null, manage));
            Fill(reviewLine, (!over, send), (true, decline));
            if (other && shown != null)
            {
                content.UpdateLayout();
                review.StartBringIntoView(new() { VerticalAlignmentRatio = 0 });
            }
            unfinished.Visibility = Shown(page.Unfinished != null);
            writing.Text = page.Unfinished ?? "";

            if (page.Suggestion != offered)
            {
                offered = page.Suggestion;
                edited.Header = offered == null ? "Suggested reply" : $"Suggested reply to “{ChatGptExamples[(int)offered.Example]}”";
                edited.Text = offered?.Text ?? "";
                sent.Content = offered != null && page.Sent != null ? ChatGptRequest(page.Sent, state!) : null;
                sent.Visibility = Shown(sent.Content != null);
                sent.IsExpanded = false;
            }
            result.Visibility = Shown(offered != null);

            if (state?.Usage is not ChatGptUsage usage) return;
            // A number that is being typed stays until the saved one changes.
            if (limit != usage.MaxRequests) most.Value = (limit = usage.MaxRequests).Value;
            used.Text = $"{usage.RequestsStarted} sent since Spoke opened." +
                (usage.LastRequest is ChatGptTokens last ? $" The last one used {last.InputTokens + last.OutputTokens} tokens." : "");
            Fill(limitLine, (true, save), (!usage.Paused, hold), (!page.Sample && usage.ManagePage != null, manage));
        }

        // A button that works stays enabled, because disabling it would drop the keyboard focus.
        void Enable()
        {
            var step = page.Step;
            if (step is ChatGptStep.Loading or ChatGptStep.Saving) return;
            connect.IsEnabled = again.IsEnabled = page.CanConnect || step == ChatGptStep.Connecting;
            list.IsEnabled = page.CanAsk(ChatGptPlace.Model) || step == ChatGptStep.Listing;
            verify.IsEnabled = page.CanSpend(ChatGptPlace.Model) || step == ChatGptStep.Checking;
            preview.IsEnabled = page.CanAsk(ChatGptPlace.Example) || step == ChatGptStep.Previewing;
            send.IsEnabled = page.CanSpend(ChatGptPlace.Example) || step == ChatGptStep.Sending;
            signOut.IsEnabled = remove.IsEnabled = step is null or ChatGptStep.Leaving;
            unlock.IsEnabled = step is null or ChatGptStep.Unlocking;
            save.IsEnabled = hold.IsEnabled = resume.IsEnabled = allow.IsEnabled = step == null;
        }

        static bool Reachable(DependencyObject? item, DependencyObject top)
        {
            for (; item != null; item = VisualTreeHelper.GetParent(item))
            {
                if (item is UIElement { Visibility: Visibility.Collapsed } or Control { IsEnabled: false }) return false;
                if (item == top) return true;
            }
            return false;
        }
        void Render()
        {
            var state = page.State;
            var focused = content.XamlRoot == null ? null : FocusManager.GetFocusedElement(content.XamlRoot) as DependencyObject;
            bool inside = Reachable(focused, content);
            filling = true;
            try
            {
                Notes(state);
                Fields(state);
                Progress();
                Enable();
            }
            finally { filling = false; }
            if (!inside) return;
            content.UpdateLayout();
            if (Reachable(focused, content)) return;
            // The control with the focus is gone. None of these sends anything.
            Control next = new Control[] { stop, edited, preview, list }.FirstOrDefault(c => Reachable(c, content) && c.IsEnabled) ?? view;
            next.Focus(FocusState.Programmatic);
        }
        page.Changed += Render;
        page.Streamed += () => writing.Text = page.Unfinished ?? "";

        form = new()
        {
            Title = "ChatGPT", Content = content, CloseButtonText = "Done", DefaultButton = ContentDialogButton.None
        };
        try
        {
            Render();
            _ = page.Load();
            while (tool.Current() && dialog == null)
            {
                removing = false;
                await Show(form);
                if (!tool.Current()) return;
                if (removing)
                {
                    if (await Ask("Remove this ChatGPT connection?", "Spoke signs out and deletes the connection from this PC. " +
                        "Do this before using a different ChatGPT account.", "Remove connection", safe: false) && tool.Current())
                        _ = page.Forget();
                }
                else if (!Edited() || await Ask("Discard your changes?", "Spoke doesn’t keep your changes to the suggested reply.",
                    "Discard", "Keep editing", safe: false)) return;
            }
        }
        // What waits for this page ends with it. A sign-in in the browser, an approved draft and signing out still finish.
        finally { await page.Close(); }
    }
}
