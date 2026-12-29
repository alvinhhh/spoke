using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace Spoke;

// Per-user files. The desktop app supplies Windows DPAPI. The contract tests supply a stand-in cipher.
public sealed class Vault(string root, Func<byte[], byte[], byte[]> protect, Func<byte[], byte[], byte[]> unprotect)
{
    private readonly Lock credentials = new();
    private static string AccountHash(string id) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(id)));
    private string Credential(string id) => Path.Combine(root, AccountHash(id) + ".dpapi");
    private static byte[] Purpose(string path) => Encoding.UTF8.GetBytes(Path.GetFileName(path));

    private void Write(string path, byte[] bytes, bool replace)
    {
        Directory.CreateDirectory(root);
        var temp = path + "." + Guid.NewGuid().ToString("N");
        try
        {
            using (var file = new FileStream(temp, FileMode.CreateNew, FileAccess.Write))
            {
                file.Write(protect(bytes, Purpose(path)));
                file.Flush(flushToDisk: true);
            }
            File.Move(temp, path, replace);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(bytes);
            File.Delete(temp);
        }
    }

    private byte[] Read(string path) => unprotect(File.ReadAllBytes(path), Purpose(path));

    public async Task<Mail> Open(bool sample)
    {
        Directory.CreateDirectory(root);
        var directory = Path.Combine(root, sample ? "sample" : "mail");
        var keyFile = directory + ".dpapi";
        if (!File.Exists(keyFile))
        {
            // Mail without its key cannot be read again. Leave it for the user to restore the key.
            if (Directory.Exists(directory) && Directory.EnumerateFileSystemEntries(directory).Any())
                throw new MailException("storage");
            Write(keyFile, RandomNumberGenerator.GetBytes(32), false);
        }
        Directory.CreateDirectory(directory);
        var key = Read(keyFile);
        try { return await Mail.Open(directory, key, sample); }
        finally { CryptographicOperations.ZeroMemory(key); }
    }

    // Removal cancels pending work before it calls Forget. The check under the lock keeps a late refresh
    // from writing the credential back.
    public void Save(string id, byte[] bytes, CancellationToken ct)
    {
        lock (credentials)
        {
            ct.ThrowIfCancellationRequested();
            Write(Credential(id), bytes, true);
        }
    }

    // A browser sign-in or another refresh may have finished while the provider was responding.
    public bool Renew(string id, ReadOnlySpan<byte> previous, byte[] bytes, CancellationToken ct)
    {
        lock (credentials)
        {
            byte[]? current = null;
            try
            {
                ct.ThrowIfCancellationRequested();
                var path = Credential(id);
                if (!File.Exists(path)) return false;
                current = Read(path);
                if (!CryptographicOperations.FixedTimeEquals(current, previous)) return false;
                ct.ThrowIfCancellationRequested();
                Write(path, bytes, true);
                return true;
            }
            finally
            {
                CryptographicOperations.ZeroMemory(current);
                CryptographicOperations.ZeroMemory(bytes);
            }
        }
    }

    public byte[] Load(string id)
    {
        lock (credentials)
        {
            var path = Credential(id);
            return File.Exists(path) ? Read(path) : throw new MailException("unauthorized");
        }
    }

    public void Forget(string id)
    {
        lock (credentials)
        {
            ForgetEndpoint(id);
            EndEndpointChange(id);
            ForgetSignIn(id);
        }
    }

    internal void ForgetSignIn(string id)
    {
        lock (credentials)
        {
            try { File.Delete(Credential(id)); }
            finally { File.Delete(TrackingFile(id)); }
        }
    }

    // Only connected mail owns these two names, so they also show whose model keys can go. Those of a
    // sample mailbox share the directory. The sign-in goes last, to find the rest again after an interruption.
    internal void ForgetOrphans(Account[] accounts)
    {
        var live = accounts.Select(a => AccountHash(a.Id)).ToHashSet(StringComparer.Ordinal);
        lock (credentials)
        {
            foreach (var file in Directory.EnumerateFiles(root))
            {
                var name = Path.GetFileName(file);
                if (name.Length <= 64 || name[64..] is not (".dpapi" or ".dpapi.inbox") ||
                    name.AsSpan(0, 64).IndexOfAnyExcept("0123456789ABCDEF") >= 0 || live.Contains(name[..64])) continue;
                try
                {
                    foreach (var model in Directory.EnumerateFiles(root, name[..64] + ".dpapi.model*")) File.Delete(model);
                    File.Delete(file);
                }
                catch (Exception e) when (e is IOException or UnauthorizedAccessException) { } // Retry on next open.
            }
        }
    }

    // Keep the opaque generation and destination in the DPAPI purpose as well as in the lookup.
    private string EndpointFile(string id, string endpointId) => Credential(id) + ".model." +
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(endpointId)));

    // The endpoint ID does not change when a key is rotated. Keep a durable marker across the
    // engine save and vault write so an interrupted rotation cannot revive the previous key.
    private string EndpointChange(string id) => Credential(id) + ".model-changing";

    internal void BeginEndpointChange(string id)
    {
        lock (credentials)
        {
            Directory.CreateDirectory(root);
            using var marker = new FileStream(EndpointChange(id), FileMode.CreateNew, FileAccess.Write);
            marker.WriteByte(1);
            marker.Flush(flushToDisk: true);
        }
    }

    internal void EndEndpointChange(string id)
    {
        lock (credentials) File.Delete(EndpointChange(id));
    }

    internal bool EndpointChangePending(string id)
    {
        // File.Exists would treat a permission error as absence.
        try { _ = File.GetAttributes(EndpointChange(id)); return true; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
    }

    internal byte[]? EndpointKey(string id, string endpointId)
    {
        lock (credentials)
        {
            if (EndpointChangePending(id)) throw new MailException("storage");
            var path = EndpointFile(id, endpointId);
            return File.Exists(path) ? Read(path) : null;
        }
    }

    internal void StoreEndpoint(string id, string endpointId, byte[] key)
    {
        lock (credentials) Write(EndpointFile(id, endpointId), key, true);
    }

    // Also clear any orphaned entry after a previous interrupted change or mailbox removal.
    internal void ForgetEndpoint(string id, string? keep = null)
    {
        lock (credentials)
        {
            if (!Directory.Exists(root)) return;
            string? retain = keep == null ? null : EndpointFile(id, keep);
            foreach (var file in Directory.EnumerateFiles(root, Path.GetFileName(Credential(id)) + ".model.*"))
                if (file != retain) File.Delete(file);
        }
    }

    // A protected opt-in lets the next session skip status requests for other connected mailboxes.
    // Progress and the actual enabled setting belong to the mailbox.
    private string TrackingFile(string id) => Credential(id) + ".inbox";
    public bool TracksInbox(Account account)
    {
        if (account.Sample) return true;
        var path = TrackingFile(account.Id);
        try { return File.Exists(path) && Read(path) is [1]; }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or CryptographicException) { return false; }
    }

    public void RememberTracking(Account account, bool enabled)
    {
        if (account.Sample) return;
        lock (credentials)
        {
            if (enabled)
            {
                if (!TracksInbox(account)) Write(TrackingFile(account.Id), [1], true);
            }
            else File.Delete(TrackingFile(account.Id));
        }
    }

    private string AppearanceFile => Path.Combine(root, "appearance.dpapi");
    public void SaveAppearance(Appearance look) => Write(AppearanceFile, JsonSerializer.SerializeToUtf8Bytes(look), true);
    // Only how the window looks. An unreadable file means the default look and must not keep mail from opening.
    public Appearance LoadAppearance()
    {
        try { return File.Exists(AppearanceFile) ? JsonSerializer.Deserialize<Appearance>(Read(AppearanceFile)) ?? new() : new(); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or CryptographicException or JsonException) { return new(); }
    }
}

