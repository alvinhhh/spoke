using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Shapes;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly TextBlock outboxCount = Theme.Text("", Theme.Secondary);
    private readonly Dictionary<Location, MailboxLink> folderLinks = [];
    private MailboxLink accountSwitcher = null!, moreLink = null!;
    private bool moreExpanded;

    private const string MailboxStyles = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <Style x:Key="Sidebar" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource SidebarBrush}" />
          </Style>
          <Style x:Key="MailboxIcon" TargetType="FontIcon">
            <Setter Property="Foreground" Value="{ThemeResource MutedBrush}" />
          </Style>
          <!-- Scoped to Compose so other sidebar commands retain their native subtle states. -->
          <ResourceDictionary x:Key="ComposeResources">
            <ResourceDictionary.ThemeDictionaries>
              <ResourceDictionary x:Key="Light">
                <SolidColorBrush x:Key="ButtonBackground" Color="#12665F" />
                <SolidColorBrush x:Key="ButtonBackgroundPointerOver" Color="#105B55" />
                <SolidColorBrush x:Key="ButtonBackgroundPressed" Color="#0E504B" />
                <SolidColorBrush x:Key="ButtonForeground" Color="#FFFFFF" />
                <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="#FFFFFF" />
                <SolidColorBrush x:Key="ButtonForegroundPressed" Color="#FFFFFF" />
                <SolidColorBrush x:Key="ButtonBorderBrush" Color="#12665F" />
                <SolidColorBrush x:Key="ButtonBorderBrushPointerOver" Color="#105B55" />
                <SolidColorBrush x:Key="ButtonBorderBrushPressed" Color="#0E504B" />
              </ResourceDictionary>
              <ResourceDictionary x:Key="Dark">
                <SolidColorBrush x:Key="ButtonBackground" Color="#74D4C8" />
                <SolidColorBrush x:Key="ButtonBackgroundPointerOver" Color="#96E1D7" />
                <SolidColorBrush x:Key="ButtonBackgroundPressed" Color="#50B7A9" />
                <SolidColorBrush x:Key="ButtonForeground" Color="#093F3B" />
                <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="#093F3B" />
                <SolidColorBrush x:Key="ButtonForegroundPressed" Color="#093F3B" />
                <SolidColorBrush x:Key="ButtonBorderBrush" Color="#74D4C8" />
                <SolidColorBrush x:Key="ButtonBorderBrushPointerOver" Color="#96E1D7" />
                <SolidColorBrush x:Key="ButtonBorderBrushPressed" Color="#50B7A9" />
              </ResourceDictionary>
              <ResourceDictionary x:Key="HighContrast">
                <SolidColorBrush x:Key="ButtonBackground" Color="{ThemeResource SystemColorButtonFaceColor}" />
                <SolidColorBrush x:Key="ButtonBackgroundPointerOver" Color="{ThemeResource SystemColorHighlightColor}" />
                <SolidColorBrush x:Key="ButtonBackgroundPressed" Color="{ThemeResource SystemColorHighlightColor}" />
                <SolidColorBrush x:Key="ButtonForeground" Color="{ThemeResource SystemColorButtonTextColor}" />
                <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}" />
                <SolidColorBrush x:Key="ButtonForegroundPressed" Color="{ThemeResource SystemColorHighlightTextColor}" />
                <SolidColorBrush x:Key="ButtonBorderBrush" Color="{ThemeResource SystemColorButtonTextColor}" />
                <SolidColorBrush x:Key="ButtonBorderBrushPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}" />
                <SolidColorBrush x:Key="ButtonBorderBrushPressed" Color="{ThemeResource SystemColorHighlightTextColor}" />
              </ResourceDictionary>
            </ResourceDictionary.ThemeDictionaries>
          </ResourceDictionary>
          <Style x:Key="Compose" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="Background" Value="{ThemeResource ButtonBackground}" />
            <Setter Property="Foreground" Value="{ThemeResource ButtonForeground}" />
            <Setter Property="BorderBrush" Value="{ThemeResource ButtonBorderBrush}" />
            <Setter Property="CornerRadius" Value="9" />
            <Setter Property="UseSystemFocusVisuals" Value="True" />
            <Setter Property="FocusVisualPrimaryBrush" Value="{ThemeResource AccentBrush}" />
            <Setter Property="FocusVisualSecondaryBrush" Value="{ThemeResource SidebarBrush}" />
            <Setter Property="FocusVisualPrimaryThickness" Value="2" />
            <Setter Property="FocusVisualSecondaryThickness" Value="1" />
            <Setter Property="FocusVisualMargin" Value="2" />
          </Style>
        </ResourceDictionary>
        """;

    private sealed record MailboxLink(Button Button, TextBlock Label, FontIcon Icon, Rectangle Selection, TextBlock? Suffix)
    {
        public void Mark(bool current)
        {
            if (Selection.Visibility == Shown(current)) return;
            Selection.Visibility = Shown(current);
            Label.FontWeight = current ? FontWeights.SemiBold : FontWeights.Normal;
            AutomationProperties.SetItemStatus(Button, current ? "Selected" : "");
        }
    }

    private FrameworkElement MakeMailboxSidebar()
    {
        var styles = (ResourceDictionary)XamlReader.Load(MailboxStyles);
        var sidebar = new Grid { Resources = styles, Style = (Style)styles["Sidebar"] };
        AutomationProperties.SetName(sidebar, "Mailboxes and folders");
        AutomationProperties.SetLandmarkType(sidebar, AutomationLandmarkType.Navigation);
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        sidebar.RowDefinitions.Add(new());
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });

        var head = new Grid();
        head.ColumnDefinitions.Add(new());
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var choices = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
        choices.Opening += (_, _) => FillMailboxChoices(choices);
        var arrow = Theme.Icon("\uE70D");
        arrow.FontSize = 10;
        arrow.Style = (Style)styles["MailboxIcon"];
        accountSwitcher = MailboxRow(new Button { Flyout = choices }, "All accounts", "\uE8B7", arrow);
        accountSwitcher.Label.FontWeight = FontWeights.SemiBold;
        AutomationProperties.SetHelpText(accountSwitcher.Button, "Switch account");
        var collapse = IconButton("\uE76B", HideMailbox, "Ctrl+B");
        collapse.Width = 32;
        collapse.Click += (_, _) => ToggleMailboxSidebar();
        Place(head, accountSwitcher.Button, 0);
        Place(head, collapse, 0, 1);

        var composeLink = Link("Compose", "\uE70F", () => Compose(ComposeMode.New), compose: true);
        Name(composeLink.Button, "Compose", "C");
        composeLink.Button.MinHeight = 38;
        composeLink.Label.FontWeight = FontWeights.SemiBold;
        var header = Column(8, head, composeLink.Button);
        header.Margin = new(8, 6, 8, 16);
        Place(sidebar, header, 0);

        var primary = Column(0);
        var sending = Column(0);
        var secondary = Column(0);
        moreLink = MailboxRow(new Button(), "More", "\uE70D");
        moreLink.Icon.FontSize = 12;
        moreLink.Button.Click += (_, _) =>
        {
            moreExpanded = !moreExpanded;
            RefreshFolderLinks();
        };
        foreach (var next in Places)
        {
            var suffix = next.Kind == Kind.Outbox ? outboxCount :
                next == Inbox || Categories.Contains(next) ? UnreadBadge() : null;
            var title = next.Kind == Kind.Reminders ? "Follow-ups" : next.Name;
            var link = Link(title, FolderGlyph(next.View, next.Kind), () => Go(next), suffix);
            folderLinks.Add(next, link);
            var group = UnderMore(next) ? secondary : Folders[0].Contains(next) ? primary : sending;
            group.Children.Add(link.Button);
        }
        sending.Children.Add(moreLink.Button);
        sending.Children.Add(secondary);
        // Background sends can change the badge without navigating to another folder.
        outboxCount.RegisterPropertyChangedCallback(TextBlock.TextProperty, (_, _) => RefreshFolderLinks());
        RefreshFolderLinks();
        var links = Column(16, primary, sending);
        links.Margin = new(8, 0, 8, 8);
        mailboxView.RegisterPropertyChangedCallback(SplitView.IsPaneOpenProperty, (_, _) => RefreshInboxCounts());
        Place(sidebar, new ScrollViewer { Content = links }, 1);

        var settingsLink = Link("Settings", "\uE713", ShowSettings).Button;
        settingsLink.Margin = new(8);
        Place(sidebar, settingsLink, 2);
        var rule = new Rectangle
        {
            Style = Theme.Get<Style>("LineStyle"), Width = 1, Height = double.NaN,
            HorizontalAlignment = HorizontalAlignment.Right
        };
        Grid.SetRowSpan(rule, 3);
        Place(sidebar, rule, 0);
        return sidebar;

        MailboxLink Link(string label, string glyph, Func<Task> run, TextBlock? suffix = null, bool compose = false)
        {
            var button = Action("", () =>
            {
                CloseSidebarOverlays();
                return run();
            });
            return MailboxRow(button, label, glyph, suffix, compose);
        }

        MailboxLink MailboxRow(Button button, string label, string glyph, FrameworkElement? suffix = null, bool compose = false)
        {
            if (compose) button.Resources = (ResourceDictionary)styles["ComposeResources"];
            button.Style = compose ? (Style)styles["Compose"] : Theme.Get<Style>(Theme.Subtle);
            button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            button.Padding = new(0);
            button.MinHeight = 34;
            AutomationProperties.SetName(button, label);
            // Leave room for the collapse control alongside the account switcher.
            var content = new Grid
            {
                ColumnSpacing = compose ? 10 : button.Flyout == null ? 9 : 6,
                Padding = compose ? new(10, 7, 10, 7) : new(9, 4, button.Flyout == null ? 9 : 4, 4)
            };
            content.ColumnDefinitions.Add(new() { Width = new(16) });
            content.ColumnDefinitions.Add(new());
            var icon = Theme.Icon(glyph);
            if (!compose) icon.Style = (Style)styles["MailboxIcon"];
            icon.FontSize = compose ? 16 : 14;
            var name = Theme.Text(label);
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            name.TextWrapping = TextWrapping.NoWrap;
            name.VerticalAlignment = VerticalAlignment.Center;
            Place(content, icon, 0);
            Place(content, name, 0, 1);
            if (suffix != null)
            {
                content.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                suffix.VerticalAlignment = VerticalAlignment.Center;
                Place(content, suffix, 0, 2);
            }
            var selection = new Rectangle
            {
                Style = Theme.Get<Style>("LineStyle"), Height = double.NaN, RadiusX = 7, RadiusY = 7,
                Visibility = Visibility.Collapsed
            };
            button.Content = new Grid { Children = { selection, content } };
            return new(button, name, icon, selection, suffix as TextBlock);
        }
    }

    private static bool UnderMore(Location location) =>
        location.Kind == Kind.Outbox || Folders[2].Contains(location) || Categories.Contains(location);

    private void FillMailboxChoices(MenuFlyout choices)
    {
        choices.Items.Clear();
        if (accounts.Length > 1)
        {
            Add(null, "All accounts");
            choices.Items.Add(new MenuFlyoutSeparator());
        }
        foreach (var account in accounts) Add(accounts.Length > 1 ? account.Id : null, account.Email);

        void Add(string? id, string name)
        {
            choices.Items.Add(Radio(name, "sidebarMailbox", AccountId == id, () =>
            {
                CloseSidebarOverlays();
                return AccountId == id ? Task.CompletedTask : ShowMailbox(id);
            }));
        }
    }

    private static string FolderGlyph(View view, Kind kind) => (view, kind) switch
    {
        (_, Kind.Drafts) => "\uE7C3", (_, Kind.Outbox) => "\uE898",
        (View.Inbox, _) => "\uE715", (View.Starred, _) => "\uE734", (View.Snoozed, _) => "\uE708",
        (View.Reminders, _) => "\uEA8F", (View.Sent, _) => "\uE724", (View.Trash, _) => "\uE74D",
        (View.All, _) => "\uE8B7", (View.Important, _) => "\uE8C9", (View.NeedsReply, _) => "\uE97A",
        (View.Waiting, _) => "\uE823", _ => "\uE8FD"
    };

    private void RefreshFolderLinks()
    {
        moreLink.Label.Text = moreExpanded ? "Less" : "More";
        moreLink.Icon.Glyph = moreExpanded ? "\uE70E" : "\uE70D";
        AutomationProperties.SetName(moreLink.Button, moreLink.Label.Text);
        AutomationProperties.SetItemStatus(moreLink.Button, moreExpanded ? "Expanded" : "Collapsed");
        foreach (var (location, link) in folderLinks)
        {
            bool current = location == place && Query.Length == 0;
            link.Mark(current);
            if (!UnderMore(location)) continue;
            bool showOutbox = location.Kind == Kind.Outbox && (place.Kind == Kind.Outbox || unsent > 0);
            link.Button.Visibility = Shown(moreExpanded || current || showOutbox);
        }
    }

    private void RefreshMailboxSidebar()
    {
        var account = accounts.Length == 1 ? accounts[0] : accounts.FirstOrDefault(a => a.Id == AccountId);
        string address = account?.Email ?? (AccountId == null ? "All accounts" : "Account unavailable");
        accountSwitcher.Label.Text = account == null ? address : compactLabels.GetValueOrDefault(account.Id, address);
        accountSwitcher.Icon.Glyph = account == null ? "\uE8B7" : "\uE77B";
        AutomationProperties.SetName(accountSwitcher.Button, address);
        ToolTipService.SetToolTip(accountSwitcher.Button, $"Switch account · {address}");
        RefreshFolderLinks();
        ShowOutboxCount();
        RefreshInboxCounts();
    }
}
