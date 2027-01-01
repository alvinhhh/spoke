namespace Spoke;

internal sealed record SavedSearchRow(string Name, string Query, string[] AccountIds);

// A name is unique within one mailbox. The label shown in a menu is never a storage key.
public sealed class SavedSearch
{
    private readonly Account[] accounts;
    private readonly string? selection;
    public string Name { get; }
    public string Query { get; }
    public string[] AccountIds { get; }
    public string? AccountId { get; }
    public string Title { get; }

    internal SavedSearch(Account[] accounts, string? selection, SavedSearchRow row)
    {
        this.accounts = accounts;
        this.selection = selection;
        Name = row.Name;
        Query = row.Query;
        AccountIds = row.AccountIds;
        if (AccountIds.Length == 1)
        {
            var owner = accounts.SingleOrDefault(a => a.Id == AccountIds[0]);
            if (owner == null || selection != null && owner.Id != selection) throw new MailException("wrongAccount");
            AccountId = accounts.Length == 1 ? null : owner.Id;
            var label = owner.Sample && owner.Id is "work" or "personal"
                ? owner.Id == "work" ? "Work" : "Personal"
                : SearchSession.DisplayAddress(accounts, owner);
            Title = accounts.Length == 1 ? Name : $"{Name} · {label}";
            return;
        }

        // Refuse an incomplete set even if the account list changed after the read.
        if (selection != null || AccountIds.Length < 2 || AccountIds.Length != accounts.Length ||
            !AccountIds.ToHashSet().SetEquals(accounts.Select(a => a.Id))) throw new MailException("wrongAccount");
        Title = $"{Name} · All accounts";
    }

    public bool Current(Account[] current, string? id) => accounts == current && selection == id;
}
