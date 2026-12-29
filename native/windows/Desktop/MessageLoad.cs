using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private StackPanel LoadMessageAction(Letter row, ThreadKey key, bool images = false)
    {
        var problem = Theme.Text("", Theme.Secondary);
        problem.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetLiveSetting(problem, AutomationLiveSetting.Polite);
        SetNote(problem, "");
        // Mail stored by an earlier version is read again only when asked, and still without loading anything remote.
        string label = images ? "Find images" : "Load message";
        bool Needed(Account owner, Message message) =>
            images ? Mail.CanFindImages(owner, key, message) : Mail.CanLoadMessage(owner, key, message);
        var panel = Column(4);
        Button button = null!;
        button = Action(label, FetchBody, quiet: true);
        AutomationProperties.SetAutomationId(button, images ? "FindImages" : "LoadMessage");
        AutomationProperties.SetHelpText(button, "Message from " + Sender(row.Message));
        if (images) ToolTipService.SetToolTip(button, "Download this message again to show where its images go");
        AutomationProperties.SetLiveSetting(button, AutomationLiveSetting.Polite);
        panel.Children.Add(button);
        panel.Children.Add(problem);
        return panel;

        async Task FetchBody()
        {
            var store = mail;
            var access = auth;
            var message = row.Message;
            var owner = Scope.FirstOrDefault(a => a.Id == key.AccountId);
            if (owner == null || !Needed(owner, message)) return;
            var visit = (results.Generation, results.SelectionVersion);
            using var request = CancellationTokenSource.CreateLinkedTokenSource(work.Token);
            var ct = request.Token;
            void Left(object sender, RoutedEventArgs args) => request.Cancel();
            bool Current() => !closing && !ct.IsCancellationRequested && store == mail && !sample && MailShown &&
                dialog == null && composer == null && (panes || detail) && shown?.Thread == key && Conversation == key &&
                visit == (results.Generation, results.SelectionVersion) && results.Matches(store, accounts, AccountId, Query) &&
                Scope.Any(a => ReferenceEquals(a, owner)) && button.IsLoaded && row.Children.Contains(panel) &&
                (reader.Children.Contains(row) || reader.Children.OfType<History>().Any(history => history.Children.Contains(row))) &&
                row.Message.Id == message.Id &&
                row.Message.Revision == message.Revision && Needed(owner, row.Message);

            if (!Current()) return;
            button.Unloaded += Left;
            SetNote(problem, "");
            button.Content = images ? "Finding images…" : "Loading message…";
            try
            {
                var secret = await Task.Run(() => access.Secret(owner, ct), ct);
                if (!Current()) return;
                await store.LoadMessage(owner, key, message, secret, ct);
                // Another read may already have cached the body. Reread even when changed is zero.
                await pages.RefreshWhenIdle(Current, () => Load(reread: true));
                if (images && Current()) SetNote(problem, "No images were found in this message.");
            }
            catch (Exception e)
            {
                if (Current()) SetNote(problem, e switch
                {
                    MailException { Code: "conflict" } => "This message changed. Reopen the conversation.",
                    MailException { Code: "unavailable" or "tooLarge" } => "The full message is unavailable or too large to load.",
                    MailException { Code: "rateLimited" } => "The mail provider asked Spoke to wait. Try again later.",
                    _ => Explain(e)
                });
            }
            finally
            {
                button.Unloaded -= Left;
                button.Content = label;
            }
        }
    }
}
