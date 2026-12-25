using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly QuerySlot modelWork = new();

    private static string SourceLimits(ModelPreview preview) =>
        $"{preview.SourceIds.Length} source messages · {preview.Omitted} omitted · {preview.Withheld} lines withheld" +
        (preview.Shortened ? " · Latest excerpt shortened" : "");

    // Only the excerpts approved with this request. Nothing is read from the mailbox here.
    private static StackPanel SourceReview(ModelPreview preview)
    {
        var list = Column(8, Theme.Text("Source excerpts", Theme.Strong));
        if (preview.Sources.Length == 0) list.Children.Add(Theme.Text("No conversation messages were included."));
        else list.Children.Add(Theme.Text("Exact excerpts in the request, oldest first."));
        list.Children.Add(Theme.Text(SourceLimits(preview)));
        if (preview.Omitted > 0 || preview.Withheld > 0 || preview.Shortened)
            list.Children.Add(Theme.Text("Text left out can include corrections. Check the conversation too."));
        for (int i = 0; i < preview.Sources.Length; i++)
        {
            var source = preview.Sources[i];
            bool last = i == preview.Sources.Length - 1;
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

    private async Task AskModel()
    {
        if (composer is not { Account.Sample: true } open || dialog != null || open.ModelProgress.IsOpen) return;
        var source = modelWork.Start();
        var client = mail.Models(open.Account, vault);
        var session = open.Session;
        ModelPreview? preview = null;
        try
        {
            var saved = await client.Status(source.Token);
            if (!saved.Enabled || saved.Endpoint == null)
            {
                Notify("Set up a model endpoint for this sample mailbox in Settings first.");
                return;
            }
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
            if (!await Ask("Ask a model", ModelPage(Column(12, Theme.Text($"{ProviderName(saved.Endpoint)} · {saved.Endpoint.Model}"),
                Theme.Text("Use fictional text only. Write can include the subject and conversation excerpts. Other tasks use the message alone."),
                task, instruction)), "Preview") || !modelWork.Active(source)) return;
            var chosen = (ModelTask)task.SelectedIndex;
            if (chosen is ModelTask.ChangeTone or ModelTask.Translate && string.IsNullOrWhiteSpace(instruction.Text))
            {
                Notify("Enter a tone or language for this task.", InfoBarSeverity.Warning);
                return;
            }

            await session.Flush();
            source.Token.ThrowIfCancellationRequested();
            var original = session.Current;
            bool Current()
            {
                session.Capture();
                return !closing && composer == open && modelWork.Active(source) && session.Current == original;
            }

            preview = await client.Preview(original, saved, chosen, instruction.Text.ReplaceLineEndings("\n"), source.Token);
            if (!Current()) { Stale(); return; }
            var content = Destination(open.Account, preview.Endpoint, preview.Loopback);
            content.Children.Add(Theme.Text($"From {session.Sender} · Approval expires {When(preview.ExpiresAt)}"));
            content.Children.Add(Theme.Text(SourceLimits(preview)));
            content.Children.Add(Theme.Text("Instructions", Theme.Strong));
            content.Children.Add(ModelText(preview.Instructions));
            content.Children.Add(Theme.Text("Prompt", Theme.Strong));
            content.Children.Add(ModelText(preview.Prompt));
            content.Children.Add(Theme.Text("Check both inputs for private text. Canceling after submission can’t undo transmission or charges."));
            var approval = await ApproveModel("Review model request", "Send once", content);
            if (approval == null) return;
            if (!Current()) { Stale(); return; }

            void StopRequest()
            {
                if (!modelWork.Active(source)) return;
                modelWork.Cancel();
                open.ModelProgress.IsOpen = false;
                Notify("Model request canceled.");
            }
            Say(open.ModelProgress, "Waiting for the model. Editing cancels this request.",
                action: Action("Cancel", Do(StopRequest)));
            ModelProposal proposal;
            session.Changed += StopRequest;
            session.Copied += StopRequest;
            try { proposal = await client.Submit(session.Current, preview, approval.Value, source.Token); }
            catch (MailException e) when (e.Code == "modelInterrupted" && modelWork.Active(source) && !closing)
            {
                Notify("The model request stopped before a response arrived. The provider may have received it and charged for it.",
                    InfoBarSeverity.Warning);
                return;
            }
            catch (OperationCanceledException) when (modelWork.Active(source) && !closing)
            {
                Notify("The model request stopped during preparation. Start a new preview.", InfoBarSeverity.Warning);
                return;
            }
            finally
            {
                session.Changed -= StopRequest;
                session.Copied -= StopRequest;
                if (modelWork.Active(source)) open.ModelProgress.IsOpen = false;
            }
            source.Token.ThrowIfCancellationRequested();
            if (!Current()) { Stale(); return; }
            if (!proposal.Text.StartsWith(proposal.Message, StringComparison.Ordinal)) throw new MailException("invalid");
            var edited = Input("Proposed message", lines: true);
            edited.Text = proposal.Message;
            var review = Column(10, Theme.Text("Check facts and commitments. Warnings can miss errors."));
            foreach (var warning in proposal.Warnings)
            {
                var kind = warning.Kind switch
                {
                    "amount" => "amount", "attachment" => "attachment", "commitment" => "commitment",
                    "link" => "link or address", "placeholder" => "placeholder", _ => "detail"
                };
                review.Children.Add(ModelText($"Check {kind} · {warning.Text}"));
            }
            review.Children.Add(edited);
            review.Children.Add(SourceReview(preview));
            if (proposal.Text.Length > proposal.Message.Length)
            {
                review.Children.Add(Theme.Text("Retained text", Theme.Strong));
                review.Children.Add(ModelText(proposal.Text[proposal.Message.Length..]));
            }
            review.Children.Add(Theme.Text("Current message", Theme.Strong));
            review.Children.Add(ModelText(original.Body.Length == 0 ? "(Empty)" : original.Body));
            if (!await Ask("Review proposal", ModelPage(review), "Replace message", "Keep current", safe: false)) return;
            var message = edited.Text.ReplaceLineEndings("\n").TrimEnd();
            if (!Current() || !await session.ApplyModel(client, original, proposal,
                message == proposal.Message ? null : message, source.Token)) { Stale(); return; }
            OfferText(open, original.Body);
            open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!modelWork.Active(source)) { }
        catch (MailException e) { Notify(ModelError(e), InfoBarSeverity.Error); }
        finally
        {
            // The request ID revokes both an in-flight call and any proposal it created.
            modelWork.Finish(source);
            if (preview != null) await client.Cancel(preview.RequestId);
        }
    }
}
