using System.IO.Pipelines;
using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Identity.Client;
using Spoke.LocalSignIn;

const string client = "11111111-2222-3333-4444-555555555555", user = "00000000-0000-0000-0000-0000000000aa", tenant = "00000000-0000-0000-0000-0000000000bb";
const string subject = user + "." + tenant, redirect = SignIn.Redirect;
var checks = 0;

void That(bool ok, string name)
{
    checks++;
    if (!ok) throw new InvalidOperationException("Failed: " + name);
}

static string Quote(string text) => "\"" + JsonEncodedText.Encode(text) + "\"";
static string Interactive(string? hint = null) =>
    $$"""{"clientId":"{{client}}"{{(hint == null ? "" : ",\"hint\":" + Quote(hint))}},"forceRefresh":false}""";
static string Silent(string cache, string subject, bool force = false) =>
    $$"""{"clientId":"{{client}}","subject":{{Quote(subject)}},"cache":"{{cache}}","forceRefresh":{{(force ? "true" : "false")}}}""";

// Runs one request. The browser gets the page's query and returns the callback line, or null to close stdin.
static async Task<(JsonElement Result, Uri? Page)> Ask(string request, Server server, Func<Dictionary<string, string>, string?>? browser = null,
    TimeSpan? time = null)
{
    var stdin = new Pipe();
    var stdout = new Pipe();
    using var output = stdout.Writer.AsStream();
    var run = Helper.Run(stdin.Reader.AsStream(), output, new SignIn(server)
    {
        BrowserTime = time ?? TimeSpan.FromSeconds(20), RequestTime = TimeSpan.FromSeconds(20)
    });
    async Task Send(string line) { await stdin.Writer.WriteAsync(Encoding.UTF8.GetBytes(line)); }
    using var lines = new StreamReader(stdout.Reader.AsStream());
    async Task<JsonElement> Line() => JsonDocument.Parse(await lines.ReadLineAsync() ?? throw new InvalidOperationException("No line")).RootElement;

    await Send(request + "\n");
    Uri? page = null;
    var line = await Line();
    if (line.TryGetProperty("url", out var url))
    {
        page = new Uri(url.GetString()!);
        if (time == null)
        {
            var answer = browser!(Query(page.Query));
            if (answer == null) await stdin.Writer.CompleteAsync(); else await Send(answer + "\n");
        }
        line = await Line();
    }
    await run;
    await stdout.Writer.CompleteAsync();
    if (await lines.ReadLineAsync() != null) throw new InvalidOperationException("More than one result");
    return (line, page);
}

static Dictionary<string, string> Query(string query) => query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries).Select(p => p.Split('=', 2))
    .ToDictionary(p => Uri.UnescapeDataString(p[0]), p => Uri.UnescapeDataString(p[1].Replace('+', ' ')));
static string Callback(string uri) => "{\"callback\":" + Quote(uri) + "}";
static string Error(JsonElement line) => line.EnumerateObject().Count() == 1 ? line.GetProperty("error").GetString()! : "none";

// A sign-in, its page and its code exchange.
var server = new Server();
var challenge = "";
var (signedIn, page) = await Ask(Interactive(), server, query =>
{
    challenge = query["code_challenge"];
    return Callback($"{redirect}?code=synthetic-code&state={Uri.EscapeDataString(query["state"])}");
});
var sent = Query(page!.Query);
That(page.GetLeftPart(UriPartial.Path) == "https://login.microsoftonline.com/common/oauth2/v2.0/authorize", "Fixed authority");
That(sent["client_id"] == client && sent["redirect_uri"] == redirect && sent["response_type"] == "code", "Page names this client and callback");
That(sent["code_challenge_method"] == "S256" && sent["prompt"] == "select_account" && !sent.ContainsKey("login_hint"), "PKCE and account choice");
That(sent["scope"].Split(' ').Order().SequenceEqual(new[] { "Mail.ReadWrite", "Mail.Send", "User.Read", "offline_access", "openid", "profile" }.Order(StringComparer.CurrentCulture)), "Scopes: " + sent["scope"]);
var exchange = server.Tokens.Single();
That(exchange["code"] == "synthetic-code" && exchange["redirect_uri"] == redirect && exchange["grant_type"] == "authorization_code", "Code exchange");
var verifier = Convert.ToBase64String(SHA256.HashData(Encoding.ASCII.GetBytes(exchange["code_verifier"]))).TrimEnd('=').Replace('+', '-').Replace('/', '_');
That(verifier == challenge && !exchange.ContainsKey("client_secret"), "Verifier matches the page, and no secret");
That(signedIn.EnumerateObject().Select(p => p.Name).SequenceEqual(["accessToken", "subject", "expiresAt", "cache"]), "Token fields");
That(signedIn.GetProperty("accessToken").GetString() == "synthetic-access-1" && signedIn.GetProperty("subject").GetString() == subject, "Token and subject");
var left = signedIn.GetProperty("expiresAt").GetInt64() - DateTimeOffset.UtcNow.ToUnixTimeSeconds();
That(left is > 3500 and <= 3600, "Expiry in Unix seconds");
var cache = signedIn.GetProperty("cache").GetString()!;

