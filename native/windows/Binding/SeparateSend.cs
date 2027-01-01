namespace Spoke;

// Sending one new message as a copy for each person in To. This only decides when to offer it and whom to name in the confirmation.
// The engine checks the addresses, the count and the delivery choices again, and it alone makes the copies.
public static class SeparateSend
{
    public const int Most = 25;

    // Two readable addresses in To are enough to offer it. Whatever else is in the way is explained when it is used.
    public static bool IsOffered(Draft draft) =>
        draft.ThreadId == null && Entries(draft.To).Count(entry => Address(entry) != null) >= 2;

    // What to correct first, or null. Nobody is left out or merged to make a list fit.
    public static string? Issue(Draft draft)
    {
        if (!string.IsNullOrWhiteSpace(draft.Cc) || !string.IsNullOrWhiteSpace(draft.Bcc))
            return "To send separately, move everyone to To or clear Cc and Bcc.";
        var entries = Entries(draft.To);
        // The engine refuses an empty place in the list, even at the end.
        if (entries.Count > 1 && entries.Contains("")) return "To send separately, remove the extra comma or semicolon from To.";
        var addresses = entries.Select(Address).OfType<string>().ToArray();
        if (!string.IsNullOrWhiteSpace(draft.To) && (addresses.Length != entries.Count || draft.To.Any(char.IsControl)))
            return "To send separately, complete or correct each address in To.";
        if (addresses.Distinct(StringComparer.OrdinalIgnoreCase).Count() != addresses.Length)
            return "To send separately, remove repeated addresses from To.";
        return addresses.Length is >= 2 and <= Most ? null : $"To send separately, enter 2 to {Most} addresses in To.";
    }

    // Require 2 to 25 distinct To addresses and nobody in Cc or Bcc.
    public static string[]? Recipients(Draft draft) =>
        draft.ThreadId == null && Issue(draft) == null ? [.. Entries(draft.To)] : null;

    private static List<string> Entries(string to)
    {
        var found = new List<string>();
        bool quoted = false;
        int start = 0;
        for (int i = 0; i < to.Length; i++)
        {
            // A separator inside a quoted name is part of that name.
            if (to[i] == '"') quoted = !quoted;
            if (quoted || to[i] is not (',' or ';')) continue;
            found.Add(to[start..i].Trim());
            start = i + 1;
        }
        found.Add(to[start..].Trim());
        return found;
    }

    // What every copy asks for, in one line. Images and receipts are named only if they are on.
    public static string Delivery(TrackingSettings asks) => "Every message: " + string.Join(" · ", new[]
    {
        !asks.Pixel ? null : asks.Sample ? "shows sample opens"
            : "tracked image from " + (Uri.TryCreate(asks.Origin, UriKind.Absolute, out var service) ? service.Authority : asks.Origin),
        asks.Receipt ? "asks for a read receipt" : null,
        asks.SpokeFooter ? "“Sent with Spoke” at the end" : "no “Sent with Spoke” link"
    }.OfType<string>()) + ".";

    // Anything but one person in To alone. Text that can't be read counts as a group, because this only decides whether to ask.
    public static bool IsGroup(Draft draft)
    {
        if (!string.IsNullOrWhiteSpace(draft.Cc) || !string.IsNullOrWhiteSpace(draft.Bcc)) return true;
        bool quoted = false, ended = false, any = false;
        foreach (char c in draft.To)
        {
            if (c == '"') quoted = !quoted;
            if (!quoted && c is ',' or ';') ended = any;
            else if (!char.IsWhiteSpace(c))
            {
                if (ended) return true;
                any = true;
            }
        }
        return quoted;
    }

    // Shown above the addresses when a draft that was queued separately is about to go out as one message.
    public static string GroupNote(DraftSession session) =>
        "This message was last set to go out separately. Now everyone gets the same message, and the addresses in To and Cc are visible to all of them." +
        (session.CanSendSeparately ? $" To avoid that, cancel and choose {session.SendSeparatelyLabel}." : "");

    // The button that answers it. Plain Send would not say what is different this time.
    public static string GroupLabel(DraftSession session, bool andDone = false) =>
        session.SendLabel() + " to everyone" + (andDone ? " & Done" : "");

    private static string? Address(string entry)
    {
        // Only the last entry can have a quote that was never closed.
        if (entry.Count(c => c == '"') % 2 != 0) return null;
        var address = entry;
        int open = entry.IndexOf('<');
        if (open >= 0)
        {
            if (entry.AsSpan(0, open).ContainsAny('@', '>') || !entry.EndsWith('>')) return null;
            address = entry[(open + 1)..^1].Trim();
        }
        int at = address.IndexOf('@');
        if (at is < 1 or > 64 || at != address.LastIndexOf('@') || address.AsSpan().ContainsAny(" <>\",;:()\\") ||
            !address.All(char.IsAscii)) return null;
        bool name = address[..at].Split('.').All(part => part.Length > 0);
        bool domain = address[(at + 1)..].Split('.').All(part => part.Length is > 0 and <= 63 && part[0] != '-' && part[^1] != '-' &&
            part.All(c => char.IsAsciiLetterOrDigit(c) || c == '-'));
        return name && domain ? address : null;
    }
}
