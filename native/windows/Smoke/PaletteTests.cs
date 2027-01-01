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
        foreach (var query in new[] { "  UNDO SEND  ", "undo send delay", "undo send duration", "accounts", "account settings", "keyboard shortcuts", "shortcuts" })
            That(PaletteSearch.Matches("Settings", query, hasTarget: true), query);
        foreach (var query in new[] { "undo", "send", "send later", "done" })
            That(!PaletteSearch.Matches("Settings", query), "mail command: " + query);
        That(PaletteSearch.Matches("Folders and accounts", "switch account") &&
            !PaletteSearch.Matches("Folders", "switch account") && !PaletteSearch.Matches("Settings", "switch account"),
            "only the multi-account picker offers account switching");
        That(!PaletteSearch.Matches("Go to Hide reading pane", "split"), "literal folder name");
        That(PaletteSearch.Matches("Go to Paper stock", "paper"), "custom mailbox");
        That(!PaletteSearch.Matches("Go to Paper stock", "stock go"), "keep literal order for mailboxes");
        foreach (var query in new[] { "go to reminders", "reminder", "follow ups", "followup", "follow-ups" })
            That(PaletteSearch.Matches("Go to Follow-ups", query), query);
        That(!PaletteSearch.Matches("Stop reminder", "go to reminders"), "navigation does not stop a reminder");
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
        That(!PaletteSearch.Matches("Stop reminder", "archive") &&
            !PaletteSearch.Matches("Go to Follow-ups", "archive"), "archive aliases do not stop or navigate to reminders");
        That(!PaletteSearch.Matches("Done", "go to archive"), "navigation does not run the Done action");
        // Exercise the same default selection as Enter in the dialog.
        string? First(string query, bool targeted, params string[] names)
        {
            var result = PaletteSearch.Filter(names, name => name, query, targeted);
            return result.Matches.ElementAtOrDefault(result.SelectedIndex);
        }
        foreach (bool targeted in new[] { false, true })
        {
            var empty = PaletteSearch.Filter(new[] { "Send this draft", "Done", "Go to Done" }, name => name, "zzzz", targeted);
            That(empty.Matches.Count == 0 && empty.SelectedIndex == -1, "no fallback command for an unmatched query");
        }
        var settings = PaletteSearch.SettingsCommands("back", "search",
            [("Inbox", "G then I", "inbox folder"), ("Done", "G then E", "done folder"),
                ("Trash", "", "trash folder"), ("Starred", "G then S", "starred folder")]);
        string? InSettings(string query)
        {
            var result = PaletteSearch.Filter(settings, c => c.Name, query, hasTarget: false);
            return result.Matches.ElementAtOrDefault(result.SelectedIndex).Run;
        }
        That(InSettings("") == "back" && InSettings("search") == "search" && InSettings("inbox") == "inbox folder" &&
            InSettings("done") == "done folder" && InSettings("trash") == "trash folder" && InSettings("star") == "starred folder",
            "Settings only navigates, even for a folder named like a mail action");
        foreach (var query in new[] { "move to trash", "undo", "reply", "forward", "remove star", "mark as read",
            "snooze", "label", "summarize", "open draft", "next message", "clear selection" })
            That(InSettings(query) == null, "no command for hidden mail in Settings: " + query);
        foreach (var query in new[] { "Done", "done", "don", "archive", "arch", "  ARCHIVE  ", "archive done" })
        {
            That(First(query, true, "Reply", "Go to Inbox", "Go to Done") == null,
                "a blocked Done must not open the folder: " + query);
            That(First(query, false, "Reply", "Go to Inbox", "Go to Done") == "Go to Done",
                "without an inbox conversation the folder still opens: " + query);
        }
        foreach (var query in new[] { "done", "archive", "  ARCHIVE  " })
        {
            string[] names = ["Stop reminder", "Send & Done", "Schedule & Done", "Go to Archive", "Go to Done"];
            var available = PaletteSearch.Filter(names.Append("Done"), name => name, query, true);
            That(available.SelectedIndex == 0 && available.Matches.SequenceEqual(["Done", "Go to Done"]),
                "Enter files and Down opens the folder: " + query);
            var blocked = PaletteSearch.Filter(names, name => name, query, true);
            That(blocked.SelectedIndex == -1 && blocked.Matches.SequenceEqual(["Go to Done"]),
                "a blocked action leaves navigation visible without redirecting Enter: " + query);
        }
        That(First("don", true, "Stop reminder", "Send & Done", "Schedule & Done", "Done") == "Done",
            "a prefix cannot stop a reminder or send a draft");
        foreach (var folder in new[] { "Go to Inbox", "Show full inbox" })
        {
            string[] names = ["Inbox achievements…", "Show unread mail", "Move to Inbox", folder];
            var inbox = PaletteSearch.Filter(names, name => name, "  INBOX ", true);
            That(inbox.SelectedIndex == 0 && inbox.Matches.Take(2).SequenceEqual([folder, "Move to Inbox"]),
                "Inbox opens the full folder before offering to move the conversation");
            That(First("move to inbox", true, names) == "Move to Inbox" &&
                First("go to inbox", true, names) == folder, "explicit inbox commands");
        }
        That(First("inbox", false, "Show unread mail", "Inbox achievements…", "Go to Inbox") == "Go to Inbox" &&
            First("", true, "Stop reminder", "Done") == "Stop reminder", "only rank named destinations");
        foreach (var query in new[] { "go to done", "Go to archive", "go done", "to done", "go to d", "archived", "" })
            That(PaletteSearch.Matches("Go to Done", query, hasTarget: true), "deliberate navigation: " + query);
        foreach (var query in new[] { "Stop reminder", "stop", "done with reminder" })
            That(First(query, true, "Done", "Go to Done", "Stop reminder") == "Stop reminder", query);
        That(First("to done", true, "Stop reminder", "Go to Done") == "Go to Done",
            "the old reminder alias cannot intercept folder navigation");
        That(PaletteSearch.Matches("Go to Archive", "go to archive", hasTarget: true), "explicit mailbox name");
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
        var original = Item(1, 100);
        var mailboxes = new Dictionary<string, string> { ["work"] = "Work", ["home"] = "Home" };
        var mail = original with { Sender = "  Sam\t Lee ", Subject = "Trip\r\nplans", Preview = "Private body", HasDraft = true };
        var home = mail with { AccountId = "home" };
        That(PaletteSearch.SelectionLabel(true, [(mail.Key, mail)], mailboxes) == "Work · Sam Lee · Trip plans",
            "one line of mailbox, sender and subject only");
        That(PaletteSearch.SelectionLabel(true, [(home.Key, home), (mail.Key, mail)], mailboxes) == "2 conversations",
            "only the conversation count across mailboxes");
        That(PaletteSearch.SelectionLabel(false, [(mail.Key, mail)], mailboxes) == null &&
            PaletteSearch.SelectionLabel(false, [(home.Key, home), (mail.Key, mail)], mailboxes) == null &&
            PaletteSearch.SelectionLabel(true, [], mailboxes) == null, "hidden or absent selection");
        That(PaletteSearch.SelectionLabel(true, [(home.Key, mail)], mailboxes) == null &&
            PaletteSearch.SelectionLabel(true, [(mail.Key, mail with { Folder = "drafts" })], mailboxes) == null &&
            PaletteSearch.SelectionLabel(true, [(null, null), (mail.Key, mail)], mailboxes) == null,
            "never describe another mailbox, a draft or part of a selection");
        That(PaletteSearch.SelectionLabel(true, [(mail.Key, mail with { Sender = " ", Subject = "" })], mailboxes) == "Work",
            "omit missing fields without falling back to the preview");
        var outside = Item(2, 99) with { Folder = "archive" };
        That(FilingSelection.Matches([original, outside], [outside, original with { Unread = true }]),
            "reordering and read flags preserve the filing targets");
        foreach (var changed in new[] { original with { AccountId = "home" }, Item(3, 100), Item(1, 101),
            original with { Count = 2 }, original with { InboxMembership = false } })
            That(!FilingSelection.Matches([original, outside], [changed, outside]), "reject a stale filing selection");
        That(!FilingSelection.Matches([outside], [outside with { Folder = "trash" }]) &&
            !FilingSelection.Matches([original, outside], [original]), "reject a moved or missing conversation");
        var position = SearchPosition.Capture(original, null, 76)!;
        var other = original with { AccountId = "home" };
        That(SearchPosition.Capture(original, "home", 76) == null &&
            SearchPosition.Capture(original, "work", 76) == position && position.Top == 76,
            "narrowing search can only keep a message from the chosen mailbox");
        That(position.Restore([other.Key, original.Key], true) is [var restored] && restored == original.Key &&
            position.Restore([other.Key], true) == null && position.Restore([original.Key], false) == null,
            "a moved selection, a missing thread or another account wins over going back");
        var arrivals = new InboxArrivals();
        arrivals.Update(null, [original, other], atTop: true);
        var history = arrivals.Capture();
        var scrolled = SearchPosition.Capture(original, null, null, history, other, 8)!;
        That(scrolled.Viewport?.Key == other.Key && scrolled.Viewport.Top == 8 &&
            scrolled.Restore([other.Key, original.Key], true) is [var active] && active == original.Key,
            "return to the visible message without selecting or opening it");
        var newest = SearchPosition.Capture(original, null, null, history, atStart: true)!;
        That(newest.AtStart && newest.Viewport == null &&
            newest.Restore([other.Key, original.Key], true) is [var kept] && kept == original.Key &&
            !SearchPosition.Capture(original, "work", null, history, atStart: true)!.AtStart &&
            !SearchPosition.Capture(original, null, null, atStart: true)!.AtStart,
            "a jump to the top follows new mail while the old selection stays offscreen in the same Inbox");
        var neighbor = Item(3, 92);
        That(newest.VisibleAnchor([neighbor, other, original]) == neighbor.Key &&
            scrolled.VisibleAnchor([original, other, neighbor]) == other.Key &&
            scrolled.VisibleAnchor([other with { At = 120 }, original, neighbor]) == neighbor.Key &&
            scrolled.VisibleAnchor([original, neighbor]) == neighbor.Key && scrolled.VisibleAnchor([]) == null,
            "keep the nearest older message after archiving or a new reply during search");
        var afterJump = new SelectionWindow(scrolled);
        That(afterJump.NeedsMore([original]) && !afterJump.NeedsMore([other]),
            "keep both the offscreen selection and the visible row when a search closes");
        That(SearchPosition.Capture(original, null, 20, history, other, 8)?.Viewport == null &&
            SearchPosition.Capture(original, null, null, null, other, 8)?.Viewport == null &&
            SearchPosition.Capture(original, "work", null, history, other, 8)?.Viewport == null &&
            SearchPosition.Capture(original, null, null, history, original, 8)?.Viewport == null,
            "ignore a separate anchor when the selection is visible or the mailbox changed");
        var visits = new SearchSession();
        var returning = new SearchReturn(position, visits, 12, 25);
        That(returning.Pending(12, 25, null) == position && returning.Pending(12, 25, "work") == position &&
            returning.Pending(12, 25, "home") == null, "keep a pending return across a reload of the same mailbox");
        That(returning.Pending(13, 25, null) == null && returning.Pending(12, 26, null) == null,
            "a key or scroll during the pending return wins over the previous selection");
        visits.SelectionChanged(cleared: true);
        That(returning.Pending(12, 25, null) == null, "do not restore a cleared selection after a resize");
        var afterSearch = new SelectionWindow(position);
        That(afterSearch.NeedsMore([Item(4, 101), other]) && !afterSearch.NeedsMore([original]),
            "a new arrival can push the original conversation past the first page");
        var window = new SelectionWindow([Item(1, 100), Item(2, 99), Item(3, 98)], false);
        That(window.NeedsMore([Item(3, 123), Item(1, 100)]) &&
            !window.NeedsMore([Item(2, 99), Item(4, 98)]), "a reply that moves the oldest selection does not hide its neighbor");
        var missing = new SelectionWindow([Item(1, 100), Item(2, 99)], false);
        That(missing.NeedsMore([Item(1, 100), Item(3, 99)]) && !missing.NeedsMore([Item(4, 98)]),
            "check equal timestamps and stop after the missing thread");
        var repeats = new SelectionWindow([Item(1, 100), Item(2, 99)], false);
        That(repeats.NeedsMore([Item(3, 150)]) && !repeats.NeedsMore([Item(3, 150)]), "stop on a repeated page");
        var related = Item(3, 150) with { Related = true };
        var mixed = new SelectionWindow([Item(1, 100), related], false);
        That(mixed.NeedsMore([Item(1, 100), Item(2, 99)]) && !mixed.NeedsMore([related]),
            "a newer related selection can follow an older literal result");
        That(!new SelectionWindow([Item(1, 100)], false).NeedsMore([related]),
            "stop looking for a missing literal result once related results begin");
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
