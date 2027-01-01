namespace Spoke;

internal enum MailShortcut
{
    None, Consume, New, Next, Previous, Open, BackToReply, Select, Done, Undo, Reply, ReplyAll, Forward,
    Star, Snooze, Move, Read, Search, Commands, Settings, Pane, Folders,
    Inbox, AllMail, Sent, Drafts, Starred, Reminders, Outbox, DoneFolder
}

// ConsoleKey uses Windows virtual-key values, so this routing can also run without WinUI.
internal sealed class MailShortcuts
{
    internal const int Timeout = 1200;
    private long? started;
    private long? generation;
    private ConsoleKey? activation;

    // Focus can switch to a text field before the key that opened it is
    // released. A fresh press in the field may repeat normally.
    internal void ClaimActivation(ConsoleKey key) => activation = key;

    // Windows sends separate key-downs for Shift, Ctrl, Alt and the Windows keys.
    // The following letter, arrow or fresh Enter owns the next navigation.
    internal bool ChangesNavigation(ConsoleKey key, bool repeat) =>
        (int)key is not (0x10 or 0x11 or 0x12 or 0x5B or 0x5C or >= 0xA0 and <= 0xA5) &&
        !(repeat && key == ConsoleKey.Enter && activation == key);

    private static readonly Dictionary<ConsoleKey, MailShortcut> destinations = new()
    {
        [ConsoleKey.I] = MailShortcut.Inbox, [ConsoleKey.E] = MailShortcut.DoneFolder,
        [ConsoleKey.A] = MailShortcut.AllMail,
        [ConsoleKey.T] = MailShortcut.Sent, [ConsoleKey.D] = MailShortcut.Drafts,
        [ConsoleKey.S] = MailShortcut.Starred, [ConsoleKey.H] = MailShortcut.Reminders,
        [ConsoleKey.L] = MailShortcut.Outbox, [ConsoleKey.G] = MailShortcut.Folders
    };

    internal static string Hint(MailShortcut destination) =>
        destination == MailShortcut.None ? "" : "G then " + destinations.Single(pair => pair.Value == destination).Key;

    internal void Cancel() => started = null;

    // Keep the original deadline so a pending destination can't become a
    // single-key action on a newly focused conversation.
    internal void InvalidateContext() => generation = null;

    internal MailShortcut Route(ConsoleKey key, long now, bool ctrl = false, bool shift = false,
        bool alt = false, bool blocked = false, bool repeat = false, long page = 0)
    {
        if (key == activation)
        {
            if (repeat) return MailShortcut.Consume;
            activation = null;
        }
        bool prefix = started is long at && now - at is >= 0 and < Timeout;
        if (prefix && repeat && key == ConsoleKey.G && !blocked && !ctrl && !shift && !alt)
        {
            InvalidateContext();
            return MailShortcut.None;
        }
        Cancel();
        if (blocked || repeat || alt) return MailShortcut.None;
        if (ctrl) return (key, shift) switch
        {
            (ConsoleKey.K, false) => MailShortcut.Commands,
            (ConsoleKey.OemComma, false) => MailShortcut.Settings,
            (ConsoleKey.F, false) => MailShortcut.Search,
            (ConsoleKey.Z, false) => MailShortcut.Undo,
            _ => MailShortcut.None
        };
        if (shift) return key switch
        {
            ConsoleKey.R => MailShortcut.ReplyAll,
            ConsoleKey.Oem2 => MailShortcut.Commands,
            _ => MailShortcut.None
        };
        if (prefix && generation == page)
        {
            // An invalid second letter must not act on the current conversation.
            if (destinations.TryGetValue(key, out var destination)) return destination;
            return (int)key is >= 'A' and <= 'Z' || key is ConsoleKey.Escape or ConsoleKey.Delete or ConsoleKey.Enter
                ? MailShortcut.Consume : MailShortcut.None;
        }
        if (key == ConsoleKey.G)
        {
            generation = page;
            started = now;
            return MailShortcut.Consume;
        }
        if (prefix && destinations.ContainsKey(key)) return MailShortcut.Consume;
        return key switch
        {
            ConsoleKey.C => MailShortcut.New,
            ConsoleKey.J => MailShortcut.Next,
            ConsoleKey.K => MailShortcut.Previous,
            ConsoleKey.Enter => MailShortcut.Open,
            ConsoleKey.X => MailShortcut.Select,
            ConsoleKey.E => MailShortcut.Done,
            ConsoleKey.Z => MailShortcut.Undo,
            ConsoleKey.R => MailShortcut.Reply,
            ConsoleKey.A => MailShortcut.ReplyAll,
            ConsoleKey.F => MailShortcut.Forward,
            ConsoleKey.S => MailShortcut.Star,
            ConsoleKey.H => MailShortcut.Snooze,
            ConsoleKey.V or ConsoleKey.L => MailShortcut.Move,
            ConsoleKey.U => MailShortcut.Read,
            ConsoleKey.Oem2 => MailShortcut.Search,
            ConsoleKey.P => MailShortcut.Pane,
            _ => MailShortcut.None
        };
    }