public enum InboxLayout { SingleLine, PreviewBelow, Stacked }

// Use the width available for mail after margins and Windows text scaling.
public sealed record Appearance(bool ReadingPane = false, double ListShare = 0.36, bool Compact = false, bool ShowShortcuts = false)
{
    public bool ShowMailboxes { get; init; } = true;
    public bool ShowContext { get; init; } = true;
    public bool MarkReadWhenOpened { get; init; } = true;

    // How long a message sent now waits for Undo. Anything else in the file counts as the default.
    public const int DefaultUndoSeconds = 10;
    public static IReadOnlyList<int> UndoChoices { get; } = [5, DefaultUndoSeconds, 20, 30];
    public int UndoSeconds { get; init => field = UndoChoices.Contains(value) ? value : DefaultUndoSeconds; } = DefaultUndoSeconds;

    public InboxLayout Layout(double width) => width switch
    {
        < 640 => InboxLayout.Stacked,
        < 720 when Compact => InboxLayout.Stacked,
        < 900 when !Compact => InboxLayout.PreviewBelow,
        _ => InboxLayout.SingleLine
    };
}

public sealed record Session(Mail Mail, Account[] Accounts, bool Sample)
{
    // Finishes opening the next store before the caller gives up the current one, so a failed switch changes nothing.
    public static async Task<Session> Open(Vault vault, bool sample) =>
        await Open(vault, sample, await Task.Run(() => vault.Open(sample)));

