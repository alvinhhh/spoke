// Used only by test-desktop.ps1, which compiles it in Windows PowerShell 5.1. Keep to C# 5 and ASCII.
// Finds and operates controls inside one window. It never searches the desktop.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public sealed class SpokeTestWindow
{
    // UI Automation control types.
    public const int Button = 50000, CheckBox = 50002, Edit = 50004, Hyperlink = 50005, ListItem = 50007, List = 50008, Text = 50020, Thumb = 50027;

    private const int BoundingRectangle = 30001, ControlType = 30003, Name = 30005, IsEnabled = 30010, IsOffscreen = 30022, ItemStatus = 30026;
    private const int HasKeyboardFocus = 30008, AutomationId = 30011, HasValue = 30043, Value = 30045, ExpandCollapseState = 30070, IsSelected = 30079;
    private const int InvokePattern = 10000, ValuePattern = 10002, ExpandCollapsePattern = 10005, Descendants = 4;

    private readonly IntPtr window;
    private readonly int processId;
    private readonly IUIAutomation automation;

    // Why the last call found or did nothing, when there is more to say than that the control is missing. No screen text.
    public string Problem { get; private set; }

    public SpokeTestWindow(IntPtr window, int processId)
    {
        int owner;
        GetWindowThreadProcessId(window, out owner);
        if (owner != processId || !IsAppWindow(window)) throw new ArgumentException("This is not a window of the started app.");
        this.window = window;
        this.processId = processId;
        // Without this, Windows scales coordinates for a display that is not at 100%.
        SetThreadDpiAwarenessContext(new IntPtr(-4));
        automation = (IUIAutomation)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("ff48dba4-60ef-4201-aa87-54103eef594e"), true));
    }

    public static bool IsAppWindow(IntPtr window)
    {
        var name = new StringBuilder(256);
        return window != IntPtr.Zero && GetClassName(window, name, name.Capacity) > 0 && name.ToString() == "WinUIDesktopWin32WindowClass";
    }

    // On screen, with exactly this name.
    public bool Shows(int type, string name)
    {
        return Try(delegate { return Find(type, n => n == name, true) != null; });
    }

    public bool ShowsToolbarReply(string name)
    {
        return Try(delegate {
            return Find(automation.ElementFromHandle(window), Button, n => n == name, true, "ReaderToolbarReply") != null;
        });
    }

    // On screen, with a name that contains every part.
    public bool ShowsParts(int type, params string[] parts)
    {
        return Try(delegate { return Find(type, n => ContainsAll(n, parts), true) != null; });
    }

    public bool HiddenParts(int type, params string[] parts)
    {
        return Try(delegate { return Find(type, n => ContainsAll(n, parts), true) == null; });
    }

    // Present, even if it has to be scrolled into view.
    public bool Exists(int type, string name)
    {
        return Try(delegate { return Find(type, n => n == name, false) != null; });
    }

    // False also when the window could not be read, so a failed search never counts as absence.
    public bool Absent(int type, string name)
    {
        return Try(delegate { return Find(type, n => n == name, false) == null; });
    }

    public bool RowAbsent(params string[] parts)
    {
        return Try(delegate { return Find(ListItem, n => ContainsAll(n, parts), false) == null; });
    }

    public bool RowSelected(params string[] parts)
    {
        return Try(delegate
        {
            var row = Find(ListItem, n => ContainsAll(n, parts), true);
            return row != null && Equals(row.GetCurrentPropertyValue(IsSelected), true);
        });
    }

    // Check the whole two-account fixture, including the selection before Delete.
    public bool DraftRows(string[] first, string[] second, int selected)
    {
        return Try(delegate
        {
            var found = automation.ElementFromHandle(window).FindAll(Descendants, automation.CreatePropertyCondition(ControlType, ListItem));
            var rows = new List<IUIAutomationElement>();
            for (int i = 0; found != null && i < found.GetLength(); i++)
            {
                var row = found.GetElement(i);
                var name = row.GetCurrentPropertyValue(Name) as string;
                if (name != null && name.Contains("Mailbox ") && Visible(row)) rows.Add(row);
            }
            if (rows.Count != (second == null ? 1 : 2)) return false;
            rows.Sort((a, b) => ((double[])a.GetCurrentPropertyValue(BoundingRectangle))[1]
                .CompareTo(((double[])b.GetCurrentPropertyValue(BoundingRectangle))[1]));
            for (int i = 0; i < rows.Count; i++)
            {
                var name = rows[i].GetCurrentPropertyValue(Name) as string;
                if (name == null || !ContainsAll(name, i == 0 ? first : second)) return false;
                if (selected >= 0 && !Equals(rows[i].GetCurrentPropertyValue(IsSelected), selected == i)) return false;
            }
            return true;
        });
    }

    // Only the disposable runner's sample settings. Never set a password or invoke Connect.
    public bool EnterSetupAddress() { return SetSetupField("Email address", "", "sample@web.de"); }

    public bool MismatchSetupPort() { return SetSetupField("Outgoing port", "587", "465"); }

    public bool RestoreSetupPort() { return SetSetupField("Outgoing port", "465", "587"); }

    public bool EditSetupServers()
    {
        return SetSetupField("User name for incoming mail", "sample@web.de", "sample-in") &&
            SetSetupField("User name for outgoing mail", "sample@web.de", "sample-out") &&
            SetSetupField("Outgoing port", "465", "2525");
    }

    public bool ChooseSeparatePasswords()
    {
        return Try(delegate
        {
            if (Find(Edit, n => n == "Outgoing app password", true) != null) return true;
            var choice = Find(CheckBox, n => n == "Use a different password for sending", true);
            if (choice == null) return false;
            choice.SetFocus();
            return Key(choice, 0x20);
        });
    }

    // One enabled Edit servers button above the password field, which keeps the initial focus. Does not read the password.
    public bool EditBeforePassword(bool separate = false)
    {
        return Try(delegate
        {
            var root = automation.ElementFromHandle(window);
            var password = Find(root, Edit, n => n == (separate ? "Incoming app password" : "App password"), true);
            if (separate != (Find(root, Edit, n => n == "Outgoing app password", true) != null)) return false;
            var buttons = root.FindAll(Descendants, automation.CreatePropertyCondition(Name, "Edit servers"));
            IUIAutomationElement edit = null;
            for (int i = 0, count = buttons == null ? 0 : buttons.GetLength(); i < count; i++)
            {
                var element = buttons.GetElement(i);
                if (!Equals(element.GetCurrentPropertyValue(ControlType), Button)) continue;
                if (edit != null) { Problem = "Edit servers appears twice."; return false; }
                edit = element;
            }
            if (password == null || edit == null || !Visible(edit) || !Equals(edit.GetCurrentPropertyValue(IsEnabled), true)) return false;
            var above = (double[])edit.GetCurrentPropertyValue(BoundingRectangle);
            var below = (double[])password.GetCurrentPropertyValue(BoundingRectangle);
            if (above[1] + above[3] > below[1]) { Problem = "Edit servers is not above the password."; return false; }
            if (Equals(password.GetCurrentPropertyValue(HasKeyboardFocus), true)) return true;
            Problem = "The password field does not have keyboard focus.";
            return false;
        });
    }

    private bool SetSetupField(string field, string initial, string replacement)
    {
        return Try(delegate
        {
            var box = Find(Edit, n => n == field, field == "Email address");
            if (box == null || Find(Button, n => n == "Continue", true) == null ||
                !Equals(box.GetCurrentPropertyValue(IsEnabled), true) || !Equals(box.GetCurrentPropertyValue(HasValue), true)) return false;
            var current = box.GetCurrentPropertyValue(Value) as string;
            if (current == replacement) return true;
            if (current != initial) return false;
            var pattern = box.GetCurrentPattern(ValuePattern) as IUIAutomationValuePattern;
            if (pattern == null) return false;
            pattern.SetValue(replacement);
            return false;
        });
    }

    public bool PreviewHolds(string field, string expected)
    {
        return Try(delegate
        {
            var box = Find(Edit, n => n == field, true);
            var content = box == null ? null : box.GetCurrentPropertyValue(Value) as string;
            return content != null && content.TrimEnd('\r', '\n') == expected;
        });
    }

    public bool Disabled(string button)
    {
        return Try(delegate
        {
            var element = Find(Button, n => n == button, true);
            return element != null && !(bool)element.GetCurrentPropertyValue(IsEnabled);
        });
    }

    public bool Press(string button, string id = null) { return Activate(Button, n => n == button, id); }
    public bool PressParts(params string[] parts) { return Activate(Button, n => ContainsAll(n, parts), null); }

    // Offscreen controls can be omitted from the automation tree. Scroll the
    // reader, then look up the live button again before sending it a key.
    private bool RevealReaderFooter(IUIAutomationElement page, string reason)
    {
        Problem = reason;
        if (!Equals(page.GetCurrentPropertyValue(HasKeyboardFocus), true)) page.SetFocus();
        else if (!Key(page, 0x23)) Problem += " Could not send End to the reader.";
        return false;
    }

    // These must be controls inside the conversation, not items in a toolbar menu.
    public bool ReaderActions(string replyName, bool group)
    {
        return Try(delegate
        {
            var page = First(automation.ElementFromHandle(window), AutomationId, "ConversationReader", Visible);
            if (page == null) return false;
            var reply = Find(page, Button, n => n == replyName, false, "ConversationReply");
            var forward = Find(page, Button, n => n == "Forward", false, "ConversationForward");
            if (reply == null || forward == null) return RevealReaderFooter(page, "Missing Reply or Forward in the reader.");
            if (!Visible(forward)) return RevealReaderFooter(page, "Forward is offscreen.");
            var all = Find(page, Button, n => n.StartsWith("Reply all", StringComparison.Ordinal), false, "ConversationReplyAll");
            if (group != (all != null && Visible(all))) return false;
            var view = (double[])page.GetCurrentPropertyValue(BoundingRectangle);
            var buttons = group ? new[] { reply, all, forward } : new[] { reply, forward };
            foreach (var action in buttons)
            {
                if (!Visible(action) || !Equals(action.GetCurrentPropertyValue(IsEnabled), true)) return false;
                var bounds = (double[])action.GetCurrentPropertyValue(BoundingRectangle);
                if (bounds[0] < view[0] - 1 || bounds[0] + bounds[2] > view[0] + view[2] + 1 ||
                    bounds[1] < view[1] - 1 || bounds[1] + bounds[3] > view[1] + view[3] + 1) return false;
            }
            return true;
        });
    }

    public bool ReaderAction(string name, string id, bool keyboard = false)
    {
        return Try(delegate
        {
            var page = First(automation.ElementFromHandle(window), AutomationId, "ConversationReader", Visible);
            if (page == null) { Problem = "The conversation reader is not visible."; return false; }
            var action = First(page, AutomationId, id, e => Equals(e.GetCurrentPropertyValue(ControlType), Button));
            if (action == null) return RevealReaderFooter(page, id + " is missing from the reader.");
            if (!Equals(action.GetCurrentPropertyValue(Name), name)) { Problem = id + " has an unexpected label."; return false; }
            if (!Equals(action.GetCurrentPropertyValue(IsEnabled), true)) { Problem = id + " is disabled."; return false; }
            if (!Visible(action)) return RevealReaderFooter(page, id + " is offscreen.");
            if (keyboard && !Equals(action.GetCurrentPropertyValue(HasKeyboardFocus), true))
            {
                Problem = id + " has not taken focus.";
                action.SetFocus();
                return false;
            }
            if (keyboard ? Key(action, 0x0D) : Invoke(action)) return true;
            Problem = "Could not activate " + id + ".";
            return false;
        });
    }

    public bool ReaderMoveToInbox()
    {
        return Try(delegate
        {
            var root = automation.ElementFromHandle(window);
            if (First(root, AutomationId, "ConversationReader", Visible) == null) return false;
            // The sidebar still has a Done folder. Only the reader action must disappear.
            if (First(root, AutomationId, "DoneConversation", Visible) != null) return false;
            var restore = Find(root, Button, n => n == "Move to Inbox", true, "MoveConversationToInbox");
            return restore != null && Equals(restore.GetCurrentPropertyValue(IsEnabled), true) && Invoke(restore);
        });
    }

    // Invoke the checkmark belonging to one row, without hovering or selecting it.
    public bool RowDone(bool keyboard, params string[] parts)
    {
        return RowAction("Done", "DoneConversation", keyboard, parts);
    }

    public bool RowMoveToInbox(bool keyboard, params string[] parts)
    {
        return RowAction("Move to Inbox", "MoveConversationToInbox", keyboard, parts);
    }

    public bool RowCanMoveToInbox(params string[] parts)
    {
        return Try(delegate
        {
            var row = Find(ListItem, n => ContainsAll(n, parts), true);
            var restore = row == null ? null : Find(row, Button, n => n == "Move to Inbox", true, "MoveConversationToInbox");
            var done = row == null ? null : Find(row, Button, n => n == "Done", true, "DoneConversation");
            return restore != null && Equals(restore.GetCurrentPropertyValue(IsEnabled), true) && done == null;
        });
    }

    // Whether the last DoubleClickDone pressed the second row in time. If not, that attempt proves nothing.
    public bool SecondDoneLanded { get; private set; }

    // Double-click Done on one row with the mouse, holding the second press until the next row's Done
    // has moved under the pointer. UI Automation's Invoke would bypass the pointer handling under test.
    // False means nothing was clicked, so the caller can ask again. True means the first row was clicked.
    public bool DoubleClickDone(string[] first, string[] second)
    {
        SecondDoneLanded = false;
        return Try(delegate
        {
            var done = DoneButton(first);
            var next = DoneButton(second);
            if (done == null || next == null) { Problem = "Both rows need an enabled Done button."; return false; }
            Spot point;
            if (!PointAt(done, out point)) return false;
            if (Contains(next, point)) { Problem = "The two Done buttons overlap."; return false; }

            // Start before the first press and stop after the second, so the measured time is never too short.
            long limit = GetDoubleClickTime();
            var clock = System.Diagnostics.Stopwatch.StartNew();
            if (!LeftClick(null)) return false;

            // The first row is on its way out. From here on, never return false or let Try do so.
            Problem = "The next Done button did not settle under the pointer within the double-click time.";
            string settled = null;
            while (clock.ElapsedMilliseconds < limit - 50)
            {
                try
                {
                    if (next == null) next = DoneButton(second);
                    var place = next == null ? null : Place(next);
                    if (place != null && place == settled && AtPointer(next, point)
                        && Equals(next.GetCurrentPropertyValue(IsEnabled), true) && clock.ElapsedMilliseconds < limit - 50)
                    {
                        var previous = next.GetCurrentPropertyValue(ItemStatus) as string;
                        long pressed = 0;
                        if (!LeftClick(delegate { pressed = clock.ElapsedMilliseconds; })) return true;
                        if (pressed > limit) throw new System.IO.IOException("The second press came after the double-click time.");
                        // WinUI can report the list item itself for a hit on the icon.
                        // Require the next button's actual pointer Click, including release.
                        while (clock.ElapsedMilliseconds < limit + 750)
                        {
                            if (Try(delegate
                            {
                                var target = DoneButton(second);
                                var stamp = target == null ? null : target.GetCurrentPropertyValue(ItemStatus) as string;
                                return !string.IsNullOrEmpty(stamp) && stamp != previous;
                            }))
                            {
                                SecondDoneLanded = true;
                                Problem = null;
                                break;
                            }
                            Thread.Sleep(15);
                        }
                        if (!SecondDoneLanded) Problem = "The next Done button did not receive the second click.";
                        return true;
                    }
                    settled = place;
                }
                // The list may rebuild the row while it moves. Look it up again.
                catch (COMException) { next = null; settled = null; }
                catch (TimeoutException) { next = null; settled = null; }
                catch (InvalidOperationException) { next = null; settled = null; }
                Thread.Sleep(15);
            }
            return true;
        });
    }

    // Undo with the mouse. Windows queues this behind an earlier click, so it can't overtake a second Done.
    public bool ClickUndo()
    {
        return Try(delegate
        {
            var undo = Find(Button, n => n == "Undo", true);
            Spot point;
            return undo != null && Equals(undo.GetCurrentPropertyValue(IsEnabled), true) && PointAt(undo, out point) && LeftClick(null);
        });
    }

    private IUIAutomationElement DoneButton(string[] parts)
    {
        var row = Find(ListItem, n => ContainsAll(n, parts), true);
        var done = row == null ? null : Find(row, Button, n => n == "Done", true, "DoneConversation");
        return done != null && Equals(done.GetCurrentPropertyValue(IsEnabled), true) ? done : null;
    }

    // Move the pointer to the middle of a button and confirm that a press there would reach it.
    private bool PointAt(IUIAutomationElement button, out Spot point)
    {
        var place = (double[])button.GetCurrentPropertyValue(BoundingRectangle);
        point = new Spot { X = (int)(place[0] + place[2] / 2), Y = (int)(place[1] + place[3] / 2) };
        if (!Covers(point)) return false;
        if (GetForegroundWindow() != window)
        {
            SetForegroundWindow(window);
            Problem = "The sample window is not in front.";
            return false;
        }
        if (!SetCursorPos(point.X, point.Y)) { Problem = "Could not position the mouse."; return false; }
        Thread.Sleep(200);
        if (GetAsyncKeyState(1) < 0) { Problem = "A mouse button is already held down."; return false; }
        if (AtPointer(button, point)) return true;
        Problem = "The button is not under the pointer.";
        return false;
    }

    private static bool Contains(IUIAutomationElement element, Spot point)
    {
        var place = element.GetCurrentPropertyValue(BoundingRectangle) as double[];
        return place != null && place.Length == 4 && point.X > place[0] && point.X < place[0] + place[2] - 1
            && point.Y > place[1] && point.Y < place[1] + place[3] - 1;
    }

    private bool AtPointer(IUIAutomationElement button, Spot point)
    {
        Spot pointer;
        return GetCursorPos(out pointer) && pointer.X == point.X && pointer.Y == point.Y
            && GetForegroundWindow() == window && Covers(point) && Contains(button, point);
    }

    // False only if the button never went down. It is always released.
    private bool LeftClick(Action whileDown)
    {
        if (!LeftButton(2)) { Problem = "Windows refused the mouse press."; return false; }
        try
        {
            if (whileDown != null) whileDown();
            Thread.Sleep(50);
        }
        finally
        {
            if (!LeftButton(4)) throw new System.IO.IOException("Windows could not release the mouse button.");
        }
        return true;
    }

    private static bool LeftButton(uint flag)
    {
        return SendInput(1, new[] { new Input { MouseFlags = flag } }, Marshal.SizeOf(typeof(Input))) == 1;
    }

    private bool RowAction(string name, string id, bool keyboard, string[] parts)
    {
        return Try(delegate
        {
            var row = Find(ListItem, n => ContainsAll(n, parts), true);
            var action = row == null ? null : Find(row, Button, n => n == name, true, id);
            if (action == null || !Equals(action.GetCurrentPropertyValue(IsEnabled), true)) return false;
            if (keyboard && !Equals(action.GetCurrentPropertyValue(HasKeyboardFocus), true))
            {
                action.SetFocus();
                return false;
            }
            return keyboard ? Key(action, 0x0D) : Invoke(action);
        });
    }

    public bool ReviewLink(string label) { return Activate(Hyperlink, n => n == label, null); }

    // A history button's accessible name includes a localized date and an optional unread prefix.
    public bool PressHistory(string subject)
    {
        return Activate(Button, n => n.StartsWith(subject + " \u00b7 ", StringComparison.Ordinal) ||
            n.StartsWith("Unread \u00b7 " + subject + " \u00b7 ", StringComparison.Ordinal), null);
    }

    private bool Activate(int type, Predicate<string> matches, string id)
    {
        return Try(delegate
        {
            var element = Find(automation.ElementFromHandle(window), type, matches, true, id);
            if (element == null || !(bool)element.GetCurrentPropertyValue(IsEnabled)) return false;
            if (Invoke(element)) return true;
            Problem = "The control cannot be invoked through UI Automation.";
            return false;
        });
    }

    // Opens a list row. WinUI rows may not offer the invoke pattern, so then this clicks once on the sender's name.
    public bool OpenRow(params string[] parts)
    {
        return Try(delegate
        {
            var row = Find(ListItem, n => ContainsAll(n, parts), true);
            return row != null && (Invoke(row) || Click(row));
        });
    }

    // Tab from the reader, allowing for a selectable subject with the same name. Never tab past the disclosure.
    public bool ReachEarlier(string subject, string preview)
    {
        return Try(delegate
        {
            var focused = Focused();
            if (focused == null) return false;
            if (Disclosure(focused, preview, false)) return true;
            var id = focused.GetCurrentPropertyValue(AutomationId) as string;
            if (id == "ConversationReader" || focused.GetCurrentPropertyValue(Name) as string == subject)
                Problem = Key(focused, 0x09) ? "Tab was sent to the reader." : "The reader lost focus before Tab.";
            else Problem = FocusReport(focused, preview);
            return false;
        });
    }

    // The same button must retain focus through each change of its accessible name and state.
    public bool EarlierKey(string namePart, bool expanded, string key)
    {
        if (key != "Space" && key != "R") throw new ArgumentException("Unexpected reader key.");
        return Try(delegate
        {
            var focused = Focused();
            if (focused == null) return false;
            if (!Disclosure(focused, namePart, expanded)) { Problem = FocusReport(focused, namePart); return false; }
            return Key(focused, key == "Space" ? (ushort)0x20 : (ushort)0x52);
        });
    }

    private static bool Disclosure(IUIAutomationElement element, string part, bool expanded)
    {
        var name = element.GetCurrentPropertyValue(Name) as string;
        return (int)element.GetCurrentPropertyValue(ControlType) == Button && name != null && name.Contains(part)
            && Equals(element.GetCurrentPropertyValue(ExpandCollapseState), expanded ? 1 : 0) && Visible(element);
    }

    // Report only control metadata, including whether the expected text matched.
    private static string FocusReport(IUIAutomationElement element, string expected)
    {
        var name = element.GetCurrentPropertyValue(Name) as string;
        var state = element.GetCurrentPropertyValue(ExpandCollapseState);
        return "Focused control type " + element.GetCurrentPropertyValue(ControlType)
            + ", expected label " + (name != null && name.Contains(expected))
            + ", visible " + Visible(element) + ", expansion " + (state is int ? state.ToString() : "unavailable") + ".";
    }

    private IUIAutomationElement Focused()
    {
        CheckWindow();
        if (GetForegroundWindow() != window)
        {
            SetForegroundWindow(window);
            Problem = "The sample window is not in front.";
            return null;
        }
        // The WinUI hosting pane can report focus along with the control inside it.
        // UI Automation lists ancestors first, so take the innermost focused control.
        var matches = automation.ElementFromHandle(window).FindAll(Descendants, automation.CreatePropertyCondition(HasKeyboardFocus, true));
        int count = matches.GetLength();
        if (count > 0) return matches.GetElement(count - 1);
        Problem = "No descendant of the sample window has keyboard focus.";
        return null;
    }

    // Only type into the sample search box. The last key in "quote" is
    // also the archive shortcut, so it must never go to a conversation.
    public bool SearchQuote(bool submit, bool cancel = false, bool estimate = false)
    {
        return Try(delegate
        {
            if (Find(Button, n => n == "Close search", true) == null) return false;
            var box = Focused();
            if (box == null || !Visible(box) || !Equals(box.GetCurrentPropertyValue(ControlType), Edit)
                || !Equals(box.GetCurrentPropertyValue(HasValue), true))
            {
                Problem = "The search field does not have keyboard focus.";
                return false;
            }
            var query = box.GetCurrentPropertyValue(Value) as string;
            if (!String.Equals(query, submit ? (estimate ? "800" : "quote") : "", StringComparison.OrdinalIgnoreCase))
            {
                Problem = "The search field does not have the expected query.";
                return false;
            }
            if (submit) return Key(box, 0x0D);
            if (estimate) return Key(box, '8', '0', '0');
            // Close in the same input burst, before the debounce expires.
            return cancel ? Key(box, 'Q', 'U', 'O', 'T', 'E', 0x1B) : Key(box, 'Q', 'U', 'O', 'T', 'E');
        });
    }

    public bool FocusedEdit(string label, string text)
    {
        return Try(delegate
        {
            var box = Focused();
            return box != null && Visible(box) && Equals(box.GetCurrentPropertyValue(ControlType), Edit)
                && Equals(box.GetCurrentPropertyValue(Name), label)
                && Equals(box.GetCurrentPropertyValue(Value), text);
        });
    }

    public bool FocusedButton(string label) { return FocusedControl(Button, label); }

    public bool FocusedLink(string label) { return FocusedControl(Hyperlink, label); }

    private bool FocusedControl(int type, string label)
    {
        return Try(delegate
        {
            var control = Focused();
            if (control == null) return false;
            if (Equals(control.GetCurrentPropertyValue(ControlType), type) && Visible(control)
                && Equals(control.GetCurrentPropertyValue(Name), label)) return true;
            Problem = FocusReport(control, label);
            return false;
        });
    }

    public bool FocusedQuote(bool closeSearch, params string[] parts)
    {
        return Try(delegate
        {
            var row = Focused();
            if (row == null) return false;
            var name = row.GetCurrentPropertyValue(Name) as string;
            if (!Equals(row.GetCurrentPropertyValue(ControlType), ListItem) || !Visible(row)
                || name == null || !ContainsAll(name, parts))
            {
                Problem = FocusReport(row, parts[0]);
                return false;
            }
            return !closeSearch || Key(row, 0x1B);
        });
    }

    // Send E Z or E E Z from the selected inbox row, with no wait for the archive to finish.
    public bool ArchiveAndUndo(bool twice, params string[] parts)
    {
        return twice ? SelectedKeys(parts, 'E', 'E', 'Z') : SelectedKeys(parts, 'E', 'Z');
    }

    public bool TogglePane(params string[] parts)
    {
        return SelectedKeys(parts, 'P');
    }

    private bool SelectedKeys(string[] parts, params ushort[] keys)
    {
        return Try(delegate
        {
            var row = Focused();
            if (row == null) return false;
            var name = row.GetCurrentPropertyValue(Name) as string;
            if (!Equals(row.GetCurrentPropertyValue(ControlType), ListItem) ||
                !Equals(row.GetCurrentPropertyValue(IsSelected), true) || !Visible(row) ||
                name == null || !ContainsAll(name, parts))
            {
                var expected = Find(ListItem, n => ContainsAll(n, parts), true);
                Problem = FocusReport(row, parts[0]) + (expected == null ? " Expected row missing." :
                    " Expected row selected " + expected.GetCurrentPropertyValue(IsSelected)
                    + ", focused " + expected.GetCurrentPropertyValue(HasKeyboardFocus) + ".");
                return false;
            }
            return Key(row, keys);
        });
    }

    private bool Key(IUIAutomationElement target, params ushort[] keys)
    {
        var inputs = new Input[2 * keys.Length];
        for (int i = 0; i < keys.Length; i++)
        {
            inputs[2 * i] = new Input { Type = 1, Key = keys[i] };
            inputs[2 * i + 1] = new Input { Type = 1, Key = keys[i], Flags = 2 };
        }
        return SendKeys(target, inputs);
    }

    private bool SendKeys(IUIAutomationElement target, Input[] inputs)
    {
        // Never add keys to a shortcut already held down or retry a partial sequence.
        foreach (int modifier in new[] { 0x10, 0x11, 0x12, 0x5B, 0x5C })
            if (GetAsyncKeyState(modifier) < 0) return false;
        if (!(bool)target.GetCurrentPropertyValue(HasKeyboardFocus) || GetForegroundWindow() != window) return false;
        if (SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(Input))) != inputs.Length)
            throw new System.IO.IOException("Windows could not send the complete key sequence.");
        return true;
    }

    // Only the sample reply is edited. UI Automation can replace the body without
    // typing into whichever control happens to have focus or using the clipboard.
    public bool WriteQuoteDraft(string subject, string message)
    {
        return Try(delegate
        {
            var editor = Editor();
            return editor != null && Sender(editor, "alex@northwind.example") != null &&
                Holds(editor, "To", "maya@paper.example") &&
                SetReplyField(editor, "Subject", subject) && SetReplyField(editor, "Message", message);
        });
    }

    private bool SetReplyField(IUIAutomationElement editor, string field, string value)
    {
        var box = Find(editor, Edit, n => n == field, true);
        if (box == null || !Equals(box.GetCurrentPropertyValue(IsEnabled), true) ||
            !Equals(box.GetCurrentPropertyValue(HasValue), true)) return false;
        if (ReplyValue(box, field) == value) return true;
        var pattern = box.GetCurrentPattern(ValuePattern) as IUIAutomationValuePattern;
        if (pattern == null) return false;
        pattern.SetValue(value);
        return false; // Read it back on the next poll.
    }

    // The message editor is open and shows this sender, this one recipient and this subject.
    // Look only inside the editor, because the list and the reader name the same people.
    public bool Writes(string from, string to, string subject, string message = null)
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            if (Sender(editor, from) == null)
            {
                Problem = "The message editor does not show the expected sender next to From.";
                return false;
            }
            var body = Find(editor, Edit, n => n == "Message", true);
            if (body == null || !(bool)body.GetCurrentPropertyValue(HasKeyboardFocus))
            {
                Problem = "The reply body does not have keyboard focus.";
                return false;
            }
            foreach (var name in new[] { "Cc", "Bcc" })
            {
                // Collapsed, empty fields may remain in the raw UI Automation tree.
                var copy = Find(editor, Edit, n => n == name, false);
                if (copy == null) continue;
                if (Visible(copy) || !(bool)copy.GetCurrentPropertyValue(HasValue) || copy.GetCurrentPropertyValue(Value) as string != "")
                {
                    Problem = "The field " + name + " should be collapsed and empty.";
                    return false;
                }
            }
            return Holds(editor, "To", to) && Holds(editor, "Subject", subject) &&
                (message == null || Holds(editor, "Message", message));
        });
    }

    public bool CopyFieldsReady(string focused = "Cc")
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            var box = Find(editor, Edit, n => n == focused, true);
            return box != null && (bool)box.GetCurrentPropertyValue(HasKeyboardFocus)
                && Holds(editor, "Cc", "") && Holds(editor, "Bcc", "")
                && Find(editor, Button, n => n == "Add Cc and Bcc", true) == null;
        });
    }

    public bool FocusReplyField(string name)
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            var box = Find(editor, Edit, n => n == name, true);
            if (box == null) return false;
            if ((bool)box.GetCurrentPropertyValue(HasKeyboardFocus)) return true;
            box.SetFocus();
            return false;
        });
    }

    public bool ReplyShortcut(bool conversation, string field = "Message")
    {
        return ReplyChord(field, conversation ? 'H' : 'O');
    }

    public bool CopyShortcut(bool blind, string field)
    {
        return ReplyChord(field, blind ? 'B' : 'C');
    }

    public bool SendQuoteAndDone(string subject, string message)
    {
        return Writes("alex@northwind.example", "maya@paper.example", subject, message) &&
            ReplyChord("Message", 0x0D);
    }

    public bool ConversationFromClose()
    {
        return Try(delegate
        {
            var root = automation.ElementFromHandle(window);
            var close = Find(root, Button, n => true, true, "CloseComposer");
            if (close == null) return false;
            if (!(bool)close.GetCurrentPropertyValue(HasKeyboardFocus))
            {
                close.SetFocus();
                return false;
            }
            return ControlShift(close, 'H');
        });
    }

    private bool ReplyChord(string field, ushort key)
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            var box = Find(editor, Edit, n => n == field, true);
            if (box == null) return false;
            return ControlShift(box, key);
        });
    }

    private bool ControlShift(IUIAutomationElement target, ushort key)
    {
        return SendKeys(target, new[] {
            new Input { Type = 1, Key = 0x11 }, new Input { Type = 1, Key = 0x10 },
            new Input { Type = 1, Key = key }, new Input { Type = 1, Key = key, Flags = 2 },
            new Input { Type = 1, Key = 0x10, Flags = 2 }, new Input { Type = 1, Key = 0x11, Flags = 2 }
        });
    }

    // The send has a short deadline. Query by name and send Z in the same poll,
    // only after the list has focus and the new notice has an enabled Undo send.
    public bool UndoQuoteSend(params string[] queuedQuote)
    {
        return Try(delegate
        {
            var root = automation.ElementFromHandle(window);
            // Details may follow the status when the queue returned a To preview.
            if (Find(root, Text, n => n.StartsWith("Queued · Done after sending.", StringComparison.Ordinal), true) == null)
            {
                if (First(root, Name, "You can undo this for a few seconds.", Visible) != null)
                    throw new System.IO.IOException("The sample reply asked for send confirmation.");
                if (Find(root, Text, n => n == "Queued." || n.StartsWith("Queued. To ", StringComparison.Ordinal), true) != null)
                    throw new System.IO.IOException("The sample reply used Send instead of Send & Done.");
                return false;
            }
            // The sidebar count may be below the fold. The compact layout uses a separate button.
            Predicate<IUIAutomationElement> button = e => Equals(e.GetCurrentPropertyValue(ControlType), Button);
            if (First(root, Name, "Outbox (1)", button) == null && First(root, Name, "1 in Outbox", button) == null)
            {
                Problem = "Expected exactly one pending message across both sample mailboxes.";
                return false;
            }
            if (First(root, Name, "Undo send", e => button(e) && Visible(e) && Equals(e.GetCurrentPropertyValue(IsEnabled), true)) == null)
                return false;
            var row = Focused();
            if (row == null || !Visible(row) || !Equals(row.GetCurrentPropertyValue(ControlType), ListItem)) return false;
            // Usually the quote still has focus. Avoid a tree search during the short undo window.
            var name = row.GetCurrentPropertyValue(Name) as string;
            if ((name == null || !ContainsAll(name, queuedQuote)) &&
                Find(root, ListItem, n => ContainsAll(n, queuedQuote), true) == null)
            {
                Problem = "Expected the Work quote to announce Reply in Outbox.";
                return false;
            }
            return Key(row, 'Z');
        });
    }

    // The source file belongs to the original. Neither it nor the conversation
    // control should be mistaken for fields or attachments of the outgoing mail.
    public bool ReplySourceBar()
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            var draft = (double[])editor.GetCurrentPropertyValue(BoundingRectangle);
            double right = 0;
            foreach (var label in new[] { "Show 1 earlier message", "Preview print-quote.txt", "Save print-quote.txt", "Hide original" })
            {
                var button = Find(Button, n => n == label, true);
                if (button == null) return false;
                var rect = (double[])button.GetCurrentPropertyValue(BoundingRectangle);
                if (rect[0] < right - 1 || rect[1] + rect[3] > draft[1] + 1)
                {
                    Problem = label + " overlaps another control or the draft.";
                    return false;
                }
                right = rect[0] + rect[2];
            }
            return true;
        });
    }

    // A text with every part, inside the named area only. The conversation above the reply holds the same messages.
    public bool AreaHolds(string area, params string[] parts)
    {
        return Try(delegate
        {
            // A dialog, its title and its page can share one name.
            foreach (var place in Areas(area))
                if (Find(place, Text, n => ContainsAll(n, parts), false) != null) return true;
            Problem = "The area " + area + " is missing or does not hold the expected text.";
            return false;
        });
    }

    // The two figures must be available together before either row is opened. The corrected quote keeps
    // its question and its file, and the earlier one stays the smaller of the two.
    public bool ComparesQuotes(string area)
    {
        return Try(delegate
        {
            foreach (var place in Areas(area))
            {
                var newest = First(place, ExpandCollapseState, 0, e => Visible(e) && Named(e, "Newest, ") &&
                    Named(e, "Replying to") && Named(e, "1 attachment") && Named(e, "USD 650") &&
                    Named(e, "by Friday?"));
                var earlier = First(place, ExpandCollapseState, 0, e => Visible(e) && Named(e, "Earlier, ") &&
                    !Named(e, "Replying to") && Named(e, "USD 800"));
                var file = Find(place, Button, n => n == "Preview print-quote.txt", true);
                if (newest == null || earlier == null || file == null) continue;
                var panel = (double[])place.GetCurrentPropertyValue(BoundingRectangle);
                var first = (double[])newest.GetCurrentPropertyValue(BoundingRectangle);
                var second = (double[])earlier.GetCurrentPropertyValue(BoundingRectangle);
                var middle = (double[])file.GetCurrentPropertyValue(BoundingRectangle);
                if (first[1] >= panel[1] - 1 && first[1] + first[3] <= middle[1] + 1 && middle[1] + middle[3] <= second[1] + 1 &&
                    first[3] > second[3] * 1.3 && second[1] + second[3] <= panel[1] + panel[3] + 1) return true;
                Problem = "The two quote previews overlap, do not fit in the conversation or give the corrected quote too little room.";
                return false;
            }
            Problem = "Both distinct quote previews, the reply target and its file must be visible.";
            return false;
        });
    }

    // True once every message from this sender is unfolded in the named area. Until then each call unfolds one.
    public bool UnfoldAll(string area, string sender)
    {
        return Try(delegate
        {
            foreach (var place in Areas(area))
            {
                var folded = First(place, ExpandCollapseState, 0, e => Named(e, sender));
                if (folded == null)
                {
                    if (First(place, ExpandCollapseState, 1, e => Named(e, sender)) != null) return true;
                    continue;
                }
                var pattern = folded.GetCurrentPattern(ExpandCollapsePattern) as IUIAutomationExpandCollapsePattern;
                if (pattern == null) Problem = "The folded message cannot be unfolded through UI Automation.";
                else
                {
                    pattern.Expand();
                    Problem = "A message was still folded.";
                }
                return false;
            }
            Problem = "The area " + area + " does not show an unfolded message from the expected sender.";
            return false;
        });
    }

    // Esc goes out only while the named area has the focus, so it can never reach the reply behind a dialog.
    public bool Escape(string area)
    {
        return Try(delegate
        {
            foreach (var page in Areas(area))
            {
                if ((bool)page.GetCurrentPropertyValue(HasKeyboardFocus)) return Key(page, 0x1B);
                var child = page.FindFirst(Descendants, automation.CreatePropertyCondition(HasKeyboardFocus, true));
                if (child != null) return Key(child, 0x1B);
            }
            Problem = "The conversation does not have focus.";
            return false;
        });
    }

    public bool CanReturnToDraft()
    {
        return Try(delegate
        {
            var root = automation.ElementFromHandle(window);
            return Find(root, Button, n => n == "Back to draft", true) != null &&
                Find(root, Button, n => true, false, "CloseComposer") == null;
        });
    }

    // Both areas must be on screen and separate. A matching string in the
    // original cannot stand in for a visible address in the editor.
    public bool ReplyBelow(string name)
    {
        return Try(delegate
        {
            var editor = Editor();
            if (editor == null) return false;
            var rect = (double[])editor.GetCurrentPropertyValue(BoundingRectangle);
            foreach (var area in Areas(name))
            {
                var original = (double[])area.GetCurrentPropertyValue(BoundingRectangle);
                if (original[1] + original[3] <= rect[1] + 1) return true;
            }
            Problem = name + " does not appear above the editor.";
            return false;
        });
    }

    // Where the sender and the fields of the editor are now. Null while they can't be read.
    public string EditorLayout(string from)
    {
        string layout = null;
        Try(delegate
        {
            var editor = Editor();
            var sender = editor == null ? null : Sender(editor, from);
            if (sender == null) return false;
            var places = new StringBuilder(Place(sender));
            foreach (var name in new[] { "To", "Subject", "Message" })
            {
                var field = Find(editor, Edit, n => n == name, true);
                if (field == null)
                {
                    Problem = "The message editor does not show all of its fields.";
                    return false;
                }
                places.Append(' ').Append(Place(field));
            }
            layout = places.ToString();
            return true;
        });
        return layout;
    }

    public void Maximize()
    {
        CheckWindow();
        ShowWindowAsync(window, 3); // SW_MAXIMIZE
    }

    private void CheckWindow()
    {
        int owner;
        GetWindowThreadProcessId(window, out owner);
        if (owner != processId || !IsAppWindow(window)) throw new InvalidOperationException("The sample window is no longer available.");
    }

    // Some graphics drivers can return success but draw nothing except the title bar.
    private static bool HasContent(Bitmap image)
    {
        int dim = 255, bright = 0;
        for (int y = 70; y < image.Height - 24; y += 3)
            for (int x = 22; x < image.Width - 22; x += 3)
            {
                var pixel = image.GetPixel(x, y);
                int level = (pixel.R + pixel.G + pixel.B) / 3;
                dim = Math.Min(dim, level);
                bright = Math.Max(bright, level);
                if (bright - dim >= 60) return true;
            }
        return false;
    }

    // Draws this window alone, also when another one covers it.
    public void Save(string path, string previous)
    {
        CheckWindow();
        Bounds bounds;
        if (!GetWindowRect(window, out bounds) || bounds.Right <= bounds.Left || bounds.Bottom <= bounds.Top)
            throw new InvalidOperationException("The window has no size.");
        using (var image = Capture(bounds))
        {
            CheckWindow();
            if (!HasContent(image)) throw new InvalidOperationException("Windows returned an empty picture of the app.");
            SaveFrame(image, path, previous);
        }
    }

    private Bitmap Capture(Bounds bounds)
    {
        using (var surface = new Bitmap(bounds.Right - bounds.Left, bounds.Bottom - bounds.Top))
        {
            using (var graphics = Graphics.FromImage(surface))
            {
                var target = graphics.GetHdc();
                try
                {
                    // 2 includes content that the graphics card composes, which is all of WinUI.
                    if (!PrintWindow(window, target, 2)) throw new InvalidOperationException("Windows could not draw the window.");
                }
                finally { graphics.ReleaseHdc(target); }
            }
            // GetWindowRect includes invisible resize handles. PrintWindow leaves those
            // pixels blank. Both rectangles are in physical pixels on this DPI-aware thread.
            Bounds frame;
            const int extendedFrameBounds = 9;
            var area = new Rectangle(0, 0, surface.Width, surface.Height);
            if (DwmGetWindowAttribute(window, extendedFrameBounds, out frame, Marshal.SizeOf(typeof(Bounds))) == 0 &&
                frame.Left >= bounds.Left && frame.Top >= bounds.Top && frame.Right <= bounds.Right && frame.Bottom <= bounds.Bottom &&
                frame.Right > frame.Left && frame.Bottom > frame.Top)
                area = new Rectangle(frame.Left - bounds.Left, frame.Top - bounds.Top, frame.Right - frame.Left, frame.Bottom - frame.Top);
            return surface.Clone(area, PixelFormat.Format24bppRgb);
        }
    }

    private static void SaveFrame(Bitmap image, string path, string previous)
    {
        if (!String.IsNullOrEmpty(previous))
        {
            // UI Automation can see the dialog before the compositor draws it.
            // A blinking caret or focus border alone is not a new page.
            using (var before = new Bitmap(previous))
            {
                if (before.Size != image.Size) throw new InvalidOperationException("The window size changed.");
                int different = 0, samples = 0;
                for (int y = 64; y < image.Height - 20; y += 6)
                    for (int x = 22; x < image.Width - 22; x += 6)
                    {
                        samples++;
                        var a = before.GetPixel(x, y);
                        var b = image.GetPixel(x, y);
                        if (Math.Abs(a.R - b.R) + Math.Abs(a.G - b.G) + Math.Abs(a.B - b.B) >= 60) different++;
                    }
                if (different * 100 <= samples) throw new InvalidOperationException("The picture still shows the previous view.");
            }
        }
        image.Save(path, ImageFormat.Png);
    }

    private bool Try(Func<bool> action)
    {
        Problem = null;
        try { return action(); }
        // Controls come and go while the app loads. The caller asks again until its own time limit.
        catch (COMException e) { Problem = "UI Automation error 0x" + e.ErrorCode.ToString("X8") + "."; }
        catch (TimeoutException) { Problem = "The app did not answer UI Automation in time."; }
        catch (InvalidOperationException) { Problem = "UI Automation refused the operation."; }
        return false;
    }

    private static bool ContainsAll(string name, string[] parts)
    {
        foreach (var part in parts)
            if (name.IndexOf(part, StringComparison.Ordinal) < 0) return false;
        return parts.Length > 0;
    }

    private static bool Named(IUIAutomationElement element, string part)
    {
        var name = element.GetCurrentPropertyValue(Name) as string;
        return name != null && name.Contains(part);
    }

    private List<IUIAutomationElement> Areas(string name)
    {
        var areas = new List<IUIAutomationElement>();
        var found = automation.ElementFromHandle(window).FindAll(Descendants, automation.CreatePropertyCondition(Name, name));
        for (int i = 0, count = found == null ? 0 : found.GetLength(); i < count; i++)
        {
            var element = found.GetElement(i);
            if (Visible(element)) areas.Add(element);
        }
        return areas;
    }

    private IUIAutomationElement First(IUIAutomationElement parent, int property, object value, Predicate<IUIAutomationElement> match)
    {
        var found = parent.FindAll(Descendants, automation.CreatePropertyCondition(property, value));
        for (int i = 0, count = found == null ? 0 : found.GetLength(); i < count; i++)
        {
            var element = found.GetElement(i);
            if (match(element)) return element;
        }
        return null;
    }

    private IUIAutomationElement Editor()
    {
        var found = automation.ElementFromHandle(window).FindAll(Descendants, automation.CreatePropertyCondition(Name, "Message editor"));
        for (int i = 0, count = found == null ? 0 : found.GetLength(); i < count; i++)
        {
            var element = found.GetElement(i);
            if (Visible(element)) return element;
        }
        Problem = "The message editor is not on screen.";
        return null;
    }

    // The address has to be on the line of the From label and to the right of it.
    private IUIAutomationElement Sender(IUIAutomationElement editor, string address)
    {
        var label = Find(editor, Text, n => n == "From", true);
        var value = Find(editor, Text, n => n == address, true);
        if (label == null || value == null) return null;
        var left = label.GetCurrentPropertyValue(BoundingRectangle) as double[];
        var right = value.GetCurrentPropertyValue(BoundingRectangle) as double[];
        if (left == null || left.Length != 4 || right == null || right.Length != 4) return null;
        var middle = left[1] + left[3] / 2;
        return right[0] > left[0] && middle >= right[1] && middle <= right[1] + right[3] ? value : null;
    }

    private static string ReplyValue(IUIAutomationElement box, string field)
    {
        // WinUI uses CR for paragraph breaks. Compare all other characters exactly.
        var value = box.GetCurrentPropertyValue(Value) as string;
        return field == "Message" && value != null ? value.Replace("\r\n", "\n").Replace('\r', '\n') : value;
    }

    private bool Holds(IUIAutomationElement editor, string field, string text)
    {
        var box = Find(editor, Edit, n => n == field, true);
        if (box == null) Problem = "The message editor does not show the field " + field + ".";
        else if (!(bool)box.GetCurrentPropertyValue(HasValue)) Problem = "UI Automation cannot read the field " + field + ".";
        else if (ReplyValue(box, field) != text) Problem = "The field " + field + " does not hold the expected text.";
        else return true;
        return false;
    }

    private static string Place(IUIAutomationElement element)
    {
        var place = element.GetCurrentPropertyValue(BoundingRectangle) as double[];
        return place == null ? "" : string.Join(",", place);
    }

    private IUIAutomationElement Find(int type, Predicate<string> match, bool visible)
    {
        return Find(automation.ElementFromHandle(window), type, match, visible);
    }

    private IUIAutomationElement Find(IUIAutomationElement parent, int type, Predicate<string> match, bool visible, string id = null)
    {
        var found = parent.FindAll(Descendants, automation.CreatePropertyCondition(ControlType, type));
        for (int i = 0, count = found == null ? 0 : found.GetLength(); i < count; i++)
        {
            var element = found.GetElement(i);
            var name = element.GetCurrentPropertyValue(Name) as string;
            if (name != null && match(name) && (!visible || Visible(element)) &&
                (id == null || Equals(element.GetCurrentPropertyValue(AutomationId), id))) return element;
        }
        return null;
    }

    private static bool Visible(IUIAutomationElement element)
    {
        var place = element.GetCurrentPropertyValue(BoundingRectangle) as double[];
        return place != null && place.Length == 4 && place[2] > 0 && place[3] > 0 && !(bool)element.GetCurrentPropertyValue(IsOffscreen);
    }

    private static bool Invoke(IUIAutomationElement element)
    {
        var pattern = element.GetCurrentPattern(InvokePattern) as IUIAutomationInvokePattern;
        if (pattern == null) return false;
        pattern.Invoke();
        return true;
    }

    public bool Hover(int x, int y)
    {
        if (GetForegroundWindow() != window || !Covers(new Spot { X = x, Y = y })) return false;
        // Place the cursor inside the row, then deliver real mouse motion.
        // Setting the position alone need not raise a PointerMoved event.
        if (!SetCursorPos(x, y)) { Problem = "Could not position the mouse."; return false; }
        if (GetForegroundWindow() != window || !Covers(new Spot { X = x + 1, Y = y })) return false;
        var move = new Input { MouseX = 1, MouseFlags = 1 }; // INPUT_MOUSE, MOUSEEVENTF_MOVE
        if (SendInput(1, new[] { move }, Marshal.SizeOf(typeof(Input))) == 1) return true;
        Problem = "Windows refused mouse movement.";
        return false;
    }

    private bool Click(IUIAutomationElement row)
    {
        var place = (double[])row.GetCurrentPropertyValue(BoundingRectangle);
        // Hovering shows archive and trash buttons at the right end of a row. Stay far from them.
        if (place[2] < 400)
        {
            Problem = "The row is too narrow to click safely.";
            return false;
        }
        var point = new Spot { X = (int)place[0] + 60, Y = (int)(place[1] + place[3] / 2) };
        if (!Covers(point)) return false;
        if (!SetCursorPos(point.X, point.Y))
        {
            Problem = "Windows did not allow moving the pointer. The test needs an interactive desktop.";
            return false;
        }
        Thread.Sleep(200);
        // Checked again right before the click, so that it can't reach another app.
        if (!Covers(point)) return false;
        mouse_event(2, 0, 0, 0, UIntPtr.Zero);
        try { Thread.Sleep(50); }
        finally { mouse_event(4, 0, 0, 0, UIntPtr.Zero); }
        return true;
    }

    private bool Covers(Spot point)
    {
        if (GetAncestor(WindowFromPoint(point), 2) == window) return true;
        SetForegroundWindow(window);
        Problem = "Another window covers the row, or the row is outside the screen.";
        return false;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Spot { public int X, Y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct Bounds { public int Left, Top, Right, Bottom; }

    // Windows x64 INPUT with the KEYBDINPUT and MOUSEINPUT members of its union.
    [StructLayout(LayoutKind.Explicit, Size = 40)]
    private struct Input
    {
        [FieldOffset(0)] public uint Type;
        [FieldOffset(8)] public ushort Key;
        [FieldOffset(12)] public uint Flags;
        [FieldOffset(8)] public int MouseX;
        [FieldOffset(20)] public uint MouseFlags;
    }

    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool ShowWindowAsync(IntPtr window, int command);
    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] private static extern uint SendInput(uint count, Input[] inputs, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out int processId);
    [DllImport("user32.dll")] private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out Bounds bounds, int size);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetWindowRect(IntPtr window, out Bounds bounds);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool PrintWindow(IntPtr window, IntPtr target, uint flags);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetCursorPos(out Spot point);
    [DllImport("user32.dll")] private static extern uint GetDoubleClickTime();
    [DllImport("user32.dll")] private static extern IntPtr WindowFromPoint(Spot point);
    [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr window, uint kind);
    [DllImport("user32.dll")] private static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);

    // The order of the methods is the binary interface in UIAutomationClient.h. Those named Skip are never called.
    [ComImport, Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomation
    {
        void Skip1();
        void Skip2(); void Skip3();
        IUIAutomationElement ElementFromHandle(IntPtr window);
        void Skip5();
        void Skip6(); void Skip7(); void Skip8(); void Skip9(); void Skip10(); void Skip11(); void Skip12();
        void Skip13(); void Skip14(); void Skip15(); void Skip16(); void Skip17(); void Skip18(); void Skip19(); void Skip20();
        IUIAutomationCondition CreatePropertyCondition(int property, [MarshalAs(UnmanagedType.Struct)] object value);
    }

    [ComImport, Guid("352ffba8-0973-437c-a61f-f64cafd81df9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationCondition { }

    [ComImport, Guid("14314595-b4bc-4055-95f2-58f2e42c9855"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationElementArray
    {
        int GetLength();
        IUIAutomationElement GetElement(int index);
    }

    [ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationElement
    {
        void SetFocus(); void Skip2();
        IUIAutomationElement FindFirst(int scope, IUIAutomationCondition condition);
        IUIAutomationElementArray FindAll(int scope, IUIAutomationCondition condition);
        void Skip5(); void Skip6(); void Skip7();
        [return: MarshalAs(UnmanagedType.Struct)] object GetCurrentPropertyValue(int property);
        void Skip9(); void Skip10(); void Skip11(); void Skip12(); void Skip13();
        [return: MarshalAs(UnmanagedType.IUnknown)] object GetCurrentPattern(int pattern);
    }

    [ComImport, Guid("fb377fbe-8ea6-46d5-9c73-6499642d3059"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationInvokePattern { void Invoke(); }

    [ComImport, Guid("a94cd8b1-0844-4cd6-9d2d-640537ab39e9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationValuePattern { void SetValue([MarshalAs(UnmanagedType.BStr)] string value); }

    [ComImport, Guid("619be086-1f4e-4ee4-bafa-210128738730"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationExpandCollapsePattern { void Expand(); }
}
