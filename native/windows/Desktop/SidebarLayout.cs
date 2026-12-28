using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Shapes;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private const string ShowMailboxPane = "Show mailbox sidebar", HideMailbox = "Hide mailbox sidebar";
    private const string ShowContextPane = "Show context sidebar", HideContext = "Hide context sidebar";
    private readonly SplitView mailboxView = new(), contextView = new() { PanePlacement = SplitViewPanePlacement.Right };
    private readonly StackPanel sidebarButtons = new() { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Left };
    // Carry each sidebar up beside the caption buttons, so it reads as one column.
    private readonly Grid mailboxTop = SidebarTop(HorizontalAlignment.Left), contextTop = SidebarTop(HorizontalAlignment.Right);
    private Button showMailboxes = null!, showContext = null!;
    // Other appearance changes can still call SaveLook while sample mail is open.
    // Keep sample sidebar choices out of that snapshot.
    private Appearance sampleSidebars = new();
    private Appearance SidebarLook => sample ? sampleSidebars : look;

    private bool MailboxInline => mailboxView.IsPaneOpen && mailboxView.DisplayMode == SplitViewDisplayMode.Inline;
    private bool ContextInline => contextView.IsPaneOpen && contextView.DisplayMode == SplitViewDisplayMode.Inline;
    private bool HasInlineSidebar => MailboxInline || ContextInline;
    private static bool IsOverlay(SplitView view) => view.IsPaneOpen && view.DisplayMode == SplitViewDisplayMode.Overlay;
    private bool OverlayOpen => IsOverlay(mailboxView) || IsOverlay(contextView);

    // The system default can be a small window even on a large display. Grow it once,
    // within the current work area, leaving a maximized window alone.
    private void SizeMailWindow()
    {
        if (AppWindow.Presenter is not OverlappedPresenter { State: OverlappedPresenterState.Restored } ||
            root.XamlRoot is not XamlRoot host) return;
        var area = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Nearest)?.WorkArea;
        if (area is not { } screen) return;
        int width = Math.Min(screen.Width, (int)(1300 * host.RasterizationScale));
        if (AppWindow.Size.Width >= width) return;
        int height = Math.Min(screen.Height, Math.Max(AppWindow.Size.Height, (int)(840 * host.RasterizationScale)));
        AppWindow.MoveAndResize(new(screen.X + (screen.Width - width) / 2, screen.Y + (screen.Height - height) / 2, width, height));
    }

    private void BuildSidebars()
    {
        // Native overlays handle light dismissal and keyboard focus when the window
        // is narrow. The list, reader and both sidebar trees stay mounted on resize.
        mailboxView.Pane = MakeMailboxSidebar();
        contextView.Pane = MakeContextSidebar(ToggleContextSidebar);
        contextView.Content = split;
        mailboxView.Content = contextView;
        desk.Children.Add(mailboxView);
        // Below the drag region, which stays on top of them.
        root.Children.Insert(0, mailboxTop);
        root.Children.Insert(1, contextTop);

        showMailboxes = IconButton("\uE700", ShowMailboxPane, "Ctrl+B");
        showContext = IconButton("\uE8A0", ShowContextPane, "Ctrl+.");
        showMailboxes.Click += (_, _) => ToggleMailboxSidebar();
        showContext.Click += (_, _) => ToggleContextSidebar();
        foreach (var button in new[] { showMailboxes, showContext })
        {
            button.Height = 32;
            button.AllowFocusOnInteraction = false;
            sidebarButtons.Children.Add(button);
        }
        Place(root, sidebarButtons, 0);
        UpdateSidebarButtons();
        mailboxView.RegisterPropertyChangedCallback(SplitView.IsPaneOpenProperty, (_, _) => UpdateSidebarButtons());
        contextView.RegisterPropertyChangedCallback(SplitView.IsPaneOpenProperty, (_, _) =>
        {
            UpdateSidebarButtons();
            RefreshVisibleContext();
        });
    }

    private static Grid SidebarTop(HorizontalAlignment side) => new()
    {
        Style = Theme.Get<Style>("SidebarStyle"), HorizontalAlignment = side, IsHitTestVisible = false, Visibility = Visibility.Collapsed,
        Children =
        {
            new Rectangle
            {
                Style = Theme.Get<Style>("LineStyle"), Width = 1, Height = double.NaN,
                HorizontalAlignment = side == HorizontalAlignment.Left ? HorizontalAlignment.Right : HorizontalAlignment.Left
            }
        }
    };

    private void UpdateSidebarButtons()
    {
        bool active = stage.Children.Contains(desk) && MailShown;
        showMailboxes.Visibility = Shown(active && !mailboxView.IsPaneOpen);
        showContext.Visibility = Shown(active && composer == null && !contextView.IsPaneOpen);
        // The buttons sit beside the draggable region, clear of the caption buttons.
        double width = (showMailboxes.Visibility == Visibility.Visible ? showMailboxes.Width : 0)
            + (showContext.Visibility == Visibility.Visible ? showContext.Width : 0);
        titleBar.Margin = new(width, 0, 0, 0);
        Extend(mailboxTop, mailboxView, MailboxInline);
        Extend(contextTop, contextView, ContextInline);

        void Extend(Grid top, SplitView view, bool inline)
        {
            top.Width = view.OpenPaneLength;
            top.Visibility = Shown(active && inline);
        }
    }

    private void RefreshVisibleContext()
    {
        if (contextView.Pane == null) return;
        RefreshOpenActivityScope();
        RefreshContextSidebar(contextView.IsPaneOpen && MailShown && stage.Children.Contains(desk) &&
            !closing && !work.IsCancellationRequested && mail != null && results.InMailbox(mail, accounts, AccountId));
    }

    private void ArrangeSidebars(double width, double scale)
    {
        bool active = MailShown && stage.Children.Contains(desk);
        mailboxView.Visibility = Shown(active);
        double units = width / scale;
        // At 1280 logical pixels both sidebars fit around a 320 / 480
        // split. The divider can still move down to the list and reader minima.
        double room = units - (panes ? 810 : 550);
        // Reserve enough for the chosen reading mode before allocating either side.
        // A temporarily folded pane returns automatically as space becomes available.
        Fit(mailboxView, SidebarLook.ShowMailboxes, Math.Clamp(Math.Round(units * 0.15), 188, 226));
        Fit(contextView, composer == null && SidebarLook.ShowContext, Math.Clamp(Math.Round(units * 0.21), 245, 300));
        newMessage.Visibility = settingsCommand.Visibility = Shown(!MailboxInline);
        ShowOutboxCount();
        UpdateSidebarButtons();

        void Fit(SplitView view, bool wanted, double size)
        {
            bool inline = active && wanted && room >= size;
            if (inline) room -= size;
            bool overlay = active && wanted && IsOverlay(view);
            view.OpenPaneLength = Math.Min(width, size * scale);
            view.DisplayMode = inline ? SplitViewDisplayMode.Inline : SplitViewDisplayMode.Overlay;
            view.IsPaneOpen = inline || overlay;
        }
    }

    private void ToggleMailboxSidebar() => ToggleSidebar(mailboxView);
    private void ToggleContextSidebar()
    {
        if (composer == null) ToggleSidebar(contextView);
    }

    private void ToggleSidebar(SplitView view)
    {
        if (closing || !MailShown || !stage.Children.Contains(desk)) return;
        bool opening = !view.IsPaneOpen;
        var opener = view == mailboxView ? showMailboxes : showContext;
        bool moveFocus = HasFocus(opening ? opener : view.Pane);
        CloseSidebarOverlays();
        // Only an explicit toggle changes the preference. Resizing and dismissing
        // an overlay can close either view without changing what to show next time.
        var next = view == mailboxView
            ? SidebarLook with { ShowMailboxes = opening }
            : SidebarLook with { ShowContext = opening };
        if (sample) sampleSidebars = next;
        else if (next != look)
        {
            look = next;
            _ = Run(SaveLook);
        }
        Arrange();
        if (opening && !view.IsPaneOpen) view.IsPaneOpen = true;
        if (opening && view == contextView && OpensSelected) _ = Run(recentOpens.Enter);
        if (!moveFocus) return;
        if (!opening) opener.Focus(FocusState.Keyboard);
        else if (FocusManager.FindFirstFocusableElement(view.Pane) is Control first) first.Focus(FocusState.Keyboard);
    }

    private void CloseSidebarOverlays()
    {
        if (IsOverlay(mailboxView)) mailboxView.IsPaneOpen = false;
        if (IsOverlay(contextView)) contextView.IsPaneOpen = false;
    }
}