    internal static bool Valid(Account[] accounts, bool sample) =>
        accounts.All(a => a != null && a.Sample == sample && !string.IsNullOrWhiteSpace(a.Id)) &&
        accounts.DistinctBy(a => a.Id).Count() == accounts.Length;

    internal static async Task<Session> Open(Vault vault, bool sample, Mail mail)
    {
        try
        {
            var accounts = sample ? await mail.Sample() : await mail.Accounts();
            if (!Valid(accounts, sample)) throw new MailException("wrongAccount");
            if (!sample)
            {
                // Rust owns mail.lock exclusively. Finish before publishing the handle to
                // sign-in, while no other process or window can register a mailbox.
                try { await Task.Run(() => vault.ForgetOrphans(accounts)); }
                catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
            }
            foreach (var account in accounts)
            {
                // An inaccessible model key must not prevent reading mail. A pending rotation
                // still blocks key reads, and cleanup will run again on the next open.
                try { await mail.Models(account, vault).Reconcile(); }
                catch (Exception e) when (e is IOException or UnauthorizedAccessException or MailException) { }
            }
            return new(mail, accounts, sample);
        }
        catch
        {
            await mail.DisposeAsync();
            throw;
        }
    }
}

public sealed partial class Mail
{
    // A new sign-in can reuse a removed ID. Keep its registration and credential
    // write together, outside the interval between removal and vault cleanup.
    internal readonly SemaphoreSlim accountChanges = new(1);

    public async Task RemoveConnected(Account account, Vault vault, Action stopRefresh, Func<Task> reload, bool discardUnsent = false)
    {
        if (account.Sample || string.IsNullOrWhiteSpace(account.Id)) throw new MailException("wrongAccount");
        await accountChanges.WaitAsync();
        try
        {
            try { await Remove(account.Id, discardUnsent); }
            catch (MailException e) when (e.Code == "storage")
            {
                // Removing the database files can fail after the catalogue commit.
                // A failed or untrusted list proves nothing. Keep the original error.
                try
                {
                    var accounts = await Accounts();
                    if (Session.Valid(accounts, false) && accounts.All(a => a.Id != account.Id)) await Finish();
                }
                catch (Exception) { }
                throw;
            }
            await Finish();
        }
        finally { accountChanges.Release(); }

        async Task Finish()
        {
            stopRefresh();
            try
            {
                await Task.Run(() =>
                {
                    // Once mail.lock can pass to another process, only the next
                    // connected open can safely decide which credentials to delete.
                    lock (gate)
                        if (closing == null) vault.Forget(account.Id);
                });
            }
            finally { await reload(); }
        }
    }
}

public static class Connection
{
    // The engine verifies the mailbox from the Graph profile, which the mail permissions alone do not cover.
    // MSAL adds offline access.
    public static readonly string[] GraphScopes = ["User.Read", "Mail.ReadWrite", "Mail.Send"];

    // The engine waits for the browser on a local port. A sign-in that stops early ends that session.
    public static async Task<GoogleTokens> Google(Mail mail, string clientId, string? email, Action<Uri> browse, CancellationToken ct)
    {
        var flow = await mail.GoogleStart(clientId, email, ct);
        try
        {
            ct.ThrowIfCancellationRequested();
            var page = new Uri(flow.Url);
            if (page.Scheme != Uri.UriSchemeHttps || page.Host != "accounts.google.com" || !page.IsDefaultPort) throw new MailException("unauthorized");
            try { browse(page); }
            catch (Exception e) when (e is System.ComponentModel.Win32Exception or InvalidOperationException or NotSupportedException)
            {
                throw new MailException("signInBrowser");
            }
            var tokens = await mail.GoogleFinish(flow.Session, ct);
            return string.IsNullOrEmpty(tokens.RefreshToken) ? throw new MailException("unauthorized") : tokens;
        }
        catch
        {
            try { await mail.GoogleCancel(flow.Session); }
            catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
            throw;
        }
    }

