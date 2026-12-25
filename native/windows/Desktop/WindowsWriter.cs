using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.AI;
using Microsoft.Windows.AI.Text;

namespace Spoke.Desktop;

// A session has just two inputs, with separate roles. No mailbox, tools, history or network fallback.
internal static class WindowsWriter
{
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern int GetCurrentPackageFullName(ref uint length, IntPtr name);

    private static bool HasIdentity()
    {
        uint length = 0;
        const int moreSpace = 122;
        return OperatingSystem.IsWindowsVersionAtLeast(10, 0, 26100) &&
            GetCurrentPackageFullName(ref length, IntPtr.Zero) == moreSpace && length > 0;
    }

    internal static bool Packaged { get; } = HasIdentity();

    internal static Task<AIFeatureReadyState> State(CancellationToken ct) => Task.Run(() =>
    {
        try { if (Packaged) return LanguageModel.GetReadyState(); }
        catch (Exception) { } // Earlier Windows installations can lack the runtime class.
        return AIFeatureReadyState.NotSupportedOnCurrentSystem;
    }, ct);

    internal static string Unavailable(AIFeatureReadyState state) => state switch
    {
        AIFeatureReadyState.NotReady => "The Windows language model needs to be installed first.",
        AIFeatureReadyState.DisabledByUser => "Allow Spoke to use AI models in Windows Settings.",
        AIFeatureReadyState.CapabilityMissing => "This package lacks permission to use Windows AI models.",
        AIFeatureReadyState.OSUpdateNeeded => "Update Windows to use the local language model.",
        AIFeatureReadyState.NotCompatibleWithSystemHardware => "This PC doesn’t support the Windows language model.",
        _ => "The Windows language model is unavailable on this PC."
    };

    // Run only after an explicit installation choice, before obtaining any mail or draft text.
    internal static Task Install(CancellationToken ct) => Task.Run(async () =>
    {
        if (Packaged && LanguageModel.GetReadyState() == AIFeatureReadyState.NotReady)
            await LanguageModel.EnsureReadyAsync().AsTask(ct);
    }, ct);

    internal static Task<string> Generate(string instructions, string prompt, CancellationToken ct) => Task.Run(async () =>
    {
        if (!Packaged || LanguageModel.GetReadyState() != AIFeatureReadyState.Ready)
            throw new MailException("unavailable");
        using var model = await LanguageModel.CreateAsync().AsTask(ct);
        ct.ThrowIfCancellationRequested();
        var context = model.CreateContext(instructions);
        // Keep system content filters enabled. A partial response can still fail moderation.
        var result = await model.GenerateResponseAsync(context, prompt, new LanguageModelOptions()).AsTask(ct);
        ct.ThrowIfCancellationRequested();
        return result.Status switch
        {
            LanguageModelResponseStatus.Complete when !string.IsNullOrWhiteSpace(result.Text) && result.Text.Length <= 32_768 => result.Text,
            LanguageModelResponseStatus.PromptLargerThanContext => throw new MailException("modelLength"),
            LanguageModelResponseStatus.PromptBlockedByContentModeration or LanguageModelResponseStatus.ResponseBlockedByContentModeration
                or LanguageModelResponseStatus.BlockedByPolicy => throw new MailException("modelBlocked"),
            LanguageModelResponseStatus.UnsupportedLanguage or LanguageModelResponseStatus.LanguageMismatch => throw new MailException("modelLanguage"),
            LanguageModelResponseStatus.InsufficientVideoRam or LanguageModelResponseStatus.BlockedByGameMode => throw new MailException("modelBusy"),
            _ => throw new MailException("unavailable")
        };
    }, ct);
}

internal sealed partial class Workspace
{
    private const string LocalWritingDetail =
        "Phi Silica runs on this PC. Write can use the subject, message and excerpts from the conversation. Rewrites use only the message.";

    private async Task<Grid> OnDeviceSetting(Account account)
    {
        var client = mail.DeviceModel(account.Id);
        bool enabled = await client.Status();
        return Toggle("Write on this PC", enabled, async on => { await client.Consent(on); }, LocalWritingDetail);
    }

