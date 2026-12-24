using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.System;
using Windows.UI.Core;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private static bool Down(VirtualKey key) =>
        InputKeyboardSource.GetKeyStateForCurrentThread(key).HasFlag(CoreVirtualKeyStates.Down);

    private bool Within(Func<DependencyObject, bool> match)
    {
        if (root.XamlRoot == null) return false;
        for (var element = FocusManager.GetFocusedElement(root.XamlRoot) as DependencyObject; element != null; element = VisualTreeHelper.GetParent(element))
            if (match(element)) return true;
        return false;
    }
    private bool HasFocus(DependencyObject pane) => Within(e => e == pane);
    private bool Typing() => Within(e => e is TextBox or PasswordBox or RichEditBox or AutoSuggestBox or ComboBox);

    private async void Key(object sender, KeyRoutedEventArgs e)
    {
        if (dialog != null || closing || e.Handled || e.KeyStatus.WasKeyDown || !stage.Children.Contains(nav)) return;
        bool ctrl = Down(VirtualKey.Control), shift = Down(VirtualKey.Shift), alt = Down(VirtualKey.Menu);
        if (Down(VirtualKey.LeftWindows) || Down(VirtualKey.RightWindows)) return;
        if (Shortcut(e.Key, ctrl, shift, alt) is not Func<Task> run) return;
        e.Handled = true;
        await Run(run);
    }

    private Func<Task>? Shortcut(VirtualKey key, bool ctrl, bool shift, bool alt)
    {
        bool mailShown = split.Visibility == Visibility.Visible;
        if (alt) return key == VirtualKey.Left && narrow && detail && composer == null ? Do(Return) : null;
        if (ctrl) return (key, shift) switch
        {
            (VirtualKey.K, false) => Palette,
            (VirtualKey.F, false) when mailShown => Do(() => search.Focus(FocusState.Keyboard)),
            (VirtualKey.Enter, false) when composer != null => Send,
            (VirtualKey.Z, false) when !Typing() => Undo,
            _ => null
        };
        if (key == VirtualKey.F5) return Refresh;
        if (key == VirtualKey.F6 && mailShown) return Do(() => NextPane(shift));
        if (key == VirtualKey.Escape)
        {
            if (composer != null && HasFocus(composer.Pane)) return SaveAndClose;
            if (Typing() && mailShown) return Query == "" ? Do(FocusList) : () => Find("");
            return narrow && detail && composer == null ? Do(Return) : null;
        }
        if (Typing() || !mailShown) return null;
        if (key == VirtualKey.Enter) return HasFocus(list) && Selected is Entry entry ? () => OpenEntry(entry) : null;
        if (key == VirtualKey.Delete) return HasFocus(list) || HasFocus(reading) ? Trash : null;
        if ((int)key == 191) return shift ? Palette : Do(() => search.Focus(FocusState.Keyboard));
        return shift ? null : key switch
        {
            VirtualKey.C => () => Compose(ComposeMode.New),
            VirtualKey.R => () => Compose(ComposeMode.Reply),
            VirtualKey.A => () => Compose(ComposeMode.ReplyAll),
            VirtualKey.F => () => Compose(ComposeMode.Forward),
            VirtualKey.J => Do(() => Navigate(1)),
            VirtualKey.K => Do(() => Navigate(-1)),
            VirtualKey.E => Archive,
            VirtualKey.S => ToggleStar,
            VirtualKey.U => ToggleRead,
            VirtualKey.Z => Undo,
            _ => null
        };
    }

    private static Func<Task> Do(Action action) => () => { action(); return Task.CompletedTask; };

    private void NextPane(bool backward)
    {
        var panes = new List<(DependencyObject Pane, Action Enter)> { (nav, () => (nav.SelectedItem as Control)?.Focus(FocusState.Keyboard)) };
        if (listPane.Visibility == Visibility.Visible) panes.Add((listPane, FocusList));
        if (composer != null) panes.Add((composer.Pane, () => composer?.Body.Focus(FocusState.Keyboard)));
        else if (readerPane.Visibility == Visibility.Visible) panes.Add((readerPane, () => reading.Focus(FocusState.Keyboard)));
        // The innermost pane that holds the focus, because the sidebar control contains the others.
        int current = Math.Max(0, panes.FindLastIndex(p => HasFocus(p.Pane)));
        panes[(current + (backward ? panes.Count - 1 : 1)) % panes.Count].Enter();
    }

    private void Navigate(int by)
    {
        if (list.Items.Count == 0) return;
        int next = Math.Clamp(list.SelectedIndex + by, 0, list.Items.Count - 1);
        if (next != list.SelectedIndex || list.SelectedItems.Count > 1) list.SelectedIndex = next;
        list.ScrollIntoView(list.SelectedItem);
        list.UpdateLayout();
        FocusList();
    }

    private async Task Palette()
    {
        var commands = new List<(string Name, string Keys, Func<Task> Run)>
        {
            ("New message", "C", () => Compose(ComposeMode.New)), ("New message from another address", "", () => Compose(ComposeMode.New, true)),
            ("Reply", "R", () => Compose(ComposeMode.Reply)), ("Reply all", "A", () => Compose(ComposeMode.ReplyAll)),
            ("Forward", "F", () => Compose(ComposeMode.Forward)), ("Send this draft", "Ctrl+Enter", Send),
            ("Archive", "E", Archive), ("Move to trash", "Delete", Trash), ("Undo", "Z", Undo),
            (star.Label, "S", ToggleStar), (unread.Label, "U", ToggleRead),
            ("Snooze…", "", async () => { if (await ChooseTime("Snooze until") is long at) await Snooze(at); }),
            ("Add a label…", "", () => Label(true)), ("Remove a label…", "", () => Label(false)), ("Summarize", "", Summarize),
            ("Next conversation", "J", Do(() => Navigate(1))), ("Previous conversation", "K", Do(() => Navigate(-1))),
            ("Next pane", "F6", Do(() => NextPane(false))),
            ("Search", "/", Do(() => search.Focus(FocusState.Keyboard))), ("Set search filters…", "", ChooseFilters), ("Save this search…", "", SaveSearch),
            ("Refresh", "F5", Refresh), ("Settings", "", Do(() => nav.SelectedItem = nav.SettingsItem))
        };
        commands.AddRange(Places.OfType<Location>().Select(p => ("Go to " + p.Name, "", (Func<Task>)(() => Go(p)))));
        var filter = Input("Find a command");
        var choices = new ListView { MaxHeight = 360 };
        AutomationProperties.SetName(choices, "Commands");
        var matches = commands;
        void Filter()
        {
            matches = commands.Where(c => c.Name.Contains(filter.Text.Trim(), StringComparison.CurrentCultureIgnoreCase)).ToList();
            choices.ItemsSource = matches.Select(c => c.Keys.Length > 0 ? $"{c.Name}  ({c.Keys})" : c.Name).ToArray();
            if (matches.Count > 0) choices.SelectedIndex = 0;
        }
        filter.TextChanged += (_, _) => Filter();
        Filter();
        filter.PreviewKeyDown += (_, e) =>
        {
            if (e.Key is not (VirtualKey.Up or VirtualKey.Down) || matches.Count == 0) return;
            choices.SelectedIndex = Math.Clamp(choices.SelectedIndex + (e.Key == VirtualKey.Up ? -1 : 1), 0, matches.Count - 1);
            choices.ScrollIntoView(choices.SelectedItem);
            e.Handled = true;
        };
        if (await Ask("Commands", Column(8, filter, choices), "Run", "Close") && choices.SelectedIndex >= 0 && choices.SelectedIndex < matches.Count)
            await matches[choices.SelectedIndex].Run();
    }
}
