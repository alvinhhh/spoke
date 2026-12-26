using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Shapes;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly TextBlock outboxCount = Theme.Text("", Theme.Secondary);
    private readonly StackPanel mailboxChoices = Column(0);
    private readonly Dictionary<Location, MailboxLink> folderLinks = [];
    private readonly List<(string? Id, MailboxLink Link)> accountLinks = [];
    private Account[]? sidebarAccounts;

    private sealed record MailboxLink(Button Button, TextBlock Label, FrameworkElement Selection, TextBlock? Suffix)
    {
        public void Mark(bool current)
        {
            if (Selection.Visibility == Shown(current)) return;
            Selection.Visibility = Shown(current);
            Label.FontWeight = current ? FontWeights.SemiBold : FontWeights.Normal;
            AutomationProperties.SetItemStatus(Button, current ? "Selected" : "");
        }
    }

    private MailboxLink MailboxAction(string label, string glyph, Func<Task> run, TextBlock? suffix = null, bool account = false)
    {
        var button = Action("", () =>
        {
            CloseSidebarOverlays();
            return run();
        }, quiet: true);
        button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        button.Padding = new(0);
        button.MinHeight = 30;
        AutomationProperties.SetName(button, label);
        var content = new Grid { ColumnSpacing = 10, Padding = new(10, 4, 10, 4) };
        content.ColumnDefinitions.Add(new() { Width = new(16) });
        content.ColumnDefinitions.Add(new());
        var icon = Theme.Icon(glyph);
        icon.FontSize = 15;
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
        FrameworkElement selection;
        if (account)
        {
            content.ColumnDefinitions.Add(new() { Width = new(16) });
            var check = Theme.Icon("\uE73E");
            check.FontSize = 12;
            check.Visibility = Visibility.Collapsed;
            AutomationProperties.SetAccessibilityView(check, AccessibilityView.Raw);
            Place(content, check, 0, 2);
            selection = check;
            button.Content = content;
        }
        else
        {
            selection = new Rectangle
            {
                Style = Theme.Get<Style>("LineStyle"), Height = double.NaN, RadiusX = 4, RadiusY = 4,
                Visibility = Visibility.Collapsed
            };
            button.Content = new Grid { Children = { selection, content } };
        }
        return new(button, name, selection, suffix);
    }

    private FrameworkElement MakeMailboxSidebar()
    {
        var sidebar = new Grid { Style = Theme.Get<Style>("WindowStyle") };
        AutomationProperties.SetName(sidebar, "Mailboxes and folders");
        AutomationProperties.SetLandmarkType(sidebar, AutomationLandmarkType.Navigation);
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        sidebar.RowDefinitions.Add(new());
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });

        var head = new Grid { Margin = new(8, 6, 8, 6) };
        head.ColumnDefinitions.Add(new());
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var compose = MailboxAction("Compose", "\uE70F", () => Compose(ComposeMode.New));
        Name(compose.Button, "New message", "C");
        compose.Label.FontWeight = FontWeights.SemiBold;
        var collapse = IconButton("\uE76B", HideMailbox, "Ctrl+B");
        collapse.Width = 32;
        collapse.Click += (_, _) => ToggleMailboxSidebar();
        Place(head, compose.Button, 0);
        Place(head, collapse, 0, 1);
        Place(sidebar, head, 0);

        var links = Column(8);
        mailboxView.RegisterPropertyChangedCallback(SplitView.IsPaneOpenProperty, (_, _) => RefreshInboxCounts());
        links.Margin = new(8, 4, 8, 8);
        foreach (var group in Folders) links.Children.Add(Group(group));
        links.Children.Add(mailboxChoices);
        links.Children.Add(Column(4, Section("Categories"), Group(Categories)));
        Place(sidebar, new ScrollViewer { Content = links }, 1);

        var settingsLink = MailboxAction("Settings", "\uE713", ShowSettings).Button;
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

        StackPanel Group(Location[] locations)
        {
            var group = Column(0);
            foreach (var next in locations)
            {
                var suffix = next.Kind == Kind.Outbox ? outboxCount :
                    next == Inbox || Categories.Contains(next) ? UnreadBadge() : null;
                var link = MailboxAction(next.Name, FolderGlyph(next.View, next.Kind), () => Go(next), suffix);
                folderLinks.Add(next, link);
                group.Children.Add(link.Button);
            }
            return group;
        }
    }

    private static TextBlock Section(string name)
    {
        var label = Theme.Text(name, Theme.Secondary);
        label.Margin = new(11, 2, 0, 4);
        label.FontWeight = FontWeights.SemiBold;
        return label;
    }

    private static string FolderGlyph(View view, Kind kind) => (view, kind) switch
    {
        (_, Kind.Drafts) => "\uE70F", (_, Kind.Outbox) => "\uE898",
        (View.Inbox, _) => "\uE715", (View.Starred, _) => "\uE734", (View.Snoozed, _) => "\uE708",
        (View.Reminders, _) => "\uEA8F", (View.Sent, _) => "\uE724", (View.Trash, _) => "\uE74D",
        (View.All, _) => "\uE8B7", (View.Important, _) => "\uE8C9", (View.NeedsReply, _) => "\uE97A",
        (View.Waiting, _) => "\uE823", _ => "\uE8FD"
    };

    private void RefreshMailboxSidebar()
    {
        if (sidebarAccounts != accounts)
        {
            sidebarAccounts = accounts;
            accountLinks.Clear();
            mailboxChoices.Children.Clear();
            mailboxChoices.Children.Add(Section(accounts.Length > 1 ? "Mailboxes" : "Mailbox"));
            if (accounts.Length > 1) AddMailbox(null, "All accounts", "All accounts");
            foreach (var account in accounts)
            {
                if (accounts.Length > 1) AddMailbox(account.Id, compactLabels.GetValueOrDefault(account.Id, account.Email), account.Email);
                else
                {
                    var address = Theme.Text(account.Email);
                    address.TextTrimming = TextTrimming.CharacterEllipsis;
                    address.TextWrapping = TextWrapping.NoWrap;
                    address.Margin = new(11, 4, 0, 4);
                    ToolTipService.SetToolTip(address, account.Email);
                    mailboxChoices.Children.Add(address);
                }
            }
        }
        foreach (var (location, link) in folderLinks) link.Mark(location == place && Query.Length == 0);
        foreach (var (id, link) in accountLinks) link.Mark(AccountId == id);
        ShowOutboxCount();
        RefreshInboxCounts();

        void AddMailbox(string? id, string label, string address)
        {
            var link = MailboxAction(label, id == null ? "\uE8B7" : "\uE77B", () => ShowMailbox(id), account: true);
            Name(link.Button, address, "");
            accountLinks.Add((id, link));
            mailboxChoices.Children.Add(link.Button);
        }
    }
}