    private async Task WriteOnDevice()
    {
        if (!WindowsWriter.Packaged || composer is not { } open || dialog != null || open.ModelProgress.IsOpen) return;
        var source = modelWork.Start();
        var ct = source.Token;
        var client = mail.DeviceModel(open.Account.Id);
        var session = open.Session;
        DeviceModelRequest? request = null;
        bool Active() => !closing && composer == open && modelWork.Active(source);
        void Stop()
        {
            if (!Active()) return;
            modelWork.Cancel();
            open.ModelProgress.IsOpen = false;
            Notify("Writing canceled.");
        }

        try
        {
            var state = await WindowsWriter.State(ct);
            if (!Active()) return;
            if (state == AIFeatureReadyState.NotReady)
            {
                if (!await Ask("Install the Windows language model?",
                    "Windows may download several gigabytes to this PC. No mail is needed for installation.",
                    "Install", safe: false) || !Active()) return;
                Say(open.ModelProgress, "Preparing the Windows model…", action: Action("Cancel", Do(Stop)));
                try { await WindowsWriter.Install(ct); }
                finally { if (Active()) open.ModelProgress.IsOpen = false; }
                state = await WindowsWriter.State(ct);
                if (!Active()) return;
            }
            if (state != AIFeatureReadyState.Ready) { Notify(WindowsWriter.Unavailable(state), InfoBarSeverity.Warning); return; }
            var enabled = await client.Status(ct);
            if (!Active()) return;
            if (!enabled)
            {
                if (!await Ask("Allow local writing for " + session.Sender + "?",
                    LocalWritingDetail + " You can turn this off in Settings.", "Allow", safe: false) || !Active()) return;
                await client.Consent(true, ct);
                if (!Active()) return;
            }
            var choice = await ChooseWritingTask("Write on this PC", session.Sender, LocalWritingDetail);
            if (choice is not (var task, var instruction) || !Active()) return;
            await session.Flush();
            if (!Active()) return;
            var original = session.Current;
            bool Current()
            {
                if (!Active()) return false;
                session.Capture();
                return Active() && session.Current == original;
            }
            request = await client.Begin(original, task, instruction, ct);
            if (!Current()) { if (Active()) Stale(); return; }
            var preview = Column(10, Theme.Text($"From {session.Sender} · Expires {When(request.ExpiresAt)}"),
                Theme.Text(SourceLimits(request.Sources.Length, request.Omitted, request.Withheld, request.Shortened)),
                Theme.Text("Instructions", Theme.Strong), ModelText(request.Instructions),
                Theme.Text("Prompt", Theme.Strong), ModelText(request.Prompt));
            if (!await Ask("Review input for Phi Silica", ModelPage(preview), "Generate on this PC", safe: false)) return;
            if (!Current()) { if (Active()) Stale(); return; }
            long remaining = request.ExpiresAt - Now;
            if (remaining <= 0) { Stale(); return; }
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct);
            timeout.CancelAfter(TimeSpan.FromSeconds(remaining));
            Say(open.ModelProgress, "Writing on this PC. Editing cancels this request.", action: Action("Cancel", Do(Stop)));
            session.Changed += Stop;
            session.Copied += Stop;
            DeviceModelProposal proposal;
            try
            {
                var answer = await WindowsWriter.Generate(request.Instructions, request.Prompt, timeout.Token);
                if (!Current()) { if (Active()) Stale(); return; }
                proposal = await client.Finish(original, request, answer, timeout.Token);
            }
            finally
            {
                session.Changed -= Stop;
                session.Copied -= Stop;
                if (Active()) open.ModelProgress.IsOpen = false;
            }
            if (!Current()) { if (Active()) Stale(); return; }
            var review = await ReviewWriting(original, proposal.Message, proposal.Text, proposal.Warnings,
                SourceReview(request.Sources, request.Omitted, request.Withheld, request.Shortened), "Review local draft");
            if (!review.Apply || !Active()) return;
            if (!Current() || !await session.ApplyDeviceModel(client, original, proposal, review.Edit, ct)) { if (Active()) Stale(); return; }
            OfferText(open, original.Body);
            open.Body.Focus(FocusState.Programmatic);
        }
        catch (Exception) when (!Active()) { }
        catch (Exception failure)
        {
            // Never put the system exception or an excerpt in the notice.
            Notify(failure switch
            {
                MailException { Code: "modelLength" } => "The input is too long for Phi Silica. Try a shorter message.",
                MailException { Code: "modelBlocked" } => "Windows declined this request.",
                MailException { Code: "modelLanguage" } => "Phi Silica couldn’t use that language. Try another one.",
                MailException { Code: "modelBusy" } => "Windows needs more resources for this request. Try again later.",
                MailException { Code: "conflict" or "changed" } => "The conversation or draft changed. Start a new preview.",
                MailException { Code: "invalid" } => "Check the message and instructions before trying again.",
                OperationCanceledException => "Local writing stopped. Start a new preview.",
                _ => "Couldn’t finish local writing. Check the Windows model and start a new preview."
            }, InfoBarSeverity.Warning);
        }
        finally
        {
            modelWork.Finish(source);
            if (request != null) await client.Cancel(request.RequestId);
        }
    }
}
