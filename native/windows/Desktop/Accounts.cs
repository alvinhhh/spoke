using System.Diagnostics;
using System.Net;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Identity.Client;

namespace Spoke.Desktop;

internal sealed class Accounts(Mail mail, Vault vault)
{
    private static string ClientId(string key) => Assembly.GetExecutingAssembly()
        .GetCustomAttributes<AssemblyMetadataAttribute>().SingleOrDefault(a => a.Key == key)?.Value ?? "";
    private static readonly string Google = ClientId("GoogleClientId"), MicrosoftId = ClientId("MicrosoftClientId");
    private static readonly TimeSpan BrowserTime = TimeSpan.FromMinutes(5);

    // Whether this build can sign in at the provider through the browser.
    public static bool Configured(Provider provider) => provider switch
    {
        Provider.Gmail => Google.EndsWith(".apps.googleusercontent.com", StringComparison.Ordinal) && Google.Contains('-'),
        Provider.Graph => Guid.TryParse(MicrosoftId, out var id) && id != Guid.Empty,
        _ => false
    };

    private static IPublicClientApplication Microsoft() => PublicClientApplicationBuilder.Create(MicrosoftId)
        .WithAuthority(AzureCloudInstance.AzurePublic, AadAuthorityAudience.AzureAdAndPersonalMicrosoftAccount)
        .WithRedirectUri("http://localhost").Build();

    // IMAP and POP3 mailboxes sign in at their own servers, without a browser.
    public Task<Account> Connect(MailServerSettings settings, string appPassword, Account? expected, CancellationToken ct,
        string? outgoingPassword = null) =>
        Connection.SignIn(mail, vault, settings, appPassword, expected?.Id, ct, outgoingPassword);

    public Task<bool> PreferSeparatePasswords(Account account, CancellationToken ct) =>
        ServerPasswordMode.PreferSeparate(vault, account, ct);

    // What a sync needs: the app password of an IMAP or POP3 mailbox, otherwise an access token. Neither ever stands in for the other.
    public Task<string> Secret(Account account, CancellationToken ct) =>
        account.Standard ? Connection.AppPassword(vault, account, ct) : Token(account, ct);

    // The time limit covers only the browser. Connecting afterwards ends on its own.
    public async Task<Account> SignIn(Provider provider, Account? expected, string? email, CancellationToken ct)
    {
        if (!Configured(provider)) throw new MailException("unavailable");
        string token;
        byte[] credential;
        using (var browser = CancellationTokenSource.CreateLinkedTokenSource(ct))
        {
            browser.CancelAfter(BrowserTime);
            try
            {
                (token, credential) = await (provider == Provider.Gmail
                    ? GoogleBrowser(email, browser.Token) : Mapped(() => MicrosoftBrowser(email, browser.Token)));
            }
            catch (OperationCanceledException) when (browser.IsCancellationRequested && !ct.IsCancellationRequested)
            {
                throw new MailException("signInTimeout");
            }
        }
        try
        {
            return await Connection.Commit(mail, provider, token, expected?.Id, id => vault.Save(id, [.. credential], ct), ct);
        }
        finally { CryptographicOperations.ZeroMemory(credential); }
    }

    private async Task<(string Token, byte[] Credential)> GoogleBrowser(string? email, CancellationToken ct)
    {
        var tokens = await Connection.Google(mail, Google, email,
            page => Process.Start(new ProcessStartInfo(page.AbsoluteUri) { UseShellExecute = true }), ct);
        return (tokens.AccessToken, Encoding.UTF8.GetBytes(tokens.RefreshToken));
    }

    // Each account keeps a token cache of its own, so a cached sign-in can never answer for another mailbox.
    private static async Task<(string Token, byte[] Credential)> MicrosoftBrowser(string? email, CancellationToken ct)
    {
        var app = Microsoft();
        byte[]? cache = null;
        app.UserTokenCache.SetAfterAccess(args => cache = args.TokenCache.SerializeMsalV3());
        var request = app.AcquireTokenInteractive(Connection.GraphScopes).WithUseEmbeddedWebView(false);
        request = email == null ? request.WithPrompt(Prompt.SelectAccount) : request.WithLoginHint(email);
        AuthenticationResult result;
        try { result = await request.ExecuteAsync(ct); }
        // Access was declined on Microsoft's page. Its answer has one of these two forms.
        catch (MsalException e) when (!ct.IsCancellationRequested && e.ErrorCode is MsalError.AccessDenied or MsalError.AuthenticationCanceledError)
        {
            throw new MailException("denied");
        }
        return (result.AccessToken, cache ?? throw new MailException("unauthorized"));
    }

    // The sync pump and searches call this. Problems come back as the engine's own error codes.
    public async Task<string> Token(Account account, CancellationToken ct)
    {
        if (account.Sample || account.Kind is not Provider provider) throw new MailException("wrongAccount");
        if (!Configured(provider)) throw new MailException("unavailable");
        var credential = await Task.Run(() => vault.Load(account.Id), ct).ConfigureAwait(false);
        try
        {
            if (provider == Provider.Graph) return await Mapped(() => MicrosoftSilent(account, credential, ct));
            var refresh = Encoding.UTF8.GetString(credential);
            var tokens = await mail.GoogleRefresh(Google, refresh, ct).ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            if (!string.IsNullOrEmpty(tokens.RefreshToken) && tokens.RefreshToken != refresh)
                vault.Renew(account.Id, credential, Encoding.UTF8.GetBytes(tokens.RefreshToken), ct);
            return tokens.AccessToken;
        }
        finally { CryptographicOperations.ZeroMemory(credential); }
    }

    private async Task<string> MicrosoftSilent(Account account, byte[] cache, CancellationToken ct)
    {
        var app = Microsoft();
        // MSAL can read and update its cache more than once in a request.
        var stored = cache;
        app.UserTokenCache.SetBeforeAccess(args => args.TokenCache.DeserializeMsalV3(stored));
        app.UserTokenCache.SetAfterAccess(args =>
        {
            if (!args.HasStateChanged || ct.IsCancellationRequested) return;
            var next = args.TokenCache.SerializeMsalV3();
            try
            {
                if (vault.Renew(account.Id, stored, [.. next], ct)) (stored, next) = (next, stored);
            }
            finally { CryptographicOperations.ZeroMemory(next); }
        });
        try
        {
            var user = (await app.GetAccountsAsync()).SingleOrDefault() ?? throw new MailException("unauthorized");
            var result = await app.AcquireTokenSilent(Connection.GraphScopes, user).ExecuteAsync(ct);
            ct.ThrowIfCancellationRequested();
            return result.AccessToken;
        }
        finally { CryptographicOperations.ZeroMemory(stored); }
    }

    private static async Task<T> Mapped<T>(Func<Task<T>> request)
    {
        try { return await request(); }
        catch (MsalClientException e) when (e.ErrorCode == MsalError.AuthenticationCanceledError) { throw new OperationCanceledException(); }
        catch (MsalServiceException e) when (e.StatusCode == (int)HttpStatusCode.TooManyRequests) { throw new MailException("rateLimited"); }
        catch (MsalServiceException e) when (e.StatusCode is 0 or >= 500) { throw new MailException("offline"); }
        catch (HttpRequestException) { throw new MailException("offline"); }
        catch (MsalException) { throw new MailException("unauthorized"); }
    }
}