// A known address goes to the page, which then asks for nothing more than it must.
(_, page) = await Ask(Interactive("one+tag@example.com"), new Server(), query => Callback($"{redirect}/?state={query["state"]}&code=synthetic-code#"));
sent = Query(page!.Query);
That(sent["login_hint"] == "one+tag@example.com" && !sent.ContainsKey("prompt"), "Hint without account choice");

// Renewal in a new process.
server = new Server();
var (kept, noPage) = await Ask(Silent(cache, subject), server);
That(noPage == null && server.Tokens.Count == 0 && kept.GetProperty("accessToken").GetString() == "synthetic-access-1", "Cached token without a request");
That(kept.GetProperty("cache").GetString() is { Length: > 0 }, "A cached answer still returns the cache");
server = new Server { Number = 2 };
var (renewed, _) = await Ask(Silent(cache, subject, force: true), server);
That(server.Tokens.Single()["refresh_token"] == "synthetic-refresh-1" && renewed.GetProperty("accessToken").GetString() == "synthetic-access-2", "Forced renewal");
server = new Server { Number = 3 };
var (again, _) = await Ask(Silent(renewed.GetProperty("cache").GetString()!, subject, force: true), server);
That(server.Tokens.Single()["refresh_token"] == "synthetic-refresh-2" && again.GetProperty("subject").GetString() == subject, "The new cache holds the new refresh token");

// Refused before any request.
async Task Refused(string request, string code, string name)
{
    var none = new Server();
    var (line, shown) = await Ask(request, none);
    That(Error(line) == code && shown == null && none.Requests == 0, name + ": " + line.GetRawText());
}
await Refused(Silent(cache, "someone-else"), "wrongAccount", "Another subject");
await Refused(Silent(Convert.ToBase64String("{}"u8), subject), "unauthorized", "Empty cache");
await Refused(Silent(Convert.ToBase64String("not a cache"u8), subject), "unauthorized", "Damaged cache");
await Refused(Silent("*", subject), "unavailable", "Cache that is not Base64");
await Refused($$"""{"clientId":"{{client}}","subject":"x","forceRefresh":false}""", "unavailable", "Subject without cache");
await Refused($$"""{"clientId":"{{client}}","cache":"e30=","forceRefresh":false}""", "unavailable", "Cache without subject");
await Refused("""{"clientId":"client","forceRefresh":false}""", "registration", "Client that is not a UUID");
await Refused($$"""{"clientId":"{{Guid.Empty}}","forceRefresh":false}""", "registration", "Empty client");
await Refused($$"""{"clientId":"{{client}}"}""", "unavailable", "Missing field");
await Refused($$"""{"clientId":"{{client}}","forceRefresh":false,"more":1}""", "unavailable", "Unknown field");
await Refused($$"""{"clientId":"{{client}}","clientId":"{{client}}","forceRefresh":false}""", "unavailable", "Repeated field");
await Refused("null", "unavailable", "No request");
await Refused("{", "unavailable", "Broken JSON");

