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
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <SolidColorBrush x:Key="SelectionFill" Color="#11081144" />
              <SolidColorBrush x:Key="SelectionEdge" Color="Transparent" />
              <x:Double x:Key="SelectionStroke">0</x:Double>
              <SolidColorBrush x:Key="KeyFill" Color="#F2F3F5" />
              <x:Double x:Key="KeyOpacity">0.7</x:Double>
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <SolidColorBrush x:Key="SelectionFill" Color="#17E1E1FF" />
              <SolidColorBrush x:Key="SelectionEdge" Color="Transparent" />
              <x:Double x:Key="SelectionStroke">0</x:Double>
              <SolidColorBrush x:Key="KeyFill" Color="#383A41" />
              <x:Double x:Key="KeyOpacity">0.7</x:Double>
            </ResourceDictionary>
            <!-- An outline keeps the label readable in every contrast theme. -->
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="SelectionFill" Color="Transparent" />
              <SolidColorBrush x:Key="SelectionEdge" Color="{ThemeResource SystemColorWindowTextColor}" />
              <x:Double x:Key="SelectionStroke">2</x:Double>
              <SolidColorBrush x:Key="KeyFill" Color="Transparent" />
              <x:Double x:Key="KeyOpacity">1</x:Double>
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
          <Style x:Key="Selection" TargetType="Rectangle">
            <Setter Property="Fill" Value="{ThemeResource SelectionFill}" />
            <Setter Property="Stroke" Value="{ThemeResource SelectionEdge}" />
            <Setter Property="StrokeThickness" Value="{ThemeResource SelectionStroke}" />
            <Setter Property="RadiusX" Value="6" />
            <Setter Property="RadiusY" Value="6" />
          </Style>
          <Style x:Key="MailboxIcon" TargetType="FontIcon">
            <Setter Property="Foreground" Value="{ThemeResource MutedBrush}" />
          </Style>
          <Style x:Key="CurrentIcon" TargetType="FontIcon">
            <Setter Property="Foreground" Value="{ThemeResource AccentBrush}" />
          </Style>
          <Style x:Key="Compose" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="CornerRadius" Value="8" />
          </Style>
          <Style x:Key="KeyCap" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource KeyFill}" />
            <Setter Property="CornerRadius" Value="4" />
            <Setter Property="MinWidth" Value="18" />
            <Setter Property="Padding" Value="4,1,4,1" />
          </Style>
          <!-- Takes the button's own color, which changes under the pointer in High Contrast. -->
          <Style x:Key="KeyText" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
            <Setter Property="FontSize" Value="11" />
            <Setter Property="LineHeight" Value="14" />
            <Setter Property="Opacity" Value="{ThemeResource KeyOpacity}" />
            <Setter Property="HorizontalAlignment" Value="Center" />
            <Setter Property="AutomationProperties.AccessibilityView" Value="Raw" />
          </Style>
        </ResourceDictionary>
        """;

    private sealed record MailboxLink(Button Button, Grid Content, TextBlock Label, FontIcon Icon, Rectangle Selection, TextBlock? Suffix,
        Style RestingIcon, Style CurrentIcon)
    {
        public void Mark(bool current)
        {
            if (Selection.Visibility == Shown(current)) return;
            Selection.Visibility = Shown(current);
            Icon.Style = current ? CurrentIcon : RestingIcon;
            Label.FontWeight = current ? FontWeights.SemiBold : FontWeights.Normal;
            AutomationProperties.SetItemStatus(Button, current ? "Selected" : "");
        }
    }

    private FrameworkElement MakeMailboxSidebar()
    {
        var styles = (ResourceDictionary)XamlReader.Load(MailboxStyles);
        var sidebar = new Grid { Resources = styles, Style = Theme.Get<Style>("SidebarStyle") };
        AutomationProperties.SetName(sidebar, "Mailboxes and folders");
        AutomationProperties.SetLandmarkType(sidebar, AutomationLandmarkType.Navigation);
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        sidebar.RowDefinitions.Add(new());
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });

        var head = new Grid();
        head.ColumnDefinitions.Add(new());
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var arrow = Theme.Icon("\uE70D");
        arrow.FontSize = 10;
        arrow.Style = (Style)styles["MailboxIcon"];
        accountSwitcher = MailboxRow(new Button { Flyout = MailboxChoices() }, "All accounts", "\uE8B7", arrow);
        accountSwitcher.Label.FontWeight = FontWeights.SemiBold;
        AutomationProperties.SetHelpText(accountSwitcher.Button, "Switch account");
        // WinUI sets Label.Parent only after it attaches the button's content.
        accountSwitcher.Content.SizeChanged += (_, _) => ShowSidebarAddress();
        var collapse = IconButton("\uE76B", HideMailbox, "Ctrl+B");
        collapse.Width = 32;
        collapse.Click += (_, _) => ToggleMailboxSidebar();
        Place(head, accountSwitcher.Button, 0);
        Place(head, collapse, 0, 1);

        var key = new Border
        {
            Style = (Style)styles["KeyCap"], Child = new TextBlock { Text = "C", Style = (Style)styles["KeyText"] }
        };
        var composeLink = Link("Compose", "\uE70F", () => Compose(ComposeMode.New), key, compose: true);
        Name(composeLink.Button, "Compose", "C");
        composeLink.Button.MinHeight = 36;
        composeLink.Label.FontWeight = FontWeights.SemiBold;
        var header = Column(8, head, composeLink.Button);
        header.Margin = new(8, 6, 8, 14);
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
            var suffix = next.Kind == Kind.Outbox ? outboxCount : Categories.Contains(next) ? UnreadBadge() : null;
            var link = Link(next.Name, FolderGlyph(next.View, next.Kind), () => Go(next), suffix);
            folderLinks.Add(next, link);
            var group = UnderMore(next) ? secondary : Folders[0].Contains(next) ? primary : sending;
            if (next != Inbox)
            {
                group.Children.Add(link.Button);
                continue;
            }
            // Give the count its own keyboard stop without nesting buttons.
            var row = new Grid();
            row.ColumnDefinitions.Add(new());
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            inboxFilter = Action("", () =>
            {
                CloseSidebarOverlays();
                return Go(UnreadOnly ? Inbox : UnreadInbox);
            }, quiet: true);
            inboxFilter.MinWidth = inboxFilter.MinHeight = 32;
            inboxFilter.Padding = new(8, 0, 8, 0);
            Place(row, link.Button, 0);
            Place(row, inboxFilter, 0, 1);
            group.Children.Add(row);
        }
        sending.Children.Add(moreLink.Button);
        sending.Children.Add(secondary);
        // Background sends can change the badge without navigating to another folder.
        outboxCount.RegisterPropertyChangedCallback(TextBlock.TextProperty, (_, _) => RefreshFolderLinks());
        RefreshFolderLinks();
        var links = Column(10, primary, new Rectangle { Style = Theme.Get<Style>("LineStyle"), Margin = new(9, 0, 9, 0) }, sending);
        links.Margin = new(8, 0, 8, 8);
        mailboxView.RegisterPropertyChangedCallback(SplitView.IsPaneOpenProperty, (_, _) => RefreshInboxCounts());
        Place(sidebar, new ScrollViewer { Content = links }, 1);

        var settingsLink = Link("Settings", "\uE713", ShowSettings).Button;
        updateLink = Link("Update Spoke", "\uE896", ShowUpdates);
        updateLink.Button.Visibility = Visibility.Collapsed;
        var bottom = Column(2, updateLink.Button, settingsLink);
        bottom.Margin = new(8);
        Place(sidebar, bottom, 2);
        var rule = new Rectangle
        {
            Style = Theme.Get<Style>("LineStyle"), Width = 1, Height = double.NaN,
            HorizontalAlignment = HorizontalAlignment.Right
        };
        Grid.SetRowSpan(rule, 3);
        Place(sidebar, rule, 0);
        return sidebar;

        MailboxLink Link(string label, string glyph, Func<Task> run, FrameworkElement? suffix = null, bool compose = false)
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
            button.Style = compose ? (Style)styles["Compose"] : Theme.Get<Style>(Theme.Subtle);
            if (compose) button.Resources = Theme.Raised();
            button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            button.Padding = new(0);
            button.MinHeight = 32;
            AutomationProperties.SetName(button, label);
            // Leave room for the collapse control alongside the account switcher.
            var content = new Grid
            {
                ColumnSpacing = button.Flyout == null ? 9 : 6,
                Padding = compose ? new(9, 5, 8, 5) : new(9, 4, button.Flyout == null ? 9 : 4, 4)
            };
            content.ColumnDefinitions.Add(new() { Width = new(16) });
            content.ColumnDefinitions.Add(new());
            var icon = Theme.Icon(glyph);
            if (!compose) icon.Style = (Style)styles["MailboxIcon"];
            icon.FontSize = 14;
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
                Style = (Style)styles["Selection"], Visibility = Visibility.Collapsed
            };
            button.Content = new Grid { Children = { selection, content } };
            return new(button, content, name, icon, selection, suffix as TextBlock,
                (Style)styles["MailboxIcon"], (Style)styles["CurrentIcon"]);
        }
    }

    private static bool UnderMore(Location location) =>
        location.Kind == Kind.Outbox || location.View == View.Trash || Categories.Contains(location);

    private MenuFlyout MailboxChoices()
    {
        var choices = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
        choices.Opening += (_, _) => FillMailboxChoices(choices);
        return choices;
    }

    private void FillMailboxChoices(MenuFlyout choices)
    {
        choices.Items.Clear();
        if (accounts.Length > 1)
        {
            Add(null);
            choices.Items.Add(new MenuFlyoutSeparator());
        }
        foreach (var account in accounts) Add(account);
        AddMailboxActions(choices);

        void Add(Account? account)
        {
            var id = accounts.Length > 1 ? account?.Id : null;
            choices.Items.Add(MailboxRadio(account, "sidebarMailbox", AccountId == id, () =>
            {
                if (account != null && !accounts.Any(a => Mailboxes.SameMailbox(a, account))) return Task.CompletedTask;
                CloseSidebarOverlays();
                return PickMailbox(accounts.Length > 1 ? account?.Id : null);
            }));
        }
    }

    private static string FolderGlyph(View view, Kind kind) => (view, kind) switch
    {
        (_, Kind.Drafts) => "\uE7C3", (_, Kind.Outbox) => "\uE898",
        (View.Inbox, _) => "\uE715", (View.Starred, _) => "\uE734", (View.Snoozed, _) => "\uE708",
        (View.Reminders, _) => "\uEA8F", (View.Archive, _) => "\uE73E", (View.Sent, _) => "\uE724", (View.Trash, _) => "\uE74D",
        (View.All, _) => "\uE8B7", (View.Important, _) => "\uE8C9", (View.NeedsReply, _) => "\uE97A",
        (View.Waiting, _) => "\uE823", _ => "\uE8FD"
    };

    private void RefreshFolderLinks()
    {
        RefreshInboxFilter();
        moreLink.Label.Text = moreExpanded ? "Less" : "More";
        moreLink.Icon.Glyph = moreExpanded ? "\uE70E" : "\uE70D";
        AutomationProperties.SetName(moreLink.Button, moreLink.Label.Text);
        AutomationProperties.SetItemStatus(moreLink.Button, moreExpanded ? "Expanded" : "Collapsed");
        foreach (var (location, link) in folderLinks)
        {
            bool current = (location == place && Query.Length == 0) || (location == Inbox && UnreadOnly);
            link.Mark(current);
            if (!UnderMore(location)) continue;
            bool showOutbox = location.Kind == Kind.Outbox && (place.Kind == Kind.Outbox || unsent > 0);
            link.Button.Visibility = Shown(moreExpanded || current || showOutbox);
        }
    }

    private void RefreshMailboxSidebar()
    {
        string address = MailboxAddress;
        ShowSidebarAddress();
        AutomationProperties.SetName(accountSwitcher.Button, address);
        ToolTipService.SetToolTip(accountSwitcher.Button, $"Switch account · {address}");
        RefreshFolderLinks();
        ShowOutboxCount();
        RefreshInboxCounts();
    }

    private void ShowSidebarAddress()
    {
        bool address = CurrentMailbox != null;
        var label = accountSwitcher.Label;
        // An address needs the room of the icon and smaller text to stay readable in the narrowest sidebar.
        accountSwitcher.Icon.Visibility = Shown(!address);
        Grid.SetColumn(label, address ? 0 : 1);
        Grid.SetColumnSpan(label, address ? 2 : 1);
        if (address) label.FontSize = 12;
        else label.ClearValue(TextBlock.FontSizeProperty);
        var content = accountSwitcher.Content;
        double rest = content.ColumnDefinitions[1].ActualWidth;
        // Before the first layout there is no width to fit.
        ShowAddress(label, MailboxAddress, rest > 0 ? content.ColumnDefinitions[0].ActualWidth + content.ColumnSpacing + rest : 0);
    }
}
