using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace Spoke;

// Per-user files. The desktop app supplies Windows DPAPI. The contract tests supply a stand-in cipher.
public sealed class Vault(string root, Func<byte[], byte[], byte[]> protect, Func<byte[], byte[], byte[]> unprotect)
{
    private readonly Lock credentials = new();
    private string Marker => Path.Combine(root, "sample-mode");
    private string Credential(string id) => Path.Combine(root,
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(id))) + ".dpapi");
    private string Settings(string id, bool sample) => Credential(id) + (sample ? ".sample" : ".mail");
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

    public bool UsingSample => File.Exists(Marker);
    public void UseSample(bool enabled)
    {
        if (enabled) File.WriteAllBytes(Marker, []);
        else File.Delete(Marker);
    }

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
        try { return await Mail.Open(directory, key); }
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

    public byte[] Load(string id) => File.Exists(Credential(id)) ? Read(Credential(id)) : throw new MailException("unauthorized");

    public void Forget(string id)
    {
        lock (credentials)
        {
            File.Delete(Credential(id));
            File.Delete(Settings(id, false));
        }
    }

    public string[] Snippets(string id, bool sample) => File.Exists(Settings(id, sample))
        ? JsonSerializer.Deserialize<Preferences>(Read(Settings(id, sample)))?.Snippets ?? [] : [];
    public void SaveSnippets(string id, bool sample, string[] snippets) =>
        Write(Settings(id, sample), JsonSerializer.SerializeToUtf8Bytes(new Preferences(snippets)), true);
    private sealed record Preferences(string[] Snippets);
}

public sealed record Session(Mail Mail, Account[] Accounts, bool Sample)
{
    // Finishes opening the next store before the caller gives up the current one, so a failed switch changes nothing.
    public static async Task<Session> Open(Vault vault, bool sample)
    {
        var mail = await Task.Run(() => vault.Open(sample));
        try
        {
            var accounts = sample ? await mail.Sample() : await mail.Accounts();
            if (accounts.Any(a => a.Sample != sample)) throw new MailException("wrongAccount");
            await Task.Run(() => vault.UseSample(sample));
            return new(mail, accounts, sample);
        }
        catch
        {
            await mail.DisposeAsync();
            throw;
        }
    }
}

public static class Connection
{
    // The engine verifies the mailbox from the Graph profile, which the mail permissions alone do not cover.
    // MSAL adds offline access.
    public static readonly string[] GraphScopes = ["User.Read", "Mail.ReadWrite", "Mail.Send"];

    // Once the engine has stored an account, sign-in either finishes with its credential or takes a new account out again.
    public static async Task<Account> Commit(Mail mail, Provider provider, string token, string? expectedId,
        Action<string> saveCredential, CancellationToken ct)
    {
        var known = (await mail.Accounts()).Select(a => a.Id).ToHashSet();
        var account = await mail.Connect(provider, token, expectedId, ct);
        try
        {
            if (account.Sample || (expectedId != null && account.Id != expectedId)) throw new MailException("wrongAccount");
            ct.ThrowIfCancellationRequested();
            saveCredential(account.Id);
            return account;
        }
        catch
        {
            // If this fails the account stays listed and asks to be reconnected.
            if (!known.Contains(account.Id))
                try { await mail.Remove(account.Id); }
                catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
            throw;
        }
    }
}
