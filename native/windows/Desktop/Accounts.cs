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

    public static bool Configured(Provider provider) => provider == Provider.Gmail
        ? Google.EndsWith(".apps.googleusercontent.com", StringComparison.Ordinal) && Google.Contains('-')
        : Guid.TryParse(MicrosoftId, out var id) && id != Guid.Empty;

    private static IPublicClientApplication Microsoft() => PublicClientApplicationBuilder.Create(MicrosoftId)
        .WithAuthority(AzureCloudInstance.AzurePublic, AadAuthorityAudience.AzureAdAndPersonalMicrosoftAccount)
        .WithRedirectUri("http://localhost").Build();

    // The time limit covers only the browser. Connecting afterwards ends on its own.
    public async Task<Account> SignIn(Provider provider, Account? expected, CancellationToken ct)
    {
        if (!Configured(provider)) throw new MailException("unavailable");
        string token;
        byte[] credential;
        using (var browser = CancellationTokenSource.CreateLinkedTokenSource(ct))
        {
            browser.CancelAfter(BrowserTime);
            (token, credential) = await (provider == Provider.Gmail
                ? GoogleBrowser(browser.Token) : Mapped(() => MicrosoftBrowser(expected?.Email, browser.Token)));
        }
        try
        {
            return await Connection.Commit(mail, provider, token, expected?.Id, id => vault.Save(id, [.. credential], ct), ct);
        }
        finally { CryptographicOperations.ZeroMemory(credential); }
    }

    private async Task<(string Token, byte[] Credential)> GoogleBrowser(CancellationToken ct)
    {
        var flow = await mail.GoogleStart(Google, ct);
        var url = new Uri(flow.Url);
        if (url.Scheme != Uri.UriSchemeHttps || url.Host != "accounts.google.com" || !url.IsDefaultPort) throw new MailException("unauthorized");
        Process.Start(new ProcessStartInfo(url.AbsoluteUri) { UseShellExecute = true });
        var tokens = await mail.GoogleFinish(flow.Session, ct);
        if (string.IsNullOrEmpty(tokens.RefreshToken)) throw new MailException("unauthorized");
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
        var result = await request.ExecuteAsync(ct);
        return (result.AccessToken, cache ?? throw new MailException("unauthorized"));
    }

    // The sync pump and searches call this. Problems come back as the engine's own error codes.
    public async Task<string> Token(Account account, CancellationToken ct)
    {
        var provider = (account.Sample, account.Provider) switch
        {
            (false, "gmail") => Provider.Gmail, (false, "graph") => Provider.Graph, _ => throw new MailException("wrongAccount")
        };
        if (!Configured(provider)) throw new MailException("unavailable");
        var credential = await Task.Run(() => vault.Load(account.Id), ct);
        try
        {
            if (provider == Provider.Graph) return await Mapped(() => MicrosoftSilent(account, credential, ct));
            var tokens = await mail.GoogleRefresh(Google, Encoding.UTF8.GetString(credential), ct);
            if (!string.IsNullOrEmpty(tokens.RefreshToken)) vault.Save(account.Id, Encoding.UTF8.GetBytes(tokens.RefreshToken), ct);
            return tokens.AccessToken;
        }
        finally { CryptographicOperations.ZeroMemory(credential); }
    }

    private async Task<string> MicrosoftSilent(Account account, byte[] cache, CancellationToken ct)
    {
        var app = Microsoft();
        app.UserTokenCache.SetBeforeAccess(args => args.TokenCache.DeserializeMsalV3(cache));
        app.UserTokenCache.SetAfterAccess(args =>
        {
            if (args.HasStateChanged && !ct.IsCancellationRequested) vault.Save(account.Id, args.TokenCache.SerializeMsalV3(), ct);
        });
        var user = (await app.GetAccountsAsync()).SingleOrDefault() ?? throw new MailException("unauthorized");
        var result = await app.AcquireTokenSilent(Connection.GraphScopes, user).ExecuteAsync(ct);
        ct.ThrowIfCancellationRequested();
        return result.AccessToken;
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
