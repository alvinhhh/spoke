namespace Spoke;

public static class PaletteSearch
{
    // Settings covers the list. Build its commands from navigation alone, without a selection or an undo step.
    public static List<(string Name, string Keys, T Run)> SettingsCommands<T>(T back, T search,
        IEnumerable<(string Name, string Keys, T Run)> folders) =>
        [("Back", "Esc", back), ("Search", "Ctrl+F", search), .. folders.Select(f => ("Go to " + f.Name, f.Keys, f.Run))];

    // Keep every target, including non-mail entries. A partial selection would describe the wrong action.
    public static string? SelectionLabel(bool visible, (ThreadKey? Thread, Row? Mail)[] targets,
        IReadOnlyDictionary<string, string> mailboxes)
    {
        if (!visible || targets.Length == 0 || targets.Any(t =>
            t.Mail == null || t.Mail.Folder == "drafts" || t.Mail.Key != t.Thread)) return null;
        if (targets.Length > 1) return $"{targets.Length} conversations";

        var row = targets[0].Mail!;
        string[] fields = [mailboxes.GetValueOrDefault(row.AccountId, ""), row.Sender, row.Subject];
        var label = string.Join(" · ", fields.Where(s => !string.IsNullOrWhiteSpace(s))
            .Select(s => string.Join(" ", s.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries))));
        return label.Length == 0 ? null : label;
    }

    private static bool IsDone(string query) => query.Equals("done", StringComparison.OrdinalIgnoreCase) ||
        query.Equals("archive", StringComparison.OrdinalIgnoreCase);

    public static (List<T> Matches, int SelectedIndex) Filter<T>(IEnumerable<T> commands, Func<T, string> name,
        string query, bool hasTarget)
    {
        query = query.Trim();
        var matches = commands.Where(c => Matches(name(c), query, hasTarget));
        if (IsDone(query))
            matches = matches.OrderBy(c => name(c) switch { "Done" => 0, "Go to Done" => 1, _ => 2 });
        else if (query.Equals("inbox", StringComparison.OrdinalIgnoreCase))
            matches = matches.OrderBy(c => name(c) switch
            {
                "Go to Inbox" or "Show full inbox" => 0, "Move to Inbox" => 1, _ => 2
            });

        var items = matches.ToList();
        // If Done was blocked, leave the folder available by arrow or click without redirecting Enter.
        int selected = hasTarget && IsDone(query) ? items.FindIndex(c => name(c) == "Done") :
            items.Count == 0 ? -1 : 0;
        return (items, selected);
    }

    public static bool Matches(string name, string query, bool hasTarget = false)
    {
        query = query.Trim();
        if (hasTarget && IsDone(query)) return name is "Done" or "Go to Done";
        if (hasTarget && name is ("Go to Done" or FollowUp.StopLabel or "Send & Done" or "Schedule & Done") &&
            NamesDoneAction(query)) return false;
        // Match the old phrase literally. Splitting it would match "to done" via "stop".
        if (name == FollowUp.StopLabel && "Done with reminder".Contains(query, StringComparison.CurrentCultureIgnoreCase))
            return true;
        if (name == "Clear selection" && ("deselect all".StartsWith(query, StringComparison.OrdinalIgnoreCase) ||
            query.Equals("select none", StringComparison.OrdinalIgnoreCase))) return true;
        // Leave a bare "undo" or "send" for the mail action.
        if (name == "Settings" && query.ToLowerInvariant() is "undo send" or "undo send delay" or "undo send duration" or
            "accounts" or "account settings" or "keyboard shortcuts" or "shortcuts") return true;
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
            "Folders and accounts" => "switch",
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
