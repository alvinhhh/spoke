using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class PaletteTests
{
    public static Task Run()
    {
        foreach (var action in new[] { "Show", "Hide" })
        {
            var opposite = action == "Show" ? "Hide" : "Show";
            foreach (var (label, aliases) in new[]
            {
                ("reading pane", new[] { "split", "side by side", "split view", "preview" }),
                ("context sidebar", new[] { "right sidebar", "contacts", "contact details" }),
                ("mailbox sidebar", new[] { "left sidebar", "folders", "mailboxes" }),
                ("shortcut bar", new[] { "layout" })
            })
            {
                var name = $"{action} {label}";
                That(PaletteSearch.Matches(name, "layout"), name);
                foreach (var alias in aliases)
                {
                    That(PaletteSearch.Matches(name, alias), alias);
                    That(PaletteSearch.Matches(name, $"{action}  {alias}"), alias);
                    That(!PaletteSearch.Matches(name, $"{opposite} {alias}"), opposite);
                }
            }
        }
        That(PaletteSearch.Matches("Show context sidebar", "  SHOW\tRIGHT   SIDEBAR "), "case and whitespace");
        That(!PaletteSearch.Matches("Hide context sidebar", "left sidebar"), "other sidebar");
        That(!PaletteSearch.Matches("Go to Hide reading pane", "split"), "literal folder name");
        That(PaletteSearch.Matches("Go to Paper stock", "paper"), "custom mailbox");
        That(!PaletteSearch.Matches("Go to Paper stock", "stock go"), "keep literal order for mailboxes");
        foreach (var query in new[] { "go to reminders", "reminder", "follow ups", "followup", "follow-ups" })
            That(PaletteSearch.Matches("Go to Follow-ups", query), query);
        That(!PaletteSearch.Matches("Done with reminder", "go to reminders"), "navigation does not complete a reminder");
        return Task.CompletedTask;
    }
}
