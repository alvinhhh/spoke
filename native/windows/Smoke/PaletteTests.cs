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
        foreach (var name in new[] { "Send later…", "Change send time…" })
        {
            foreach (var query in new[] { "send later", "schedule sending", "Schedule" })
                That(PaletteSearch.Matches(name, query), name + " should match " + query);
            That(!PaletteSearch.Matches(name, "go to scheduled"), "Outbox navigation must not edit the draft");
        }
        That(!PaletteSearch.Matches("Send this draft", "send later") &&
            PaletteSearch.Matches("Remind me if nobody replies…", "follow-up"), "Delivery commands stay distinct");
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
        // The palette omits Done while a newer message is unseen. Enter runs the first match.
        string? First(string query, bool targeted, params string[] names) =>
            names.FirstOrDefault(name => PaletteSearch.Matches(name, query, targeted));
        foreach (var query in new[] { "Done", "done", "don", "archive", "arch", "  ARCHIVE  ", "archive done" })
        {
            That(First(query, true, "Reply", "Go to Inbox", "Go to Done") == null,
                "a blocked Done must not open the folder: " + query);
            That(First(query, false, "Reply", "Go to Inbox", "Go to Done") == "Go to Done",
                "without an inbox conversation the folder still opens: " + query);
        }
        foreach (var query in new[] { "done", "archive" })
        {
            That(First(query, true, "Done with reminder", "Send & Done", "Reply", "Done", "Go to Done") == "Done",
                "an available Done runs first: " + query);
            That(First(query, true, "Done with reminder", "Send & Done", "Go to Archive", "Go to Done") == null,
                "a blocked action cannot change reminders, submit mail or navigate: " + query);
        }
        foreach (var query in new[] { "go to done", "Go to archive", "go done", "to done", "go to d", "archived", "" })
            That(PaletteSearch.Matches("Go to Done", query, hasTarget: true), "deliberate navigation: " + query);
        That(PaletteSearch.Matches("Done with reminder", "done with reminder", hasTarget: true) &&
            PaletteSearch.Matches("Go to Archive", "go to archive", hasTarget: true), "explicit reminder or mailbox name");
        That(PaletteSearch.Matches("Move to Inbox", "restore") && PaletteSearch.Matches("Move to Inbox", "return inbox"),
            "restore conversations from Done");
        That(!PaletteSearch.Matches("Go to Archive", "done") &&
            !PaletteSearch.Matches("Go to Archive projects", "done"), "literal provider folders retain their names");
        var keys = Enumerable.Range(0, 501).Select(i => new ThreadKey(i % 2 == 0 ? "work" : "home", (i / 2).ToString())).ToArray();
        string[] both = ["work", "home"];
        That(LoadedSelection.Capture(0, [], both) == null && LoadedSelection.Capture(2, [keys[0], null], both) == null &&
            LoadedSelection.Capture(2, keys, ["work"]) == null, "no empty, mixed or out-of-scope selection");
        var full = LoadedSelection.Capture(500, keys, both)!;
        That(full.Keys.Length == 500 && full.Label == "Select all loaded conversations (500)" &&
            full.Matches(500, keys) && !full.Matches(501, keys), "include both accounts, reject a new page");
        var limited = LoadedSelection.Capture(501, keys, both)!;
        That(limited.Label == "Select first 500 of 501 loaded conversations" && limited.Keys.SequenceEqual(keys.Take(500)),
            "cap the displayed range in list order");
        That(limited.Includes([]) && limited.Includes([keys[0], keys[499]]) &&
            !limited.Includes([keys[0], keys[500]]) && !limited.Includes([null]),
            "a capped range cannot drop the user's other selections");
        That(!limited.Matches(501, keys.Skip(1)) && !limited.Matches(501, keys.Prepend(keys[1]).Take(501)),
            "a sync cannot substitute a different conversation or mailbox");
        static Row Item(int i, long at, long? due = null) => new("work", i.ToString(), "", "", "", at,
            false, false, 1, false, "", "", "inbox", FollowUp: due is long d ? new("d", "r", d, 1) : null);
        var window = new SelectionWindow([Item(1, 100), Item(2, 99), Item(3, 98)], false);
        That(window.NeedsMore([Item(3, 123), Item(1, 100)]) &&
            !window.NeedsMore([Item(2, 99), Item(4, 98)]), "a reply that moves the oldest selection does not hide its neighbor");
        var missing = new SelectionWindow([Item(1, 100), Item(2, 99)], false);
        That(missing.NeedsMore([Item(1, 100), Item(3, 99)]) && !missing.NeedsMore([Item(4, 98)]),
            "check equal timestamps and stop after the missing thread");
        var repeats = new SelectionWindow([Item(1, 100), Item(2, 99)], false);
        That(repeats.NeedsMore([Item(3, 150)]) && !repeats.NeedsMore([Item(3, 150)]), "stop on a repeated page");
        var reminders = new SelectionWindow([Item(1, 100, 10), Item(2, 101, 20)], true);
        That(reminders.NeedsMore([Item(1, 100, 10)]) && !reminders.NeedsMore([Item(3, 101, 30)]),
            "follow-ups are ordered by due time");
        That(SelectionWindow.LostSelection(50, 0) && SelectionWindow.LostSelection(50, 49) &&
            !SelectionWindow.LostSelection(50, 50) && !SelectionWindow.LostSelection(1, 0),
            "a refresh cannot silently retarget a bulk action");
        foreach (var label in new[] { full.Label, limited.Label })
            That(PaletteSearch.Matches(label, "select all") && PaletteSearch.Matches(label, "select loaded") &&
                !PaletteSearch.Matches(label, "deselect all"), label);
        That(PaletteSearch.Matches("Clear selection", "deselect all") && PaletteSearch.Matches("Clear selection", "select none") &&
            !PaletteSearch.Matches("Clear selection", "select all"), "clear and select remain distinct");
        return Task.CompletedTask;
    }
}