    // Only the message surface above an open reply gets these shortcuts.
    // Text fields and controls inside the message keep their own keys.
    internal static MailShortcut ReplyReader(ConsoleKey key, bool ctrl, bool shift, bool alt) =>
        (key, ctrl, shift, alt) switch
        {
            (ConsoleKey.Enter or ConsoleKey.R, false, false, false) => MailShortcut.BackToReply,
            (ConsoleKey.K, true, false, false) or (ConsoleKey.Oem2, false, true, false) => MailShortcut.Commands,
            _ => MailShortcut.None
        };

    internal static MailShortcut Enter(bool onRow, bool onReader, bool reading, bool sameRow) =>
        reading && (onReader || onRow && sameRow) ? MailShortcut.Reply :
        onRow ? MailShortcut.Open : MailShortcut.None;

    // Ctrl+Space can clear the last selection without moving keyboard focus.
    internal static int NextIndex(int count, int selected, int focused, int by) =>
        Math.Clamp((selected >= 0 ? selected : focused) + by, 0, count - 1);

    internal static bool CanReplyAll(Message message) => message.Folder != "drafts" &&
        (message.CanReplyAll ?? message.To.Length + message.Cc.Length > 1);
}

// Returning to the list may leave the original thread selected. Only the
// request from this visit can open an editor or ask about a saved reply.
internal sealed class ReplyRequest(QuerySlot reads, ThreadKey thread, DraftSession? editor)
{
    private readonly CancellationTokenSource source = reads.Start();
    internal bool Active => reads.Active(source);
    internal bool Current(ThreadKey? selected, DraftSession? open) =>
        Active && thread == selected && ReferenceEquals(editor, open);
    internal void Finish() => reads.Finish(source);
}

// A save can move a draft to another group or create a separate copy.
// Remember the confirmed identity, without holding the editor or its text.
internal sealed class DraftReturn(Draft saved, SearchSession results, long windowInput, long listInput)
{
    private readonly (string Account, string Id) key = (saved.AccountId, saved.Id);
    private readonly (long Generation, long Selection, long Focus, long Input) position = results.Position(listInput);

    internal bool Current(long input, long list) => input == windowInput && results.Position(list) == position;
    internal bool Matches(object source) => source is DraftRow row && (row.AccountId, row.Id) == key;
}

internal static class FilingSelection
{
    // Order and read/star flags may change while the palette is open.
    internal static bool Matches(IEnumerable<Row> expected, IEnumerable<Row> current)
    {
        static (ThreadKey, long, int, string, bool) Snapshot(Row row) =>
            (row.Key, row.At, row.Count, row.Folder, row.InInbox);
        var targets = expected.Select(Snapshot).ToHashSet();
        return targets.Count > 0 && targets.SetEquals(current.Select(Snapshot));
    }
}

// The palette can stay open across a sync. Bind the range to the conversations
// it described, including their accounts, without retaining the list's mail.
internal sealed record LoadedSelection(int Loaded, ThreadKey[] Keys)
{
    private const int Limit = 500; // Maximum conversations in one mutation.
    internal string Label => Loaded > Limit ? $"Select first {Limit} of {Loaded} loaded conversations" :
        $"Select all loaded conversations ({Loaded})";

    internal static LoadedSelection? Capture(int loaded, IEnumerable<ThreadKey?> rows, IEnumerable<string> scope)
    {
        if (loaded <= 0) return null;
        var accounts = scope.ToHashSet();
        var keys = rows.Take(Math.Min(loaded, Limit)).OfType<ThreadKey>().ToArray();
        return keys.Length == Math.Min(loaded, Limit) && keys.All(key => accounts.Contains(key.AccountId))
            ? new(loaded, keys) : null;
    }

    internal bool Includes(IEnumerable<ThreadKey?> selected)
    {
        var included = Keys.ToHashSet();
        return selected.All(key => key != null && included.Contains(key));
    }

    internal bool Matches(int loaded, IEnumerable<ThreadKey?> rows) =>
        loaded == Loaded && rows.Take(Keys.Length).SequenceEqual(Keys);
}

// Keep the conversation's place and which arrivals the reader had seen.
// A mailbox switch can keep a matching result, but never a row from another account.
internal sealed record SearchPosition(ThreadKey Key, long At, bool Related, double? Top, InboxArrivals.Position? Inbox)
{
    internal sealed record Anchor(ThreadKey Key, long At, bool Related, double Top, bool NewMailFocused);
    internal Anchor? Viewport { get; private init; }
    internal bool AtStart { get; private init; }

