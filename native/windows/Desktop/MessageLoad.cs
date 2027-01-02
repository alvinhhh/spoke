using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private enum LoadPart { Body, Images, Formatting }

    private ConversationVisit? ReaderLocation() => ConversationVisit.Of(mail, Conversation, results, viewed);

    private void RefreshOpenedHtml(Letter row, bool expanded = false)
    {
        if (row.RefreshHtml != null && viewed.RequestHtml(ReaderLocation(), row.Message, expanded)) ResumeHtml();
    }

    private void ResumeHtml()
    {
        if (!viewed.HasPendingHtml || !PicturesActive) return;
        // Wait until the reader has restored the scroll position after an open or a local reread.
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (!viewed.HasPendingHtml || !PicturesActive || !MailShown || composer != null || dialog != null) return;
            var here = ReaderLocation();
            var owner = Scope.FirstOrDefault(a => a.Id == here?.Thread.AccountId);
            foreach (var row in Letters.ToArray())
                if (row.RefreshHtml is { } fetch && viewed.PendingHtml(here, row.Message, owner) is { } reason && VisibleLetter(row))
                    _ = Run(() => fetch(reason));
        });
    }

    private bool VisibleLetter(Letter row)
    {
        if (!PicturesActive || !MailShown || composer != null || dialog != null ||
            readerPane.Visibility != Visibility.Visible || !row.IsLoaded ||
            row.ActualHeight <= 0 || reading.ViewportHeight <= 0 || (panes && !ReaderMatchesSelection)) return false;
        double top = row.TransformToVisual(reading).TransformPoint(default).Y;
        return top < reading.ViewportHeight && top + row.ActualHeight > 0;
    }

    private StackPanel LoadMessageAction(Letter row, ThreadKey key, LoadPart part = LoadPart.Body)
    {
        bool images = part == LoadPart.Images, formatted = part == LoadPart.Formatting, busy = false;
        bool updating = formatted && row.Message.ReaderHtml != null;
        bool manualLayout = updating && !row.Message.NeedsHtmlRefresh;
        var problem = Theme.Text("", Theme.Secondary);
        problem.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetLiveSetting(problem, AutomationLiveSetting.Polite);
        string issue = formatted ? Mail.HtmlRefreshReason(row.Message.HtmlRefreshIssue) : "";
        SetNote(problem, issue);
        if (formatted) AutomationProperties.SetAutomationId(problem, "FormattedEmailStatus");
        string label = issue.Length > 0 ? "Retry formatting" : manualLayout ? "Refresh formatting" : updating ? "Update layout" :
            formatted ? "Load formatted email" : images ? "Find images" : "Load message";
        bool Needed(Account owner, Message message) => formatted ? Mail.CanRefreshHtml(owner, key, message) :
            images ? Mail.CanFindImages(owner, key, message) : Mail.CanLoadMessage(owner, key, message);
        var panel = Column(4);
        Button button = null!;
        button = Action(label, () => FetchBody(MessageLoadReason.Manual), quiet: true);
        if (formatted && !manualLayout)
        {
            row.RefreshHtml = FetchBody;
            button.Loaded += (_, _) => ResumeHtml();
        }
        AutomationProperties.SetAutomationId(button, formatted ? "LoadFormattedEmail" : images ? "FindImages" : "LoadMessage");
        AutomationProperties.SetHelpText(button, "Message from " + Sender(row.Message));
        if (images) ToolTipService.SetToolTip(button, "Download this message again to show where its images go");
        AutomationProperties.SetLiveSetting(button, AutomationLiveSetting.Polite);
        panel.Children.Add(button);
        panel.Children.Add(problem);
        return panel;

        async Task FetchBody(MessageLoadReason reason)
        {
            if (busy) return;
            bool automatic = reason == MessageLoadReason.Automatic;
            var store = mail;
            var access = auth;
            var message = row.Message;
            var owner = Scope.FirstOrDefault(a => a.Id == key.AccountId);
            if (owner == null || !Needed(owner, message)) return;
            var visit = ReaderLocation();
            var hydration = formatted ? viewed.Hydrating(visit, message) : null;
            ReaderVisit.HtmlAttempt? attempt = null;
            SyncPage? result = null;
            using var request = CancellationTokenSource.CreateLinkedTokenSource(work.Token);
            var ct = request.Token;
            void Left(object sender, RoutedEventArgs args) => request.Cancel();
            bool SameReader() => !closing && store == mail && !sample && composer == null &&
                (panes || detail) && shown?.Thread == key && visit?.Thread == key && visit == ReaderLocation() &&
                results.Matches(store, accounts, AccountId, Query) && Scope.Any(a => ReferenceEquals(a, owner));
            bool SameVisit() => MailShown && dialog == null && SameReader();
            bool Displayed() => !ct.IsCancellationRequested && SameVisit() && button.IsLoaded && row.Children.Contains(panel) &&
                (reader.Children.Contains(row) || reader.Children.OfType<History>().Any(history => history.Children.Contains(row))) &&
                row.Message.Id == message.Id && Needed(owner, row.Message);
            bool Current() => row.Message.Revision == message.Revision && Displayed() && (!formatted || VisibleLetter(row));
            bool Reread()
            {
                if (!formatted) return Current();
                // The cached body can change behind a dialog or Settings.
                // The visibility checks above still gate every remote picture.
                if (!SameReader()) return false;
                if (!MailShown) rereadAfterSettings = true;
                return MailShown && !ct.IsCancellationRequested && button.IsLoaded && Needed(owner, row.Message);
            }

            if (!Current()) return;
            busy = true;
            button.Unloaded += Left;
            SetNote(problem, "");
            button.Content = updating ? "Updating layout…" : formatted ? "Loading formatted email…" :
                images ? "Finding images…" : "Loading message…";
            try
            {
                var secret = await Task.Run(() => access.Secret(owner, ct), ct);
                // Marking read may have finished while credentials were being retrieved.
                // A matching content version identifies the same copy across flag changes.
                if (formatted && !string.IsNullOrWhiteSpace(message.ContentVersion) && message.ContentVersion == row.Message.ContentVersion)
                    message = row.Message;
                if (!Current()) return;
                if (formatted && (attempt = viewed.BeginHtml(visit, message, reason, owner)) == null) return;
                try { result = await store.LoadMessage(owner, key, message, secret, ct, attempt); }
                catch (MailException e) when (e.Code == "conflict" && attempt != null && reason != MessageLoadReason.Manual)
                {
                    // Sync may have changed a flag while this request waited for its account.
                    await pages.RefreshWhenIdle(Reread, () => Load(reread: true));
                    if (SameReader() && Letters.FirstOrDefault(letter => letter.Message.Id == message.Id) is { } updated &&
                        viewed.RequeueHtml(ReaderLocation(), attempt, updated.Message)) ResumeHtml();
                    else if (Displayed()) SetNote(problem, "This message changed. Try again.");
                    return;
                }
                catch (MailException e) when (formatted && e.Code is "notFound" or "tooLarge" or "unavailable")
                {
                    // The engine records permanent failures on the saved copy. Reread it even for an automatic attempt.
                    if (Current()) SetNote(problem, Mail.HtmlRefreshReason(e.Code));
                    await pages.RefreshWhenIdle(Reread, () => Load(reread: true));
                    return;
                }
                if (hydration != null) viewed.RememberHydrated(hydration, ReaderLocation(), result.ReaderImageVersion);
                // Another read may already have cached the body. Reread even when changed is zero.
                await pages.RefreshWhenIdle(Reread, () => Load(reread: true));
                // An overlapping read can replace the body first, unloading the old button and canceling its token.
                if (hydration != null && SameVisit() && PicturesActive && readerPane.Visibility == Visibility.Visible &&
                    Letters.FirstOrDefault(letter => letter.Message.Id == message.Id) is { Pictures: { } pictures } fresh &&
                    viewed.IncludeHydrated(ReaderLocation(), fresh.Message))
                    await LoadPictures(fresh, pictures);
                if (images && Current()) SetNote(problem, "No images were found in this message.");
                if (formatted && !automatic && Current())
                    SetNote(problem, issue.Length > 0 ? issue : updating ? "No updated layout is available." : "Only plain text is available.");
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested)
            {
                if (attempt != null && SameReader() && !work.IsCancellationRequested)
                {
                    // A collapsed letter has no panel yet. Its next expansion checks the stored copy again.
                    var latest = Letters.FirstOrDefault(letter => letter.Message.Id == message.Id)?.Message ?? message;
                    if (viewed.RequeueHtml(ReaderLocation(), attempt, latest)) ResumeHtml();
                }
            }
            catch (Exception e)
            {
                if (formatted && attempt == null && visit == ReaderLocation())
                    attempt = viewed.BeginHtml(visit, message, reason, owner);
                if (automatic && attempt != null && result == null && e is MailException failure &&
                    SameReader() && !work.IsCancellationRequested)
                {
                    var latest = Letters.FirstOrDefault(letter => letter.Message.Id == message.Id)?.Message ?? message;
                    viewed.WaitForHtmlRead(ReaderLocation(), attempt, latest, owner, pump, failure.Code);
                }
                if (Displayed()) SetNote(problem, e switch
                {
                    MailException { Code: "conflict" } => "This message changed. Try again.",
                    MailException { Code: "unavailable" or "tooLarge" } => "The full message is unavailable or too large to load.",
                    MailException { Code: "rateLimited" } => "The mail provider asked Spoke to wait. Try again later.",
                    MailException { Code: "syncBusy" } => "This account is syncing. Try again shortly.",
                    _ => Explain(e)
                });
            }
            finally
            {
                busy = false;
                button.Unloaded -= Left;
                button.Content = label;
            }
        }
    }
}
