using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Shapes;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;
using Path = System.IO.Path;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private enum Kind { Mail, Reminders, Drafts, Outbox }
    private sealed record Location(string Name, string Glyph, View View, Kind Kind = Kind.Mail);
    private sealed record OtherVersion(Draft Draft);
    private sealed record Entry(object Source, (string Account, string Id) Id, ThreadKey? Thread, string From, string Subject,
        string Preview, string Time, bool Unread = false, bool Starred = false, bool Files = false);

    private static readonly Location?[] Places =
    [
        new("Inbox", "\uE715", View.Inbox), new("Important", "\uE8C9", View.Important), new("Needs reply", "\uE8CA", View.NeedsReply),
        new("Waiting", "\uE823", View.Waiting), new("Newsletters", "\uE7BC", View.Newsletters), null,
        new("Starred", "\uE734", View.Starred), new("Snoozed", "\uE708", View.Snoozed),
        new("Reminders", "\uEA8F", View.Reminders, Kind.Reminders), null,
        new("Drafts", "\uE8A5", View.All, Kind.Drafts), new("Outbox", "\uE898", View.All, Kind.Outbox),
        new("Sent", "\uE724", View.Sent), null, new("All mail", "\uE8A9", View.All), new("Trash", "\uE74D", View.Trash)
    ];

    // A grid of its own only so the pointer can show that the edge moves.
    private sealed partial class Divider : Grid
    {
        public Divider() => ProtectedCursor = InputSystemCursor.Create(InputSystemCursorShape.SizeWestEast);
    }

    private readonly NavigationView nav = new() { AlwaysShowHeader = false, IsBackButtonVisible = NavigationViewBackButtonVisible.Collapsed };
    private readonly InfoBadge waiting = new() { Visibility = Visibility.Collapsed };
    private readonly Grid split = new(), listPane = new() { RowSpacing = 8 }, readerPane = new();
    private readonly ColumnDefinition listColumn = new(), dividerColumn = new(), readerColumn = new();
    private readonly ScrollViewer settings = new() { Visibility = Visibility.Collapsed };
    private readonly ComboBox mailbox = new() { HorizontalAlignment = HorizontalAlignment.Right };
    private readonly AutoSuggestBox search = new() { PlaceholderText = "Search all mail", UpdateTextOnSelect = false };
    private readonly MenuFlyout searches = new();
    private readonly ListView list = new() { SelectionMode = ListViewSelectionMode.Extended, IsItemClickEnabled = true };
    private readonly TextBlock heading = Theme.Text("Inbox", Theme.Heading);
    private readonly TextBlock coverage = Theme.Text("", Theme.Secondary), syncNote = Theme.Text("", Theme.Secondary);
    private readonly CommandBar commands = new() { DefaultLabelPosition = CommandBarDefaultLabelPosition.Right };
    private readonly StackPanel reader = new() { Spacing = 20 };
    private readonly ScrollViewer reading = new() { Padding = new(20, 12, 20, 24), IsTabStop = true, UseSystemFocusVisuals = true };
    private readonly RowDefinition composeRow = new() { Height = new(0) }, readingRow = new();
    private readonly QuerySlot pages = new(), threads = new(), online = new();
    private Button menu = null!, back = null!, more = null!;
    private AppBarButton reply = null!, replyAll = null!, forward = null!, archive = null!, undo = null!, star = null!, unread = null!,
        dismiss = null!, summarize = null!;
    private AppBarButton[] conversationCommands = [];
    private Dictionary<string, string> saved = [];
    private (string Message, Func<Task> Run, long? Until)? last;
    private Location place = Places[0]!;
    private Entry? shown;
    private double share = 30.0 / 84;
    private bool rebuilding, acting, compact, narrow, detail;
    private int nextOffset;

    private string? AccountId => accounts.Length > 1 && mailbox.SelectedIndex > 0 ? accounts[mailbox.SelectedIndex - 1].Id : null;
    private IEnumerable<Account> Scope => accounts.Where(a => AccountId == null || a.Id == AccountId);
    private string Query => search.Text.Trim();
    private Entry? Selected => list.SelectedItem as Entry;
    private ThreadKey[] Selection => list.SelectedItems.OfType<Entry>().Select(e => e.Thread).OfType<ThreadKey>().Distinct().ToArray();

    private void BuildInbox()
    {
        BuildSidebar();
        BuildList();
        BuildReader();
        split.ColumnDefinitions.Add(listColumn);
        split.ColumnDefinitions.Add(dividerColumn);
        split.ColumnDefinitions.Add(readerColumn);
        Place(split, listPane, 0);
        Place(split, BuildDivider(), 0, 1);
        Place(split, readerPane, 0, 2);
        var content = new Grid();
        content.Children.Add(split);
        content.Children.Add(settings);
        nav.Content = content;
    }

    private void BuildSidebar()
    {
        AutomationProperties.SetName(nav, "Mail views");
        var compose = new NavigationViewItem { Content = "New message", Icon = Theme.Icon("\uE710"), SelectsOnInvoked = false };
        ToolTipService.SetToolTip(compose, "New message (C)");
        nav.MenuItems.Add(compose);
        nav.MenuItems.Add(new NavigationViewItemSeparator());
        foreach (var next in Places)
            nav.MenuItems.Add(next == null ? new NavigationViewItemSeparator() : new NavigationViewItem
            {
                Content = next.Name, Icon = Theme.Icon(next.Glyph), Tag = next, InfoBadge = next.Kind == Kind.Outbox ? waiting : null
            });
        nav.ItemInvoked += async (_, e) =>
        {
            if (e.InvokedItemContainer == compose) await Run(() => Compose(ComposeMode.New));
            // Choosing the current view again clears a search or returns from a message.
            else if (Equals(e.InvokedItemContainer?.Tag, place) && split.Visibility == Visibility.Visible && (Query != "" || detail)) await Run(() => Go(place));
        };
        nav.SelectionChanged += async (_, e) =>
        {
            if (rebuilding) return;
            if (e.IsSettingsSelected) await Run(ShowSettings);
            else if ((e.SelectedItem as NavigationViewItem)?.Tag is Location next) await Run(() => Go(next));
        };
        nav.DisplayModeChanged += (_, _) => Arrange();
    }

    private static Button IconButton(string glyph, string name)
    {
        var button = new Button { Content = Theme.Icon(glyph) };
        AutomationProperties.SetName(button, name);
        ToolTipService.SetToolTip(button, name);
        return button;
    }

    private void BuildList()
    {
        listPane.Padding = new(12, 12, 4, 8);
        for (int i = 0; i < 6; i++) listPane.RowDefinitions.Add(new() { Height = i == 4 ? new(1, GridUnitType.Star) : GridLength.Auto });
        AutomationProperties.SetName(listPane, "Conversations");
        AutomationProperties.SetLandmarkType(listPane, AutomationLandmarkType.Navigation);

        menu = IconButton("\uE700", "Views");
        menu.Click += (_, _) => nav.IsPaneOpen = true;
        heading.TextWrapping = TextWrapping.NoWrap;
        heading.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetName(mailbox, "Mailbox");
        mailbox.SelectionChanged += async (_, _) => { if (!rebuilding) await Run(() => Load(reset: true)); };
        var top = new Grid { ColumnSpacing = 8 };
        top.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        top.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        top.ColumnDefinitions.Add(new());
        Place(top, menu, 0);
        Place(top, heading, 0, 1);
        Place(top, mailbox, 0, 2);
        Place(listPane, top, 0);

        AutomationProperties.SetName(search, "Search all mail");
        search.QueryIcon = Theme.Icon("\uE721");
        // Only typing counts. Text set by the app raises the same event later.
        search.TextChanged += async (_, e) =>
        {
            if (e.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
            search.ItemsSource = Query == "" ? null : saved.Keys.Where(n => n.Contains(Query, StringComparison.CurrentCultureIgnoreCase)).ToArray();
            await Run(() => Load(debounce: true));
        };
        search.QuerySubmitted += async (_, e) => await Run(() => e.ChosenSuggestion is string name && saved.TryGetValue(name, out var query)
            ? Find(query) : SearchProvider());
        var filter = IconButton("\uE71C", "Search filters");
        filter.Flyout = searches;
        filter.VerticalAlignment = VerticalAlignment.Stretch;
        var finder = new Grid { ColumnSpacing = 4 };
        finder.ColumnDefinitions.Add(new());
        finder.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(finder, search, 0);
        Place(finder, filter, 0, 1);
        Place(listPane, finder, 1);
        Place(listPane, coverage, 2);
        Place(listPane, syncNote, 3);
        foreach (var note in new[] { coverage, syncNote })
        {
            SetNote(note, "");
            AutomationProperties.SetLiveSetting(note, AutomationLiveSetting.Polite);
        }

        AutomationProperties.SetName(list, "Conversations");
        list.IsMultiSelectCheckBoxEnabled = false;
        list.ItemTemplate = Theme.Get<DataTemplate>("EntryTemplate");
        list.ItemContainerStyle = Theme.Get<Style>("EntryStyle");
        list.ContainerContentChanging += (_, e) =>
        {
            if (e.InRecycleQueue || e.Item is not Entry entry || e.ItemContainer.ContentTemplateRoot is not Grid cell) return;
            e.Handled = true;
            Fill(cell, entry);
            AutomationProperties.SetName(e.ItemContainer, Spoken(entry));
        };
        list.SelectionChanged += async (_, _) => { if (!rebuilding) await Run(() => narrow ? Task.CompletedTask : Read()); };
        list.ItemClick += async (_, e) =>
        {
            if (e.ClickedItem is Entry entry && (narrow || entry.Source is Draft) && !Down(VirtualKey.Control) && !Down(VirtualKey.Shift))
                await Run(() => OpenEntry(entry));
        };
        Place(listPane, list, 4);
        more = Action("Load more", () => Load(append: true));
        more.HorizontalAlignment = HorizontalAlignment.Stretch;
        Place(listPane, more, 5);
    }

    private AppBarButton Command(string label, string glyph, string keys, Func<Task> run)
    {
        var button = new AppBarButton { Label = label, Icon = Theme.Icon(glyph) };
        if (keys.Length > 0) button.KeyboardAcceleratorTextOverride = keys;
        button.Click += async (_, _) => await Run(run);
        return button;
    }

    private MenuFlyoutItem Choice(string label, Func<Task> run)
    {
        var item = new MenuFlyoutItem { Text = label };
        item.Click += async (_, _) => await Run(run);
        return item;
    }

    private AppBarButton Choices(string label, string glyph, params MenuFlyoutItem[] items)
    {
        var flyout = new MenuFlyout();
        foreach (var item in items) flyout.Items.Add(item);
        return new() { Label = label, Icon = Theme.Icon(glyph), Flyout = flyout };
    }

    private void BuildReader()
    {
        AutomationProperties.SetName(readerPane, "Message");
        AutomationProperties.SetLandmarkType(readerPane, AutomationLandmarkType.Main);
        reply = Command("Reply", "\uE8CA", "R", () => Compose(ComposeMode.Reply));
        replyAll = Command("Reply all", "\uE8C2", "A", () => Compose(ComposeMode.ReplyAll));
        forward = Command("Forward", "\uE89C", "F", () => Compose(ComposeMode.Forward));
        archive = Command("Archive", "\uE7B8", "E", Archive);
        dismiss = Command("Dismiss reminder", "\uE711", "", DismissReminder);
        undo = Command("Undo", "\uE7A7", "Z", Undo);
        star = Command("Star", "\uE734", "S", ToggleStar);
        unread = Command("Mark as read", "\uE8C3", "U", ToggleRead);
        var trash = Command("Move to trash", "\uE74D", "Delete", Trash);
        var inbox = Command("Move to inbox", "\uE715", "", () => Change("moved to the inbox", keys => mail.Mutate(keys, Mutation.MoveTo("inbox"))));
        var snooze = Choices("Snooze", "\uE708",
            Choice("For an hour", () => Snooze(DateTime.Now.AddHours(1))),
            Choice("Until tomorrow morning", () => Snooze(DateTime.Today.AddDays(1).AddHours(9))),
            // The Monday after today, which is a week away on a Monday.
            Choice("Until next Monday", () => Snooze(DateTime.Today.AddDays(7 - ((int)DateTime.Today.DayOfWeek + 6) % 7).AddHours(9))),
            Choice("Choose a time…", async () => { if (await ChooseTime("Snooze until") is long at) await Snooze(at); }));
        var category = Choices("Category", "\uE8FD", [.. new[] { ("Important", "important"), ("Needs reply", "needsReply"), ("Waiting", "waiting"),
            ("Newsletters", "newsletters"), ("Other", "other"), ("Choose automatically", null) }.Select(c => Choice(c.Item1, () => Classify(c.Item2)))]);
        var label = Choices("Label", "\uE8EC", Choice("Add a label…", () => Label(true)), Choice("Remove a label…", () => Label(false)));
        summarize = Command("Summarize", "\uE8D2", "", Summarize);
        foreach (var button in new[] { reply, replyAll, forward, archive, dismiss, undo }) commands.PrimaryCommands.Add(button);
        foreach (var button in new[] { star, unread, snooze, category, label, inbox, trash, summarize }) commands.SecondaryCommands.Add(button);
        conversationCommands = [archive, star, unread, snooze, category, label, inbox, trash];
        back = IconButton("\uE72B", "Back to the list");
        back.Margin = new(8, 6, 0, 6);
        back.Click += (_, _) => Return();
        commands.Content = back;

        // Lines stay readable on wide screens. The spare column takes what is left.
        var lines = new Grid();
        lines.ColumnDefinitions.Add(new() { Width = new(1000, GridUnitType.Star), MaxWidth = 760 });
        lines.ColumnDefinitions.Add(new());
        lines.Children.Add(reader);
        reading.Content = lines;
        readerPane.RowDefinitions.Add(new() { Height = GridLength.Auto });
        readerPane.RowDefinitions.Add(composeRow);
        readerPane.RowDefinitions.Add(readingRow);
        Place(readerPane, commands, 0);
        Place(readerPane, reading, 2);
        UpdateCommands();
    }

    private Divider BuildDivider()
    {
        var thumb = new Thumb { Style = Theme.Get<Style>("DividerStyle") };
        AutomationProperties.SetName(thumb, "List width. Use the left and right arrow keys.");
        thumb.DragDelta += (_, e) => Resize(e.HorizontalChange);
        thumb.KeyDown += (_, e) =>
        {
            if (e.Key is not (VirtualKey.Left or VirtualKey.Right)) return;
            Resize(e.Key == VirtualKey.Left ? -24 : 24);
            e.Handled = true;
        };
        var divider = new Divider();
        divider.Children.Add(thumb);
        return divider;
    }

    private void Resize(double by)
    {
        double total = listColumn.ActualWidth + readerColumn.ActualWidth;
        if (narrow || total <= 0) return;
        share = Math.Clamp((listColumn.ActualWidth + by) / total, 0.2, 0.7);
        Arrange();
    }

    // Wide: sidebar 16, list 30 and reader 54 percent. Medium: the sidebar shrinks to icons. Narrow: one pane with Back.
    // The breakpoints grow with the Windows text size, because the text needs the room.
    private void Arrange()
    {
        double width = root.ActualWidth, scale = display.TextScaleFactor;
        if (width <= 0) return;
        bool wasNarrow = narrow;
        nav.CompactModeThresholdWidth = 641 * scale;
        nav.ExpandedModeThresholdWidth = 1008 * scale;
        nav.OpenPaneLength = width < 1008 * scale ? 240 * scale : Math.Min(width * 0.16, 320 * scale);
        narrow = width < 641 * scale;
        nav.IsPaneToggleButtonVisible = !narrow;
        menu.Visibility = Shown(narrow);
        back.Visibility = Shown(narrow);
        listPane.Visibility = Shown(!narrow || !detail);
        readerPane.Visibility = Shown(!narrow || detail);
        listColumn.Width = narrow && detail ? new(0) : new(narrow ? 1 : share, GridUnitType.Star);
        dividerColumn.Width = new(narrow ? 0 : 9);
        readerColumn.Width = narrow && !detail ? new(0) : new(narrow ? 1 : 1 - share, GridUnitType.Star);
        listColumn.MinWidth = narrow ? 0 : 220;
        readerColumn.MinWidth = narrow ? 0 : 300;
        ArrangeComposer();
        if (wasNarrow && !narrow && composer == null && Selected?.Id != shown?.Id) _ = Run(Read);
    }

    private static Visibility Shown(bool visible) => visible ? Visibility.Visible : Visibility.Collapsed;

    private void ShowDetail(bool show)
    {
        detail = show;
        Arrange();
    }

    private void Return()
    {
        ShowDetail(false);
        FocusList();
    }

    private void FocusList()
    {
        if (list.SelectedItem != null && list.ContainerFromItem(list.SelectedItem) is ListViewItem item) item.Focus(FocusState.Keyboard);
        else list.Focus(FocusState.Keyboard);
    }

    private void ResetInbox()
    {
        rebuilding = true;
        try
        {
            mailbox.ItemsSource = accounts.Select(a => a.Email).Prepend("All mailboxes").ToArray();
            mailbox.SelectedIndex = 0;
            mailbox.Visibility = Shown(accounts.Length > 1);
            search.Text = "";
            Select(Places[0]!);
        }
        finally { rebuilding = false; }
    }

    private void Select(Location next)
    {
        place = next;
        detail = false;
        settings.Visibility = Visibility.Collapsed;
        split.Visibility = Visibility.Visible;
        nav.SelectedItem = nav.MenuItems.OfType<NavigationViewItem>().Single(i => Equals(i.Tag, next));
    }

    private async Task Go(Location next)
    {
        if (!await Leave()) return;
        rebuilding = true;
        try
        {
            search.Text = "";
            Select(next);
        }
        finally { rebuilding = false; }
        Arrange();
        await Load(reset: true);
    }

    private Task Go(View view) => Go(Places.First(p => p?.View == view && p.Kind == Kind.Mail)!);
    private Task Go(Kind kind) => Go(Places.First(p => p?.Kind == kind)!);

    private async Task Find(string query)
    {
        search.Text = query;
        await Load();
        FocusList();
    }

    private async Task Load(bool reset = false, bool append = false, bool debounce = false, bool reread = false, ThreadKey[]? restore = null)
    {
        if (closing || mail == null) return;
        var source = pages.Start();
        try
        {
            if (reset)
            {
                threads.Cancel();
                rebuilding = true;
                list.Items.Clear();
                rebuilding = false;
                nextOffset = 0;
                await LoadSearches();
            }
            if (debounce) await Task.Delay(170, source.Token);
            var query = Query;
            var current = query == "" ? place : new("Search", "", View.All);
            heading.Text = current.Name;
            Title = current.Name + " - Spoke";
            int offset = append ? nextOffset : 0, count = append ? 50 : Math.Max(50, nextOffset);
            var (entries, page) = await Fetch(current.Kind, current.View, query, count, offset, source.Token);
            if (!pages.Active(source)) return;
            nextOffset = offset + entries.Count;
            if (page != null) version = page.Version;
            Merge(append ? [.. list.Items.OfType<Entry>(), .. entries] : entries, restore, current.Kind);
            more.Visibility = Shown(page?.More == true);
            SetNote(coverage, Coverage(current.Kind, page));
            UpdateCommands();
            if (restore != null && list.SelectedItem != null) list.ScrollIntoView(list.SelectedItem);
            bool moved = Selected?.Id != shown?.Id;
            // One pane at a time: never leave a message open that the commands would no longer act on.
            if (composer == null && narrow && detail && moved) ShowDetail(false);
            else if (composer == null && (narrow ? detail && reread : reread || moved || list.SelectedItems.Count > 1)) await Read();
        }
        catch (Exception) when (!pages.Active(source)) { }
        // A filter that is still being typed is not a failure. The previous rows stay until the search makes sense.
        catch (MailException e) when (e.Code == "invalid" && Query != "")
        {
            SetNote(coverage, "Finish the filter. Dates look like after:2026-12-24.");
        }
        catch
        {
            SetNote(coverage, "Couldn’t load mail. Press F5 to try again.");
            throw;
        }
        finally { pages.Finish(source); }
    }

    private async Task<(List<Entry> Entries, MailPage? Page)> Fetch(Kind kind, View view, string query, int count, int offset, CancellationToken ct)
    {
        var entries = new List<Entry>();
        switch (kind)
        {
            case Kind.Drafts:
                var drafts = await mail.Drafts(AccountId);
                entries.AddRange(drafts.Select(d => DraftEntry(d, d, "")));
                foreach (var account in Scope)
                    foreach (var other in (await mail.Status(account.Id)).ConflictingDrafts)
                        if (!drafts.Any(d => d.Id == other.Id && (d.To, d.Cc, d.Bcc, d.Subject, d.Body) == (other.To, other.Cc, other.Bcc, other.Subject, other.Body)))
                            entries.Add(DraftEntry(new OtherVersion(other), other, "Another version of a draft"));
                return (entries, null);
            case Kind.Outbox:
                foreach (var item in await mail.Outbox(AccountId))
                    entries.Add(new(item, (item.AccountId, item.DraftId), null, State(item), Named(item.Subject), "", Short(item.Due)));
                return (entries, null);
            case Kind.Reminders:
                foreach (var account in Scope)
                    foreach (var reminder in (await mail.Reminders(account.Id)).Where(r => r.State == "active").OrderBy(r => r.Due))
                    {
                        var key = new ThreadKey(account.Id, reminder.ThreadId);
                        var newest = (await mail.Thread(key, ct)).LastOrDefault();
                        entries.Add(new(reminder, (account.Id, reminder.DraftId), key, newest?.To.FirstOrDefault() ?? "", Named(newest?.Subject ?? ""),
                            (reminder.Due <= Now ? "Due " : "Reminds you ") + When(reminder.Due), Short(reminder.Due), Unread: reminder.Due <= Now));
                    }
                return (entries, null);
        }
        MailPage page;
        do
        {
            page = await mail.List(AccountId, view, query, Math.Min(count - entries.Count, 200), offset + entries.Count, ct);
            entries.AddRange(page.Rows.Select(r => new Entry(r, (r.AccountId, r.ThreadId), r.Key, r.Sender,
                Named(r.Subject) + (r.Count > 1 ? $" ({r.Count})" : ""), r.Preview, Short(r.At), r.Unread, r.Starred, r.HasAttachments)));
        } while (page.More && page.Rows.Length > 0 && entries.Count < count);
        return (entries, page);
    }

    private static Entry DraftEntry(object source, Draft draft, string preview) => new(source, (draft.AccountId, draft.Id), null,
        draft.To.Length > 0 ? draft.To : "No recipient", Named(draft.Subject),
        preview.Length > 0 ? preview : draft.Body.ReplaceLineEndings(" ").Trim(), "", Files: draft.Attachments.Length > 0);

    private static string Named(string subject) => subject.Length > 0 ? subject : "(No subject)";
    private static string State(Outgoing item) => item.State switch
    {
        "queued" => "Waiting to send", "sending" => "Sending", "uncertain" => "Delivery uncertain",
        "failed" => "Not sent", "submitted" => "Sent to provider", _ => item.State
    };
    private static string Short(long at)
    {
        var time = DateTimeOffset.FromUnixTimeSeconds(at).LocalDateTime;
        return time.ToString(time.Date == DateTime.Today ? "t" : "d");
    }

    private string Coverage(Kind kind, MailPage? page)
    {
        var notes = new List<string>();
        if (page?.Offline == true) notes.Add("Offline.");
        if (page?.Incomplete == true) notes.Add("Not all mail is on this device yet.");
        if (list.Items.Count == 0) notes.Add(kind switch
        {
            Kind.Drafts => "No drafts.", Kind.Outbox => "Nothing is waiting to send.", Kind.Reminders => "No reminders.",
            _ => Query == "" ? "No conversations." : sample ? "No matches." : "No matches on this device. Press Enter to search the server."
        });
        else if (kind == Kind.Outbox) notes.Add("Stored only on this device. Messages leave while Spoke is open and online.");
        return string.Join(' ', notes);
    }

    // Changes only the rows that differ, so the selection, scroll position and focus stay put.
    private void Merge(List<Entry> entries, ThreadKey[]? restore, Kind kind)
    {
        var target = entries.DistinctBy(e => (e.Id, e.Source is OtherVersion)).ToArray();
        var keep = list.SelectedItems.OfType<Entry>().Select(e => e.Id).ToHashSet();
        int position = Math.Max(0, list.SelectedIndex);
        bool focused = HasFocus(list);
        rebuilding = true;
        try
        {
            for (int i = 0; i < target.Length; i++)
                if (i == list.Items.Count) list.Items.Add(target[i]);
                else if (!target[i].Equals(list.Items[i])) list.Items[i] = target[i];
            while (list.Items.Count > target.Length) list.Items.RemoveAt(list.Items.Count - 1);
            var wanted = target.Where(e => restore != null ? e.Thread is ThreadKey key && restore.Contains(key) : keep.Contains(e.Id)).ToArray();
            if (!wanted.SequenceEqual(list.SelectedItems.OfType<Entry>()))
            {
                list.SelectedItems.Clear();
                foreach (var entry in wanted) list.SelectedItems.Add(entry);
            }
            // Drafts and queued mail open only when chosen.
            if (list.SelectedItem == null && target.Length > 0 && composer == null && kind is Kind.Mail or Kind.Reminders)
                list.SelectedIndex = Math.Min(position, target.Length - 1);
        }
        finally { rebuilding = false; }
        if (focused && !HasFocus(list)) FocusList();
    }

    private void Fill(Grid cell, Entry entry)
    {
        TextBlock Text(string name) => (TextBlock)cell.FindName(name);
        cell.Padding = new(0, compact ? 4 : 9, 0, compact ? 4 : 10);
        var weight = entry.Unread ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
        ((Ellipse)cell.FindName("Unread")).Visibility = Shown(entry.Unread);
        (Text("From").Text, Text("From").FontWeight) = (entry.From, weight);
        (Text("Subject").Text, Text("Subject").FontWeight) = (entry.Subject, weight);
        Text("Time").Text = entry.Time;
        Text("Marks").Text = (entry.Starred ? "\uE735 " : "") + (entry.Files ? "\uE723" : "");
        Text("Preview").Text = entry.Preview;
        Text("Preview").Visibility = Shown(!compact && entry.Preview.Length > 0);
        var owner = Owner(entry.Id.Account);
        Text("Mailbox").Text = owner.Email;
        Text("Mailbox").Style = Theme.Get<Style>(Theme.MailboxStyle(owner));
        Text("Mailbox").Visibility = Shown(accounts.Length > 1 && AccountId == null);
    }

    private string Spoken(Entry entry) => string.Join(", ", new[]
    {
        entry.Unread ? "Unread" : null, entry.From, entry.Subject, entry.Time, entry.Starred ? "Starred" : null,
        entry.Files ? "Has attachments" : null, "Mailbox " + Owner(entry.Id.Account).Email
    }.OfType<string>().Where(s => s.Length > 0));

    private async Task OpenEntry(Entry entry)
    {
        if (!Equals(list.SelectedItem, entry))
        {
            rebuilding = true;
            list.SelectedItem = entry;
            rebuilding = false;
        }
        if (composer?.Session.Current.Id != entry.Id.Id) await Read();
        ShowDetail(true);
        if (composer != null) composer.Body.Focus(FocusState.Programmatic);
        else reading.Focus(FocusState.Programmatic);
    }

    private async Task Read()
    {
        var entry = Selected;
        if (!await Leave())
        {
            // The draft could not be saved, so stay with it.
            rebuilding = true;
            list.SelectedItem = list.Items.OfType<Entry>().FirstOrDefault(e => e.Id == shown?.Id);
            rebuilding = false;
            return;
        }
        var source = threads.Start();
        try
        {
            bool same = entry?.Id == shown?.Id;
            shown = entry;
            if (!same) reader.Children.Clear();
            UpdateCommands();
            int selected = list.SelectedItems.Count;
            if (entry == null || selected > 1)
            {
                reader.Children.Clear();
                reader.Children.Add(Theme.Text(selected > 1 ? $"{selected} conversations selected" : "No conversation selected", Theme.Secondary));
                return;
            }
            if (entry.Source is Draft draft) await Edit(draft, source);
            else if (entry.Source is OtherVersion { Draft: var other }) ShowOther(other);
            else if (entry.Source is Outgoing item) ShowOutgoing(item);
            else if (entry.Thread is ThreadKey key)
            {
                var messages = await mail.Thread(key, source.Token);
                if (!threads.Active(source)) return;
                ShowThread(key, messages, (entry.Source as Row)?.Reason ?? entry.Preview);
                if (!same) reading.ChangeView(null, 0, null, true);
            }
        }
        catch (Exception) when (!threads.Active(source)) { }
        finally { threads.Finish(source); }
    }

    private void ShowThread(ThreadKey key, Message[] messages, string note)
    {
        reader.Children.Clear();
        var owner = Owner(key.AccountId);
        var top = Column(4, Theme.Text(Named(messages.LastOrDefault()?.Subject ?? ""), Theme.Heading), Theme.Text(owner.Email, Theme.MailboxStyle(owner)));
        if (note.Length > 0) top.Children.Add(Theme.Text(note, Theme.Secondary));
        ((TextBlock)top.Children[0]).IsTextSelectionEnabled = true;
        reader.Children.Add(top);
        foreach (var message in messages)
        {
            if (reader.Children.Count > 1) reader.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle") });
            reader.Children.Add(MessagePanel(message));
        }
    }

    private StackPanel MessagePanel(Message message)
    {
        var from = Theme.Text(message.SenderName.Length > 0 && message.SenderName != message.From
            ? $"{message.SenderName} <{message.From}>" : message.From, Theme.Strong);
        var head = new Grid { ColumnSpacing = 12 };
        head.ColumnDefinitions.Add(new());
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(head, from, 0);
        Place(head, Theme.Text(When(message.At), Theme.Secondary), 0, 1);
        var panel = Column(4, head, Theme.Text("To " + string.Join(", ", message.To), Theme.Secondary));
        if (message.Cc.Length > 0) panel.Children.Add(Theme.Text("Cc " + string.Join(", ", message.Cc), Theme.Secondary));
        if (message.Bcc is { Length: > 0 } hidden) panel.Children.Add(Theme.Text("Bcc " + string.Join(", ", hidden), Theme.Secondary));
        var body = Theme.Text(message.Body);
        body.IsTextSelectionEnabled = true;
        body.Margin = new(0, 8, 0, 4);
        panel.Children.Add(body);
        foreach (var (file, index) in message.Attachments.Select((a, i) => (a, i)))
            panel.Children.Add(Action("Save " + file.Name, () => Download(message, index)));
        return panel;
    }

    private void Detail(Draft? draft, Account account, string subject, string text, params Button[] actions)
    {
        reader.Children.Clear();
        reader.Children.Add(Column(4, Theme.Text(Named(subject), Theme.Heading), Theme.Text(account.Email, Theme.MailboxStyle(account))));
        reader.Children.Add(Theme.Text(text));
        if (actions.Length > 0) reader.Children.Add(Line(actions));
        if (draft == null) return;
        reader.Children.Add(Theme.Text("To " + draft.To, Theme.Secondary));
        reader.Children.Add(Theme.Text(draft.Body));
    }

    private void ShowOther(Draft other) => Detail(other, Owner(other.AccountId), other.Subject,
        "This draft was changed in two places. Spoke kept both versions.",
        Action("Edit as a separate draft", async () =>
        {
            var copy = await DraftSession.Recreate(mail, other, await Sender(other));
            await Go(Kind.Drafts);
            await Edit(copy);
        }, true));

    // The engine may no longer know the sender of a version it did not keep as a draft.
    private async Task<string> Sender(Draft draft)
    {
        try { return await mail.Identity(draft); }
        catch (MailException) { return Owner(draft.AccountId).Email; }
    }

    private void ShowOutgoing(Outgoing item)
    {
        var account = Owner(item.AccountId);
        Button edit = Action("Edit message", () => Reopen(item), true), check = Action("Open Sent", () => Go(View.Sent), true),
            retry = Action("Try again", async () => { await mail.Retry(item.AccountId); pump.Request(); await Sync(); await Load(reread: true); });
        var (text, actions) = item.State switch
        {
            "queued" => ($"Waiting on this device. It leaves {(item.Due <= Now ? "as soon as Spoke is online" : When(item.Due))}.", new[] { edit }),
            "sending" => ("Spoke is handing this message to the mail provider. It can no longer be changed.", []),
            "uncertain" => ("The provider didn’t confirm delivery. Check Sent before writing again. Spoke won’t send it a second time on its own.", [check]),
            "failed" => ("The provider didn’t accept this message. Nothing was sent.", [edit, retry]),
            "submitted" => ("The mail provider accepted this message.", [check]),
            _ => (item.State, Array.Empty<Button>())
        };
        Detail(null, account, item.Subject, text, actions);
    }

    private async Task Reopen(Outgoing item)
    {
        var draft = await mail.CancelSend(item.AccountId, item.DraftId);
        if (draft.AccountId != item.AccountId || draft.Id != item.DraftId) throw new MailException("wrongAccount");
        last = null;
        await CountOutbox();
        await Load();
        await Edit(draft);
    }

    private async Task CountOutbox()
    {
        int count = (await mail.Outbox()).Length;
        waiting.Value = count;
        waiting.Visibility = Shown(count > 0);
    }

    // Known document types keep their extension and Windows is told where they came from. Anything else is saved as plain data.
    private static readonly HashSet<string> Documents = new(StringComparer.OrdinalIgnoreCase)
    {
        ".pdf", ".txt", ".csv", ".ics", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".docx", ".xlsx", ".pptx", ".odt", ".ods", ".zip"
    };

    private async Task Download(Message message, int index)
    {
        var name = string.Concat(message.Attachments[index].Name.Split(Path.GetInvalidFileNameChars()));
        var extension = Path.GetExtension(name);
        var type = Documents.Contains(extension) ? extension : ".bin";
        var picker = new FileSavePicker { SuggestedFileName = Path.GetFileNameWithoutExtension(name) is { Length: > 0 } stem ? stem : "Attachment" };
        picker.FileTypeChoices.Add(type == ".bin" ? "Binary file" : type[1..].ToUpperInvariant() + " file", new List<string> { type });
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        if (await picker.PickSaveFileAsync() is not StorageFile file) return;
        var attachment = await mail.Attachment(message.AccountId, message.Id, index);
        await FileIO.WriteBytesAsync(file, await Task.Run(() => Convert.FromBase64String(attachment.Data)));
        try { await File.WriteAllTextAsync(file.Path + ":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n"); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException) { }
        Notify("Attachment saved.");
    }

    private void UpdateCommands()
    {
        var rows = list.SelectedItems.OfType<Entry>().Where(e => e.Thread != null).ToArray();
        foreach (var button in conversationCommands) button.IsEnabled = rows.Length > 0;
        foreach (var button in new[] { reply, replyAll, forward, summarize }) button.IsEnabled = rows.Length == 1;
        dismiss.Visibility = Shown(Selected?.Source is Reminder);
        undo.IsEnabled = last != null;
        star.Label = rows.Length > 0 && rows.All(e => e.Starred) ? "Remove star" : "Star";
        unread.Label = rows.Any(e => e.Unread) ? "Mark as read" : "Mark as unread";
    }

    private Task Archive() => Change("archived", keys => mail.Mutate(keys, Mutation.Archive), leaves: true);
    private Task Trash() => Change("moved to trash", keys => mail.Mutate(keys, Mutation.Trash), leaves: true);
    private Task Snooze(DateTime until) => Snooze(new DateTimeOffset(until).ToUnixTimeSeconds());
    private Task Snooze(long until) => Change("snoozed until " + When(until), keys => mail.Snooze(keys, until), leaves: true);
    private Task ToggleStar()
    {
        bool on = star.Label == "Star";
        return Change(on ? "starred" : "no longer starred", keys => mail.Mutate(keys, Mutation.Star(on)));
    }
    private Task ToggleRead()
    {
        bool read = unread.Label == "Mark as read";
        return Change(read ? "marked as read" : "marked as unread", keys => mail.Mutate(keys, Mutation.Read(read)));
    }

    private async Task Change(string done, Func<ThreadKey[], Task<Receipt>> apply, bool leaves = false)
    {
        var keys = Selection;
        if (keys.Length == 0 || acting || !await Leave()) return;
        acting = true;
        try
        {
            if (leaves && place is { Kind: Kind.Mail, View: View.Inbox } && Query == "")
            {
                pages.Cancel();
                int index = list.SelectedIndex;
                bool focused = HasFocus(list);
                rebuilding = true;
                foreach (var item in list.SelectedItems.ToArray()) list.Items.Remove(item);
                if (list.Items.Count > 0) list.SelectedIndex = Math.Clamp(index, 0, list.Items.Count - 1);
                rebuilding = false;
                if (focused) FocusList();
                if (narrow) ShowDetail(false);
                else _ = Run(Read);
            }
            var result = await apply(keys);
            if (result.Changed == 0) { Notify("Nothing to change."); return; }
            Offer(result.Changed == 1 ? $"Conversation {done}." : $"{result.Changed} conversations {done}.", async () =>
            {
                await mail.Undo(result.ReceiptId);
                await Load(restore: keys);
            });
        }
        finally
        {
            acting = false;
            rebuilding = false;
            await Load();
        }
    }

    private void Offer(string message, Func<Task> run, long? until = null)
    {
        last = (message, run, until);
        Notify(message, action: "Undo", run: Undo, until: until);
        UpdateCommands();
    }

    private async Task Undo()
    {
        if (acting) return;
        if (last is not var (_, run, until) || until <= Now) { last = null; UpdateCommands(); Notify("Nothing to undo."); return; }
        acting = true;
        try
        {
            last = null;
            await run();
            Notify("Undone.");
        }
        finally { acting = false; UpdateCommands(); }
    }

    private async Task Classify(string? category)
    {
        var keys = Selection;
        foreach (var key in keys) await mail.Classify(key, category);
        await Load();
        Notify(keys.Length == 1 ? "Category changed." : $"{keys.Length} categories changed.");
    }

    private async Task Label(bool apply)
    {
        var box = Input("Label");
        if (await Ask(apply ? "Add a label" : "Remove a label", box, apply ? "Add" : "Remove") && box.Text.Trim() is { Length: > 0 } name)
            await Change(apply ? $"labeled {name}" : $"no longer labeled {name}", keys => mail.Mutate(keys, Mutation.SetLabel(name, apply)));
    }

    private async Task DismissReminder()
    {
        if (Selected is not { Source: Reminder reminder, Id: var (account, _) }) return;
        await mail.Dismiss(account, reminder.DraftId);
        Notify("Reminder dismissed.");
        await Load();
    }

    private async Task Summarize()
    {
        if (Selected?.Thread is not ThreadKey key || !await AllowLocal(key.AccountId)) return;
        var source = suggestions.Start();
        try
        {
            var messages = await mail.Thread(key, source.Token);
            var result = await mail.Summary(key, source.Token);
            var sources = Review.Sources(result, messages);
            if (suggestions.Active(source) && Selected?.Thread == key)
                await Show(new() { Title = "Summary", Content = ReviewContent(sources, Theme.Text(result.Text)), CloseButtonText = "Close" });
        }
        finally { suggestions.Finish(source); }
    }

    private async Task LoadSearches()
    {
        var all = new Dictionary<string, string>();
        foreach (var account in Scope)
            foreach (var (name, query) in await mail.Searches(account.Id)) all[name] = query;
        saved = all;
        searches.Items.Clear();
        searches.Items.Add(Choice("Set filters…", ChooseFilters));
        searches.Items.Add(Choice("Save this search…", SaveSearch));
        if (saved.Count == 0) return;
        searches.Items.Add(new MenuFlyoutSeparator());
        foreach (var (name, query) in saved.OrderBy(s => s.Key)) searches.Items.Add(Choice(name, () => Find(query)));
    }

    private async Task SaveSearch()
    {
        var query = Query;
        if (query == "") { Notify("Enter a search or set filters first."); return; }
        var box = Input("Name");
        if (!await Ask("Save this search", Column(12, Theme.Text(query, Theme.Secondary), box), "Save") || box.Text.Trim() is not { Length: > 0 } name) return;
        foreach (var account in Scope.ToArray()) await mail.SaveSearch(account.Id, name, query);
        await LoadSearches();
        Notify("Search saved.");
    }

    private async Task ChooseFilters()
    {
        var current = SearchFilters.Parse(Query);
        TextBox from = Input("From"), to = Input("To"), subject = Input("Subject"), words = Input("Contains");
        var after = new CalendarDatePicker { Header = "On or after" };
        var before = new CalendarDatePicker { Header = "Before" };
        CheckBox files = new() { Content = "Has attachments" }, unread = new() { Content = "Unread" }, starred = new() { Content = "Starred" };
        void Set(SearchFilters filters)
        {
            (from.Text, to.Text, subject.Text, words.Text) = (filters.From, filters.To, filters.Subject, filters.Words);
            (files.IsChecked, unread.IsChecked, starred.IsChecked) = (filters.Attachment, filters.Unread, filters.Starred);
            static DateTimeOffset? Day(DateOnly? day) => day is DateOnly value ? new DateTimeOffset(value.ToDateTime(new(12, 0))) : null;
            (after.Date, before.Date) = (Day(filters.After), Day(filters.Before));
        }
        static DateOnly? Chosen(CalendarDatePicker picker) => picker.Date is DateTimeOffset day ? DateOnly.FromDateTime(day.Date) : null;
        Set(current);
        var form = Column(12);
        string? local = null;
        foreach (var account in Scope) if (local == null && (await mail.Status(account.Id)).LocalAI) local = account.Id;
        if (local != null)
        {
            var wish = Input("Describe the mail");
            wish.PlaceholderText = "Unread mail from Kim with attachments";
            form.Children.Add(wish);
            form.Children.Add(Action("Fill in filters", async () =>
            {
                if (wish.Text.Trim().Length == 0) return;
                var found = await mail.DescribeSearch(local, wish.Text.Trim(), work.Token);
                Set(new(found.From ?? "", found.To ?? "", found.Subject ?? "", found.Text ?? "", null, null, found.HasAttachment, found.Unread, found.Starred));
            }));
        }
        foreach (var item in new UIElement[] { from, to, subject, words, Line(after, before), Theme.Text("Dates are UTC days.", Theme.Secondary),
            files, unread, starred }) form.Children.Add(item);
        if (!await Ask("Search filters", new ScrollViewer { Content = form, Padding = new(0, 0, 16, 0) }, "Search")) return;
        await Find(new SearchFilters(from.Text.Trim(), to.Text.Trim(), subject.Text.Trim(), words.Text.Trim(), Chosen(after), Chosen(before),
            files.IsChecked == true, unread.IsChecked == true, starred.IsChecked == true).ToQuery());
    }

    // Enter asks the provider for older matches. Typing alone never leaves the device.
    private async Task SearchProvider()
    {
        var query = Query;
        await Load();
        FocusList();
        if (query == "" || sample) return;
        var source = online.Start();
        var problems = new List<string>();
        try
        {
            SetNote(syncNote, "Searching the server…");
            foreach (var account in Scope.ToArray())
                try
                {
                    var page = await mail.RemoteSearch(account.Id, await auth.Token(account, source.Token), query, source.Token);
                    if (!online.Active(source) || query != Query) return;
                    if (page.Changed > 0) await Load();
                    if (page.More) problems.Add($"{account.Email}: only the first results are shown. Add a word or filter to narrow them.");
                }
                catch (MailException e) { problems.Add($"{account.Email}: {e.Message}"); }
        }
        finally
        {
            if (online.Active(source)) SetNote(syncNote, string.Join("\n", problems));
            online.Finish(source);
        }
    }
}
