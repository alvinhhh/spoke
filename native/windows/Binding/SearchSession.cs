namespace Spoke;

// All three operations belong to the UI thread. A refresh of the same list can
// replace a page without interrupting an explicit server search.
public sealed class SearchSession
{
    public QuerySlot Pages { get; } = new();
    public QuerySlot Provider { get; } = new();
    public QuerySlot Saved { get; } = new();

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
        return true;
    }
}