// Callbacks that do not answer the page never reach the token endpoint.
foreach (var (name, make) in new (string, Func<string, string>)[]
{
    ("Scheme", s => $"https://auth?code=c&state={s}"),
    ("Host", s => $"msauth.org.spoke.mail.mac://other?code=c&state={s}"),
    ("Port", s => $"{redirect}:1?code=c&state={s}"),
    ("User", s => $"msauth.org.spoke.mail.mac://me@auth?code=c&state={s}"),
    ("Path", s => $"{redirect}/more?code=c&state={s}"),
    ("Fragment", s => $"{redirect}?code=c&state={s}#x"),
    ("Changed state", s => $"{redirect}?code=c&state={s}x"),
    ("No state", _ => $"{redirect}?code=c"),
    ("Repeated state", s => $"{redirect}?code=c&state={s}&state={s}"),
    ("Encoded repeated state", s => $"{redirect}?code=c&state={s}&%73tate=x"),
    ("Repeated code", s => $"{redirect}?code=c&code=d&state={s}"),
    ("Code and error", s => $"{redirect}?code=c&error=access_denied&state={s}"),
    ("Neither", s => $"{redirect}?state={s}"),
    ("Error without state", _ => $"{redirect}?error=access_denied"),
    ("Relative", s => $"?code=c&state={s}")
})
{
    server = new Server();
    var (line, _) = await Ask(Interactive(), server, query => Callback(make(Uri.EscapeDataString(query["state"]))));
    That(Error(line) == "unauthorized" && server.Tokens.Count == 0, name + ": " + line.GetRawText());
}

async Task Answered(string code, string name, Func<Dictionary<string, string>, string?> browser, TimeSpan? time = null)
{
    server = new Server();
    var (line, _) = await Ask(Interactive(), server, browser, time);
    That(Error(line) == code && server.Tokens.Count == 0, name + ": " + line.GetRawText());
}
await Answered("cancelled", "Closed window", _ => null);
await Answered("unavailable", "Broken callback line", _ => "{");
await Answered("signInTimeout", "Unanswered page", _ => null, TimeSpan.FromMilliseconds(50));
await Answered("denied", "Refused access", q => Callback($"{redirect}?error=access_denied&error_description=private&state={q["state"]}"));
await Answered("denied", "Cancel on the page", q => Callback($"{redirect}?error=access_denied&error_subcode=cancel&state={q["state"]}"));
await Answered("registration", "Client that may not sign in", q => Callback($"{redirect}?error=unauthorized_client&state={q["state"]}"));
await Answered("offline", "Microsoft out of order", q => Callback($"{redirect}?error=server_error&state={q["state"]}"));

// Failures of the token endpoint. The answer's own text stays here. MSAL remembers a refusal for the rest of the process,
// so each case has an account and a refresh token of its own.
var people = 0;
async Task<JsonElement> Renew(Server server)
{
    server.User = $"00000000-0000-0000-0001-{++people:D12}";
    var (first, _) = await Ask(Interactive(), new Server { User = server.User, Number = 100 + people }, q => Callback($"{redirect}?code=c&state={q["state"]}"));
    var (line, _) = await Ask(Silent(first.GetProperty("cache").GetString()!, first.GetProperty("subject").GetString()!, force: true), server);
    return line;
}
async Task Failed(string code, string name, Server failing)
{
    var line = await Renew(failing);
    That(Error(line) == code && failing.Tokens.Count > 0, name + ": " + line.GetRawText());
}
static Server Fails(int status, string error, string more = "") =>
    new() { Status = (HttpStatusCode)status, Body = $$"""{"error":"{{error}}","error_description":"AADSTS0: private one@example.com"{{more}}}""" };
await Failed("denied", "Missing consent", Fails(400, "invalid_grant", ",\"suberror\":\"consent_required\""));
await Failed("unauthorized", "Ended sign-in", Fails(400, "invalid_grant"));
await Failed("registration", "Unknown client", Fails(400, "unauthorized_client"));
await Failed("registration", "Client that needs a secret", Fails(401, "invalid_client"));
await Failed("unavailable", "Unexpected service response", Fails(403, "service_blocked"));
await Failed("rateLimited", "Rate limit", Fails(429, "temporarily_unavailable"));
await Failed("offline", "Server error", Fails(503, "temporarily_unavailable"));
await Failed("offline", "No network", new Server { Down = true });
await Failed("denied", "Fewer permissions than asked", new Server { Scope = "User.Read Mail.ReadWrite" });
var full = await Renew(new Server { Scope = "https://graph.microsoft.com/User.Read https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/mail.send" });
That(full.TryGetProperty("accessToken", out _), "Permissions with their resource");
That(!new Request { ClientId = client, ForceRefresh = false, Hint = "private" }.ToString().Contains("private")
    && !new Token("private", "private", 0, []).ToString().Contains("private")
    && !new Browse("private").ToString().Contains("private")
    && !new Answer { Callback = "private" }.ToString().Contains("private"), "Diagnostics redact sign-in material");

