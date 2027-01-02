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

    // Version 1 may have omitted links without leaving any evidence in the text.
    // Only a confirmed omission (both flags) can queue a saved layout for download.
    internal static bool OffersHtmlRefresh(Message message, bool queued = false) => message.ReaderHtml == null
        ? message.NeedsHtmlRefresh || message.CanRequestHtml
        : message.CanRequestHtml && (message.NeedsHtmlRefresh || !queued && message.HtmlVersion == 1);

    public static bool CanRefreshHtml(Account account, ThreadKey key, Message message) =>
        OffersHtmlRefresh(message) && CanRead(account, key, message) &&
        !message.IsUnsent() && !message.Labels.Contains("spoke:body-unavailable");

    public static string HtmlRefreshReason(string? issue) => issue switch
    {
        null => "",
        "notFound" => "The original message couldn’t be found.",
        "tooLarge" => "The original message is too large to format.",
        _ => "The formatted message is unavailable."
    };

    // Only the engine knows whether a sender qualifies for a formatting exception.
    public static string? FormattingAddress(ThreadKey key, Message message) =>
        message.AccountId == key.AccountId && message.ThreadId == key.ThreadId && message.ReaderHtml == null &&
        !message.IsUnsent() && !message.Labels.Contains("spoke:body-unavailable") &&
        !string.IsNullOrWhiteSpace(message.FormatSender) ? message.FormatSender : null;

    private static bool CanRead(Account account, ThreadKey key, Message message) =>
        !account.Sample && account.Kind != null && !string.IsNullOrWhiteSpace(account.Id) &&
        account.Id == key.AccountId && message.AccountId == key.AccountId &&
        !string.IsNullOrWhiteSpace(key.ThreadId) && message.ThreadId == key.ThreadId &&
        !string.IsNullOrWhiteSpace(message.Id) && !string.IsNullOrWhiteSpace(message.Folder) &&
        message.Folder != "drafts" &&
        (!string.IsNullOrWhiteSpace(message.Revision) || account.Standard && message.Revision == "");

    // Read this version in turn with the account's sync and any exclusive refresh work.
    public async Task<SyncPage> LoadMessage(Account account, ThreadKey key, Message message, string secret,
        CancellationToken ct = default, ReaderVisit.HtmlAttempt? attempt = null)
    {
        if (!CanLoadMessage(account, key, message) && !CanFindImages(account, key, message) &&
            !CanRefreshHtml(account, key, message)) throw new MailException("conflict");
        if (string.IsNullOrWhiteSpace(secret)) throw new MailException("unauthorized");
        var request = new
        {
            op = "loadMessage", key.AccountId, key.ThreadId, messageId = message.Id, messageRevision = message.Revision,
            token = account.Standard ? null : secret, appPassword = account.Standard ? ServerPassword.Stored(secret, incomingOnly: true) : null
        };
        try
        {
            return await Call<SyncPage>(request, ct, refresh, stored: attempt != null, sensitive: true, pullAccount: key.AccountId,
                onDispatch: attempt == null ? null : attempt.MarkDispatched).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            attempt?.Failed(ReaderVisit.Dispatch.Interrupted);
            throw;
        }
        catch (MailException e) when (e.Code == "conflict")
        {
            attempt?.Failed(ReaderVisit.Dispatch.Conflict);
            throw;
        }
    }
}
