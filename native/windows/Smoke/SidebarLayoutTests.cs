using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class SidebarLayoutTests
{
    public static Task Run() => StandIn.WithVault((root, vault) =>
    {
        That(vault.LoadAppearance() is { ShowMailboxes: true, ShowContext: true }, "both sidebars shown by default");
        var legacy = JsonSerializer.Deserialize<Appearance>(
            """{"ReadingPane":true,"ListShare":0.4,"Compact":true,"ShowShortcuts":false}""")!;
        That(legacy is { ShowMailboxes: true, ShowContext: true, Compact: true, ShowShortcuts: false },
            "existing profiles keep their appearance and start with both sidebars");

        var contextOnly = legacy with { ShowMailboxes = false };
        vault.SaveAppearance(contextOnly);
        That(vault.LoadAppearance() == contextOnly, "hide only mailboxes");
        vault.SaveAppearance(vault.LoadAppearance() with { ShowContext = false });
        That(vault.LoadAppearance() is { ShowMailboxes: false, ShowContext: false }, "hide both sidebars");
        vault.SaveAppearance(vault.LoadAppearance() with { ShowMailboxes = true, ReadingPane = false });
        var mailboxesOnly = legacy with { ShowContext = false, ReadingPane = false };
        That(vault.LoadAppearance() == mailboxesOnly, "changing reading mode preserves the hidden context sidebar");

        var refused = new Vault(root, (_, _) => throw new IOException("Cannot save"), (data, _) => data);
        try
        {
            refused.SaveAppearance(legacy);
            throw new InvalidOperationException("Expected a failed appearance write");
        }
        catch (IOException) { }
        That(vault.LoadAppearance() == mailboxesOnly, "a failed save leaves the last sidebar choices intact");
        File.WriteAllBytes(Path.Combine(root, "appearance.dpapi"), []);
        That(vault.LoadAppearance() is { ShowMailboxes: true, ShowContext: true }, "unreadable appearance restores defaults");
        return Task.CompletedTask;
    });
}
