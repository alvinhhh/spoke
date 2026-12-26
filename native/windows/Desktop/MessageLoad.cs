using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private StackPanel LoadMessageAction(Letter row, ThreadKey key)
    {
        var problem = Theme.Text("", Theme.Secondary);
        problem.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetLiveSetting(problem, AutomationLiveSetting.Polite);
        SetNote(problem, "");
        const string label = "Load message";
        var panel = Column(4);
        Button button = null!;
        button = Action(label, FetchBody, quiet: true);
        AutomationProperties.SetAutomationId(button, "LoadMessage");
        AutomationProperties.SetHelpText(button, "Message from " + Sender(row.Message));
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
            if (owner == null || !Mail.CanLoadMessage(owner, key, message)) return;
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
                row.Message.Revision == message.Revision && Mail.CanLoadMessage(owner, key, row.Message);

            if (!Current()) return;
            button.Unloaded += Left;
            SetNote(problem, "");
            button.Content = "Loading message…";
            try
            {
                var secret = await Task.Run(() => access.Secret(owner, ct), ct);
                if (!Current()) return;
                await store.LoadMessage(owner, key, message, secret, ct);
                // Another read may already have cached the body. Reread even when changed is zero.
                await pages.RefreshWhenIdle(Current, () => Load(reread: true));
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
