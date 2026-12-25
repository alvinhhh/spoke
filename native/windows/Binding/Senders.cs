using System.Text.Json.Serialization;

namespace Spoke;

// The addresses a mailbox may send from. That is a permission and says nothing about whose addresses they are: a shared one can also be
// another connected mailbox or somebody who writes to this one. PreviousSender is only there for a saved draft whose own address is no longer one of them.
public sealed record SenderOptions([property: JsonRequired] string AccountId, [property: JsonRequired] string Email,
    [property: JsonRequired] string[] Addresses, string? PreviousSender = null)
{
    internal void Check(Account account, string? draftId)
    {
        static bool Same(string? a, string? b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
        if (AccountId != account.Id || !Same(Email, account.Email) || Addresses is not { Length: > 0 and <= 256 } || !Same(Addresses[0], account.Email))
            throw new MailException("wrongAccount");
        string?[] others = [.. Addresses.Skip(1), .. PreviousSender == null ? Array.Empty<string>() : [PreviousSender]];
        if (PreviousSender != null && draftId == null || !others.All(Plain) ||
            others.Append(Addresses[0]).Distinct(StringComparer.OrdinalIgnoreCase).Count() != others.Length + 1) throw new MailException("internal");
    }

    // One address and nothing else, because it is shown as the sender.
    private static bool Plain(string? address) => address?.IndexOf('@') is > 0 and var at && at < address.Length - 1 && at == address.LastIndexOf('@') && address.Length <= 254 &&
        address.All(c => c is > ' ' and < '\u007F' and not ('<' or '>' or ',' or ';'));
}

// One address of one mailbox. The same address can be there for several mailboxes, and the message is sent through the chosen one.
public sealed record SenderChoice(Account Account, string Address)
{
    public static async Task<SenderChoice[]> For(Mail mail, IEnumerable<Account> accounts)
    {
        var choices = new List<SenderChoice>();
        foreach (var account in accounts.ToArray())
            choices.AddRange((await mail.SenderOptions(account)).Addresses.Select(a => new SenderChoice(account, a)));
        return [.. choices];
    }

    // Names the mailbox only where the address alone doesn't tell.
    public string Label(IEnumerable<SenderChoice> all) =>
        !all.Any(c => c.Account.Id != Account.Id && c.Address.Equals(Address, StringComparison.OrdinalIgnoreCase)) ? Address
            : Address.Equals(Account.Email, StringComparison.OrdinalIgnoreCase) ? Address + " · its own mailbox" : $"{Address} · through {Account.Email}";
}
