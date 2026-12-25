namespace Spoke;

// The browser chooses the signed-in account. Never include mailbox details in the address.
public sealed class ProviderAccess
{
    public string Label { get; }
    public Uri Page { get; }

    private ProviderAccess(string label, string page) => (Label, Page) = (label, new Uri(page));

    private static readonly ProviderAccess Google = new("Google Account", "https://myaccount.google.com/linkedapps");
    private static readonly ProviderAccess Work = new("Work or school account", "https://myapplications.microsoft.com/");
    private static readonly ProviderAccess Personal = new("Personal Microsoft account", "https://account.live.com/consent/Manage");

    // A Microsoft email address alone cannot distinguish a work account from a personal one.
    public static ProviderAccess[] For(Account account) => account switch
    {
        { Sample: false, Kind: Provider.Gmail } => [Google],
        { Sample: false, Kind: Provider.Graph } => [Work, Personal],
        _ => []
    };
}
