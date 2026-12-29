using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly QuerySlot modelWork = new();

    private static string SourceLimits(int count, int omitted, int withheld, bool shortened) =>
        $"{count} source messages · {omitted} omitted · {withheld} lines withheld" +
        (shortened ? " · Latest excerpt shortened" : "");

    // Only the excerpts approved with this request. Nothing is read from the mailbox here.
    private static StackPanel SourceReview(ModelSource[] sources, int omitted, int withheld, bool shortened)
    {
        var list = Column(8, Theme.Text("Source excerpts", Theme.Strong));
        if (sources.Length == 0) list.Children.Add(Theme.Text("No conversation messages were included."));
        else list.Children.Add(Theme.Text("Exact excerpts in the request, oldest first."));
        list.Children.Add(Theme.Text(SourceLimits(sources.Length, omitted, withheld, shortened)));
        if (omitted > 0 || withheld > 0 || shortened)
            list.Children.Add(Theme.Text("Text left out can include corrections. Check the conversation too."));
        for (int i = 0; i < sources.Length; i++)
        {
            var source = sources[i];
            bool last = i == sources.Length - 1;
            var title = $"Message {i + 1} · {(source.Own ? "You" : "Correspondent")}{(last ? " · Latest included" : "")}";
            var item = new Expander
            {
                Header = Theme.Text(title), Content = ModelText(source.Text.Length == 0 ? "(Empty)" : source.Text), IsExpanded = last,
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
            };
            AutomationProperties.SetName(item, title);
            list.Children.Add(item);
        }
        return list;
    }

    private async Task<(ModelTask Task, string Instruction)?> ChooseWritingTask(string title, string destination, string detail,
        ComboBox? models = null)
    {
        var task = new ComboBox
        {
            Header = "Task", ItemsSource = new[] { "Write", "Shorten", "Expand", "Change tone", "Translate" },
            SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch
        };
        var instruction = Input("Instructions (optional)", lines: true);
        task.SelectionChanged += (_, _) => instruction.Header = (ModelTask)task.SelectedIndex switch
        {
            ModelTask.ChangeTone => "Tone", ModelTask.Translate => "Language", _ => "Instructions (optional)"
        };
        var page = Column(12, Theme.Text(destination, Theme.Strong), Theme.Text(detail), task, instruction);
        if (models != null) page.Children.Insert(2, models);
        if (!await Ask(title, ModelPage(page), "Preview")) return null;
        var chosen = (ModelTask)task.SelectedIndex;
        if (chosen is ModelTask.ChangeTone or ModelTask.Translate && string.IsNullOrWhiteSpace(instruction.Text))
        {
            Notify("Enter a tone or language for this task.", InfoBarSeverity.Warning);
            return null;
        }
        return (chosen, instruction.Text.ReplaceLineEndings("\n"));
    }

    private async Task<(bool Apply, string? Edit)> ReviewWriting(Draft original, string suggested, string text,
        ModelWarning[] warnings, StackPanel excerpts, string title)
    {
        if (!text.StartsWith(suggested, StringComparison.Ordinal)) throw new MailException("invalid");
        var edited = Input("Proposed message", lines: true);
        edited.Text = suggested;
        var review = Column(10, Theme.Text("Check facts and commitments. Warnings can miss errors."));
        foreach (var warning in warnings)
        {
            var kind = warning.Kind switch
            {
                "amount" => "amount", "attachment" => "attachment", "commitment" => "commitment",
                "link" => "link or address", "placeholder" => "placeholder", _ => "detail"
            };
            review.Children.Add(ModelText($"Check {kind} · {warning.Text}"));
        }
        review.Children.Add(edited);
        review.Children.Add(excerpts);
        if (text.Length > suggested.Length)
        {
            review.Children.Add(Theme.Text("Retained text", Theme.Strong));
            review.Children.Add(ModelText(text[suggested.Length..]));
        }
        review.Children.Add(Theme.Text("Current message", Theme.Strong));
        review.Children.Add(ModelText(original.Body.Length == 0 ? "(Empty)" : original.Body));
        if (!await Ask(title, ModelPage(review), "Replace message", "Keep current", safe: false)) return (false, null);
        var message = edited.Text.ReplaceLineEndings("\n").TrimEnd();
        return (true, message == suggested ? null : message);
    }

    private async Task<(bool Apply, string? Edit)> ReviewWriting(Draft original, DeviceModelProposal proposal,
        DeviceModelRequest request, Mail.DeviceModelClient client, Func<bool> current, CancellationToken ct)
    {
        if (!proposal.Text.StartsWith(proposal.Message, StringComparison.Ordinal)) throw new MailException("invalid");
        if (composer is not { } open) return (false, null);
        var session = open.Session;
        var edited = Input("Proposed message", lines: true);
        edited.Text = proposal.Message;
        AutomationProperties.SetAutomationId(edited, "DeviceModelReviewMessage");
        var note = DialogNote();
        AutomationProperties.SetAutomationId(note, "DeviceModelReviewWarnings");
        AutomationProperties.SetName(note, "Message warnings");
        var excerpts = SourceReview(request.Sources, request.Omitted, request.Withheld, request.Shortened);
        AutomationProperties.SetAutomationId(excerpts, "DeviceModelReviewSources");
        var content = Column(10, Theme.Text("Check facts and commitments. Warnings can miss errors."), edited, excerpts);
        if (proposal.Text.Length > proposal.Message.Length)
        {
            content.Children.Add(Theme.Text("Retained text", Theme.Strong));
            content.Children.Add(ModelText(proposal.Text[proposal.Message.Length..]));
        }
        content.Children.Add(Theme.Text("Current message", Theme.Strong));
        content.Children.Add(ModelText(original.Body.Length == 0 ? "(Empty)" : original.Body));
        var page = ModelPage(content);
        var layout = new Grid { MinWidth = DialogWidth, MaxHeight = page.MaxHeight };
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        var warningPage = new ScrollViewer { Content = note, MaxHeight = layout.MaxHeight * .4 };
        Grid.SetRow(warningPage, 1);
        layout.Children.Add(page);
        layout.Children.Add(warningPage);
        var form = new ContentDialog
        {
            Title = "Review local draft", Content = layout, PrimaryButtonText = "Replace message",
            CloseButtonText = "Keep current", DefaultButton = ContentDialogButton.Close, IsPrimaryButtonEnabled = false
        };
        AutomationProperties.SetAutomationId(form, "DeviceModelReview");
        var checks = new QuerySlot();
        bool live = true;
        string? reviewed = null;
        string Message() => edited.Text.ReplaceLineEndings("\n").TrimEnd();
        bool Current() => live && !ct.IsCancellationRequested && !closing && !finishing && composer == open &&
            open.Account.Id == original.AccountId && proposal.AccountId == original.AccountId &&
            proposal.DraftId == original.Id && proposal.ThreadId == original.ThreadId &&
            request.AccountId == original.AccountId && request.DraftId == original.Id && request.ThreadId == original.ThreadId &&
            proposal.ExpiresAt > Now && current() && live && session.Current == original;
        void EndReview()
        {
            live = false;
            checks.Cancel();
            form.IsPrimaryButtonEnabled = false;
        }
        void Invalidate()
        {
            EndReview();
            if (dialog == form) form.Hide();
        }
        async Task RefreshWarnings()
        {
            checks.Cancel();
            reviewed = null;
            form.IsPrimaryButtonEnabled = false;
            if (!Current())
            {
                Say(note, "The draft or review changed. Keep the current message and start a new preview.", InfoBarSeverity.Warning);
                return;
            }
            var message = Message();
            if (string.IsNullOrWhiteSpace(message) || Proposal.TooLong(message))
            {
                Say(note, "Enter a message of up to 16,384 characters.", InfoBarSeverity.Warning);
                return;
            }
            // Clear old warnings immediately, including while an earlier preview is still returning.
            Say(note, "Checking message…");
            var source = checks.Start();
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, source.Token);
            try
            {
                await Task.Delay(250, linked.Token);
                var preview = await Task.Run(() => client.Preview(original, proposal,
                    message == proposal.Message ? null : message, linked.Token), linked.Token);
                if (!checks.Active(source) || linked.IsCancellationRequested || !Current() || Message() != message) return;
                Say(note, preview.Warnings.Length == 0 ? "No warnings found." : string.Join("\n", preview.Warnings.Select(WarningLine)),
                    preview.Warnings.Length == 0 ? InfoBarSeverity.Informational : InfoBarSeverity.Warning);
                reviewed = message;
                form.IsPrimaryButtonEnabled = true;
            }
            catch (OperationCanceledException) { }
            catch (Exception)
            {
                if (!checks.Active(source) || linked.IsCancellationRequested || !Current() || Message() != message) return;
                Say(note, "Couldn’t check this message. Edit it to retry, or keep the current message.", InfoBarSeverity.Error);
            }
            finally { checks.Finish(source); }
        }

        async void Changed(object sender, TextChangedEventArgs args) => await RefreshWarnings();
        edited.TextChanged += Changed;
        session.Changed += Invalidate;
        session.Copied += Invalidate;
        form.PrimaryButtonClick += (_, e) =>
        {
            // The control can already hold new text before TextChanged is delivered.
            e.Cancel = reviewed == null || reviewed != Message() || !Current();
            if (!e.Cancel) EndReview();
        };
        form.CloseButtonClick += (_, _) => EndReview();
        form.Closing += (_, _) => EndReview();
        using var canceled = ct.Register(() => { DispatcherQueue.TryEnqueue(Invalidate); });
        ContentDialogResult choice;
        try
        {
            ct.ThrowIfCancellationRequested();
            if (!Current()) return (false, null);
            _ = RefreshWarnings();
            choice = await Show(form);
        }
        finally
        {
            edited.TextChanged -= Changed;
            session.Changed -= Invalidate;
            session.Copied -= Invalidate;
            EndReview();
        }
        if (choice != ContentDialogResult.Primary || ct.IsCancellationRequested || reviewed == null ||
            reviewed != Message() || !current() || composer != open || session.Current != original || proposal.ExpiresAt <= Now)
            return (false, null);
        return (true, reviewed == proposal.Message ? null : reviewed);
    }

    // One request from the open draft. It belongs to the text it started with and ends as soon as that changes.
    private sealed class ModelRun(Workspace owner, Editing open, CancellationTokenSource source)
    {
        public Editing Open => open;
        public DraftSession Session => open.Session;
        public Draft Original { get; } = open.Session.Current;
        public CancellationToken Token { get; } = source.Token;
        // Drops the preview and any proposal it led to.
        public Func<Task>? Revoke { get; set; }

        public bool Active() => !owner.closing && !owner.finishing && owner.composer == open && owner.modelWork.Active(source);
        public bool Current(long expiresAt = long.MaxValue)
        {
            if (!Active()) return false;
            Session.Capture();
            if (!Active()) return false;
            if (Session.Current == Original && expiresAt > Now) return true;
            owner.Stale();
            return false;
        }
        public void Stop()
        {
            if (!owner.modelWork.Active(source)) return;
            owner.modelWork.Cancel();
            open.ModelProgress.IsOpen = false;
            if (!owner.closing && owner.composer == open) owner.Notify("Model request canceled.");
        }
        public void EndProgress() { if (owner.modelWork.Active(source)) open.ModelProgress.IsOpen = false; }
    }

    private async Task WithModel(Func<ModelRun, Task> ask, Func<MailException, Account, string> explain)
    {
        if (closing || finishing || composer is not { } open || dialog != null || open.ModelProgress.IsOpen) return;
        open.Session.Capture();
        var source = modelWork.Start();
        var run = new ModelRun(this, open, source);
        try { await ask(run); }
        catch (Exception) when (!run.Active()) { }
        catch (MailException e) { Notify(explain(e, open.Account), InfoBarSeverity.Error); }
        finally
        {
            // The request ID revokes both an in-flight call and any proposal it created.
            modelWork.Finish(source);
            if (run.Revoke != null) await run.Revoke();
        }
    }

    // The two inputs, word for word, below the destination.
    private static void AddInputs(StackPanel content, ModelRun run, string instructions, string prompt, string limits, long expiresAt)
    {
        content.Children.Add(Theme.Text($"From {run.Session.Sender} · Approval expires {When(expiresAt)}"));
        content.Children.Add(Theme.Text(limits));
        content.Children.Add(Theme.Text("Instructions", Theme.Strong));
        content.Children.Add(ModelText(instructions));
        content.Children.Add(Theme.Text("Prompt", Theme.Strong));
        content.Children.Add(ModelText(prompt));
        content.Children.Add(Theme.Text("Check both inputs for private text. Canceling after submission can’t undo transmission or charges."));
    }

    // Sends what was approved, once, and replaces the message only after the user has reviewed the answer.
    private async Task SubmitModel(ModelRun run, string waiting, Func<Task<ModelProposal>> submit, Func<StackPanel> excerpts, string title,
        Func<ModelProposal, string?, Task<bool>> apply)
    {
        var (open, session, original) = (run.Open, run.Session, run.Original);
        Say(open.ModelProgress, waiting, action: Action("Cancel", Do(run.Stop)));
        ModelProposal proposal;
        session.Changed += run.Stop;
        session.Copied += run.Stop;
        try { proposal = await submit(); }
        catch (MailException e) when (e.Code == "modelInterrupted" && run.Active())
        {
            Notify("The model request stopped before a response arrived. The provider may have received it and charged for it.",
                InfoBarSeverity.Warning);
            return;
        }
        catch (OperationCanceledException) when (run.Active())
        {
            Notify("The model request stopped during preparation. Start a new preview.", InfoBarSeverity.Warning);
            return;
        }
        finally
        {
            session.Changed -= run.Stop;
            session.Copied -= run.Stop;
            run.EndProgress();
        }
        if (!run.Current(proposal.ExpiresAt)) return;
        var review = await ReviewWriting(original, proposal.Message, proposal.Text, proposal.Warnings, excerpts(), title);
        if (!review.Apply || !run.Current(proposal.ExpiresAt)) return;
        if (!await apply(proposal, review.Edit))
        {
            if (run.Active()) Stale();
            return;
        }
        if (!run.Active()) return;
        OfferText(open, original.Body);
        open.Body.Focus(FocusState.Programmatic);
    }

    private Task AskModel() => WithModel(async run =>
    {
        var (account, original) = (run.Open.Account, run.Original);
        var client = mail.Models(account, vault);
        var saved = await client.Status(run.Token);
        if (!run.Current()) return;
        if (!saved.Enabled || saved.Endpoint == null)
        {
            Notify(account.Sample ? "Set up a model provider for this sample mailbox in Settings first."
                : $"Set up a {ModelServer(account).ToLowerInvariant()} for this mailbox in Settings first.");
            return;
        }
        var choice = await ChooseWritingTask(AskModelLabel(account), $"{ProviderName(saved.Endpoint)} · {saved.Endpoint.Model}",
            (account.Sample ? "Use fictional text only. " : "") +
            "Write can include the subject and conversation excerpts. Other tasks use the message alone.");
        if (choice is not (var chosen, var instruction) || !run.Current()) return;

        await run.Session.Flush();
        if (!run.Current()) return;

        var preview = await client.Preview(original, saved, chosen, instruction, run.Token);
        run.Revoke = () => client.Cancel(preview.RequestId);
        if (!run.Current(preview.ExpiresAt)) return;
        var content = Destination(account, preview.Endpoint, preview.Loopback);
        AddInputs(content, run, preview.Instructions, preview.Prompt,
            SourceLimits(preview.Sources.Length, preview.Omitted, preview.Withheld, preview.Shortened), preview.ExpiresAt);
        var approval = await ApproveModel(account, preview.Loopback,
            $"Send the instructions and prompt above to {ServiceName(preview.Endpoint)}", "Review model request", "Send once", content);
        if (approval == null || !run.Current(preview.ExpiresAt)) return;

        await SubmitModel(run, "Waiting for the model. Editing cancels this request.",
            () => client.Submit(original, preview, approval.Value, run.Token),
            () => SourceReview(preview.Sources, preview.Omitted, preview.Withheld, preview.Shortened), "Review proposal",
            (proposal, edit) => run.Session.ApplyModel(client, original, proposal, edit, run.Token));
    }, ModelError);

    // The user's own ChatGPT plan, only for this request and only when chosen here. No model server or key ever takes its place.
    private Task AskChatGpt() => WithModel(async run =>
    {
        var (account, original) = (run.Open.Account, run.Original);
        if (!Mail.ChatGptClient.Writes(account)) return;
        var client = mail.ChatGpt(account);
        var state = await client.Status(run.Token);
        if (!run.Current()) return;
        var tested = state.Tested;
        var held = state.Status == ChatGptStatus.Ready ? state.Usage?.Block(Now) : null;
        if (state.Identity is not { } identity || tested.Length == 0 || held != null)
        {
            var why = held != null ? ChatGptHeld(held, state.Usage?.WaitUntil) : state.Status switch
            {
                ChatGptStatus.Ready when state.SignIn?.Running == true => "Finish signing in to ChatGPT.",
                ChatGptStatus.Ready => state.Error?.Message ?? "Test a model in ChatGPT settings first.",
                ChatGptStatus.NotConnected or ChatGptStatus.SignedOut => "Connect ChatGPT for this mailbox first.",
                _ => ChatGptAbout(state, sample: false)
            };
            Notify(why, InfoBarSeverity.Warning, state.Status == ChatGptStatus.Unavailable ? null : "ChatGPT settings", () =>
            {
                notice.IsOpen = false;
                return OpenTool(ShowChatGpt, account);
            });
            return;
        }

        string Named(ChatGptModel model) => model.Name.Length == 0 || model.Name == model.Slug ? model.Slug : $"{model.Name} ({model.Slug})";
        var models = new ComboBox
        {
            Header = "Model", ItemsSource = tested.Select(Named).ToArray(), SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch
        };
        var choice = await ChooseWritingTask("Ask ChatGPT", "OpenAI · Using ChatGPT plan",
            "Write can include the subject and conversation excerpts. Other tasks use the message alone. Nothing is sent before you review it. " +
            "Don’t share children’s personal data.", models);
        if (choice is not (var chosen, var instruction) || models.SelectedIndex < 0 || !run.Current()) return;
        var model = tested[models.SelectedIndex];

        await run.Session.Flush();
        if (!run.Current()) return;

        var preview = await client.PreviewPlan(original, identity, model.Slug, chosen, instruction, run.Token);
        run.Revoke = () => client.CancelPlan(preview.RequestId);
        if (!run.Current(preview.ExpiresAt)) return;
        var content = Column(8, ModelText(account.Email), Theme.Text("Using ChatGPT plan", Theme.Strong), Fact("Goes to", "OpenAI"),
            Fact("ChatGPT account", ChatGptAccount(identity)), Fact("Model", Named(model)), Fact("Cost", preview.Cost));
        if (state.Usage?.ManagePage is Uri usage) content.Children.Add(new HyperlinkButton { Content = "Manage usage", NavigateUri = usage });
        AddInputs(content, run, preview.Instructions, preview.Prompt,
            SourceLimits(preview.Sources.Length, preview.Omitted, preview.Withheld, preview.Shortened), preview.ExpiresAt);
        content.Children.Add(Theme.Text("Don’t share children’s personal data."));
        var approval = await ApproveModel(account, false, "Send the instructions and prompt above to OpenAI", "Review ChatGPT request",
            "Send once", content, charges: "Use my ChatGPT plan, which may charge credits");
        if (approval == null || !run.Current(preview.ExpiresAt)) return;

        await SubmitModel(run, "Waiting for ChatGPT. Editing cancels this request.",
            () => client.SubmitPlan(original, preview, approval.Value, run.Token),
            () => SourceReview(preview.Sources, preview.Omitted, preview.Withheld, preview.Shortened), "Review ChatGPT draft",
            (proposal, edit) => run.Session.ApplyModel(client, original, proposal, edit, run.Token));
    }, ChatGptError);

    private static string ChatGptError(MailException problem, Account account) => problem.Code switch
    {
        "unauthorized" => "Sign in to ChatGPT again in this mailbox’s settings.",
        "denied" => "ChatGPT refused the request. Check the connection and plan in this mailbox’s settings.",
        "rateLimited" => "ChatGPT can’t take more requests now. Check your usage and limits, then try again later.",
        "offline" => "Couldn’t reach ChatGPT. Check your connection, then start a new preview.",
        "invalid" => "Check the text length and model. ChatGPT can also return unusable text.",
        "conflict" or "changed" => "The draft, conversation or ChatGPT connection changed, or the review expired. Start a new preview.",
        "wrongAccount" => "This mailbox changed. Close the draft and open it again.",
        _ => "ChatGPT couldn’t finish the request. It may still count toward your plan."
    };
}
