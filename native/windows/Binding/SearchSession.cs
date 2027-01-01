namespace Spoke;

// A description can fill part of the form. If it changes, put the manual
// values back, including corrections made since the form was filled.
public sealed record SuggestedFilters(SearchFilters Before, SearchFilters Filled)
{
    public SearchFilters Manual(SearchFilters current) => current with
    {
        From = current.From == Filled.From ? Before.From : current.From,
        To = current.To == Filled.To ? Before.To : current.To,
        Subject = current.Subject == Filled.Subject ? Before.Subject : current.Subject,
        Words = current.Words == Filled.Words ? Before.Words : current.Words,
        Attachment = current.Attachment == Filled.Attachment ? Before.Attachment : current.Attachment,
        Unread = current.Unread == Filled.Unread ? Before.Unread : current.Unread,
        Starred = current.Starred == Filled.Starred ? Before.Starred : current.Starred
    };
}

// Search operations belong to the UI thread. A refresh of the same list can
// replace a page without interrupting an explicit server search.
public sealed class SearchSession
{
    // A one-account window also uses null for its selection. Compare the
    // actual mailboxes before reusing a query after a connection change.
    public static bool SameMailboxes(Account[] before, Account[] after, string? selection)
    {
        static IEnumerable<(string, string, string, bool)> Owners(Account[] accounts, string? id) =>
            accounts.Where(a => id == null || a.Id == id).Select(a => (a.Id, a.Provider, a.Email, a.Sample));

        var previous = Owners(before, selection).ToHashSet();
        return previous.Count != 0 && previous.SetEquals(Owners(after, after.Length == 1 ? null : selection));
    }

    public static string Hint(Account[] accounts, string? accountId)
    {
        if (accounts.Length > 1 && accountId == null) return "Search all accounts";
        var account = accounts.Length == 1 ? accounts[0] : accounts.FirstOrDefault(a => a.Id == accountId);
        if (account == null) return "Search mail";

        return $"Search {DisplayAddress(accounts, account)}";
    }

    internal static string DisplayAddress(Account[] accounts, Account account)
    {
        var address = account.Email;
        var same = accounts.Where(a => a.Email.Equals(address, StringComparison.OrdinalIgnoreCase)).ToArray();
        if (same.Length == 1) return address;

        // A display name can itself be the address, or be shared by both accounts.
        var names = same.Select(a => a.Name.Trim()).ToArray();
        if (names.All(name => name.Length > 0 && !name.Equals(address, StringComparison.OrdinalIgnoreCase)) &&
            names.Distinct(StringComparer.OrdinalIgnoreCase).Count() == same.Length)
            return $"{address} ({account.Name.Trim()})";
        if (Mailboxes.PickerProvider(account) is string provider &&
            same.Count(a => Mailboxes.PickerProvider(a) == provider) == 1)
            return $"{address} ({provider})";
        return $"{address} ({Array.IndexOf(same, account) + 1})";
    }

    public QuerySlot Pages { get; } = new();
    public QuerySlot Provider { get; } = new();
    public QuerySlot Saved { get; } = new();
    public QuerySlot FilterSuggestions { get; } = new();

    // A refresh stays on the same list. Editing and then returning to the same
    // text starts a new one, even if both lists were empty.
    public long Generation { get; private set; }

    // An in-flight Undo may update the page, but cannot take the selection
    // back from a person who has moved within it or chosen another mailbox.
    public long SelectionVersion { get; private set; }
    public bool SelectionCleared { get; private set; }
    public void SelectionChanged() => SelectionChanged(cleared: false);
    public void SelectionChanged(bool cleared)
    {
        SelectionCleared = cleared;
        SelectionVersion++;
        if (focusWhileSearching != null) CancelFocus();
    }
    public ThreadKey[]? RestoreSelection(long origin, ThreadKey[]? selection) =>
        origin == SelectionVersion ? selection : null;

    // A container can be measured again after it has taken focus. Pending
    // layout work belongs to the same list, selection and input gesture.
    public (long Generation, long Selection, long Focus, long Input) Position(long input) =>
        (Generation, SelectionVersion, FocusVersion, input);

