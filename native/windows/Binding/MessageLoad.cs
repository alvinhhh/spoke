namespace Spoke;

public sealed partial class Mail
{
    public static bool CanLoadMessage(Account account, ThreadKey key, Message message) =>
        message.Labels.Contains("spoke:body-unavailable") && CanRead(account, key, message);

    // Mail stored by an earlier version has its text, but not where its pictures go. Reading it again supplies that.
    public static bool CanFindImages(Account account, ThreadKey key, Message message) =>
        !message.ImagesScanned && message.Pictures == null && !message.Labels.Contains("spoke:body-unavailable") &&
        (message.RemoteImages > message.SuspectedTrackers || message.Attachments.Any(file =>
            file.Mime.Split(';', 2)[0].Trim().ToLowerInvariant() is "image/png" or "image/jpeg" or "image/jpg" or "image/gif" or "image/webp")) && CanRead(account, key, message);

    private static bool CanRead(Account account, ThreadKey key, Message message) =>
        !account.Sample && account.Kind != null && !string.IsNullOrWhiteSpace(account.Id) &&
        account.Id == key.AccountId && message.AccountId == key.AccountId &&
        !string.IsNullOrWhiteSpace(key.ThreadId) && message.ThreadId == key.ThreadId &&
        !string.IsNullOrWhiteSpace(message.Id) && !string.IsNullOrWhiteSpace(message.Folder) &&
        message.Folder != "drafts" &&
        (!string.IsNullOrWhiteSpace(message.Revision) || account.Standard && message.Revision == "");

    // Read only this version of this message, in turn with sync and account removal.
    public Task<SyncPage> LoadMessage(Account account, ThreadKey key, Message message, string secret, CancellationToken ct = default)
    {
        if (!CanLoadMessage(account, key, message) && !CanFindImages(account, key, message)) throw new MailException("conflict");
        if (string.IsNullOrWhiteSpace(secret)) throw new MailException("unauthorized");
        return Call<SyncPage>(new
        {
            op = "loadMessage", key.AccountId, key.ThreadId, messageId = message.Id, messageRevision = message.Revision,
            token = account.Standard ? null : secret, appPassword = account.Standard ? ServerPassword.Stored(secret, incomingOnly: true) : null
        }, ct, refresh, sensitive: true);
    }
}
