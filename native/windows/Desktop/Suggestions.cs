using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly QuerySlot suggestions = new();

    private async Task<bool> AllowLocal(string accountId, Func<bool>? current = null)
    {
        var status = await mail.Status(accountId);
        if (current?.Invoke() == false) return false;
        if (status.LocalAI) return true;
        if (!await Ask("Turn on local suggestions?", $"For {Owner(accountId).Email}, Spoke reads the open conversation and your draft text on this device. " +
            "It uses no attachments, no cloud model and costs nothing. You can turn this off in Settings.", "Turn on")) return false;
        if (current?.Invoke() == false) return false;
        await mail.SetLocalAI(accountId, true);
        return true;
    }

    // Every source opens in place, so a suggestion can be checked against the messages it came from.
    private static ScrollViewer ReviewContent(Message[] sources, params UIElement[] items)
    {
        var content = Column(12, items);
        content.Children.Add(Theme.Text(sources.Length == 0 ? "Based on your draft only" : "Based on", Theme.Strong));
        foreach (var message in sources)
            content.Children.Add(new Expander
            {
                Header = Theme.Text($"{message.From}, {When(message.At)}"), Content = Theme.Text(message.Body),
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left
            });
        return new() { Content = content, Padding = new(0, 0, 16, 0) };
    }

    private TextBlock ReviewSender(Editing open)
    {
        var (session, account) = (open.Session, open.Account);
        var (draft, store) = (session.Current, mail);
        var sender = session.Sender;
        var line = Theme.Text("Sender unavailable", Theme.Secondary);
        line.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetAutomationId(line, "SuggestionSender");
        if (draft.AccountId != account.Id || string.IsNullOrWhiteSpace(account.Email)) return line;

        var mailbox = $"Mailbox {account.Email}";
        var unavailable = $"Sender unavailable · {mailbox}";
        if (open.SenderNote.IsOpen || string.IsNullOrWhiteSpace(sender))
            line.Text = unavailable;
        else if (sender.Equals(account.Email, StringComparison.OrdinalIgnoreCase))
            line.Text = $"From {sender}";
        else
        {
            // The draft keeps its alias even after the mailbox loses permission to use it.
            line.Text = mailbox;
            bool Current() => line.IsLoaded && !closing && mail == store && composer == open && session.Current.Id == draft.Id;
            line.Loaded += async (_, _) =>
            {
                if (!Current()) return;
                SenderOptions? options = null;
                try { options = await store.SenderOptions(account, session.Stored ? draft.Id : null); }
                catch (MailException) { }
                catch (Exception e) when (e is OperationCanceledException or ObjectDisposedException) { return; }
                if (!Current()) return;
                line.Text = !open.SenderNote.IsOpen && options?.Addresses.Contains(sender, StringComparer.OrdinalIgnoreCase) == true
                    ? $"From {sender} · through {account.Email}" : unavailable;
            };
        }
        return line;
    }

    // Keep the actual editor in view while the cited messages scroll. There is no
    // second copy of the suggestion to refresh when a keystroke precedes TextChanged.
    private FrameworkElement ReviewLayout(ScrollViewer page, TextBox suggestion, FrameworkElement note)
    {
        double scale = display.TextScaleFactor;
        // ContentDialog caps its height even when the host window is much taller.
        double room = Math.Clamp(root.ActualHeight - 260, 160, 540);
        page.IsTabStop = true;
        page.MaxHeight = room;
        if (string.IsNullOrEmpty(AutomationProperties.GetAutomationId(suggestion)))
            AutomationProperties.SetAutomationId(suggestion, "SuggestionMessage");
        AutomationProperties.SetAutomationId(page, "SuggestionSources");
        suggestion.MinHeight = 80 * scale;
        suggestion.MaxHeight = Math.Clamp(room * .35, 96 * scale, 160 * scale);
        ScrollViewer.SetVerticalScrollBarVisibility(suggestion, ScrollBarVisibility.Auto);

        if (page.Content is StackPanel content)
        {
            // With large type or a short window, let the whole review scroll together.
            bool compact = room < 256 * scale;
            if (compact)
            {
                content.Children.Insert(0, suggestion);
                content.Children.Insert(1, note);
            }
            if (composer is Editing open) content.Children.Insert(0, ReviewSender(open));
            if (compact) return page;
        }
        var layout = new Grid { MinWidth = DialogWidth, MaxHeight = room, RowSpacing = 8 };
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.Children.Add(suggestion);
        Grid.SetRow(page, 1);
        layout.Children.Add(page);
        var warnings = new ScrollViewer
        {
            Content = note, IsTabStop = true, MaxHeight = Math.Max(64 * scale, room * .24)
        };
        AutomationProperties.SetName(warnings, "Message warnings");
        Grid.SetRow(warnings, 2);
        layout.Children.Add(warnings);
        return layout;
    }

    private async Task Suggest()
    {
        if (closing || finishing || dialog != null || composer is not Editing open) return;
        var session = open.Session;
        session.Capture();
        var original = session.Current;
        var source = suggestions.Start();
        bool Active() => !closing && !finishing && composer == open && suggestions.Active(source);
        bool Current()
        {
            if (!Active()) return false;
            session.Capture();
            return Active() && session.Current == original;
        }
        void Cancel()
        {
            if (suggestions.Active(source)) suggestions.Cancel();
        }
        Proposal? pending = null;
        try
        {
            if (!await AllowLocal(open.Account.Id, Current) || !Current()) return;
            var wish = Input("What should the message say?");
            if (!await Ask("Suggest text", wish, "Suggest") || !Current()) return;
            Notify("Writing a suggestion on this device…", action: "Cancel", run: Do(Cancel));
            var button = notice.ActionButton;
            void Dismiss()
            {
                if (notice.ActionButton == button) notice.IsOpen = false;
            }
            // A replacement request can take over the notice before the old call returns.
            using (source.Token.Register(Dismiss))
            {
                session.Changed += Cancel;
                session.Copied += Cancel;
                try { pending = await session.Suggest(wish.Text.Trim(), source.Token); }
                finally
                {
                    session.Changed -= Cancel;
                    session.Copied -= Cancel;
                    Dismiss();
                }
            }
            if (!Current() || pending.Original != original) return;
            var result = await ReviewText(open, pending, source.Token);
            if (result == Reviewed.Used) pending = null;
            else if (result == Reviewed.Stale && Active()) Stale();
        }
        catch (Exception) when (!Active()) { }
        finally
        {
            suggestions.Finish(source);
            if (pending != null) await session.Reject(pending);
        }
    }

    // Undo swaps the two texts, so what was written after the replacement can be brought back the same way.
    private void OfferText(Editing open, string before)
    {
        if (closing || finishing || composer != open) return;
        var store = mail;
        var (account, id) = (open.Account.Id, open.Session.Current.Id);
        bool Target(Editing? editor) => editor != null && (editor.Session.Current.AccountId, editor.Session.Current.Id) == (account, id);
        Offer("Message replaced.", async () =>
        {
            var previous = composer;
            bool Here() => !closing && !finishing && mail == store && composer == previous && Target(open);
            if (!Here()) throw new MailException("changed");
            Draft? reopened = null;
            if (!Target(previous))
            {
                reopened = await store.OpenDraft(account, id, Seen(account, id, open.Session.Saved));
                if (!Here()) throw new MailException("changed");
                await Edit(reopened, open.Origin, here: Here);
            }
            if (closing || finishing || mail != store || composer is not Editing now || !Target(now))
                throw new MailException("changed");
            now.Session.Capture();
            // Opening awaits the provider status after the editor has already accepted input.
            if (reopened != null && !ReferenceEquals(now.Session.Current, reopened)) throw new MailException("changed");
            var replaced = now.Session.Current.Body;
            now.Session.Edit(d => d with { Body = before });
            OfferText(now, replaced);
        }, account: account);
    }

    private void Stale() => Notify("This suggestion is out of date. Ask for a new one.", InfoBarSeverity.Warning);

    // While the review field settles, the draft can receive input ahead of its TextChanged event.
    private async Task Dispatched()
    {
        var open = composer;
        var draft = open?.Session.Current;
        var done = new TaskCompletionSource();
        if (!DispatcherQueue.TryEnqueue(() => done.SetResult())) throw new OperationCanceledException();
        await done.Task;
        if (closing || finishing || open == null || composer != open) throw new OperationCanceledException();
        open.Session.Capture();
        if (open.Session.Current != draft) throw new MailException("changed");
    }
}
