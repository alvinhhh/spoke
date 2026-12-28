using System.Net;
using Microsoft.Identity.Client;
using Microsoft.Identity.Client.Extensibility;

namespace Spoke.LocalSignIn;

internal static class Helper
{
    // Writes exactly one token or error, after at most one page for the browser.
    public static async Task Run(Stream input, Stream output, SignIn signIn)
    {
        var channel = new Channel(input, output);
        string code;
        try
        {
            using var limit = new CancellationTokenSource(signIn.RequestTime);
            Request? request;
            try { request = await channel.Read(Json.Default.Request, limit.Token); }
            catch (OperationCanceledException) { request = null; }
            if (request == null) throw new Failure("unavailable");
            await channel.Write(await signIn.Token(request, channel), Json.Default.Token);
            return;
        }
        catch (Failure e) { code = e.Code; }
        catch (IOException) { throw; }
        catch { code = "unavailable"; }
        await channel.Write(new Problem(code), Json.Default.Problem);
    }
}

internal sealed class SignIn(IMsalHttpClientFactory? http = null)
{
    public const string Redirect = "msauth.org.spoke.mail.mac://auth";
    private const string Authority = "https://login.microsoftonline.com/common";
    private const string Graph = "https://graph.microsoft.com/";
    private static readonly string[] Scopes = ["User.Read", "Mail.ReadWrite", "Mail.Send"];

    public TimeSpan BrowserTime { get; init; } = TimeSpan.FromMinutes(5);
    // For Microsoft's answers, before and after the browser, and for the app's request.
    public TimeSpan RequestTime { get; init; } = TimeSpan.FromMinutes(2);

    public async Task<Token> Token(Request request, Channel channel)
    {
        if (!Guid.TryParseExact(request.ClientId, "D", out var client) || client == Guid.Empty) throw new Failure("registration");
        // Half a credential must not turn into a sign-in page.
        if (request.Subject is null != request.Cache is null || request.Subject is "" || request.Cache is { Length: 0 })
            throw new Failure("unavailable");

        var app = PublicClientApplicationBuilder.Create(client.ToString("D")).WithAuthority(Authority).WithRedirectUri(Redirect)
            .WithLegacyCacheCompatibility(false).WithHttpClientFactory(http ?? new Http()).Build();
        var cache = request.Cache;
        app.UserTokenCache.SetBeforeAccess(args => { if (cache != null) args.TokenCache.DeserializeMsalV3(cache); });
        app.UserTokenCache.SetAfterAccess(args => { if (args.HasStateChanged) cache = args.TokenCache.SerializeMsalV3(); });

        var result = request.Subject is { } subject
            ? await Silent(app, subject, request.ForceRefresh) : await Interactive(app, request.Hint, channel);
        return Checked(result, request.Subject, cache);
    }

    private async Task<AuthenticationResult> Silent(IPublicClientApplication app, string subject, bool force)
    {
        using var limit = new CancellationTokenSource(RequestTime);
        try
        {
            var accounts = (await app.GetAccountsAsync()).ToList();
            if (accounts.Count == 0) throw new Failure("unauthorized");
            var matching = accounts.Where(a => a.HomeAccountId?.Identifier == subject).ToList();
            if (matching.Count != 1) throw new Failure("wrongAccount");
            return await app.AcquireTokenSilent(Scopes, matching[0]).WithForceRefresh(force).ExecuteAsync(limit.Token);
        }
        catch (Exception e) { throw Mapped(e); }
    }

    private async Task<AuthenticationResult> Interactive(IPublicClientApplication app, string? hint, Channel channel)
    {
        using var limit = new CancellationTokenSource(RequestTime);
        var browser = new Browser(channel, BrowserTime, () => limit.CancelAfter(Timeout.InfiniteTimeSpan), () => limit.CancelAfter(RequestTime));
        var request = app.AcquireTokenInteractive(Scopes).WithCustomWebUi(browser);
        // Without a prompt of its own, MSAL would ask for the account even when it is known.
        request = string.IsNullOrEmpty(hint) ? request.WithPrompt(Prompt.SelectAccount) : request.WithLoginHint(hint).WithPrompt(Prompt.NoPrompt);
        try { return await request.ExecuteAsync(limit.Token); }
        catch (Exception e) { throw browser.Failure ?? Mapped(e); }
    }

    private static Token Checked(AuthenticationResult result, string? expected, byte[]? cache)
    {
        var subject = result.Account?.HomeAccountId?.Identifier;
        if (string.IsNullOrEmpty(subject) || expected != null && subject != expected) throw new Failure("wrongAccount");
        var granted = result.Scopes.Select(s => s.StartsWith(Graph, StringComparison.OrdinalIgnoreCase) ? s[Graph.Length..] : s)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        if (!Scopes.All(granted.Contains)) throw new Failure("denied");
        if (string.IsNullOrEmpty(result.AccessToken) || result.ExpiresOn <= DateTimeOffset.UtcNow || cache == null)
            throw new Failure("unauthorized");
        return new(result.AccessToken, subject, result.ExpiresOn.ToUnixTimeSeconds(), cache);
    }