    public static Task<Account> Commit(Mail mail, Provider provider, string token, string? expectedId,
        Action<string> saveCredential, CancellationToken ct) =>
        provider is Provider.Gmail or Provider.Graph
            ? Commit(mail, provider, async () => new(await mail.Connect(provider, token, expectedId, ct), null), expectedId, saveCredential, ct)
            : throw new MailException("unavailable");

    // Sign in at both confirmed servers before replacing the account's single vault entry.
    public static async Task<Account> SignIn(Mail mail, Vault vault, MailServerSettings settings, string appPassword, string? expectedId,
        CancellationToken ct, string? outgoingPassword = null)
    {
        if (settings.Provider is not (Provider.Imap or Provider.Pop3)) throw new MailException("unavailable");
        if (settings.Problem is string problem) throw new MailException(problem);
        var password = ServerPassword.Supplied(appPassword, outgoingPassword);
        async Task<Mail.PreparedAccount> Prepare()
        {
            try { return await mail.PrepareStandard(settings, password, expectedId, ct); }
            // The usual words for these codes are about a mailbox that is already connected.
            catch (MailException e)
            {
                throw new MailException(e.Code switch
                {
                    "offline" => "serverOffline", "unauthorized" => "serverRefused", "denied" => "serverDenied", "invalid" => "serverInvalid",
                    "unavailable" => "serverUnsupported", "wrongAccount" when expectedId == null => "addressInUse", _ => e.Code
                });
            }
        }
        return await Commit(mail, settings.Provider, Prepare, expectedId, id => vault.Save(id, password.Encode(), ct), ct);
    }

    // The servers of a connected mailbox, for signing in there again. They stay as they are, because other servers make another mailbox.
    public static async Task<MailServerSettings> Servers(Mail mail, Account account)
    {
        if (!account.Standard) throw new MailException("unavailable");
        var settings = await mail.ServerSettings(account.Id);
        return settings.Provider == account.Kind && settings.Email.Equals(account.Email, StringComparison.OrdinalIgnoreCase)
            ? settings : throw new MailException("wrongAccount");
    }

    // Opaque credential for sync, reply checks and message loading. Only standard mailboxes use this format.
    public static async Task<string> AppPassword(Vault vault, Account account, CancellationToken ct)
    {
        if (account.Sample || !account.Standard) throw new MailException("wrongAccount");
        var secret = await Task.Run(() => vault.Load(account.Id), ct);
        try { return ServerPassword.Decode(secret); }
        finally { CryptographicOperations.ZeroMemory(secret); }
    }

    // Once the engine has stored an account, sign-in either finishes with its credential or takes a new account out again.
    private static async Task<Account> Commit(Mail mail, Provider provider, Func<Task<Mail.PreparedAccount>> connect, string? expectedId,
        Action<string> saveCredential, CancellationToken ct)
    {
        await mail.accountChanges.WaitAsync(ct);
        try { return await Register(mail, provider, connect, expectedId, saveCredential, ct); }
        finally { mail.accountChanges.Release(); }
    }

    private static async Task<Account> Register(Mail mail, Provider provider, Func<Task<Mail.PreparedAccount>> connect, string? expectedId,
        Action<string> saveCredential, CancellationToken ct)
    {
        var known = (await mail.Accounts()).Select(a => a.Id).ToHashSet();
        ct.ThrowIfCancellationRequested();
        var (account, receipt) = await connect();
        try
        {
            if (account.Sample || account.Kind != provider || (expectedId != null && account.Id != expectedId)) throw new MailException("wrongAccount");
            if (provider is Provider.Imap or Provider.Pop3 &&
                (known.Contains(account.Id) || receipt != null) && string.IsNullOrWhiteSpace(receipt))
                throw new MailException("conflict");
            ct.ThrowIfCancellationRequested();
            saveCredential(account.Id);
        }
        catch
        {
            // If this fails the account stays listed and asks to be reconnected.
            if (receipt == null && !known.Contains(account.Id))
                try { await mail.Remove(account.Id); }
                catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
            throw;
        }
        // The mailbox was there before and its new credential is stored, so a failure here takes neither back.
        if (receipt != null) await mail.ResumeStandard(account.Id, receipt);
        return account;
    }
}
