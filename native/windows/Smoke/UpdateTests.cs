using System.IO.Compression;
using System.Security.Cryptography;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class UpdateTests
{
    public static Task Run()
    {
        var root = Directory.CreateTempSubdirectory("spoke-update-");
        try
        {
            var local = root.FullName;
            var old = root.CreateSubdirectory("Spoke").FullName;
            var installed = Path.Combine(local, "Programs", "Spoke", "App");
            That(!AppUpdates.Portable(installed + Path.DirectorySeparatorChar, local), "setup path");
            That(AppUpdates.Portable(old, local) && AppUpdates.Portable(installed + "Backup", local), "portable path");
            var now = DateTimeOffset.UtcNow;
            That(AppUpdates.Due(now, default) && AppUpdates.Due(now, now.AddHours(-6)) &&
                AppUpdates.Due(now, now.AddMinutes(1)) && !AppUpdates.Due(now, now.AddHours(-5)), "update timer");

            var pref = new UpdatePreferences(false, now, "1.0.2", "1.0.2", false);
            That(pref.ForBuild("1.0.2", false).ForStorage(false) == pref, "remember successful check");
            That(pref.ForBuild("1.0.3", false).Checked == default && pref.ForBuild("1.0.2", true).Checked == default,
                "another version or portable copy needs a fresh check");
            var viewed = pref with { Seen = "1.0.3", Automatic = true };
            That(viewed.ForStorage(true) == viewed with { Checked = default } && viewed.Checked == now,
                "reading notes or changing settings cannot hide a pending update on relaunch");

            string profile = root.CreateSubdirectory("SpokeMail").FullName;
            var kept = new[] { Path.Combine(old, "SpokeMail.exe"), Path.Combine(profile, "draft"),
                Path.Combine(profile, "search"), Path.Combine(profile, "queue") };
            foreach (string path in kept) File.WriteAllText(path, "original");
            var setup = Path.Combine(local, AppUpdates.FileName(false));
            File.WriteAllText(setup, "original");
            var package = new UpdatePackage(AppUpdates.FileName(false), 8,
                Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(setup))));
            using (var file = AppUpdates.OpenVerified(setup, package)) That(file.Position == 0, "hash resets stream");
            File.WriteAllText(setup, "changed!");
            Rejected(() => AppUpdates.OpenVerified(setup, package).Dispose(), "contents changed");
            Rejected(() => AppUpdates.OpenVerified(setup, package with { Name = "new.exe" }).Dispose(), "other file");
            foreach (var name in new[] { "../overwrite", "/absolute", "dir\\..\\overwrite", "file:stream" })
            {
                using var archive = Package(name);
                Rejected(() => AppUpdates.UnpackPortable(archive, old, "1.0.3"), "unsafe entry");
            }
            using (var archive = Package()) Rejected(() => AppUpdates.UnpackPortable(archive, old, "1.0.5"), "wrong version");
            using (var archive = Package()) Rejected(() => AppUpdates.UnpackPortable(archive, old, "../other"), "invalid version");
            using (var archive = Package())
            {
                var executable = AppUpdates.UnpackPortable(archive, old, "1.0.3");
                That(executable == Path.Combine(local, "Spoke-1.0.3", "SpokeMail.exe") &&
                    File.ReadAllText(executable) == "new", "ready in a separate folder");
                File.WriteAllText(executable, "keep");
                using var again = Package();
                Rejected(() => AppUpdates.UnpackPortable(again, old, "1.0.3"), "existing destination");
                That(File.ReadAllText(executable) == "keep", "cannot replace another copy");
            }
            That(kept.All(file => File.ReadAllText(file) == "original") &&
                !Directory.EnumerateDirectories(local, ".spoke-*").Any() &&
                !File.Exists(Path.Combine(local, "overwrite")), "profiles, previous copy and unrelated files left alone");
            return Task.CompletedTask;
        }
        finally { root.Delete(recursive: true); }
    }

    public static async Task History()
    {
        var reply = await AppUpdates.History();
        That(reply.Status == "history" && reply.Releases?.Any(note => note.Version == "1.0.2"
            && note.Changes.Length > 0) == true && reply.Package == null, "release notes work without a mail profile");
    }

    private static void Rejected(Action test, string description)
    {
        try { test(); }
        catch (Exception e) when (e is InvalidDataException or IOException) { return; }
        throw new InvalidOperationException($"Expected rejection of {description}.");
    }

    private static MemoryStream Package(string? extra = null)
    {
        var data = new MemoryStream();
        using (var zip = new ZipArchive(data, ZipArchiveMode.Create, leaveOpen: true))
        {
            foreach (var name in new[] { "SpokeMail.exe", "spoke.dll", "ThirdPartyNotices.txt", "SpokeMail.deps.json", extra })
            {
                if (name == null) continue;
                using var writer = new StreamWriter(zip.CreateEntry(name).Open());
                writer.Write(name.EndsWith(".json") ? """{"libraries":{"SpokeMail/1.0.3":{}}}""" : "new");
            }
        }
        data.Position = 0;
        return data;
    }
}