    internal static SearchPosition? Capture(Row row, string? account, double? top, InboxArrivals.Position? inbox = null,
        Row? first = null, double? firstTop = null, bool newMailFocused = false, bool atStart = false)
    {
        if (account != null && row.AccountId != account) return null;
        var position = new SearchPosition(row.Key, row.At, row.Related, top, inbox);
        // New mail and ordinary scrolling can leave the selection offscreen.
        if (top != null || inbox == null || inbox.AccountId != account) return position;
        if (atStart) return position with { AtStart = true };
        if (first == null || first.Key == row.Key || firstTop == null ||
            (account != null && first.AccountId != account)) return position;
        return position with { Viewport = new(first.Key, first.At, first.Related, firstTop.Value, newMailFocused) };
    }

    internal ThreadKey? VisibleAnchor(IEnumerable<Row> rows)
    {
        if (AtStart) return rows.FirstOrDefault()?.Key;
        if (Viewport is not { } first) return null;
        // Another device may have filed the visible conversation, or a
        // reply may have moved it. Stay near the same time in the Inbox.
        ThreadKey? older = null, last = null;
        foreach (var row in rows)
        {
            if (row.Key == first.Key && row.At == first.At) return row.Key;
            if (row.At < first.At) older ??= row.Key;
            last = row.Key;
        }
        return older ?? last;
    }

    internal ThreadKey[]? Restore(IEnumerable<ThreadKey?> visible, bool current) =>
        current && visible.Contains(Key) ? [Key] : null;
}

// A resize or a refresh can replace the in-flight page after the list has
// already been cleared. Only carry the position through that same visit.
internal sealed class SearchReturn(SearchPosition position, SearchSession results, long navigation, long scroll)
{
    private readonly long generation = results.Generation, selection = results.SelectionVersion;

    internal SearchPosition? Pending(long input, long list, string? account) =>
        results.Generation == generation && results.SelectionVersion == selection &&
        input == navigation && list == scroll && (account == null || account == position.Key.AccountId)
            ? position : null;
}

// New messages can move selected threads off the loaded page. Retain only
// their keys and ordering values while the replacement list is fetched.
internal sealed class SelectionWindow
{
    private readonly bool followUps;
    private readonly Dictionary<ThreadKey, (long At, bool Related)> pending = [];
    private readonly HashSet<ThreadKey> boundaries = [];

    internal SelectionWindow(SearchPosition position)
    {
        pending[position.Key] = (position.At, position.Related);
        if (position.Viewport is { } first) pending[first.Key] = (first.At, first.Related);
    }

    public SelectionWindow(IEnumerable<Row> selected, bool followUps)
    {
        this.followUps = followUps;
        foreach (var row in selected)
            pending[row.Key] = (followUps ? row.FollowUp?.Due ?? 0 : row.At, row.Related);
    }

    public bool NeedsMore(Row[] rows)
    {
        if (pending.Count == 0 || rows.Length == 0) return false;
        foreach (var row in rows) pending.Remove(row.Key);
        var last = rows[^1];
        if (pending.Count == 0 || !boundaries.Add(last.Key)) return false;
        if (followUps) return last.FollowUp is { } next && pending.Values.Any(item => item.At >= next.Due);
        return pending.Values.Any(item => item.Related != last.Related ? item.Related : item.At <= last.At);
    }

    // Done can shrink the last page, even to an empty inbox. Make room for
    // the restored rows. A full page already filled the gaps with older mail.
    internal static int RefreshCount(int loaded, int added, bool more, ThreadKey[]? inboxRestore)
    {
        int restored = inboxRestore?.Length ?? 0;
        int count = loaded + added;
        return Math.Max(50, more ? Math.Max(count, restored) : count + restored);
    }

    public static bool LostSelection(int selected, int retained) => selected > 1 && retained != selected;

    // Undo can name another conversation beyond the page. Keep the current
    // selection available until we know whether the receipt has a visible row.
    internal static bool WantsSidebarRow(ThreadKey key, IEnumerable<ThreadKey?> selected, ThreadKey[]? restore) =>
        selected.Contains(key) || restore?.Contains(key) == true;

    internal static ThreadKey[]? VisibleRestore(ThreadKey[]? restore, IEnumerable<ThreadKey?> loaded) =>
        restore != null && loaded.Any(key => key != null && restore.Contains(key)) ? restore : null;

    // A delivery can move a cached conversation ahead of the page just read.
    internal static int SidebarIndex(IEnumerable<long> dates, long at) => dates.TakeWhile(date => date >= at).Count();
}