    // An edit can be followed by an empty page before a provider or sync
    // returns matches. Only the first populated page starts at the top.
    private bool startAtTop;
    public bool TakeInitialPosition(bool populated)
    {
        if (!populated || !startAtTop) return false;
        startAtTop = false;
        return true;
    }

    // Explicit keyboard moves (Ctrl+arrow) can focus an unselected row.
    public bool ShouldSelectFirst(bool searching, bool inbox, bool explicitRow, int selectedCount) =>
        !SelectionCleared && !explicitRow && selectedCount == 0 && (searching ? text.Length != 0 : inbox);

    // A same-query refresh can replace the page that was supposed to focus
    // the results. Carry that request until the first matching page arrives.
    private bool? focusWhileSearching;
    private long focusInput;
    public bool WaitingForRows { get; private set; }
    public long FocusVersion { get; private set; }

    public void CancelFocus()
    {
        focusWhileSearching = null;
        WaitingForRows = false;
        FocusVersion++;
    }

    public void RequestFocus(bool searching, long input = 0)
    {
        CancelFocus();
        focusWhileSearching = searching;
        focusInput = input;
    }

    public bool TakeFocus(bool searching, bool waitForRows = false, long input = 0)
    {
        if (focusWhileSearching == null) return false;
        if (focusWhileSearching != searching || focusInput != input)
        {
            CancelFocus();
            return false;
        }
        // An empty cache can precede both first sync and provider results.
        WaitingForRows = waitForRows;
        if (WaitingForRows) return false;
        focusWhileSearching = null;
        return true;
    }

    // AccountId alone is null for both a single mailbox and all mailboxes.
    private (Mail? Store, Account[]? Accounts, string? AccountId) mailbox;
    private string text = "";

    public bool InMailbox(Mail store, Account[] accounts, string? accountId) =>
        mailbox == (store, accounts, accountId);

    public bool Matches(Mail store, Account[] accounts, string? accountId, string query) =>
        InMailbox(store, accounts, accountId) && text == query;

    public async Task SuggestFilters(SearchFilters original, Func<CancellationToken, Task<ParsedSearch>> describe,
        Action<SearchFilters> apply, CancellationToken stop = default)
    {
        var source = FilterSuggestions.Start();
        SearchFilters suggestion;
        try
        {
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(source.Token, stop);
            var found = await describe(linked.Token);
            if (!FilterSuggestions.Active(source) || stop.IsCancellationRequested) return;
            // The description parser has no date fields. Keep the dates the person chose.
            suggestion = original with
            {
                From = found.From ?? "", To = found.To ?? "", Subject = found.Subject ?? "", Words = found.Text ?? "",
                Attachment = found.HasAttachment, Unread = found.Unread, Starred = found.Starred
            };
        }
        catch (Exception) when (!FilterSuggestions.Active(source) || stop.IsCancellationRequested) { return; }
        finally { FilterSuggestions.Finish(source); }
        apply(suggestion);
    }

    // Claim the page before yielding. Enter, Escape, an explicit refresh, or
    // a change of scope can all replace it while the person is still typing.
    public async Task AfterEdit(TimeSpan delay, Func<Task> load)
    {
        var source = Pages.Start();
        try
        {
            await Task.Delay(delay, source.Token);
            if (!Pages.Active(source)) return;
        }
        catch (OperationCanceledException) when (source.IsCancellationRequested) { return; }
        finally { Pages.Finish(source); }
        await load();
    }

    // Older mail starts at the end of the refreshed list. A write, including
    // Undo, can change that offset and its final reload can replace a page.
    public Task<bool> Older(ChangeQueue changes, Func<bool> active, Func<Task<bool>> append) =>
        Pages.RefreshWhenIdle(active, async () =>
        {
            if (!changes.Busy) return await append();
            await changes.WhenIdle;
            return false;
        });

    public bool Select(Mail store, Account[] accounts, string? accountId, string query, bool reset = false)
    {
        if (!reset && Matches(store, accounts, accountId, query)) return false;
        Generation++;
        SelectionVersion++;
        SelectionCleared = false;
        startAtTop = true;
        CancelFocus();
        if (!InMailbox(store, accounts, accountId)) Saved.Cancel();
        mailbox = (store, accounts, accountId);
        text = query;
        Pages.Cancel();
        Provider.Cancel();
        FilterSuggestions.Cancel();
        return true;
    }
}