// Lines and their limit.
async Task<string> Raw(byte[] input)
{
    using var output = new MemoryStream();
    await Helper.Run(new MemoryStream(input), output, new SignIn(new Server()));
    return Encoding.UTF8.GetString(output.ToArray());
}
var padded = Encoding.UTF8.GetBytes("{\"clientId\":\"x\",\"forceRefresh\":false" + new string(' ', Channel.Limit));
padded[Channel.Limit - 2] = (byte)'}';
padded[Channel.Limit - 1] = (byte)'\n';
That(await Raw(padded[..Channel.Limit]) == "{\"error\":\"registration\"}\n", "A line of 1 MiB");
padded[Channel.Limit - 1] = (byte)' ';
padded[Channel.Limit] = (byte)'\n';
That(await Raw(padded) == "{\"error\":\"unavailable\"}\n", "A longer line");
That(await Raw(Encoding.UTF8.GetBytes(Interactive())) == "{\"error\":\"unavailable\"}\n", "A line without its end");
That(await Raw([]) == "{\"error\":\"unavailable\"}\n", "No line");

Console.WriteLine($"{checks} local sign-in checks passed.");

// Stands in for login.microsoftonline.com. Any other address fails.
internal sealed class Server : HttpMessageHandler, IMsalHttpClientFactory
{
    public int Number = 1, Requests;
    public HttpStatusCode Status = HttpStatusCode.OK;
    public string? Body;
    public string User = "00000000-0000-0000-0000-0000000000aa";
    public string Scope = "User.Read Mail.ReadWrite Mail.Send openid profile";
    public bool Down;
    public List<Dictionary<string, string>> Tokens { get; } = [];

    public HttpClient GetHttpClient() => new(this, disposeHandler: false);

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
    {
        Requests++;
        var uri = request.RequestUri!;
        if (uri.Scheme != "https" || uri.Host != "login.microsoftonline.com") throw new InvalidOperationException("Unexpected address " + uri);
        if (uri.AbsolutePath == "/common/discovery/instance")
            return Json(HttpStatusCode.OK, """{"tenant_discovery_endpoint":"https://login.microsoftonline.com/common/v2.0/.well-known/openid-configuration","api-version":"1.1","metadata":[{"preferred_network":"login.microsoftonline.com","preferred_cache":"login.windows.net","aliases":["login.microsoftonline.com","login.windows.net"]}]}""");
        if (!uri.AbsolutePath.EndsWith("/oauth2/v2.0/token", StringComparison.Ordinal)) throw new InvalidOperationException("Unexpected address " + uri);
        Tokens.Add((await request.Content!.ReadAsStringAsync(ct)).Split('&').Select(p => p.Split('=', 2))
            .ToDictionary(p => Uri.UnescapeDataString(p[0]), p => Uri.UnescapeDataString(p[1].Replace('+', ' '))));
        if (Down) throw new HttpRequestException("private");
        const string tenant = "00000000-0000-0000-0000-0000000000bb";
        var id = Part("""{"alg":"none"}""") + "." + Part($$"""{"oid":"{{User}}","sub":"s","tid":"{{tenant}}","preferred_username":"one@example.com","iss":"https://login.microsoftonline.com/{{tenant}}/v2.0"}""") + ".";
        return Json(Status, Body ?? $$"""{"token_type":"Bearer","scope":"{{Scope}}","expires_in":3600,"access_token":"synthetic-access-{{Number}}","refresh_token":"synthetic-refresh-{{Number}}","id_token":"{{id}}","client_info":"{{Part($$"""{"uid":"{{User}}","utid":"{{tenant}}"}""")}}"}""");
    }

    private static HttpResponseMessage Json(HttpStatusCode status, string body) =>
        new(status) { Content = new StringContent(body, Encoding.UTF8, "application/json") };
    private static string Part(string text) => Convert.ToBase64String(Encoding.UTF8.GetBytes(text)).TrimEnd('=').Replace('+', '-').Replace('/', '_');
}
