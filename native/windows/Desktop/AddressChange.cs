using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// The provider can give a mailbox another primary address. A verified sign-in finds that out, and only the user can accept it here.
internal sealed partial class Workspace
{
    // A sign-in that finds a new address connects nothing. The engine keeps the change for a few minutes, and Settings shows it.
    private async Task FindAddress(Func<Task> signIn)
    {
        var store = mail;
        try { await signIn(); }
        catch (MailException e) when (e.Code == "addressChanged")
        {
            bool found = false;
            foreach (var account in accounts.Where(a => !a.Sample && !a.Standard).ToArray())
                found |= (await store.Status(account.Id)).AddressChange?.Fits(account, Now) == true;
            if (closing || store != mail) return;
            if (!MailShown) await ShowSettings();
            if (!found) throw;
            Notify("The provider reports a new address for this mailbox. Review it in Settings.", InfoBarSeverity.Warning);
        }
    }

    private Grid AddressReview(Account account, AddressChange change) =>
        Setting("New address: " + change.NewAddress, "Sync is paused until you review this change.",
            Action("Review", "Review the new address for " + account.Email, () => ReviewAddress(account, change)));

    private async Task ReviewAddress(Account account, AddressChange change)
    {
        if (Removing()) return;
        var store = mail;
        // Mail, drafts and Settings can all have moved on while something else had its turn.
        bool Current() => !closing && store == mail && !sample && !MailShown && composer == null && opening.IsCompleted &&
            removing.IsCompleted && accounts.Contains(account);
        async Task<bool> Offered()
        {
            var state = await store.Status(account.Id);
            if (!Current()) return false;
            if (state.AddressChange == change && change.Fits(account, Now)) return true;
            await ShowSettings();
            throw new MailException("addressStale");
        }

        if (!Current() || !await Offered()) return;
        var content = Column(12, Theme.Text($"{(account.Kind == Provider.Gmail ? "Google" : "Microsoft")} reports a new address for this mailbox."),
            Column(0, Theme.Text("Current address", Theme.Secondary), Theme.Text(change.PreviousAddress, Theme.Strong)),
            Column(0, Theme.Text("New address", Theme.Secondary), Theme.Text(change.NewAddress, Theme.Strong)),
            Theme.Text("Saved drafts will use the new address. Queued messages stay in Outbox for you to review. Sign in again afterwards to resume sync."));
        if (!await Ask("Use the new address?", content, "Use new address", safe: false) || !Current()) return;
        await EndSignIn();
        if (!Current() || !await Offered()) return;

        EndSync();
        Account updated;
        try { updated = await store.ConfirmAddress(account, change); }
        finally
        {
            // Also after a failure, because the change can have been stored before it.
            if (!closing && store == mail)
            {
                if (composer == null && shown?.Key.Account == account.Id)
                {
                    shown = null;
                    reader.Children.Clear();
                }
                await Reload();
            }
        }
        if (closing || store != mail) return;
        Notify($"This mailbox now uses {updated.Email}. Sign in again to resume sync.", action: "Sign in again",
            run: () => FindAddress(() => SignInAgain(updated)));
    }
}
