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
        foreach (var query in new[] { "Outbox", "Scheduled", "Scheduled mail", "Send later", "Go to scheduled" })
            That(PaletteSearch.Matches("Go to Outbox", query), query);
        That(!PaletteSearch.Matches("Go to Outbox projects", "scheduled"), "literal folder name");
        foreach (var query in new[] { "unread", "unread inbox", "filter unread messages" })
            That(PaletteSearch.Matches("Show unread mail", query), query);
        foreach (var query in new[] { "go to inbox", "show full inbox", "clear unread filter" })
            That(PaletteSearch.Matches("Show full inbox", query), query);
        That(!PaletteSearch.Matches("Mark as unread", "unread inbox") &&
            !PaletteSearch.Matches("Show unread mail", "mark unread"), "Navigation and message actions stay distinct");
        foreach (var query in new[] { "Done", "archive", "  ARCHIVE  " })
            That(PaletteSearch.Matches("Done", query), "archive action alias: " + query);
        foreach (var query in new[] { "go to done", "go to archive", "archive", "done" })
            That(PaletteSearch.Matches("Go to Done", query), "Done navigation alias: " + query);
        That(!PaletteSearch.Matches("Done with reminder", "archive") &&
            !PaletteSearch.Matches("Go to Follow-ups", "archive"), "archive aliases do not complete or navigate to reminders");
        That(!PaletteSearch.Matches("Done", "go to archive"), "navigation does not run the Done action");
        That(PaletteSearch.Matches("Move to Inbox", "restore") && PaletteSearch.Matches("Move to Inbox", "return inbox"),
            "restore conversations from Done");
        That(!PaletteSearch.Matches("Go to Archive", "done") &&
            !PaletteSearch.Matches("Go to Archive projects", "done"), "literal provider folders retain their names");
        return Task.CompletedTask;
    }
}
