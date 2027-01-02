using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;

namespace Spoke;

public sealed record ReleaseNote(string Version, string Date, string[] Changes);
public sealed record UpdatePackage(string Name, long Size, string Sha256);
public sealed record UpdateReply(string Status, string? Version = null, string[]? Changes = null,
    UpdatePackage? Package = null, string? Name = null, ReleaseNote[]? Releases = null, string? Error = null)
{
    public string Explanation => Error switch
    {
        "verification" => "Spoke couldn’t verify this update. Nothing was installed.",
        "storage" => "Check available disk space and try again.",
        "changed" => "The available version changed. Check again.",
        _ => "Couldn’t reach GitHub. Check your connection and try again."
    };
}

// This receipt remembers a download the user accepted. Only a fresh signed offer can authorize its reuse.
public sealed record UpdateDownload(string Folder, string Version, UpdatePackage Package)
{
    public string? Reopen(string cache, UpdateReply offer)
    {
        if (offer.Status != "available" || offer.Version != Version || offer.Package == null || offer.Package != Package ||
            !Guid.TryParseExact(Folder, "N", out var id) ||
            (Package.Name != AppUpdates.FileName(false) && Package.Name != AppUpdates.FileName(true))) return null;
        try
        {
            var directory = new DirectoryInfo(Path.Combine(cache, id.ToString("N")));
            if (!directory.Exists || directory.LastWriteTimeUtc < DateTime.UtcNow.AddDays(-1) ||
                directory.Attributes.HasFlag(FileAttributes.ReparsePoint) ||
                File.GetAttributes(cache).HasFlag(FileAttributes.ReparsePoint)) return null;
            var path = Path.Combine(directory.FullName, Package.Name);
            using var verified = AppUpdates.OpenVerified(path, offer.Package);
            return path;
        }
        catch (Exception e) when (e is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            return null;
        }
    }
}

public sealed record UpdatePreferences(bool Automatic = true, DateTimeOffset Checked = default,
    string? Seen = null, string? CheckedVersion = null, bool Portable = false, UpdateDownload? Pending = null)
{
    // The portable and installed copies share preferences but may be on different releases.
    public UpdatePreferences ForBuild(string installed, bool portable) =>
        CheckedVersion == installed && Portable == portable ? this :
            this with { CheckedVersion = installed, Portable = portable, Checked = default, Pending = null };

    // Re-fetch an outstanding signed offer at launch, even if another preference changed later.
    public UpdatePreferences ForStorage(bool hasOffer) => hasOffer ? this with { Checked = default } : this;
}

// No mail handle, profile settings or sign-in data are passed to the updater.
public static class AppUpdates
{
    [DllImport("spoke", CallingConvention = CallingConvention.Cdecl)]
    private static extern nint spoke_updates([MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    public static Task<UpdateReply> History() => Call(new { action = "history" });
    public static Task<UpdateReply> Check(bool portable, string installed) =>
        Call(new { action = "check", platform = portable ? "portable" : "windows", installed });

    private static Task<UpdateReply> Call(object request) => Task.Run(() =>
    {
        var reply = spoke_updates(JsonSerializer.Serialize(request, Json));
        try
        {
            if (reply == 0 || Marshal.PtrToStringUTF8(reply) is not string text)
                throw new InvalidDataException();
            return JsonSerializer.Deserialize<UpdateReply>(text, Json) ?? throw new InvalidDataException();
        }
        finally { if (reply != 0) Native.spoke_free(reply); }
    });

    public static bool Portable(string current, string local) =>
        !string.Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(current)),
            Path.GetFullPath(Path.Combine(local, "Programs", "Spoke", "App")), StringComparison.OrdinalIgnoreCase);

    public static bool Due(DateTimeOffset now, DateTimeOffset last) =>
        last == default || now < last || now - last >= TimeSpan.FromHours(6);

    public static string FileName(bool portable) => portable ? "Spoke-win-x64.zip" : "Spoke-Setup.exe";

    public static Task<UpdateReply> Download(bool portable, string installed, UpdateReply offer, string directory)
    {
        if (offer.Status != "available" || offer.Package?.Name != FileName(portable))
            throw new InvalidDataException();
        return Call(new { action = "download", platform = portable ? "portable" : "windows",
            installed, version = offer.Version, sha256 = offer.Package.Sha256, directory });
    }

    // Keep a read lock until ShellExecute has opened setup, or until the ZIP is unpacked.
    public static FileStream OpenVerified(string path, UpdatePackage package)
    {
        if (Path.GetFileName(path) != package.Name || File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint))
            throw new InvalidDataException();
        var stream = File.Open(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        try
        {
            if (stream.Length != package.Size ||
                !Convert.ToHexStringLower(SHA256.HashData(stream)).Equals(package.Sha256, StringComparison.Ordinal))
                throw new InvalidDataException();
            stream.Position = 0;
            return stream;
        }
        catch { stream.Dispose(); throw; }
    }

    // A direct download remains subject to the same Windows checks as a browser download.
    public static void MarkDownload(string path)
    {
        if (OperatingSystem.IsWindows())
            File.WriteAllText(path + ":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    public static string UnpackPortable(Stream verified, string appFolder, string version)
    {
        if (!Version.TryParse(version, out var targetVersion) || targetVersion.Build < 0 ||
            targetVersion.Revision >= 0 || targetVersion.ToString() != version) throw new InvalidDataException();
        var parent = Directory.GetParent(Path.TrimEndingDirectorySeparator(appFolder))?.FullName
            ?? throw new IOException();
        var target = Path.Combine(parent, "Spoke-" + version);
        var temporary = Path.Combine(parent, ".spoke-" + Guid.NewGuid().ToString("N"));
        using var zip = new ZipArchive(verified, ZipArchiveMode.Read, leaveOpen: true);
        if (zip.Entries.Count is 0 or > 10000 || zip.Entries.Sum(e => e.Length) > 2L * 1024 * 1024 * 1024 ||
            zip.GetEntry("SpokeMail.exe") == null || zip.GetEntry("spoke.dll") == null ||
            zip.GetEntry("ThirdPartyNotices.txt") == null || zip.GetEntry("SpokeMail.deps.json") is not { } deps)
            throw new InvalidDataException();
        using (var data = deps.Open())
        {
            using var manifest = JsonDocument.Parse(data);
            if (!manifest.RootElement.GetProperty("libraries").TryGetProperty($"SpokeMail/{version}", out _))
                throw new InvalidDataException();
        }
        // Extract to a new sibling. Never merge files into an existing app, or change the shared profile.
        if (Path.Exists(target) || Path.Exists(temporary)) throw new IOException();
        Directory.CreateDirectory(temporary);
        try
        {
            foreach (var entry in zip.Entries)
            {
                string name = entry.FullName.Replace('\\', '/');
                if (name.Contains(':') || name.StartsWith('/') || name.Split('/').Any(x => x is "." or "..") ||
                    (entry.ExternalAttributes & (int)FileAttributes.ReparsePoint) != 0 ||
                    (entry.ExternalAttributes >> 16 & 0xf000) == 0xa000)
                    throw new InvalidDataException();
            }
            zip.ExtractToDirectory(temporary, overwriteFiles: false);
            MarkDownload(Path.Combine(temporary, "SpokeMail.exe"));
            Directory.Move(temporary, target);
            return Path.Combine(target, "SpokeMail.exe");
        }
        catch
        {
            try { Directory.Delete(temporary, recursive: true); } catch (IOException) { }
            throw;
        }
    }
}
