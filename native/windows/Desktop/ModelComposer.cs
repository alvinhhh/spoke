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

    private async Task<(ModelTask Task, string Instruction)?> ChooseWritingTask(string title, string destination, string detail)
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
        if (!await Ask(title, ModelPage(Column(12, Theme.Text(destination, Theme.Strong),
            Theme.Text(detail), task, instruction)), "Preview")) return null;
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

    private async Task AskModel()
    {
        if (closing || finishing || composer is not { Account.Sample: true } open || dialog != null || open.ModelProgress.IsOpen) return;
        var session = open.Session;
        session.Capture();
        var original = session.Current;
        var client = mail.Models(open.Account, vault);
        var source = modelWork.Start();
        bool Active() => !closing && !finishing && composer == open && modelWork.Active(source);
        bool Current(long expiresAt = long.MaxValue)
        {
            if (!Active()) return false;
            session.Capture();
            if (!Active()) return false;
            if (session.Current == original && expiresAt > Now) return true;
            Stale();
            return false;
        }
        ModelPreview? preview = null;
        try
        {
            var saved = await client.Status(source.Token);
            if (!Current()) return;
            if (!saved.Enabled || saved.Endpoint == null)
            {
                Notify("Set up a model endpoint for this sample mailbox in Settings first.");
                return;
            }
            var choice = await ChooseWritingTask("Ask a model", $"{ProviderName(saved.Endpoint)} · {saved.Endpoint.Model}",
                "Use fictional text only. Write can include the subject and conversation excerpts. Other tasks use the message alone.");
            if (choice is not (var chosen, var instruction) || !Current()) return;

            await session.Flush();
            if (!Current()) return;

            preview = await client.Preview(original, saved, chosen, instruction, source.Token);
            if (!Current(preview.ExpiresAt)) return;
            var content = Destination(open.Account, preview.Endpoint, preview.Loopback);
            content.Children.Add(Theme.Text($"From {session.Sender} · Approval expires {When(preview.ExpiresAt)}"));
            content.Children.Add(Theme.Text(SourceLimits(preview.Sources.Length, preview.Omitted, preview.Withheld, preview.Shortened)));
            content.Children.Add(Theme.Text("Instructions", Theme.Strong));
            content.Children.Add(ModelText(preview.Instructions));
            content.Children.Add(Theme.Text("Prompt", Theme.Strong));
            content.Children.Add(ModelText(preview.Prompt));
            content.Children.Add(Theme.Text("Check both inputs for private text. Canceling after submission can’t undo transmission or charges."));
            var approval = await ApproveModel("Review model request", "Send once", content);
            if (approval == null || !Current(preview.ExpiresAt)) return;

            void StopRequest()
            {
                if (!modelWork.Active(source)) return;
                modelWork.Cancel();
                open.ModelProgress.IsOpen = false;
                if (!closing && composer == open) Notify("Model request canceled.");
            }
            Say(open.ModelProgress, "Waiting for the model. Editing cancels this request.",
                action: Action("Cancel", Do(StopRequest)));
            ModelProposal proposal;
            session.Changed += StopRequest;
            session.Copied += StopRequest;
            try { proposal = await client.Submit(original, preview, approval.Value, source.Token); }
            catch (MailException e) when (e.Code == "modelInterrupted" && Active())
            {
                Notify("The model request stopped before a response arrived. The provider may have received it and charged for it.",
                    InfoBarSeverity.Warning);
                return;
            }
            catch (OperationCanceledException) when (Active())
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
            if (!Current(proposal.ExpiresAt)) return;
            var review = await ReviewWriting(original, proposal.Message, proposal.Text, proposal.Warnings,
                SourceReview(preview.Sources, preview.Omitted, preview.Withheld, preview.Shortened), "Review proposal");
            if (!review.Apply || !Current(proposal.ExpiresAt)) return;
            if (!await session.ApplyModel(client, original, proposal, review.Edit, source.Token))
            {
                if (Active()) Stale();
                return;
            }
            if (!Active()) return;
            OfferText(open, original.Body);
            open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!Active()) { }
        catch (MailException e) { Notify(ModelError(e), InfoBarSeverity.Error); }
        finally
        {
            // The request ID revokes both an in-flight call and any proposal it created.
            modelWork.Finish(source);
            if (preview != null) await client.Cancel(preview.RequestId);
        }
    }
}
