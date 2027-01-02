using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ProviderSearchTests
{
    private static readonly Account Gmail = new("a", "gmail", "a@example.org", "A", [], "", false);
    private static readonly Account Graph = new("b", "graph", "b@example.org", "B", [], "", false);

    internal static async Task Pages()
    {
        var first = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[],"more":true,"offline":false,"offlineAccounts":["a"],"incomplete":true,"version":1}}
            """);
        var last = Wire.Decode<MailPage>("""
            {"ok":true,"data":{"rows":[],"more":false,"offline":false,"incomplete":false,"version":3}}
            """);
        var mixed = last.WithEarlierCoverage(first);
        That(!mixed.Offline && mixed.IsOffline(Gmail.Id) && !mixed.IsOffline(Graph.Id) && mixed.Incomplete &&
            !mixed.More && mixed.Version == last.Version && mixed.Rows == last.Rows,
            "The last page retains earlier search gaps and only the disconnected mailbox");
        var appended = (first with { OfflineAccounts = ["a", "c"] }).WithEarlierCoverage(mixed);
        That(appended.OfflineAccounts!.SequenceEqual(["a", "c"]) && !appended.Offline &&
            !last.WithEarlierCoverage(null).Incomplete && !last.IsOffline(Gmail.Id),
            "Append combines mailbox IDs once and a fresh list clears the old scope");
        var offline = (last with { Offline = true, Incomplete = true }).WithEarlierCoverage(mixed);
        That(offline.IsOffline(Gmail.Id) && offline.IsOffline(Graph.Id) && offline.OfflineAccounts == null &&
            !first.WithEarlierCoverage(offline).IsOffline(Graph.Id),
            "Only an explicit outage covers every mailbox and a later mixed page can recover");

        const string query = "subject:\"June plans\" has:attachment";
        Account[] scope = [Gmail, Graph, Gmail with { Id = "c", Provider = "imap" },
            Gmail with { Id = "d", Provider = "pop3" }, Gmail with { Id = "e", Sample = true }];
        var progress = new ProviderSearch(query, scope);
        var calls = new List<string>();
        var refreshed = new List<int>();
        await using var mail = new Mail(new Script().On("remoteSearch", request =>
        {
            That(request.GetProperty("query").GetString() == query, "Keep the exact filter text across pages");
            var id = request.GetProperty("accountId").GetString()!;
            calls.Add(id);
            if (id == "a") return new { more = false, changed = 1, incomplete = true, limited = true };
            if (calls.Count == 2) return new { more = true, changed = 3, incomplete = true };
            if (calls.Count == 3) throw new MailException("offline");
            return new { more = false, changed = 0, incomplete = false };
        }));
        Task Advance(bool moreOnly) => progress.Advance(moreOnly,
            (account, text) => mail.RemoteSearch(account.Id, "synthetic", text, default), () => true,
            changed => { refreshed.Add(changed); return Task.CompletedTask; });

        await Advance(true);
        That(calls.Count == 0 && !progress.More, "A continuation cannot start a search");
        await Advance(false);
        That(calls.SequenceEqual(["a", "b"]) && progress.More && progress.Limited, "One page for each supported mailbox");
        await Advance(true);
        That(calls.SequenceEqual(["a", "b", "b"]) && progress.More && progress.Errors.Count() == 1,
            "A provider failure keeps the unfinished page available");
        await Advance(true);
        That(calls.SequenceEqual(["a", "b", "b", "b"]) && refreshed.SequenceEqual([1, 3, 0]),
            "Only the unfinished mailbox resumes and its empty final page refreshes the list");
        That(!progress.More && !progress.Pending && progress.Limited && progress.Incomplete && !progress.Errors.Any(),
            "Recover from the error without dropping the other mailbox’s limit");
    }

    internal static async Task ProtectedSignIn()
    {
        const string privateDetails = "private path";
        foreach (var error in new Exception[] { new IOException(privateDetails),
            new UnauthorizedAccessException(privateDetails),
            new System.Security.Cryptography.CryptographicException(privateDetails) })
        {
            var search = new ProviderSearch("quote", [Gmail, Graph]);
            var calls = new List<string>();
            var updates = 0;
            Task<SyncPage> Fetch(Account account, string text)
            {
                calls.Add(account.Id);
                if (calls.Count == 1) throw error;
                return Task.FromResult(new SyncPage(false, 1));
            }
            Task Refresh(int changed) { updates += changed; return Task.CompletedTask; }
            await search.Advance(false, Fetch, () => true, Refresh);
            That(updates == 1 && search.Pending && search.Errors.Single().StartsWith(Gmail.Email)
                 && !search.Errors.Single().Contains(privateDetails), "A locked sign-in only affects its own mailbox");
            await search.Advance(false, Fetch, () => true, Refresh);
            That(updates == 2 && !search.Pending && !search.Errors.Any() && calls.SequenceEqual(["a", "b", "a"]),
                "After the profile is available retry only that mailbox");
        }
    }

    internal static async Task RetryAndCancel()
    {
        var progress = new ProviderSearch("quote", [Gmail, Graph]);
        var calls = new List<string>();
        int updates = 0;
        Task Refresh(int changed) { updates++; return Task.CompletedTask; }
        Task<SyncPage> Fetch(Account account, string text)
        {
            calls.Add(account.Id);
            if (calls.Count == 1) throw new MailException("syncBusy");
            return Task.FromResult(new SyncPage(false, 0, Incomplete: true));
        }
        await progress.Advance(false, Fetch, () => true, Refresh);
        That(!progress.More && progress.Pending && updates == 1, "A first-page failure does not imply more results");
        await progress.Advance(false, Fetch, () => true, Refresh);
        That(calls.SequenceEqual(["a", "b", "a"]) && !progress.Pending && progress.Incomplete && !progress.Limited,
            "Enter retries the failed account and pending headers are distinct from a provider limit");

        That(progress.IncompleteAfter(null) && progress.IncompleteAfter(true) && !progress.IncompleteAfter(false),
            "A fresh list retires a temporary coverage warning after the body arrives");
        var stale = new ProviderSearch("old", [Gmail, Graph]);
        var response = new TaskCompletionSource<SyncPage>(TaskCreationOptions.RunContinuationsAsynchronously);
        bool current = true;
        var pending = stale.Advance(false, (_, _) => response.Task, () => current, Refresh);
        current = false;
        response.SetResult(new(true, 3, Limited: true));
        await pending;
        That(!stale.More && !stale.Limited && updates == 2, "A stale response cannot offer another page or refresh the list");
    }
}
