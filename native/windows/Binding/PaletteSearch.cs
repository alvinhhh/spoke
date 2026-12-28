namespace Spoke;

public static class PaletteSearch
{
    public static bool Matches(string name, string query, bool hasTarget = false)
    {
        query = query.Trim();
        // Enter must never complete a reminder, send mail or change folders when the user meant to file.
        if (hasTarget && (query.Equals("done", StringComparison.OrdinalIgnoreCase) ||
            query.Equals("archive", StringComparison.OrdinalIgnoreCase))) return name == "Done";
        if (hasTarget && name == "Go to Done" && NamesDoneAction(query)) return false;
        if (name == "Clear selection" && ("deselect all".StartsWith(query, StringComparison.OrdinalIgnoreCase) ||
            query.Equals("select none", StringComparison.OrdinalIgnoreCase))) return true;
        var aliases = name switch
        {
            _ when name.StartsWith("Select first ", StringComparison.Ordinal) ||
                name.StartsWith("Select all loaded ", StringComparison.Ordinal) => "all",
            "Done" => "archive",
            "Go to Done" => "archived",
            "Move to Inbox" => "restore return",
            "Show unread mail" => "inbox filter messages",
            "Show full inbox" => "go to inbox clear unread filter",
            "Show reading pane" or "Hide reading pane" => "split view preview side by side layout",
            "Show context sidebar" or "Hide context sidebar" => "contacts contact details right sidebar layout",
            "Show mailbox sidebar" or "Hide mailbox sidebar" => "mailboxes folders left sidebar layout",
            "Show shortcut bar" or "Hide shortcut bar" => "layout",
            "Go to Follow-ups" => "reminders followups",
            "Go to Outbox" => "scheduled mail send later",
            "Send later…" or "Change send time…" => "schedule sending send later",
            "Remind me if nobody replies…" => "follow-up followup reminder",
            _ => ""
        };
        if (aliases.Length == 0) return name.Contains(query, StringComparison.CurrentCultureIgnoreCase);
        return query.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).All(term =>
            name.Contains(term, StringComparison.CurrentCultureIgnoreCase) ||
            aliases.Contains(term, StringComparison.CurrentCultureIgnoreCase));
    }

    // Partly typed words count too. Any other word, such as "go" or "to", asks for the folder.
    private static bool NamesDoneAction(string query) =>
        query.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries) is { Length: > 0 } terms &&
        terms.All(term => "done".StartsWith(term, StringComparison.OrdinalIgnoreCase) ||
            "archive".StartsWith(term, StringComparison.OrdinalIgnoreCase));
}
