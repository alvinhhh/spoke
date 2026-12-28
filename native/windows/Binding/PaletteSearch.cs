namespace Spoke;

public static class PaletteSearch
{
    public static bool Matches(string name, string query)
    {
        query = query.Trim();
        if (name == "Clear selection" && ("deselect all".StartsWith(query, StringComparison.OrdinalIgnoreCase) ||
            query.Equals("select none", StringComparison.OrdinalIgnoreCase))) return true;
        var aliases = name switch
        {
            _ when name.StartsWith("Select first ", StringComparison.Ordinal) ||
                name.StartsWith("Select all loaded ", StringComparison.Ordinal) => "all",
            "Done" => "archive",
            "Go to Done" => "archive",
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
}
