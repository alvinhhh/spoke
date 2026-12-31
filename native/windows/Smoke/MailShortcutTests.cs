using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class MailShortcutTests
{
    public static Task Run()
    {
        var keys = new MailShortcuts();
        foreach (var (key, action) in new[]
        {
            (ConsoleKey.C, MailShortcut.New), (ConsoleKey.J, MailShortcut.Next), (ConsoleKey.K, MailShortcut.Previous),
            (ConsoleKey.Enter, MailShortcut.Open), (ConsoleKey.X, MailShortcut.Select), (ConsoleKey.E, MailShortcut.Done),
            (ConsoleKey.Z, MailShortcut.Undo), (ConsoleKey.R, MailShortcut.Reply), (ConsoleKey.A, MailShortcut.ReplyAll),
            (ConsoleKey.F, MailShortcut.Forward), (ConsoleKey.S, MailShortcut.Star), (ConsoleKey.H, MailShortcut.Snooze),
            (ConsoleKey.V, MailShortcut.Move), (ConsoleKey.L, MailShortcut.Move), (ConsoleKey.U, MailShortcut.Read),
            ((ConsoleKey)191, MailShortcut.Search), (ConsoleKey.P, MailShortcut.Pane)
        })
        {
            That(keys.Route(key, 0) == action, key.ToString());
            That(keys.Route(key, 0, blocked: true) == MailShortcut.None, "input or editor: " + key);
            That(keys.Route(key, 0, repeat: true) == MailShortcut.None, "held key: " + key);
            That(keys.Route(key, 0, alt: true) == MailShortcut.None, "Alt+" + key);
            That(keys.Route(key, 0, ctrl: true, alt: true) == MailShortcut.None, "AltGr+" + key);
        }
        That(keys.Route(ConsoleKey.R, 0, shift: true) == MailShortcut.ReplyAll, "Shift+R");
        That(keys.Route((ConsoleKey)191, 0, shift: true) == MailShortcut.Commands, "?");
        That(keys.Route(ConsoleKey.K, 0, ctrl: true) == MailShortcut.Commands, "Ctrl+K");
        That(keys.Route((ConsoleKey)188, 0, ctrl: true) == MailShortcut.Settings, "Ctrl+,");
        That(keys.Route(ConsoleKey.F, 0, ctrl: true) == MailShortcut.Search, "Ctrl+F");
        That(keys.Route(ConsoleKey.Z, 0, ctrl: true) == MailShortcut.Undo, "Ctrl+Z");
        That(keys.Route(ConsoleKey.K, 0, ctrl: true, shift: true) == MailShortcut.None, "leave snippet shortcut alone");
        foreach (var key in new[] { ConsoleKey.C, ConsoleKey.B })
            foreach (bool blocked in new[] { false, true })
                That(keys.Route(key, 0, ctrl: true, shift: true, blocked: blocked) == MailShortcut.None, "leave Cc and Bcc to the composer: " + key);
        That(keys.Route(ConsoleKey.C, 0, ctrl: true) == MailShortcut.None, "Ctrl+C copies and never starts a message");
        That(keys.Route(ConsoleKey.Enter, 0, ctrl: true) == MailShortcut.None, "leave Send alone");
        That(keys.Route(ConsoleKey.Enter, 0, shift: true) == MailShortcut.None, "no Shift+Enter reply");
        That(keys.Route(ConsoleKey.E, 0, shift: true) == MailShortcut.None, "no Shift+E archive");
        That(keys.Route(ConsoleKey.K, 0, ctrl: true, blocked: true) == MailShortcut.None, "no palette during typing");
        That(keys.Route((ConsoleKey)188, 0, ctrl: true, repeat: true) == MailShortcut.None, "no repeated settings");
        return Task.CompletedTask;
    }

    public static Task Destinations()
    {
        var keys = new MailShortcuts();
        void Start() => That(keys.Route(ConsoleKey.G, 100) == MailShortcut.Consume, "G waits for a destination");
        foreach (var (key, destination) in new[]
        {
            (ConsoleKey.I, MailShortcut.Inbox), (ConsoleKey.A, MailShortcut.AllMail), (ConsoleKey.T, MailShortcut.Sent),
            (ConsoleKey.D, MailShortcut.Drafts), (ConsoleKey.S, MailShortcut.Starred), (ConsoleKey.H, MailShortcut.Reminders),
            (ConsoleKey.L, MailShortcut.Outbox), (ConsoleKey.G, MailShortcut.Folders), (ConsoleKey.E, MailShortcut.DoneFolder)
        })
        {
            Start();
            That(keys.Route(key, 100 + MailShortcuts.Timeout - 1) == destination, "go to " + destination);
            That(MailShortcuts.Hint(destination) == "G then " + key, "palette hint for " + destination);
            That(keys.Route(ConsoleKey.I, 200) == MailShortcut.None, "one destination per G");
            if (key == ConsoleKey.G) continue;
            Start();
            keys.InvalidateContext();
            That(keys.Route(key, 110) == MailShortcut.Consume, "selection or focus changed before " + key);
            That(keys.Route(ConsoleKey.E, 120) == MailShortcut.Done, "only one key suppressed after " + key);
            Start();
            That(keys.Route(key, 110, page: 1) == MailShortcut.Consume, "mailbox or query changed before " + key);
        }
        Start();
        That(keys.Route(ConsoleKey.I, 100 + MailShortcuts.Timeout) == MailShortcut.None, "timeout");
        Start();
        That(keys.Route(ConsoleKey.Escape, 110) == MailShortcut.Consume &&
            keys.Route(ConsoleKey.S, 120) == MailShortcut.Star, "Esc cancels only the prefix");
        Start();
        keys.InvalidateContext();
        That(keys.Route(ConsoleKey.E, 100 + MailShortcuts.Timeout) == MailShortcut.Done, "context change does not extend timeout");
        Start();
        keys.InvalidateContext();
        That(keys.Route(ConsoleKey.Enter, 110) == MailShortcut.Open, "Enter belongs to the newly focused control");
        Start();
        keys.InvalidateContext();
        That(keys.Route(ConsoleKey.G, 110) == MailShortcut.Consume &&
            keys.Route(ConsoleKey.E, 120) == MailShortcut.DoneFolder, "fresh G after focus change starts a new sequence");
        Start();
        That(keys.Route(ConsoleKey.X, 110) == MailShortcut.Consume, "unknown destination cannot toggle selection");
        Start();
        That(keys.Route(ConsoleKey.E, 110) == MailShortcut.DoneFolder &&
            keys.Route(ConsoleKey.E, 120) == MailShortcut.Done, "G then E navigates once and plain E still marks Done");
        Start();
        keys.InvalidateContext();
        That(keys.Route(ConsoleKey.E, 110, blocked: true) == MailShortcut.None, "typing E cannot navigate or mark Done");
        Start();
        That(keys.Route(ConsoleKey.I, 110, blocked: true) == MailShortcut.None &&
            keys.Route(ConsoleKey.I, 120) == MailShortcut.None, "blocked input cancels the prefix");
        Start();
        That(keys.Route(ConsoleKey.A, 110, ctrl: true) == MailShortcut.None &&
            keys.Route(ConsoleKey.I, 120) == MailShortcut.None, "Ctrl+A remains native");
        Start();
        That(keys.Route(ConsoleKey.G, 110, repeat: true) == MailShortcut.None &&
            keys.Route(ConsoleKey.E, 120) == MailShortcut.Consume, "holding G never opens folders or lets E file mail");
        return Task.CompletedTask;
    }

    public static Task Context()
    {
        var jump = new MailShortcuts();
        foreach (int modifier in new[] { 16, 17, 18, 91, 92, 160, 161, 162, 163, 164, 165 })
            That(!jump.ChangesNavigation((ConsoleKey)modifier, false) && !jump.ChangesNavigation((ConsoleKey)modifier, true),
                "A modifier alone does not cancel a sidebar jump");
        jump.ClaimActivation(ConsoleKey.Enter);
        That(!jump.ChangesNavigation(ConsoleKey.Enter, true) && jump.Route(ConsoleKey.Enter, 0, repeat: true) == MailShortcut.Consume,
            "A held Open key neither interrupts the jump nor activates another control");
        That(jump.ChangesNavigation(ConsoleKey.Enter, false) && jump.Route(ConsoleKey.Enter, 1, blocked: true) == MailShortcut.None &&
            jump.ChangesNavigation(ConsoleKey.Enter, true), "A fresh Enter and its repeats still belong to the editor");
        foreach (var key in new[] { ConsoleKey.J, ConsoleKey.DownArrow, ConsoleKey.Tab, ConsoleKey.Escape, ConsoleKey.Z, (ConsoleKey)229 })
            That(jump.ChangesNavigation(key, false) && jump.ChangesNavigation(key, true),
                "Navigation, shortcuts and typing supersede a pending jump");
        That(MailShortcuts.Enter(true, false, false, false) == MailShortcut.Open, "open the focused list row");
        That(MailShortcuts.Enter(false, true, true, false) == MailShortcut.Reply, "reply in the reader");
        That(MailShortcuts.Enter(true, false, true, true) == MailShortcut.Reply, "reply beside the same selected row");
        That(MailShortcuts.Enter(true, false, true, false) == MailShortcut.Open, "Ctrl+arrow focused another row");
        That(MailShortcuts.Enter(false, false, true, true) == MailShortcut.None, "buttons and links keep Enter");
        That(MailShortcuts.Enter(false, true, false, false) == MailShortcut.None, "no loaded conversation");
        foreach (var key in new[] { ConsoleKey.Enter, ConsoleKey.R })
        {
            var routing = new MailShortcuts();
            routing.ClaimActivation(key);
            That(routing.Route(key, 0, blocked: true, repeat: true) == MailShortcut.Consume &&
                routing.Route(key, 1, blocked: true, repeat: true) == MailShortcut.Consume,
                "holding the shortcut cannot type into the reply: " + key);
            That(routing.Route(key, 2, blocked: true) == MailShortcut.None &&
                routing.Route(key, 3, blocked: true, repeat: true) == MailShortcut.None,
                "a new press and its repeats belong to the field: " + key);
            That(MailShortcuts.ReplyReader(key, false, false, false) == MailShortcut.BackToReply,
                "return to the existing reply from its original or history: " + key);
            That(MailShortcuts.ReplyReader(key, true, false, false) == MailShortcut.None &&
                MailShortcuts.ReplyReader(key, false, true, false) == MailShortcut.None &&
                MailShortcuts.ReplyReader(key, false, false, true) == MailShortcut.None, "modified key: " + key);
        }
        That(MailShortcuts.ReplyReader(ConsoleKey.K, true, false, false) == MailShortcut.Commands &&
            MailShortcuts.ReplyReader(ConsoleKey.Oem2, false, true, false) == MailShortcut.Commands,
            "the reader above a draft supports both palette shortcuts");
        That(MailShortcuts.ReplyReader(ConsoleKey.K, true, true, false) == MailShortcut.None &&
            MailShortcuts.ReplyReader(ConsoleKey.K, true, false, true) == MailShortcut.None &&
            MailShortcuts.ReplyReader(ConsoleKey.A, false, false, false) == MailShortcut.None,
            "leave snippets, AltGr and unrelated mail actions alone");
        var reads = new QuerySlot();
        var thread = new ThreadKey("work", "t");
        var first = new ReplyRequest(reads, thread, null);
        That(first.Current(thread, null) && !first.Current(new("home", "t"), null) &&
            !first.Current(new("work", "other"), null), "only the requested mailbox and thread can take focus");
        reads.Cancel();
        That(!first.Current(thread, null), "Back cancels a pending reply even while its row is still selected");
        var next = new ReplyRequest(reads, thread, null);
        first.Finish();
        That(next.Current(thread, null), "the previous completion cannot clear a new reply on the same row");
        next.Finish();
        var group = Wire.Decode<Message>("""{"ok":true,"data":{"folder":"inbox","to":["one"],"cc":["two"]}}""");
        That(MailShortcuts.CanReplyAll(group), "older messages use To and Cc");
        That(!MailShortcuts.CanReplyAll(group with { CanReplyAll = false }), "respect explicit refusal");
        That(!MailShortcuts.CanReplyAll(group with { Cc = [] }), "single recipient");
        That(MailShortcuts.CanReplyAll(group with { Cc = [], CanReplyAll = true }), "respect explicit eligibility");
        That(!MailShortcuts.CanReplyAll(group with { Folder = "drafts" }), "draft is not a reply target");

        // Choose a later row, then clear it with Ctrl+Space. Down must not restart at zero.
        That(MailShortcuts.NextIndex(8, selected: -1, focused: 4, by: 1) == 5, "Down after deselection");
        That(MailShortcuts.NextIndex(8, -1, 4, -1) == 3, "K after deselection");
        That(MailShortcuts.NextIndex(8, 2, 4, 1) == 3, "a current selection takes precedence");
        That(MailShortcuts.NextIndex(8, -1, -1, 1) == 0, "no row focused yet");
        That(MailShortcuts.NextIndex(8, -1, 7, 1) == 7, "stay at last row");
        return Task.CompletedTask;
    }
}
