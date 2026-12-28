namespace Spoke;

internal enum MailShortcut
{
    None, Consume, New, Next, Previous, Open, Select, Done, Undo, Reply, ReplyAll, Forward,
    Star, Snooze, Move, Read, Search, Commands, Settings, Pane, Folders,
    Inbox, AllMail, Sent, Drafts, Starred, Reminders, Outbox, DoneFolder
}

// ConsoleKey uses Windows virtual-key values, so this routing can also run without WinUI.
internal sealed class MailShortcuts
{
    internal const int Timeout = 1200;
    private long? started;
    private long generation;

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

    internal MailShortcut Route(ConsoleKey key, long now, bool ctrl = false, bool shift = false,
        bool alt = false, bool blocked = false, bool repeat = false, long page = 0)
    {
        bool prefix = started is long at && generation == page && now - at is >= 0 and < Timeout;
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
        if (prefix)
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

    internal static MailShortcut Enter(bool onRow, bool onReader, bool reading, bool sameRow) =>
        reading && (onReader || onRow && sameRow) ? MailShortcut.Reply :
        onRow ? MailShortcut.Open : MailShortcut.None;

    // Ctrl+Space can clear the last selection without moving keyboard focus.
    internal static int NextIndex(int count, int selected, int focused, int by) =>
        Math.Clamp((selected >= 0 ? selected : focused) + by, 0, count - 1);

    internal static bool CanReplyAll(Message message) => message.Folder != "drafts" &&
        (message.CanReplyAll ?? message.To.Length + message.Cc.Length > 1);
}