    internal static Failure Mapped(Exception e)
    {
        if (e is Failure known) return known;
        for (var cause = e; cause != null; cause = cause.InnerException)
            if (cause is HttpRequestException or OperationCanceledException) return new("offline");
        if (e is not MsalException problem) return new("unavailable");
        var status = (HttpStatusCode)((e as MsalServiceException)?.StatusCode ?? 0);
        if (status == HttpStatusCode.TooManyRequests) return new("rateLimited");
        // An answer about the account or the registration says more than its HTTP status.
        switch (problem.ErrorCode)
        {
            // Microsoft's page reports both its Cancel button and refused access this way. A closed window never gets here.
            case MsalError.AccessDenied or MsalError.AuthenticationCanceledError or "consent_required": return new("denied");
            case MsalError.UnauthorizedClient or MsalError.InvalidClient or "invalid_scope" or "invalid_resource" or "unsupported_response_type":
                return new("registration");
            case MsalError.RequestTimeout: return new("offline");
            case MsalError.RequestThrottled: return new("rateLimited");
            case "temporarily_unavailable" or "server_error": return new("offline");
        }
        if (e is MsalUiRequiredException required)
            return new(required.Classification == UiRequiredExceptionClassification.ConsentRequired ? "denied" : "unauthorized");
        return new(status switch
        {
            HttpStatusCode.RequestTimeout or >= HttpStatusCode.InternalServerError => "offline",
            HttpStatusCode.BadRequest or HttpStatusCode.Unauthorized or 0 => "unauthorized",
            _ => "unavailable"
        });
    }

    private sealed class Http : IMsalHttpClientFactory
    {
        private readonly HttpClient client = new(new SocketsHttpHandler { AllowAutoRedirect = false, UseCookies = false })
        {
            Timeout = TimeSpan.FromSeconds(30),
            MaxResponseContentBufferSize = Channel.Limit
        };
        public HttpClient GetHttpClient() => client;
    }
}

// The app shows the page and returns the address it ended on.
internal sealed class Browser(Channel channel, TimeSpan time, Action opened, Action closed) : ICustomWebUi
{
    // MSAL may wrap what is thrown here.
    public Failure? Failure { get; private set; }

    public async Task<Uri> AcquireAuthorizationCodeAsync(Uri page, Uri redirect, CancellationToken ct)
    {
        try
        {
            var state = Single(page.Query, "state");
            if (string.IsNullOrEmpty(state)) throw new Failure("unavailable");
            opened();
            Answer? answer;
            using (var limit = CancellationTokenSource.CreateLinkedTokenSource(ct))
            {
                limit.CancelAfter(time);
                await channel.Write(new Browse(page.AbsoluteUri), Json.Default.Browse);
                try { answer = await channel.Read(Json.Default.Answer, limit.Token); }
                catch (OperationCanceledException) { throw new Failure("signInTimeout"); }
            }
            closed();
            // The app closes stdin when the person closes the window.
            if (answer == null) throw new Failure("cancelled");
            return Checked(answer.Callback, state) ?? throw new Failure("unauthorized");
        }
        catch (Failure e)
        {
            Failure = e;
            throw;
        }
    }

    // The callback reduced to the registered address and its query, or null when it does not answer this page.
    internal static Uri? Checked(string callback, string state)
    {
        if (!Uri.TryCreate(callback, UriKind.Absolute, out var uri)) return null;
        var expected = new Uri(SignIn.Redirect);
        if (uri.Scheme != expected.Scheme || uri.Host != expected.Host || !uri.IsDefaultPort || uri.UserInfo != "" ||
            uri.AbsolutePath is not ("" or "/") || uri.Fragment is not ("" or "#")) return null;
        if (Single(uri.Query, "state") != state) return null;
        var code = Single(uri.Query, "code");
        var error = Single(uri.Query, "error");
        if (code is null == error is null || (code ?? error) == "") return null;
        return new Uri(SignIn.Redirect + uri.Query);
    }

    // Null when the name is missing. An empty value when it is repeated, which no caller accepts.
    private static string? Single(string query, string name)
    {
        string? found = null;
        foreach (var part in query.TrimStart('?').Split('&'))
        {
            var pair = part.Split('=', 2);
            if (Uri.UnescapeDataString(pair[0].Replace('+', ' ')) != name) continue;
            if (found != null) return "";
            found = pair.Length == 2 ? Uri.UnescapeDataString(pair[1].Replace('+', ' ')) : "";
        }
        return found;
    }
}
