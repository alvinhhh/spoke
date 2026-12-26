namespace Spoke;

// One query in one mailbox scope. The engine holds the cursor for each account.
public sealed class ProviderSearch(string query, IEnumerable<Account> scope)
{
    private readonly Account[] accounts = scope.Where(a => a.SearchesOnline).ToArray();
    private readonly Dictionary<string, SyncPage> pages = [];
    private readonly Dictionary<string, string> errors = [];

    public string Query { get; } = query;
    public bool More => pages.Values.Any(p => p.More);
    public bool Pending => More || pages.Count < accounts.Length;
    public bool Limited { get; private set; }
    public bool Incomplete => Pending || Limited || pages.Values.Any(p => p.Incomplete);
    // A manual download can resolve the last missing body in a later list.
    public bool IncompleteAfter(bool? listIncomplete) => Pending || Limited || (listIncomplete ?? Incomplete);
    public IEnumerable<string> Errors => errors.Values;

    // Take at most one page per account. A failure leaves the last successful
    // page intact. Enter can also retry accounts that never returned a page.
    public async Task Advance(bool moreOnly, Func<Account, string, Task<SyncPage>> fetch,
        Func<bool> current, Func<int, Task> refresh)
    {
        foreach (var account in accounts)
        {
            if (!current()) return;
            if (pages.TryGetValue(account.Id, out var previous) ? !previous.More : moreOnly) continue;
            SyncPage page;
            try { page = await fetch(account, Query); }
            catch (MailException e)
            {
                if (!current()) return;
                string problem = e.Code == "rateLimited" ? "Try searching again later." : e.Message;
                errors[account.Id] = $"{account.Email}: {problem}";
                continue;
            }
            // Reading or replacing a protected sign-in can fail on just one
            // profile. Do not include the file path or exception in the UI.
            catch (Exception e) when (e is IOException or UnauthorizedAccessException
                                       or System.Security.Cryptography.CryptographicException)
            {
                if (!current()) return;
                errors[account.Id] = $"{account.Email}: Check access to the saved sign-in and local files.";
                continue;
            }
            if (!current()) return;
            pages[account.Id] = page;
            Limited |= page.Limited;
            errors.Remove(account.Id);
            // A page can finish the search without changing a single local row.
            await refresh(page.Changed);
        }
    }
}
