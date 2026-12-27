namespace Spoke;

public sealed partial class Mail
{
    public static bool CanLoadMessage(Account account, ThreadKey key, Message message) =>
        !account.Sample && account.Kind != null && !string.IsNullOrWhiteSpace(account.Id) &&
        account.Id == key.AccountId && message.AccountId == key.AccountId &&
        !string.IsNullOrWhiteSpace(key.ThreadId) && message.ThreadId == key.ThreadId &&
        !string.IsNullOrWhiteSpace(message.Id) && !string.IsNullOrWhiteSpace(message.Folder) &&
        message.Folder != "drafts" && message.Labels.Contains("spoke:body-unavailable") &&
        (!string.IsNullOrWhiteSpace(message.Revision) || account.Standard && message.Revision == "");

    // Read only this version of this message, in turn with sync and account removal.
    public Task<SyncPage> LoadMessage(Account account, ThreadKey key, Message message, string secret, CancellationToken ct = default)
    {
        if (!CanLoadMessage(account, key, message)) throw new MailException("conflict");
        if (string.IsNullOrWhiteSpace(secret)) throw new MailException("unauthorized");
        return Call<SyncPage>(new
        {
            op = "loadMessage", key.AccountId, key.ThreadId, messageId = message.Id, messageRevision = message.Revision,
            token = account.Standard ? null : secret, appPassword = account.Standard ? ServerPassword.Stored(secret, incomingOnly: true) : null
        }, ct, refresh, sensitive: true);
    }
}
