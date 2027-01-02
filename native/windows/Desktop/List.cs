using System.Collections.ObjectModel;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.System;
using TextRun = Microsoft.UI.Xaml.Documents.Run;

namespace Spoke.Desktop;

// Group conversations by day. Search results keep the passage separate from the latest message.
internal sealed partial class Workspace
{
    private sealed record Entry(object Source, (string Account, string Id) Key, ThreadKey? Thread, string Heading, string From, string Subject,
        string Preview, string Time, bool Unread = false, bool Starred = false, bool Files = false,
        // Read aloud in place of the heading and time, where those say too little.
        string Spoken = "",
        // Only for a search, with the label that goes before the passage.
        SearchMatch? Match = null, string Context = "", bool OutsidePage = false)
    {
        public string CountSuffix => Source switch
        {
            Row { FollowUp: { } item } => item.Extra,
            Row { Count: > 1 } row => $" ({row.Count})",
            _ => ""
        };
    }

    private const string Attention = "Needs attention";
    private const string ReplyInOutbox = "Reply in Outbox";

    private sealed partial class Day(string name, IEnumerable<Entry> rows) : ObservableCollection<Entry>(rows)
    {
        public string Name => name;
        public override string ToString() => name;
    }

    private readonly ListView list = new()
    {
        SelectionMode = ListViewSelectionMode.Extended, IsItemClickEnabled = true, IsMultiSelectCheckBoxEnabled = false,
        // Otherwise a grouped source selects its first row by itself.
        IsSynchronizedWithCurrentItem = false
    };
    private readonly StackPanel notes = new() { Spacing = 4 }, strip = new() { Orientation = Orientation.Horizontal };
    private readonly TextBlock coverage = Theme.Text("", Theme.Secondary), syncNote = Theme.Text("", Theme.Secondary);
    private Flow syncRow = null!;
    private readonly TextBlock providerNote = Theme.Text("", Theme.Secondary), disconnectedNote = Theme.Text("", Theme.Secondary);
    private readonly TextBlock historyNote = Theme.Text("", Theme.Secondary);
    private readonly TextBlock historyCount = Theme.Text("", Theme.Secondary);
    private Button historyLink = null!;
    private (Location Place, MailPage? Page)? coverageResult;
    private long coverageRevision;
    private Button inboxLink = null!, newMail = null!;
    private readonly InboxArrivals arrivals = new();
    private ScrollViewer? listScroller;
    private InboxEmptyAction inboxAction;
    private ShorterSearch? shorterSearch;
    private readonly SearchSession results = new();
    private QuerySlot pages => results.Pages;
    private CollectionViewSource grouped = null!;
    private ResultGroups<Day> days = [];
    private Dictionary<string, string> labels = [];
    private Dictionary<string, string> compactLabels = [];
    private Dictionary<string, string> mailboxEmails = [];
    private readonly Dictionary<ListViewItem, Entry> realized = [];
    private double labelWidth;

    // Measure once per set of accounts so different scripts share the same column.
    private void RefreshLabels()
    {
        if (searching) UpdateSearchScope();
        labels = Mailboxes.Labels(accounts);
        compactLabels = Mailboxes.CompactLabels(labels);
        mailboxEmails = accounts.ToDictionary(a => a.Id, a => a.Email);
        var measure = Theme.Text("", Theme.Secondary);
        measure.IsTextScaleFactorEnabled = false;
        measure.TextWrapping = TextWrapping.NoWrap;
        labelWidth = 56;
        foreach (string label in compactLabels.Values)
        {
            measure.Text = label;
            measure.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
            labelWidth = Math.Min(120, Math.Max(labelWidth, Math.Ceiling(measure.DesiredSize.Width) + 2));
        }
    }
    private Button more = null!, quickStar = null!, quickRead = null!, quickTrash = null!;
    private readonly CheckBox quickSelect = new()
    {
        Width = 24, Height = 28, MinWidth = 0, MinHeight = 0, Padding = new(0),
        HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
        Margin = new(-13, -5, -5, -5), IsTabStop = false, AllowFocusOnInteraction = false
    };
    private sealed record HoverActions(ListViewItem Item, Grid Cell, Grid Slot, UIElement End, Entry Row, Entry Target);
    private HoverActions? hover;
    private DateTime today = DateTime.Today;
    private DataTemplate matchTemplate = null!;
    private bool rebuilding;
    private InboxLayout layout;
    private bool lines => layout == InboxLayout.SingleLine;
    // Keep the cursor outside Entry so unrelated changes do not redraw every list item.
    private Dictionary<Row, long> rowVersions = [];
    private ThreadKey? sidebarThread;
    private int nextOffset;
    private long listInput, windowInput;
    private FocusState listFocus = FocusState.Programmatic;

    private IEnumerable<Entry> Rows => days.SelectMany(d => d);
    private Entry? Selected => list.SelectedItem as Entry;
    // Ctrl and the arrow keys can move the keyboard focus away from the selection.
    private Entry? FocusedRow => root.XamlRoot != null && FocusManager.GetFocusedElement(root.XamlRoot) is ListViewItem item
        ? list.ItemFromContainer(item) as Entry : null;

    // A thread fetch can be newer than its list row. A new page replaces
    // the source object, so it takes precedence again.
    private Entry CurrentFlags(Entry row) =>
        shown is { Thread: not null } read && row.Key == read.Key && row.Thread == read.Thread &&
        ReferenceEquals(row.Source, read.Source) ? read : row;

    // What a command acts on: the open message, or the rows selected in the list.
    private Entry[] Targets
    {
        get
        {
            if (!panes && detail) return shown is Entry open ? [open] : [];
            return [.. list.SelectedItems.OfType<Entry>().Select(CurrentFlags)];
        }
    }
    private ThreadKey? Conversation => Targets is [{ Thread: ThreadKey key }] ? key : null;

    private void BuildList()
    {
        listPane.RowDefinitions.Add(new() { Height = GridLength.Auto });
        listPane.RowDefinitions.Add(new() { Height = GridLength.Auto });
        listPane.RowDefinitions.Add(new());
        listPane.RowDefinitions.Add(new() { Height = GridLength.Auto });
        listPane.SizeChanged += (_, change) =>
        {
            // Opening and closing Undo changes the height of the list.
            if (change.NewSize.Width != change.PreviousSize.Width) ArrangeList();
        };
        AutomationProperties.SetName(listPane, "Conversations");
        syncRow = Line(syncNote);
        syncRow.Visibility = Visibility.Collapsed;
        syncNote.VerticalAlignment = VerticalAlignment.Center;
        historyLink = HistoryLink();
        foreach (var note in new[] { coverage, providerNote, disconnectedNote, syncNote })
        {
            SetNote(note, "");
            AutomationProperties.SetLiveSetting(note, AutomationLiveSetting.Polite);
            notes.Children.Add(note == syncNote ? syncRow : note);
            if (note == disconnectedNote) notes.Children.Add(historyLink);
        }
        inboxLink = Action("", FollowEmptyLink, quiet: true);
        inboxLink.AllowFocusWhenDisabled = true;
        inboxLink.Visibility = Visibility.Collapsed;
        notes.Children.Insert(1, inboxLink);

        findMore = Action("Find more online", () => SearchProvider(moreOnly: true), quiet: true);
        findMore.Visibility = Visibility.Collapsed;
        notes.Children.Add(findMore);

        AutomationProperties.SetName(list, "Conversations");
        list.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, _) => listInput++), true);
        list.AddHandler(UIElement.PointerWheelChangedEvent, new PointerEventHandler((_, _) =>
        {
            listInput++;
            navigationInput++;
            Reveal(null);
        }), true);
        list.PreviewKeyDown += (_, _) => listInput++;
        root.AddHandler(UIElement.PreviewKeyDownEvent, new KeyEventHandler((_, _) => Reveal(null)), true);
        // Scrollbar drags and ScrollIntoView can move a row without a pointer exit.
        void Scrolled(object? sender, ScrollViewerViewChangedEventArgs args)
        {
            Reveal(null);
            if (args.IsIntermediate || !arrivals.TrackingPosition) return;
            if (listScroller is { VerticalOffset: < 1 }) DismissArrivals();
            else if (FirstVisibleInboxRow() is Entry first)
            {
                int index = 0;
                foreach (var entry in Rows)
                {
                    if (ReferenceEquals(entry, first))
                    {
                        arrivals.Reached(index);
                        newMail.Visibility = Shown(arrivals.Pending);
                        break;
                    }
                    if (!entry.OutsidePage) index++;
                }
            }
        }
        list.Loaded += (_, _) =>
        {
            listScroller = ListScroller(list);
            if (listScroller != null) listScroller.ViewChanged += Scrolled;
        };
        list.Unloaded += (_, _) =>
        {
            if (listScroller != null) listScroller.ViewChanged -= Scrolled;
            listScroller = null;
            Reveal(null);
        };
        list.Resources = Theme.Rows();
        widths = new(list.Resources);
        T Get<T>(string key) => (T)list.Resources[key];
        list.ItemContainerStyle = Get<Style>("RowStyle");
        list.ItemsPanel = Get<ItemsPanelTemplate>("RowsPanel");
        matchTemplate = Get<DataTemplate>("MatchTemplate");
        list.GroupStyle.Add(new() { HeaderTemplate = Get<DataTemplate>("DayTemplate"), HeaderContainerStyle = Get<Style>("DayStyle") });
        more = Action("Load more", Older, quiet: true);
        // Its text lines up with the senders above it.
        more.Margin = new(20, 8, 0, 0);
        list.Footer = more;
        UseLayout(InboxLayout.SingleLine);

        AutomationProperties.SetName(quickSelect, "Select conversation");
        quickStar = Quick("\uE734", "Star", ToggleStar);
        quickRead = Quick("\uE8C3", "Mark as read", ToggleRead);
        quickTrash = Quick("\uE74D", "Move to trash", Trash);
        foreach (var button in new[] { quickStar, quickRead, quickTrash })
            strip.Children.Add(button);

        list.ContainerContentChanging += (_, e) =>
        {
            if (e.InRecycleQueue)
            {
                if (e.ItemContainer is ListViewItem recycled) realized.Remove(recycled);
                if (Equals(hover?.Item, e.ItemContainer)) Reveal(null);
                return;
            }
            if (e.Item is not Entry entry || e.ItemContainer is not ListViewItem item) return;
            if (item.Tag == null)
            {
                item.Tag = "ready";
                // A newly realized row can enter under a stationary pointer.
                // Let WinUI paint hover, but wait for movement to expose commands.
                item.PointerMoved += Hover;
                item.PointerExited += Unhover;
                item.PointerCanceled += Unhover;
            }
            e.Handled = true;
            realized[item] = entry;
            Fill(item, entry);
        };
        list.SelectionChanged += async (_, _) =>
        {
            if (rebuilding) return;
            draftReads.Cancel();
            results.SelectionChanged(cleared: list.SelectedItems.Count == 0);
            UpdateCommands();
            if (!panes) return;
            // The arrow keys open what they reach. Any other selection only shows it.
            if (list.SelectedItems.Count == 1 && !Down(VirtualKey.Control) && !Down(VirtualKey.Shift) &&
                (Down(VirtualKey.Up) || Down(VirtualKey.Down) || Down(VirtualKey.Home) || Down(VirtualKey.End) ||
                 Down(VirtualKey.PageUp) || Down(VirtualKey.PageDown))) viewed.Open(Selected?.Thread);
            await Run(() => Read(Selected));
        };
        list.ItemClick += async (_, e) =>
        {
            // With Ctrl or Shift a click only selects. Beside a reading pane any click selects, and a draft also opens for writing.
            if (e.ClickedItem is not Entry row || Down(VirtualKey.Control) || Down(VirtualKey.Shift)) return;
            if (!panes || row.Source is DraftRow) await Run(() => OpenEntry(row));
            else
            {
                // The selection can load it before or after this event.
                viewed.Open(row.Thread);
                MarkViewed();
            }
        };
        list.ContextRequested += ShowRowMenu;

        Place(listPane, toolbar, 0);
        Place(listPane, notes, 1);
        Place(listPane, list, 2);
        // The overlay never displaces the row someone is reading.
        newMail = Action("New mail", ShowArrivals);
        newMail.Style = Theme.Get<Style>("AccentButtonStyle");
        newMail.Content = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 6,
            Children = { Theme.Icon("\uE74A"), new TextBlock { Text = "New mail" } }
        };
        newMail.HorizontalAlignment = HorizontalAlignment.Center;
        newMail.VerticalAlignment = VerticalAlignment.Bottom;
        newMail.Margin = new(0, 0, 0, 8);
        newMail.Padding = new(14, 6, 14, 6);
        newMail.CornerRadius = new(20);
        newMail.Visibility = Visibility.Collapsed;
        AutomationProperties.SetAutomationId(newMail, "InboxNewMail");
        AutomationProperties.SetName(newMail, "Show new mail");
        AutomationProperties.SetLiveSetting(newMail, AutomationLiveSetting.Polite);
        Place(listPane, newMail, 2);
        Place(listPane, BuildShortcutGuide(), 3);
        WatchShortcuts();
    }

    private Entry? FirstVisibleInboxRow()
    {
        if (list.ItemsPanelRoot is not ItemsStackPanel { FirstVisibleIndex: >= 0 } panel ||
            list.ContainerFromIndex(panel.FirstVisibleIndex) is not ListViewItem item ||
            list.ItemFromContainer(item) is not Entry { OutsidePage: false } first ||
            RowTop(first) is not double top || top + item.ActualHeight <= 0 || top >= list.ActualHeight)
            return null;
        return first;
    }

    private void UpdateArrivals(IEnumerable<Entry> entries, InboxArrivals.Position? returning = null)
    {
        bool announce = !arrivals.Pending;
        bool atTop = listScroller is not { VerticalOffset: >= 1 };
        var rows = entries.Where(e => !e.OutsidePage).Select(e => e.Source).OfType<Row>();
        arrivals.Update(AccountId, rows, atTop, returning, atTop ? null : FirstVisibleInboxRow()?.Thread);
        newMail.Visibility = Shown(arrivals.Pending);
        if (announce && arrivals.Pending && listPane.Visibility == Visibility.Visible)
            FrameworkElementAutomationPeer.FromElement(newMail)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private void DismissArrivals()
    {
        arrivals.Acknowledge();
        newMail.Visibility = Visibility.Collapsed;
    }

    private InboxArrivals.Arrival? NewMailTarget()
    {
        // The rows touching either edge can be clipped.
        int visible = list.ItemsPanelRoot is ItemsStackPanel { FirstVisibleIndex: >= 0 } panel
            ? panel.LastVisibleIndex - panel.FirstVisibleIndex - 1 : 1;
        return arrivals.Target(Math.Max(1, visible));
    }

    private Task ShowArrivals()
    {
        if (NewMailTarget() is { } arrival && ShowingInboxCoverage &&
            Rows.FirstOrDefault(e => !e.OutsidePage && e.Thread == arrival.Key) is Entry target)
        {
            var page = arrivals.Capture();
            // Keep Enter on New mail until every group has been visited.
            bool keepButton = page?.Waiting is { Count: > 0 } waiting &&
                waiting[0].Key != arrival.Key && HasFocus(newMail);
            if (!keepButton) FocusList(target);
            if (target == Rows.FirstOrDefault()) StartResults();
            else
            {
                endPositioning?.Invoke();
                list.ScrollIntoView(target, ScrollIntoViewAlignment.Leading);
            }
            // WinUI may need a layout pass to realize and focus this row.
            void Reached()
            {
                if (!ReferenceEquals(page, arrivals.Capture()) || RowTop(target, visible: true) == null) return;
                arrivals.Reached(arrival.Index);
                newMail.Visibility = Shown(arrivals.Pending);
            }
            if (!keepButton && HasFocus(newMail) && DispatcherQueue.TryEnqueue(() =>
                {
                    if (closeAccepted) return;
                    if (HasFocus(newMail)) menu.Focus(FocusState.Keyboard);
                    Reached();
                })) return Task.CompletedTask;
            Reached();
            return Task.CompletedTask;
        }
        DismissArrivals();
        return Task.CompletedTask;
    }

    private void UseLayout(InboxLayout next)
    {
        if (next == layout && list.ItemTemplate != null) return;
        // Replacing the template can destroy the focused container. Ctrl+arrow
        // navigation means that its conversation need not be the selection.
        var focused = FocusedRow;
        layout = next;
        Reveal(null);
        realized.Clear();
        string template = layout switch
        {
            InboxLayout.SingleLine => "LineTemplate",
            InboxLayout.PreviewBelow => "PreviewTemplate",
            _ => "StackTemplate"
        };
        list.ItemTemplate = (DataTemplate)list.Resources[template];
        if (focused == null || root.XamlRoot is not XamlRoot host) return;
        var before = (windowInput, results.Position(listInput));
        DispatcherQueue.TryEnqueue(() =>
        {
            // A resize can span several layout passes. Never undo a keystroke,
            // click, new selection, account change or search in the meantime.
            if (closing || dialog != null || !MailShown || !stage.Children.Contains(desk) ||
                listPane.Visibility != Visibility.Visible || !Equals(host, root.XamlRoot) ||
                before != (windowInput, results.Position(listInput)) ||
                HasFocus(readerPane) || Typing() || FocusedRow?.Key == focused.Key) return;
            if (Rows.FirstOrDefault(row => row.Key == focused.Key) is Entry current) FocusList(current);
        });
    }

    // Selection changes made here are not the person's, so they open nothing.
    private void Quietly(Action change)
    {
        bool before = rebuilding;
        rebuilding = true;
        try { change(); }
        finally { rebuilding = before; }
    }

    private static ScrollViewer? ListScroller(DependencyObject parent)
    {
        if (parent is ScrollViewer viewer) return viewer;
        int children = VisualTreeHelper.GetChildrenCount(parent);
        for (int i = 0; i < children; i++)
            if (ListScroller(VisualTreeHelper.GetChild(parent, i)) is ScrollViewer child) return child;
        return null;
    }

    // The grouped panel can apply a queued ScrollIntoView after the first
    // frame, hiding the date or even the first match. Watch only this initial
    // layout. A wheel, key, touch, new selection or different page wins.
    private Action? endPositioning;

    private void StartResults()
    {
        endPositioning?.Invoke();
        if (!list.IsLoaded || Rows.FirstOrDefault() is not Entry first) return;
        var before = results.Position(listInput);
        list.UpdateLayout();
        HoldPosition(() => before == results.Position(listInput) && Rows.FirstOrDefault()?.Key == first.Key &&
            (FocusedRow is not Entry focus || focus.Key == first.Key),
            viewer => viewer.VerticalOffset > 0 ? 0 : null, now: true);
    }

    // Where a row is within the list. Null if it has no current container.
    private double? RowTop(Entry row, bool visible = false)
    {
        if (list.ContainerFromItem(row) is not ListViewItem { IsLoaded: true, Visibility: Visibility.Visible } item ||
            !ReferenceEquals(list.ItemFromContainer(item), row)) return null;
        double top = item.TransformToVisual(list).TransformPoint(default).Y;
        return !visible || top >= 0 && top + item.ActualHeight <= list.ActualHeight ? top : null;
    }

    // Done and Undo put a neighbor in the same place. A scroll that WinUI
    // queued around the edit can arrive after the first frame and move it away.
    // Any key, press, touch or new selection ends this at once.
    private void HoldRow(Entry row, double? top, bool restoreFocus = false, InboxArrivals.Position? inbox = null,
        Entry? selection = null, bool focusNewMail = false)
    {
        endPositioning?.Invoke();
        var key = row.Key;
        bool beside = panes;
        var before = (windowInput, Page: results.Position(listInput));
        void ResumeArrivals(ScrollViewer viewer)
        {
            // A key press or a manual scroll can end positioning before the
            // first settled frame. Keep the old Inbox history in either case.
            if (inbox is not { } saved || viewer.VerticalOffset < 1 ||
                results.Generation != before.Page.Generation || !ShowingInboxCoverage ||
                Rows.FirstOrDefault(e => !e.OutsidePage)?.Thread == row.Thread) return;
            inbox = null;
            UpdateArrivals(Rows, saved);
        }
        double? Correction(ScrollViewer viewer)
        {
            // Never measure between an edit and its layout.
            list.UpdateLayout();
            if (Rows.FirstOrDefault(r => r.Key == key) is not Entry current) return null;
            // The first frame or a resize for the Undo notice can put keyboard
            // focus back on the successor while the restored row stays selected.
            if (restoreFocus && FocusedRow is Entry focused && focused.Key != key)
                FocusList(current, tryRealized: true);
            // Group virtualization can leave a loaded container parked far
            // outside the viewport. Its coordinates aren't a scroll offset.
            if (RowTop(current) is not double found || !Listing.NearViewport(found, list.ActualHeight))
            {
                list.ScrollIntoView(current);
                list.UpdateLayout();
                if (RowTop(current) is not double realized || !Listing.NearViewport(realized, list.ActualHeight))
                    return null;
                found = realized;
            }
            if (list.ContainerFromItem(current) is not ListViewItem item || item.ActualHeight <= 0 || list.ActualHeight <= 0)
                return null;
            // A selection clipped before Search has no measured offset.
            // Keep it at the first fully visible position WinUI gives it.
            double target = Listing.VisibleTop(top ?? found, item.ActualHeight, list.ActualHeight);
            top ??= target;
            double? correction = Listing.Offset(viewer.VerticalOffset, viewer.ScrollableHeight, found, target);
            if (correction == null)
            {
                ResumeArrivals(viewer);
                if (focusNewMail && arrivals.Pending && HasFocus(list))
                    newMail.Focus(FocusState.Keyboard);
                focusNewMail = false;
            }
            return correction;
        }
        // The first frame lays out the edit, so there is nothing to measure yet.
        HoldPosition(() => before == (windowInput, results.Position(listInput)) && panes == beside &&
            Selected?.Key == (selection ?? row).Key &&
            (restoreFocus ? list.SelectedItems.Count == 1 : FocusedRow is not Entry focus || focus.Key == key),
            Correction, now: false, ended: inbox != null ? ResumeArrivals : null);
    }

    private void HoldPosition(Func<bool> current, Func<ScrollViewer, double?> correction, bool now,
        Action<ScrollViewer>? ended = null)
    {
        if (ListScroller(list) is not ScrollViewer viewer) return;
        var expiry = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        bool queued = false, done = false;

        void Stop()
        {
            if (done) return;
            done = true;
            endPositioning = null;
            CompositionTarget.Rendered -= FirstFrame;
            viewer.ViewChanged -= Moved;
            list.SizeChanged -= Resized;
            viewer.DirectManipulationStarted -= Touched;
            expiry.Stop();
            expiry.Tick -= Expired;
            ended?.Invoke(viewer);
        }
        void Touched(object? sender, object args) => Stop();
        void Expired(object? sender, object args)
        {
            // The final offset may have arrived on the tick that ends this layout.
            Position();
            Stop();
        }
        void Position()
        {
            queued = false;
            if (done) return;
            if (closing || !MailShown || dialog != null || listPane.Visibility != Visibility.Visible || !list.IsLoaded || !current())
            {
                Stop();
                return;
            }
            // A layout forced by the correction can end this through an event.
            if (correction(viewer) is double offset && !done) viewer.ChangeView(null, offset, null, true);
        }
        void Moved(object? sender, ScrollViewerViewChangedEventArgs e)
        {
            // Don't scroll recursively from a ViewChanged callback.
            if (!queued && !e.IsIntermediate) queued = DispatcherQueue.TryEnqueue(Position);
        }
        void Resized(object sender, SizeChangedEventArgs e)
        {
            // The Undo bar can resize the list without changing its scroll offset.
            if (!queued && !done && e.PreviousSize.Height != e.NewSize.Height)
                queued = DispatcherQueue.TryEnqueue(Position);
        }
        void FirstFrame(object? sender, object args)
        {
            CompositionTarget.Rendered -= FirstFrame;
            Position();
        }
        endPositioning = Stop;
        viewer.ViewChanged += Moved;
        list.SizeChanged += Resized;
        viewer.DirectManipulationStarted += Touched;
        CompositionTarget.Rendered += FirstFrame;
        expiry.Tick += Expired;
        expiry.Start();
        if (now) Position();
    }

    private void Clear(bool replaceView) => Quietly(() =>
    {
        Reveal(null);
        realized.Clear();
        rowVersions.Clear();
        // Never leave a previous result actionable while the next page loads.
        // Keep the grouped view attached within a mailbox so WinUI can reuse
        // its row containers and templates across successive edits.
        if (list.SelectedItems.Count > 0) list.SelectedItems.Clear();
        if (!replaceView)
        {
            days.Clear();
            return;
        }
        rowParts.Clear();
        days = [];
        grouped = new() { IsSourceGrouped = true, Source = days };
        list.ItemsSource = grouped.View;
    });

    // Makes one row the selection. The list finds rows by identity, so pass one that it shows.
    private void Choose(Entry row)
    {
        if (list.SelectedItems.Count > 1) Quietly(list.SelectedItems.Clear);
        list.SelectedItem = row;
    }

    private bool ConversationList => Query != "" || place.Kind == Kind.Mail;
    private bool CanSelectLoaded => MailShown && stage.Children.Contains(desk) && listPane.Visibility == Visibility.Visible &&
        !OverlayOpen && dialog == null && composer == null && !Typing() && !HasFocus(readerPane) &&
        ConversationList && results.Matches(mail, accounts, AccountId, Query);

    private LoadedSelection? LoadedRows() => LoadedSelection.Capture(list.Items.Count,
        Rows.Select(row => row.Thread), Scope.Select(account => account.Id));

    private void SelectLoaded(LoadedSelection selection)
    {
        if (selection.Loaded == selection.Keys.Length) list.SelectAll();
        else
        {
            if (!selection.Includes(Targets.Select(row => row.Thread)))
            {
                Notify("Clear the selection before choosing the first 500.");
                return;
            }
            list.SelectRange(new ItemIndexRange(0, (uint)selection.Keys.Length));
            if (!notice.IsOpen) Notify($"Selected the first {selection.Keys.Length} of {selection.Loaded} loaded conversations.");
        }
    }

    // Invalidate immediately, including the interval before AutoSuggestBox delivers TextChanged.
    private bool PrepareResults(bool reset = false)
    {
        bool mailboxChanged = !results.InMailbox(mail, accounts, AccountId);
        if (!results.Select(mail, accounts, AccountId, Query, reset)) return false;
        returningFromSearch = null;
        arrivals.Reset();
        newMail.Visibility = Visibility.Collapsed;
        sidebarThread = null;
        draftReads.Cancel();
        endPositioning?.Invoke();
        archived = null;
        restoring = null;
        if (mailboxChanged)
        {
            beforeSearch = null;
            SetSearches([]);
        }
        // Returning to the inbox must also reset WinUI's current group,
        // scroll anchor and focused row. Reuse the view only while editing.
        if (reset || mailboxChanged || days.Count > 0) Clear(reset || mailboxChanged);
        nextOffset = 0;
        more.Visibility = Visibility.Collapsed;
        ClearCoverage();
        providerSearch = null;
        findMore.Visibility = Visibility.Collapsed;
        SetNote(providerNote, "");
        // Reload can add a mailbox while a message from another account is open.
        bool keepOpen = !reset && mailboxChanged && detail && !panes && shown is Entry entry && Scope.Any(a => a.Id == entry.Key.Account);
        if (!keepOpen)
        {
            threads.Cancel();
            viewed.Cancel();
        }
        if (!keepOpen && composer == null)
        {
            shown = null;
            reader.Children.Clear();
        }
        UpdateCommands();
        return true;
    }

    private Task<bool> Older()
    {
        var origin = results.Generation;
        int offset = nextOffset;
        return results.Older(changes,
            () => !closing && results.Generation == origin && nextOffset == offset && more.Visibility == Visibility.Visible,
            () => Load(append: true));
    }

    private async Task<bool> Load(bool reset = false, bool append = false, bool reread = false, ThreadKey[]? restore = null,
        bool focus = false, int added = 0, ThreadKey? jump = null, SearchPosition? position = null)
    {
        if (closing || mail == null) return false;
        bool replaced = PrepareResults(reset);
        if (replaced) restore = null;
        // A sidebar jump will select its own target, even if it is beyond this page.
        if (replaced && jump != null) results.SelectionChanged(cleared: true);
        long selection = results.SelectionVersion;
        var input = navigationInput;
        var scroll = listInput;
        if (position != null)
            returningFromSearch = new(position, results, input, scroll);
        else if (!append && restore == null && jump == null)
            position = returningFromSearch?.Pending(input, scroll, AccountId);
        ThreadKey[]? PendingRestore() => sidebarThread != null && input != navigationInput
            ? null : results.RestoreSelection(selection, restore);
        if (focus) results.RequestFocus(searching, windowInput);
        if (reset) _ = Run(LoadSearches);
        // A routine reload of this Outbox must not move focus back to the
        // folder menu. Keep the last result until its replacement is ready.
        if (inboxAction == InboxEmptyAction.OpenSent) inboxLink.IsEnabled = false;
        var source = pages.Start();
        var query = Query;
        bool Current() => pages.Active(source) && results.Matches(mail, accounts, AccountId, Query);
        try
        {
            // An explicit refresh can supersede the preview's page hold. It must
            // not draw a page fetched before the undo reaches the store.
            if (restoring != null)
            {
                await changes.WhenIdle;
                if (!Current()) return false;
            }
            var current = query == "" ? place : new("Search", View.All);
            heading.Text = current.Name;
            string scope = AccountId is string id ? labels.GetValueOrDefault(id, Owner(id).Email)
                : accounts.Length == 1 ? accounts[0].Email : "All accounts";
            string address = AccountId is string selected ? Owner(selected).Email : scope;
            if (searching) ShowGuideKeys(HasFocus(search));
            AutomationProperties.SetItemStatus(menu, current.Name + ", " + address);
            ToolTipService.SetToolTip(menu, address);
            UpdateMailboxScope();
            if (MailShown) Title = current.Name + " - Spoke";
            if (today != DateTime.Today)
            {
                archived = null;
                viewed.Release(); // Its heading is out of date.
            }
            today = DateTime.Today;
            // New server hits can sort above the selection. Keep the rows already in view.
            int offset = append ? nextOffset : 0;
            int count = append ? 50 : SelectionWindow.RefreshCount(nextOffset, added, more.Visibility == Visibility.Visible,
                current == Inbox ? restore : null);
            var follow = current.Kind == Kind.Reminders && restore is [var target] ? target : null;
            var selectionWindow = position != null ? new SelectionWindow(position) :
                !append && restore == null && list.SelectedItems.Count > 1
                ? new SelectionWindow(list.SelectedItems.OfType<Entry>().Where(entry => entry.Thread != sidebarThread)
                    .Select(entry => entry.Source).OfType<Row>(),
                    current.Kind == Kind.Reminders)
                : null;
            long statusRevision = pump.StatusRevision;
            var (entries, older, page, versions) = await ReaderVisit.Fresh(() => viewedWrite,
                () => Fetch(current, query, count, offset, source.Token, follow, selectionWindow), source.Token);
            if (!Current()) return false;
            int fetched = entries.Count;
            // Only the contiguous pages count towards the next offset.
            int known = 0;
            if (append)
            {
                if (page != null && coverageResult is { Page: { } earlier } previous && previous.Place == current)
                    page = pump.AppendCoverage(page, earlier, coverageRevision);
                entries.InsertRange(0, Rows.Where(entry => !entry.OutsidePage));
                known = entries.Count - fetched;
            }
            var followThread = jump ?? sidebarThread;
            bool Wanted(ThreadKey key) => jump != null ? selection == results.SelectionVersion && input == navigationInput :
                SelectionWindow.WantsSidebarRow(key, list.SelectedItems.OfType<Entry>().Select(entry => entry.Thread), PendingRestore());
            if (followThread != null && page != null && query == "" && current.Kind == Kind.Mail &&
                Scope.Any(account => account.Id == followThread.AccountId) && Wanted(followThread) &&
                !entries.Any(entry => entry.Thread == followThread))
            {
                var extra = await mail.SidebarRow(followThread, current.View, page,
                    hasPreviousPage: offset > 0 || fetched > page.Rows.Length, ct: source.Token);
                if (!Current()) return false;
                if (extra != null && Wanted(followThread))
                {
                    int index = SelectionWindow.SidebarIndex(entries.Select(entry => ((Row)entry.Source).At), extra.At);
                    entries.Insert(index, MailEntry(extra, CultureInfo.CurrentCulture) with { OutsidePage = true });
                    if (append && index <= known) known++;
                    versions[extra] = page.Version;
                }
            }
            if (page != null) RefreshInboxCounts(page.Version);
            nextOffset = offset + fetched;
            // Only Poll advances the change cursor. A new list page does not
            // refresh an open conversation or invalidate a prepared reply.
            restore = PendingRestore();
            if (position != null)
                restore = position.Restore(entries.Select(entry => entry.Thread),
                    returningFromSearch?.Pending(navigationInput, listInput, AccountId) == position);
            returningFromSearch = null;
            if (sidebarThread != null && restore != null)
                restore = SelectionWindow.VisibleRestore(restore, entries.Select(entry => entry.Thread));
            if (!append && restore == null) KeepViewedRow(entries);
            if (!append) rowVersions = versions;
            else foreach (var (row, cursor) in versions) rowVersions.TryAdd(row, cursor);
            if (append || restore != null) endPositioning?.Invoke();
            // A refresh can replace a draft without a SelectionChanged event.
            if (current.Kind == Kind.Drafts && readingCc is { } cc && draftReads.Active(cc.Request) &&
                !entries.Any(e => e.Source is DraftRow row && row == cc.Draft)) draftReads.Cancel();
            // Fetch returns only the final page. Compare the full list, including
            // older pages that may contain the first row from another mailbox.
            if (current == Inbox && query.Length == 0) UpdateArrivals(entries);
            else if (!append) UpdateArrivals([]);
            bool inboxRefresh = !replaced && !append && !panes && !detail && current == Inbox && query.Length == 0;
#if SPOKE_BENCHMARK
            benchmark.MergingPage();
#endif
            Merge(entries, restore, tryRealized: inboxRefresh,
                checkPage: inboxRefresh, refreshing: !append && ConversationList && (restore == null || current == Inbox));
#if SPOKE_BENCHMARK
            benchmark.Filled(query, page);
#endif
            if (older) more.Content = current.Kind == Kind.Reminders ? "More follow-ups" : "Load more";
            more.Visibility = Shown(older);
            coverageResult = (current, page);
            coverageRevision = statusRevision;
            if (!append && query == "" && current == Inbox && page != null) CheckInbox(page);
            ShowCoverage(current.Kind, page, append);
            ShowHistoryProgress();
            RefreshOpenChoices();
            bool visible = dialog == null && composer == null && MailShown && listPane.Visibility == Visibility.Visible;
            bool waiting = results.WaitingForRows;
            if (waiting && (!visible || !(searching ? HasFocus(search) : HasFocus(menu))))
                results.CancelFocus();
            bool waitForRows = visible && days.Count == 0 && (current == Inbox || current == UnreadInbox || query != "");
            bool requested = results.TakeFocus(searching, waitForRows, windowInput);
            // Leave an empty search editable. An empty inbox uses the folder
            // menu as its keyboard stop until the first sync supplies rows.
            if (!waiting && results.WaitingForRows && !searching) menu.Focus(FocusState.Programmatic);
            // Restore the viewport separately from the selected conversation. A
            // reply can move the old anchor to the top while Search is open.
            var anchor = restore != null && position != null && ShowingInboxCoverage &&
                Selected?.Thread == position.Key &&
                position.VisibleAnchor(Rows.Where(e => !e.OutsidePage).Select(e => e.Source).OfType<Row>()) is { } key
                ? Rows.FirstOrDefault(e => !e.OutsidePage && e.Thread == key) : null;
            if ((append || requested) && visible)
                FocusList(append ? Rows.ElementAtOrDefault(known) : anchor);
            if (results.TakeInitialPosition(days.Count != 0) && !append && restore == null)
                StartResults();
            if (restore != null && Selected is Entry restored)
            {
                if (anchor != null && position?.AtStart == true)
                    StartResults();
                else if (position != null && restored.Thread == position.Key &&
                    (position.Top != null || position.Inbox != null))
                {
                    // ScrollIntoView alone can clip the selected result once
                    // WinUI measures the new groups beside the reading pane.
                    var targetRow = anchor ?? restored;
                    if (panes || position.Top == null) list.ScrollIntoView(targetRow);
                    var top = anchor == null ? position.Top : anchor.Thread == position.Viewport?.Key ? position.Viewport?.Top : 0;
                    HoldRow(targetRow, top,
                        restoreFocus: requested && !panes, inbox: position.Inbox, selection: restored,
                        focusNewMail: requested && anchor != null && position.Viewport?.NewMailFocused == true);
                }
                else list.ScrollIntoView(restored);
            }
            // An open message stays open when its row leaves the list. A delivery state moves on by itself.
            if (shown is Entry before && Rows.FirstOrDefault(r => r.Key == before.Key) is Entry now)
            {
                reread |= now.Match != before.Match || now.Source is Outgoing && now != before ||
                    (now.Source is Row && Note(now) != Note(before));
                shown = now;
            }
            else if (!panes && detail && composer == null &&
                (current.Kind == Kind.Reminders && shown?.Source is Row { FollowUp: not null } ||
                 current.Kind == Kind.Outbox && shown?.Source is Outgoing { IsQueuedReply: true } or Outgoing { IsSeparate: true }))
                Return();
            UpdateCommands();
            if (composer != null) return true;
            if (panes ? reread || !ReaderMatchesSelection : detail && reread && shown != null)
                await Read(panes ? Selected : shown);
            return Current();
        }
        catch (Exception) when (!Current()) { return false; }
        // A filter that is still being typed is not a failure.
        catch (MailException e) when (e.Code == "invalid" && Query != "")
        {
            online.Cancel();
            results.CancelFocus();
            ClearCoverage("Finish the filter. Dates look like after:2026-12-24.");
            return true;
        }
        catch
        {
            results.CancelFocus();
            ClearCoverage("Couldn’t load mail. Press F5 to try again.");
            throw;
        }
        finally { pages.Finish(source); }
    }

    private bool ListsUnread => Query == "" ? place == UnreadInbox : SearchFilters.Parse(Query).Unread;

    // Without its row, the pane would move on to the next conversation, and J and K would start from the wrong place.
    private void KeepViewedRow(List<Entry> page)
    {
        if (!panes && !detail || !ListsUnread) return;
        var rows = Rows.ToArray();
        int at = Array.FindIndex(rows, row => viewed.Keeps(row.Thread, results.Generation));
        if (at < 0 || !list.SelectedItems.Contains(rows[at])) return;
        Listing.Keep(page, rows, at, CurrentFlags(rows[at]) with { Unread = false }, row => row.Key);
    }

    // Takes the kept row out once its conversation closes. One that still says unread is waiting for its own refresh.
    private void DropViewedRow()
    {
        if (panes || detail || viewed.Close(results.Generation) is not ThreadKey key || !ListsUnread ||
            !results.Matches(mail, accounts, AccountId, Query) || !Rows.Any(row => row.Thread == key && !row.Unread)) return;
        Merge(Rows.Where(row => row.Thread != key).ToArray());
        if (coverageResult is var (current, page)) ShowCoverage(current.Kind, page);
        UpdateCommands();
    }

    private async Task<(List<Entry> Entries, bool Older, MailPage? Page, Dictionary<Row, long> Versions)> Fetch(Location current, string query, int count, int offset,
        CancellationToken ct, ThreadKey? follow, SelectionWindow? selectionWindow)
    {
        var entries = new List<Entry>();
        var versions = new Dictionary<Row, long>();
        var culture = CultureInfo.CurrentCulture;
        switch (current.Kind)
        {
            case Kind.Drafts:
                var draftAccount = AccountId;
                var overview = await mail.Overview(draftAccount, Math.Min(count, 200), offset, ct, includePreview: true);
                var states = new Dictionary<(string, string), string>();
                foreach (var (id, issues) in overview.Delivery)
                    foreach (var draft in issues.Drafts) states[(id, draft.DraftId)] = draft.State;
                var drafts = overview.Drafts;
                while (true)
                {
                    foreach (var listed in drafts.Rows)
                    {
                        // Even if an older engine returns copy previews, keep them out of list entries.
                        var draft = listed.CcPreview == null && listed.BccPreview == null ? listed :
                            listed with { CcPreview = null, BccPreview = null };
                        var note = states.GetValueOrDefault((draft.AccountId, draft.Id)) switch
                        {
                            "missing" => "Missing at the provider", "rejected" => "Not accepted by the provider", "conflict" => "Changed in two places", _ => ""
                        };
                        var line = DraftLine.Of(draft, note, today, culture);
                        entries.Add(new(draft, (draft.AccountId, draft.Id), null, note != "" ? Attention : line.Heading,
                            DraftLine.Recipient(draft), Named(draft.Subject), line.Detail, line.Time,
                            Files: draft.HasAttachments, Spoken: note != "" ? $"{Attention}, {line.Edited}" : line.Edited));
                    }
                    if (!drafts.More || drafts.Rows.Length == 0 || entries.Count >= count) break;
                    drafts = await mail.Drafts(draftAccount, Math.Min(count - entries.Count, 200), offset + entries.Count, ct, includePreview: true);
                }
                return ([.. entries.OrderBy(e => e.Heading != Attention)], drafts.More, null, versions);
            case Kind.Outbox:
                string[] order = [Attention, "Waiting", "Sent"];
                var mailboxes = Scope.Select(a => a.Id).ToHashSet();
                foreach (var item in (await mail.Outbox(AccountId)).Where(o => mailboxes.Contains(o.AccountId)).OrderBy(o => o.Due))
                    entries.Add(new(item, (item.AccountId, item.DraftId), null, item.State switch
                    {
                        "uncertain" or "failed" => order[0], "submitted" => order[2], _ => order[1]
                    }, State(item), Named(item.Subject), item.RowDetail, item.State == "queued" ? When(item.Due) : Soon(item.Due)));
                return ([.. entries.OrderBy(e => Array.IndexOf(order, e.Heading))], false, null, versions);
        }
        var view = current.Kind == Kind.Reminders ? View.FollowUps : current.View;
        long now = view == View.FollowUps ? Now : 0;
        MailPage? page = null;
        do
        {
            var next = await mail.List(AccountId, view, query, Math.Min(count - entries.Count, 200), offset + entries.Count, ct);
            page = next.WithEarlierCoverage(page);
            foreach (var row in page.Rows)
            {
                versions.TryAdd(row, page.Version);
                if (view == View.FollowUps)
                {
                    if (row.FollowUp is not { Count: > 0 } item) throw new MailException("internal");
                    var key = row.Key;
                    if (key == follow) follow = null;
                    entries.Add(new(row, (row.AccountId, row.ThreadId), key, item.Heading(now), item.To,
                        Named(row.Subject), Flat(row.Preview), ReminderTime(item.Due), row.Unread, row.Starred, row.HasAttachments));
                    continue;
                }
                entries.Add(MailEntry(row, culture));
            }
            // Rescheduling can move the selected conversation past the last loaded page.
            bool missing = selectionWindow?.NeedsMore(page.Rows) == true;
            if ((follow != null || missing) && entries.Count >= count) count += 200;
        } while (page.More && page.Rows.Length > 0 && entries.Count < count);
        return (entries, page.More, page, versions);
    }

    private Entry MailEntry(Row row, CultureInfo culture)
    {
        var at = Timeline.Local(row.At, culture);
        var heading = Timeline.MailHeading(at, today, culture, row.Related);
        var time = at is DateTime sent ? Timeline.Time(sent, today, culture) : "";
        var match = row.SearchMatch is { Informative: true } found ? found : null;
        // A passage from the latest message takes the place of its preview. An older one goes below it.
        var preview = match == null || match.ShowsLatest(row) ? Flat(row.Preview) : "";
        return new(row, (row.AccountId, row.ThreadId), row.Key, heading, Flat(row.Sender),
            (row.HasDraft ? "Draft · " : "") + Named(row.Subject), preview, time,
            row.Unread, row.Starred, row.HasAttachments, Match: match, Context: match?.Context(today, culture) ?? "");
    }

    // A line break inside a row would break its single line.
    private static string Flat(string text) => text.ReplaceLineEndings(" ").Trim();
    private static string Named(string subject) => Flat(subject) is { Length: > 0 } text ? text : "(No subject)";
    private static string State(Outgoing item) => item.State switch
    {
        "queued" when item.AwaitsSignIn => Outgoing.SignInNote,
        "queued" when item.OverdueLabel(Now) is { } late => late,
        "queued" when item.IsQueuedReply => "Queued reply",
        "queued" => "Waiting to send", "sending" => "Sending", "uncertain" => "Not confirmed",
        "failed" => "Not sent", "submitted" => "Sent to provider", _ => item.State
    };
    private static string ReminderTime(long at)
    {
        var culture = CultureInfo.CurrentCulture;
        if (Timeline.Local(at, culture) is not DateTime local) return "Unknown date";
        var today = DateTime.Today;
        if (local.Date == today) return "Today, " + local.ToString("t", culture);
        if (local.Date == today.AddDays(1)) return "Tomorrow, " + local.ToString("t", culture);
        return local.ToString("g", culture);
    }

    private static string Soon(long at) => Timeline.Local(at, CultureInfo.CurrentCulture) is DateTime local
        ? local.ToString(local.Date == DateTime.Today ? "t" : "g") : "Unknown date";

    private bool ShowingInboxCoverage => coverageResult is { Place: var location } && location == Inbox &&
        place == Inbox && Query == "" && !closing && results.Matches(mail, accounts, AccountId, Query);

    private EmptyOutbox? SentLink => EmptyOutbox.Offer(
        place.Kind == Kind.Outbox && coverageResult?.Place == place, Rows.Any(), Query, results, AccountId);

    private void RefreshInboxCoverage(bool settled = false)
    {
        if (!ShowingInboxCoverage || Rows.Any() || coverageResult?.Page is not { } page) return;
        if (settled)
        {
            if (pump.InboxActivity(Scope.ToArray(), page, coverageRevision).Reload)
            {
                ShowCoverage(Kind.Mail, page);
                // A read started before recovery can publish another partial page while we wait.
                var origin = (mail, accounts, AccountId, results.Generation);
                _ = Run(() => pages.RefreshWhenIdle(() => ShowingInboxCoverage && !Rows.Any() &&
                    origin == (mail, accounts, AccountId, results.Generation) && coverageResult?.Page is { } latest &&
                    pump.InboxActivity(Scope.ToArray(), latest, coverageRevision).Reload, () => Load()));
                return;
            }
            CheckInbox(page, confirmOnly: true);
        }
        ShowCoverage(Kind.Mail, page);
    }

    private Task FollowEmptyLink()
    {
        bool Empty() => !closing && !Rows.Any() && results.Matches(mail, accounts, AccountId, Query);
        bool Current(ShorterSearch offer) => MailShown && listPane.Visibility == Visibility.Visible &&
            dialog == null && providerSearch == null && shorterSearch == offer && offer.Current(Query, results, composing);
        if (!inboxLink.IsEnabled || !Empty()) return Task.CompletedTask;
        return inboxAction switch
        {
            InboxEmptyAction.Done when ShowingInboxCoverage => Go(View.Archive),
            InboxEmptyAction.Snoozed when ShowingInboxCoverage => Go(View.Snoozed),
            InboxEmptyAction.ShowInbox when place == UnreadInbox && Query == "" => Go(Inbox),
            InboxEmptyAction.OpenSent when SentLink is { } link =>
                Go(link.Destination, () => Empty() && SentLink == link),
            InboxEmptyAction.TryRelated when !composing && Query != "" && !SearchFilters.Parse(Query).Related =>
                Find(SearchFilters.ToggleRelated(Query), edit: true),
            InboxEmptyAction.TryShorter when shorterSearch is { } offer && Current(offer) =>
                Find(offer.Query, edit: true, current: () => Empty() && Current(offer)),
            InboxEmptyAction.ClearFilters when !composing && SearchFilters.WithoutFlags(Query) is { } rest => Find(rest, edit: true),
            _ => Task.CompletedTask
        };
    }

    private (string Text, InboxEmptyAction? Action) DescribeInbox(MailPage page)
    {
        var activity = pump.InboxActivity(Scope.ToArray(), page, coverageRevision);
        return InboxEmptyState.Describe(activity.Page, activity.Unavailable, activity.Syncing, ConfirmedInbox(page));
    }

    private void ClearCoverage(string message = "")
    {
        coverageResult = null;
        ShowCoverage(message);
        ShowHistoryProgress(reset: true);
    }

    private void ShowCoverage(Kind kind, MailPage? page, bool append = false)
    {
        if (kind == Kind.Mail && place == Inbox && Query == "" && !Rows.Any())
        {
            var (text, action) = page == null ? InboxEmptyState.Describe(null) : DescribeInbox(page);
            // A refresh keeps the button and its focus in place until the new answer is known.
            ShowCoverage(text, action ?? inboxAction);
        }
        else
        {
            var action = InboxEmptyAction.None;
            ShorterSearch? offer = null;
            if (kind == Kind.Outbox && SentLink != null) action = InboxEmptyAction.OpenSent;
            if (kind == Kind.Mail && !Rows.Any())
            {
                offer = ShorterSearch.Offer(page, Query, results, local: !append && providerSearch == null);
                if (Query == "" && place == UnreadInbox) action = InboxEmptyAction.ShowInbox;
                else if (offer != null) action = InboxEmptyAction.TryShorter;
                else if (Query != "" && page?.CanTryRelated == true) action = InboxEmptyAction.TryRelated;
                else if (Query != "" && SearchFilters.WithoutFlags(Query) != null) action = InboxEmptyAction.ClearFilters;
            }
            ShowCoverage(Coverage(kind, page), action, offer);
        }
    }

    private void ShowCoverage(string text, InboxEmptyAction action = InboxEmptyAction.None, ShorterSearch? offer = null)
    {
        SetNote(coverage, text);
        if (!inboxLink.IsEnabled) inboxLink.IsEnabled = true;
        if (inboxAction == action && shorterSearch == offer) return;
        inboxAction = action;
        shorterSearch = offer;
        if (action == InboxEmptyAction.None)
        {
            if (HasFocus(inboxLink))
            {
                if (searching) Enter(search);
                else menu.Focus(FocusState.Programmatic);
            }
        }
        else
        {
            string label = action switch
            {
                InboxEmptyAction.Done => "Go to Done",
                InboxEmptyAction.Snoozed => "View Snoozed",
                InboxEmptyAction.ShowInbox => "Show Inbox",
                InboxEmptyAction.OpenSent => "Open Sent",
                InboxEmptyAction.ClearFilters => "Clear filters",
                InboxEmptyAction.TryRelated => "Try related results",
                InboxEmptyAction.TryShorter => offer!.Label,
                _ => throw new ArgumentOutOfRangeException(nameof(action))
            };
            AutomationProperties.SetName(inboxLink, label);
            inboxLink.Content = offer == null ? label : new TextBlock { Text = label, TextWrapping = TextWrapping.Wrap };
        }
        inboxLink.Visibility = Shown(action != InboxEmptyAction.None);
    }

    // Announce changes of state. The current count is available on focus
    // without asking a screen reader to announce every new page.
    private Button HistoryLink()
    {
        var content = new Grid { ColumnSpacing = 6 };
        content.ColumnDefinitions.Add(new());
        content.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        historyNote.TextWrapping = TextWrapping.Wrap;
        historyCount.TextWrapping = TextWrapping.Wrap;
        historyCount.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(historyNote, AutomationLiveSetting.Polite);
        AutomationProperties.SetAccessibilityView(historyCount, AccessibilityView.Raw);
        Place(content, new StackPanel { Spacing = 2, Children = { historyNote, historyCount } }, 0);
        var arrow = Theme.Icon("\uE70D");
        arrow.FontSize = 10;
        arrow.VerticalAlignment = VerticalAlignment.Center;
        Place(content, arrow, 0, 1);
        var button = new Button
        {
            Content = content, Style = Theme.Get<Style>(Theme.Subtle), Flyout = MailboxChoices(),
            HorizontalAlignment = HorizontalAlignment.Left, Padding = new(4), Visibility = Visibility.Collapsed
        };
        AutomationProperties.SetHelpText(button, "Show account status");
        ToolTipService.SetToolTip(button, "Show account status");
        button.Flyout.Closed += (_, _) =>
        {
            if (!closing && !button.Flyout.IsOpen) ShowHistoryProgress();
        };
        return button;
    }

    private void SetHistoryLink(string caption, bool reset = false, string? detail = null)
    {
        var count = caption.Length == 0 ? "" : detail ?? "";
        if (historyCount.Text != count)
        {
            SetNote(historyCount, count);
            AutomationProperties.SetItemStatus(historyLink, count);
        }
        if (historyNote.Text == caption) return;
        if (caption.Length == 0)
        {
            bool open = historyLink.Flyout.IsOpen;
            // A completed import shouldn't take the menu away while someone
            // is reading it. Only leaving the list dismisses it immediately.
            if (open && !reset) return;
            bool focused = open || HasFocus(historyLink);
            if (open) historyLink.Flyout.Hide();
            if (focused && MailShown && listPane.Visibility == Visibility.Visible) Enter(searching ? search : menu);
        }
        historyNote.Text = caption;
        AutomationProperties.SetName(historyLink, caption);
        historyLink.Visibility = Shown(caption.Length > 0);
        if (caption.Length > 0 && listPane.Visibility == Visibility.Visible)
            FrameworkElementAutomationPeer.FromElement(historyNote)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private MailPage? CurrentCoveragePage => coverageResult?.Page is { } page &&
        results.Matches(mail, accounts, AccountId, Query) ? page : null;

    // A sync can replace the list's connection warning without changing rows.
    private void ShowHistoryProgress(bool reset = false)
    {
        string disconnected = "";
        string? history = null, count = null;
        if (CurrentCoveragePage is { } page)
        {
            // The empty Inbox already describes a scope-wide outage.
            if (pump.DisconnectedNote(Scope, page, coverageRevision) is string issue &&
                !(ShowingInboxCoverage && !Rows.Any() && pump.InboxActivity(Scope.ToArray(), page, coverageRevision).Page.Offline))
                disconnected = issue + ".";
            if (place.Kind == Kind.Mail && Query == "")
                (history, count) = pump.HistoryProgress(Scope, page, coverageRevision);
        }
        if (disconnectedNote.Text != disconnected) SetNote(disconnectedNote, disconnected);
        SetHistoryLink(history ?? "", reset, count);
    }

    private string Coverage(Kind kind, MailPage? page)
    {
        var parts = new List<string>();
        bool partial = providerSearch?.IncompleteAfter(page?.Incomplete) ?? (page?.Incomplete == true);
        if (partial && Query != "" && providerSearch?.Pending != true && providerSearch?.Limited != true)
            parts.Add("Search results may be incomplete.");
        if (!Rows.Any()) parts.Add(kind switch
        {
            Kind.Drafts => "No drafts.", Kind.Outbox => "Nothing is waiting to send.", Kind.Reminders => "No follow-ups.",
            _ when place == UnreadInbox && Query == "" => "No unread inbox conversations on this device.",
            _ when Query == "" => "Nothing here.",
            _ when providerSearch == null && Scope.Any(a => a.SearchesOnline) => "No matches on this device. Press Enter to search the server.",
            _ when providerSearch != null && !partial && page?.Offline != true => "No matches.",
            _ => "No matches on this device."
        });
        else if (kind == Kind.Outbox) parts.Add("Kept on this device only. Messages leave while Spoke is open and online.");
        return string.Join(' ', parts);
    }

    // A refresh can confirm a preview exactly. Compare the full records, including
    // their sources, before allocating replacement groups and indexing their keys.
    private bool SamePage(IReadOnlyList<Entry> page)
    {
        if (days.Count == 0 || days.Sum(day => day.Count) != page.Count) return false;
        int index = 0;
        foreach (var day in days)
        {
            if (day.Count == 0) return false;
            foreach (var row in day)
                if (row.Heading != day.Name || row != page[index++]) return false;
        }
        return true;
    }

    // One keyboard archive inside a day has a known successor. The write,
    // undo snapshot and subsequent refresh use the same path as any selection.
    private bool RemoveFocusedRow(Entry row)
    {
        // The command can hold the reader's copy of the selected row.
        if (panes || detail || list.SelectedItems.Count != 1 || Selected is not Entry selected ||
            !ReferenceEquals(CurrentFlags(selected), CurrentFlags(row)) || !ReferenceEquals(FocusedRow, selected)) return false;
        row = selected;
        var day = days.FirstOrDefault(group => group.Name == row.Heading);
        if (day == null) return false;
        int at = day.IndexOf(row);
        if (at < 0 || at + 1 >= day.Count || !ReferenceEquals(day[at], row)) return false;
        var next = day[at + 1];
        // Two quick presses can come before a frame. Measure the current rows.
        list.UpdateLayout();
        double? top = RowTop(row, visible: true);
        // Only a fully visible neighbor can take the focus without a scroll.
        bool ready = top != null && RowTop(next, visible: true) != null;
        Quietly(() =>
        {
            // Removing the focused container can make WinUI pick another
            // control, such as the Done button of any realized row, and scroll
            // to it. Move the selection and focus on before the row leaves.
            if (ready)
            {
                Choose(next);
                (list.ContainerFromItem(next) as ListViewItem)?.Focus(listFocus);
            }
            day.RemoveAt(at);
            if (list.SelectedItems.Count != 1 || !ReferenceEquals(Selected, next)) Choose(next);
        });
        if (!ReferenceEquals(FocusedRow, next)) FocusList(next, tryRealized: true);
        if (top is double y) HoldRow(next, y);
        return true;
    }

    // Changes only the rows that differ, so the selection, scroll position and focus stay put.
    private void Merge(IEnumerable<Entry> entries, ThreadKey[]? restore = null, bool keepFocus = true, bool tryRealized = false,
        bool followRestore = true, bool checkPage = false, bool refreshing = false)
    {
        bool unchanged = checkPage && entries is IReadOnlyList<Entry> page && SamePage(page);
        // A confirmed single-pane preview needs no changes to selection or focus.
        if (unchanged && restore == null) return;
        var next = unchanged ? null
            : entries.DistinctBy(e => e.Key).GroupBy(e => e.Heading).Select(g => new Day(g.Key, g)).ToArray();
        // A fresh single-pane result has no row to preserve or select.
        if (next != null && days.Count == 0 && restore == null && !panes)
        {
            Quietly(() => days.Update(next, d => d.Name));
            return;
        }
        var keep = list.SelectedItems.OfType<Entry>().Select(e => e.Key).ToHashSet();
        var focus = keepFocus ? FocusedRow : null;
        int position = list.SelectedIndex;
        Quietly(() =>
        {
            if (next != null)
            {
                days.Update(next, d => d.Name);
                foreach (var (day, rows) in days.Zip(next))
                    if (day != rows) Listing.Update(day, rows, e => e.Key, (a, b) => a == b);
            }
            var all = Rows.ToArray();
            var wanted = all.Where(e => restore != null ? e.Thread is ThreadKey key && restore.Contains(key) : keep.Contains(e.Key)).ToArray();
            // On Undo the receipt owns the selection. A partial page must not
            // turn the next bulk command into an action on just the visible subset.
            if (refreshing && SelectionWindow.LostSelection(restore?.Length ?? keep.Count, wanted.Length))
            {
                list.SelectedItems.Clear();
                results.SelectionChanged(cleared: true);
                if (!notice.IsOpen) Notify("Mail changed. Select the conversations again.");
                return;
            }
            // The next row takes the place of a selected one that left. A reading pane also starts with the first row. It opens what is
            // selected, so there a draft or queued message waits to be chosen.
            if (wanted.Length == 0 && all.Length > 0 && (keep.Count > 0 || (panes && composer == null && !results.SelectionCleared)) &&
                (!panes || all[0].Thread != null))
                wanted = [all[Math.Clamp(position, 0, all.Length - 1)]];
            if (wanted.Length == 1)
            {
                if (list.SelectedItems.Count != 1 || !ReferenceEquals(Selected, wanted[0])) Choose(wanted[0]);
                return;
            }
            if (wanted.ToHashSet().SetEquals(list.SelectedItems.OfType<Entry>())) return;
            list.SelectedItems.Clear();
            foreach (var entry in wanted) list.SelectedItems.Add(entry);
        });
        if (focus != null)
        {
            // Undo can finish from a store refresh instead of the in-memory
            // preview. Follow the restored selection in either case.
            var target = restore != null && followRestore ? Selected : Rows.FirstOrDefault(r => r.Key == focus.Key) ?? Selected;
            if (target == null || FocusedRow?.Key != target.Key) FocusList(target, tryRealized);
        }
    }

    // A recycled container can switch between the wide and stacked templates.
    // Cache the controls by template root, never by row or conversation.
    private readonly ConditionalWeakTable<Grid, RowParts> rowParts = new();

    private void StackResized(object sender, SizeChangedEventArgs change)
    {
        if (change.NewSize.Width == change.PreviousSize.Width) return;
        var cell = sender as Grid ?? VisualTreeHelper.GetParent((TextBlock)sender) as Grid;
        if (cell != null && rowParts.TryGetValue(cell, out var parts))
        {
            parts.ArrangeStack(cell);
            if (sender is Grid && Equals(hover?.Cell, cell)) SizeActions(cell);
        }
    }

    // How wide a row's text is before any trimming, at a text scale of 1. Rows are filled
    // again on every refresh, mostly with the same senders and times.
    private sealed class TextWidths(ResourceDictionary styles)
    {
        private readonly Dictionary<(string Text, string Style), double> known = [];
        private readonly Dictionary<string, TextBlock> samples = [];

        public double Of(string text, string style)
        {
            if (text.Length == 0) return 0;
            if (known.TryGetValue((text, style), out double width)) return width;
            if (!samples.TryGetValue(style, out var sample))
                samples[style] = sample = new() { Style = (Style)styles[style], IsTextScaleFactorEnabled = false };
            sample.Text = text;
            sample.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
            // Tabular figures and layout rounding can add a little.
            width = Math.Ceiling(sample.DesiredSize.Width) + 2;
            if (known.Count >= 500) known.Clear();
            return known[(text, style)] = width;
        }
    }
    private TextWidths widths = null!;

    private sealed class RowParts
    {
        public Button Done { get; }
        private readonly FrameworkElement trailing, actions;
        private readonly TextBlock from, subject, mailbox, time, marks, star;
        private readonly UIElement unreadMark;
        private readonly TextBlock? preview;
        private readonly bool below;
        private readonly FrameworkElement? end, slot;
        private double accountWidth;
        private bool keepDetail, followUp, showDetail;
        private readonly TextRun? title, detail;
        private TextBlock? match, latest, replyClock;
        public const string Passage = "SearchPassage", Latest = "LatestPreview";
        private double scale, inset;
        private bool? compact, bold, files, starred, showPreview;

        private readonly Style readText, unreadText;
        private readonly TextWidths widths;

        public RowParts(Grid cell, SizeChangedEventHandler resized, Func<Grid, Button> makeDone, ResourceDictionary styles, TextWidths widths)
        {
            this.widths = widths;
            (readText, unreadText) = ((Style)styles["RowTextStyle"], (Style)styles["RowUnreadStyle"]);
            TextBlock Text(string name) => (TextBlock)cell.FindName(name);
            from = Text("From");
            unreadMark = (UIElement)cell.FindName("UnreadMark");
            subject = Text("Subject");
            mailbox = Text("Mailbox");
            time = Text("Time");
            marks = Text("Marks");
            star = Text("Star");
            trailing = (FrameworkElement)cell.FindName("End");
            actions = (FrameworkElement)cell.FindName("Slot");
            Done = cell.Children.OfType<Button>().FirstOrDefault(button =>
                AutomationProperties.GetAutomationId(button) is "DoneConversation" or "MoveConversationToInbox" or "ShowDraftCc") ?? makeDone(cell);
            if (!cell.Children.Contains(Done)) cell.Children.Add(Done);
            // The native cell can outlive its managed cache entry. Reuse its
            // passage and padding even when it comes back for ordinary mail.
            inset = cell.Padding.Top;
            replyClock = cell.Children.OfType<TextBlock>().FirstOrDefault(line => line.Name == "ReplyClock");
            match = cell.Children.OfType<TextBlock>().FirstOrDefault(line => line.Name == Passage);
            if (match != null) latest = cell.Children.OfType<TextBlock>().FirstOrDefault(line => line.Name == Latest);
            preview = cell.FindName("Preview") as TextBlock;
            below = preview != null && cell.ColumnDefinitions.Count == 5;
            if (preview == null)
            {
                title = (TextRun)subject.Inlines[0];
                detail = (TextRun)subject.Inlines[1];
            }
            else if (!below)
            {
                end = (FrameworkElement)cell.FindName("End");
                slot = (FrameworkElement)cell.FindName("Slot");
                // A recycled native template can already have these handlers.
                if (cell.Tag == null)
                {
                    cell.Tag = "stack";
                    cell.SizeChanged += resized;
                    subject.SizeChanged += resized;
                }
            }
        }

        // The sender comes first on its line and the time last. The account goes between them, or
        // beside the subject when a long sender needs the space, so either way the row keeps its height.
        // The excerpt gets what the subject leaves over, only if several words can fit.
        public void ArrangeStack(Grid cell)
        {
            if (preview == null || end == null || slot == null || cell.ActualWidth <= 0 || scale <= 0) return;
            double gap = cell.ColumnSpacing;
            double width = cell.ActualWidth - cell.ColumnDefinitions[0].Width.Value - gap;
            bool narrow = width < 390 * scale, small = width < 235 * scale;
            // A wide list lines the accounts up. A narrow one has no space to spare for that.
            double label = accountWidth <= 0 ? 0 : narrow
                ? Math.Min(widths.Of(mailbox.Text, "RowNoteStyle") * scale, Math.Min(120 * scale, width * 0.4))
                : Math.Min(accountWidth, 120 * scale);
            time.MinWidth = (narrow ? 48 : 56) * scale;
            // Reserve the hover targets in the column, leaving the icons and time right-aligned.
            double targets = narrow ? 72 : Math.Max(128, 100 * scale);
            double indicators = ((starred == true ? 20 : 0) + (files == true ? 20 : 0)) * scale;
            // Reminders and scheduled messages can include a date as well as a time.
            double stamp = Math.Max(time.MinWidth, widths.Of(time.Text, "RowNoteStyle") * scale);
            double room = width - gap - Math.Max(targets, stamp + indicators + end.Margin.Right);
            double sender = widths.Of(from.Text, bold == true ? "RowUnreadStyle" : "RowTextStyle") * scale;
            // Only large text or a long date beside icons leaves too little for a name.
            bool separate = small || room < Math.Min(sender, 72 * scale);
            bool beside = !separate && label > 0 && room - gap - label >= Math.Min(sender, 160 * scale);
            bool beneath = !separate && !beside && label > 0;
            int header = separate ? 1 : 0;
            Grid.SetColumnSpan(from, separate ? 3 : beside ? 1 : 2);
            Grid.SetRow(mailbox, separate ? 1 : beneath ? 2 : 0);
            Grid.SetColumn(mailbox, beside ? 2 : 1);
            Grid.SetColumnSpan(mailbox, separate ? 2 : beneath ? 3 : 1);
            mailbox.HorizontalAlignment = HorizontalAlignment.Right;
            mailbox.Margin = new(0, beneath ? 4 : 0, 0, 0);
            mailbox.Width = separate ? double.NaN : label;
            Grid.SetRow(end, header);
            Grid.SetRow(slot, header);
            Grid.SetRow(Done, header);
            cell.ColumnDefinitions[2].MinWidth = beside ? label : 0;
            cell.ColumnDefinitions[3].MinWidth = targets;
            // A horizontal StackPanel measures its children at infinite width.
            // Let a long local date wrap before it pushes the account out of view.
            time.TextWrapping = separate ? TextWrapping.Wrap : TextWrapping.NoWrap;
            double reserved = (label > 0 ? 44 * scale : 0) + indicators;
            time.MaxWidth = separate ? Math.Max(time.MinWidth, width - 52 - reserved) : double.PositiveInfinity;

            double account = beneath ? label + gap : 0;
            subject.Margin = new(0, 3, account, 0);
            // Moving the metadata alone shouldn't also add a line for the excerpt.
            bool ownLine = keepDetail || small || (followUp && narrow);
            double start = ownLine ? 0 : Math.Ceiling(subject.ActualWidth) + 16;
            bool show = showDetail && (ownLine || subject.ActualWidth > 0 && width - start - account >= 104 * scale);
            if (show)
            {
                Grid.SetRow(preview, ownLine ? 3 : 2);
                preview.Margin = new(start, ownLine ? 2 : 4, ownLine ? 0 : account, 0);
            }
            if (showPreview != show) { preview.Visibility = Shown(show); showPreview = show; }
            bool hasExtraLine = separate || (ownLine && show) || match?.Visibility == Visibility.Visible;
            double space = compact == true ? 4 : hasExtraLine ? 7 : 10;
            if (space != inset)
            {
                cell.Padding = new(0, space, 0, space);
                inset = space;
            }
        }

        // Most rows never show a match, so its line is made for the first one.
        private bool ShowMatch(Grid cell, Entry entry, DataTemplate template)
        {
            if (entry.Match is not SearchMatch found)
            {
                if (match is { Visibility: Visibility.Visible })
                {
                    match.Visibility = Visibility.Collapsed;
                    HideLatest();
                    foreach (var run in match.Inlines.OfType<TextRun>()) run.Text = "";
                }
                return false;
            }
            if (match == null)
            {
                match = (TextBlock)template.LoadContent();
                if (preview != null)
                {
                    // At narrow widths the context alone can occupy two lines before the hit.
                    (match.TextWrapping, match.MaxLines) = (TextWrapping.Wrap, below ? 2 : 0);
                    // The ordinary stacked excerpt may currently sit beside the subject.
                    Place(cell, match, below ? Grid.GetRow(preview) : 3, Grid.GetColumn(preview), Grid.GetColumnSpan(preview));
                }
                else
                {
                    // The first keeps filling the row, for when the cell goes on to one without a match.
                    cell.RowDefinitions.Add(new());
                    cell.RowDefinitions.Add(new() { Height = GridLength.Auto });
                    // As in the stacked row, the buttons that appear on hover must not make it taller.
                    ((Grid)cell.FindName("Slot")).Margin = new(0, -5, 0, -5);
                    match.Margin = new(0, 2, 0, 0);
                    Place(cell, match, 1, Grid.GetColumn(subject), cell.ColumnDefinitions.Count - Grid.GetColumn(subject));
                }
            }
            // Only allocate an extra line for a result where the excerpt
            // could be mistaken for what the sender most recently said.
            if (entry.Preview.Length > 0)
            {
                if (latest == null)
                {
                    var position = Grid.GetRow(match);
                    cell.RowDefinitions.Add(new() { Height = GridLength.Auto });
                    latest = new TextBlock
                    {
                        // Row styles belong to the list's template dictionary.
                        Name = Latest, Style = match.Style,
                        TextWrapping = TextWrapping.Wrap, MaxLines = 2, TextTrimming = TextTrimming.WordEllipsis,
                        Margin = new(0, 2, 0, 0)
                    };
                    Place(cell, latest, position, Grid.GetColumn(match), Grid.GetColumnSpan(match));
                    Grid.SetRow(match, position + 1);
                }
                latest.Text = "Latest · " + entry.Preview;
                latest.Visibility = Visibility.Visible;
            }
            else HideLatest();
            match.Visibility = Visibility.Visible;
            ((TextRun)match.Inlines[0]).Text = entry.Context.Length > 0 ? entry.Context + "  " : "";
            var pieces = found.Pieces(match.Inlines.Count / 2 - 1);
            for (int i = 0; i < pieces.Length; i++) ((TextRun)match.Inlines[i + 1]).Text = pieces[i];
            return true;
        }

        private void HideLatest()
        {
            if (latest is not { Visibility: Visibility.Visible }) return;
            latest.Visibility = Visibility.Collapsed;
            latest.Text = "";
        }

        // Keep the clock in the sender's column. Hover replaces the trailing marks
        // with actions and the leading dot with a checkbox.
        public void SetReplyClock(Grid cell, bool queued, double textScale)
        {
            if (replyClock == null)
            {
                if (!queued) return;
                replyClock = new TextBlock
                {
                    Name = "ReplyClock", Text = "\uE917", Style = marks.Style,
                    HorizontalAlignment = HorizontalAlignment.Left
                };
                ToolTipService.SetToolTip(replyClock, ReplyInOutbox);
                Place(cell, replyClock, 0, Grid.GetColumn(from));
            }
            replyClock.Visibility = Shown(queued);
            from.Margin = new(queued ? 18 * textScale : 0, 0, from.Margin.Right, 0);
        }

        public void Bind(Grid cell, Entry entry, string label, double labelWidth, bool dense, double textScale, DataTemplate template, bool canFinish, string? mailboxEmail)
        {
            bool matched = ShowMatch(cell, entry, template);
            bool cc = entry.Source is DraftRow { HasCc: true };
            bool action = cc || entry is { Source: Row, Thread: not null };
            bool inbox = entry.Source is Row { InInbox: true };
            Done.Visibility = Shown(action);
            Done.IsEnabled = !inbox || canFinish;
            Name(Done, cc ? "Show Cc" : inbox ? "Done" : "Move to Inbox", "");
            AutomationProperties.SetAutomationId(Done, cc ? "ShowDraftCc" : inbox ? "DoneConversation" : "MoveConversationToInbox");
            AutomationProperties.SetHelpText(Done, cc ? DraftLine.CcContext((DraftRow)entry.Source, mailboxEmail, entry.Spoken) :
                inbox ? "Archive this conversation. Undo restores it." :
                "Move this conversation to Inbox. Undo restores it.");
            if (cc) Done.Content = "Cc";
            else
            {
                if (Done.Content is not FontIcon) Done.Content = new FontIcon { FontSize = 14 };
                ((FontIcon)Done.Content).Glyph = inbox ? "\uE73E" : "\uE715";
            }
            double reserve = action ? 32 : 0;
            trailing.Margin = new(trailing.Margin.Left, trailing.Margin.Top, reserve, trailing.Margin.Bottom);
            actions.Margin = new(actions.Margin.Left, actions.Margin.Top, reserve, actions.Margin.Bottom);
            if (bold != entry.Unread)
            {
                from.Style = subject.Style = entry.Unread ? unreadText : readText;
                unreadMark.Visibility = Shown(entry.Unread);
                bold = entry.Unread;
            }
            if (files != entry.Files) { marks.Visibility = Shown(entry.Files); files = entry.Files; }
            if (starred != entry.Starred) { star.Visibility = Shown(entry.Starred); starred = entry.Starred; }
            mailbox.Visibility = Shown(labelWidth > 0);
            from.Text = entry.From;
            mailbox.Text = label;
            if (below || preview == null)
            {
                if (mailbox.Width != labelWidth * textScale) mailbox.Width = labelWidth * textScale;
                if (scale != textScale)
                {
                    time.MinWidth = 56 * textScale;
                    cell.ColumnDefinitions[1].Width = new(152 * textScale);
                    scale = textScale;
                }
            }
            time.Text = entry.Time;
            if (preview != null)
            {
                subject.Text = entry.Subject + entry.CountSuffix;
                preview.Text = entry.Preview;
                // Keep draft details and the Outbox filing action and addresses visible even in a compact list.
                keepDetail = entry.Source is DraftRow or Outgoing;
                followUp = entry.Source is Row { FollowUp: not null };
                showDetail = !matched && (!dense || keepDetail) && entry.Preview.Length > 0;
                if (!below)
                {
                    scale = textScale;
                    accountWidth = labelWidth * scale;
                    compact = dense;
                    ArrangeStack(cell);
                    return;
                }
                if (inset != 10) { cell.Padding = new(0, 10, 0, 10); inset = 10; }
                if (showPreview != showDetail) { preview.Visibility = Shown(showDetail); showPreview = showDetail; }
                return;
            }
            double room = !matched ? 0 : dense ? 4 : 7;
            if (inset != room)
            {
                cell.Padding = new(0, room, 0, room);
                inset = room;
            }
            title!.Text = entry.Subject;
            detail!.Text = entry.CountSuffix + (!matched && entry.Preview.Length > 0 ? "  " + entry.Preview : "");
        }
    }

    private void Fill(ListViewItem item, Entry entry)
    {
        if (hover is { } current && Equals(current.Item, item) &&
            (!ReferenceEquals(current.Row, entry) || !Equals(current.Cell, item.ContentTemplateRoot)))
            Reveal(null);
        // A mailbox that was just removed can still have rows on screen for a moment.
        var email = mailboxEmails.GetValueOrDefault(entry.Key.Account);
        bool queued = entry.Thread is { } key && queuedReplies.ContainsKey(key);
        AutomationProperties.SetName(item, string.Join(", ", new[]
        {
            entry.Unread ? "Unread" : "", entry.From, entry.Subject + entry.CountSuffix,
            queued ? ReplyInOutbox : "",
            entry.Spoken != "" ? entry.Spoken : $"{entry.Heading} {entry.Time}", entry.Starred ? "Starred" : "",
            entry.Files ? "Has attachments" : "", accounts.Length > 1 && email != null ? "Mailbox " + email : "",
            entry.Match?.Spoken(CultureInfo.CurrentCulture) ?? "",
            entry.Match != null && entry.Preview != "" ? "Latest message: " + entry.Preview : entry.Preview
        }.Where(s => s.Length > 0)));
        item.MinHeight = look.Compact ? 32 : lines ? 42 : 60;
        if (item.ContentTemplateRoot is not Grid cell) return;

        if (!rowParts.TryGetValue(cell, out var parts))
        {
            parts = new RowParts(cell, StackResized, RowDone, list.Resources, widths);
            rowParts.Add(cell, parts);
        }
        double accountSpace = accounts.Length > 1 && AccountId == null ? labelWidth : 0;
        parts.SetReplyClock(cell, queued, display.TextScaleFactor);
        parts.Bind(cell, entry, compactLabels.GetValueOrDefault(entry.Key.Account, email ?? ""), accountSpace,
            look.Compact, display.TextScaleFactor, matchTemplate, CanFinish([entry]), email);
        if (Equals(hover?.Cell, cell)) SizeActions(cell);
    }

    private void Redraw()
    {
        foreach (var row in Rows)
            if (list.ContainerFromItem(row) is ListViewItem item) Fill(item, row);
    }

    private void RefreshDoneActions()
    {
        // A full-page reader has its own commands. Recheck its list on return.
        if (listPane.Visibility != Visibility.Visible) return;
        foreach (var (item, _) in realized)
            if (item.ContentTemplateRoot is Grid cell && rowParts.TryGetValue(cell, out var parts) &&
                list.ItemFromContainer(item) is Entry { Source: Row row } entry)
                parts.Done.IsEnabled = !row.InInbox || CanFinish([entry]);
    }

    // A second press can land on a different button after the first row leaves.
    private readonly RowDoneClicks doneClicks = new();
    [DllImport("user32")] private static extern uint GetDoubleClickTime();
    [DllImport("user32")] private static extern int GetSystemMetricsForDpi(int index, uint dpi);

    private sealed partial class RowDoneButton : Button
    {
        // Button raises Click inside OnPointerReleased. A keyboard or automation
        // invocation must never consume a pending or abandoned pointer press.
        public Func<Entry[]>? Pressed;
        public Func<Entry[]>? Releasing { get; private set; }

        protected override void OnPointerReleased(PointerRoutedEventArgs e)
        {
            Releasing = Pressed ?? (() => []);
            Pressed = null;
            try { base.OnPointerReleased(e); }
            finally { Releasing = null; }
        }
    }

    // The mailbox action is a separate target from the hover strip and never
    // changes the selection. A press stays bound to its row across refreshes.
    private Button RowDone(Grid cell)
    {
        var button = new RowDoneButton
        {
            Content = Theme.Icon("\uE73E"), Style = Theme.Get<Style>(Theme.Subtle), Padding = new(0)
        };
        Name(button, "Done", "");
        AutomationProperties.SetAutomationId(button, "DoneConversation");
        AutomationProperties.SetHelpText(button, "Archive this conversation. Undo restores it.");
        button.Width = button.Height = 28;
        button.MinWidth = button.MinHeight = 0;
        button.AllowFocusOnInteraction = false;
        button.UseSystemFocusVisuals = true;
        button.HorizontalAlignment = HorizontalAlignment.Right;
        button.VerticalAlignment = VerticalAlignment.Center;
        ((FontIcon)button.Content).FontSize = 14;
        Grid.SetColumn(button, cell.ColumnDefinitions.Count - 1);
        button.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, e) =>
        {
            var current = RowDoneRows(cell);
            button.Pressed = current;
            if (e.Pointer.PointerDeviceType != PointerDeviceType.Mouse) return;
            var point = e.GetCurrentPoint(root);
            double scale = root.XamlRoot.RasterizationScale;
            uint dpi = (uint)Math.Round(96 * scale);
            var press = new RowDoneClicks.Press(point.Timestamp, point.Position.X * scale, point.Position.Y * scale);
            const int SM_CXDOUBLECLK = 36, SM_CYDOUBLECLK = 37;
            button.Pressed = () =>
            {
                if (current() is not { Length: 1 } rows) return [];
#if SPOKE_SAMPLE
                // The desktop test needs to distinguish a suppressed click from one that missed the button.
                AutomationProperties.SetItemStatus(button, press.Microseconds.ToString(CultureInfo.InvariantCulture));
#endif
                return doneClicks.Accept(press, GetDoubleClickTime(), GetSystemMetricsForDpi(SM_CXDOUBLECLK, dpi),
                    GetSystemMetricsForDpi(SM_CYDOUBLECLK, dpi)) ? rows : [];
            };
        }), true);
        button.AddHandler(UIElement.PointerCanceledEvent, new PointerEventHandler((_, _) => button.Pressed = null), true);
        button.Click += async (_, _) =>
        {
            var current = button.Releasing ?? RowDoneRows(cell);
            if (current() is { Length: 1 } rows)
            {
                if (rows[0].Source is DraftRow)
                {
                    if (DraftCcCommand(rows[0], selected: false) is { } show) await Run(show);
                    return;
                }
                if (button.FocusState != FocusState.Unfocused && Rows.FirstOrDefault(row => row.Key == rows[0].Key) is Entry focused)
                    FocusList(focused, tryRealized: true);
                await Run(() => rows[0].Source is Row { InInbox: true } ? Archive(rows) : ToInbox(rows));
            }
        };
        return button;
    }

    private Func<Entry[]> RowDoneRows(Grid cell)
    {
        DependencyObject? container = cell;
        while (container is not (null or ListViewItem)) container = VisualTreeHelper.GetParent(container);
        if (container is not ListViewItem item || list.ItemFromContainer(item) is not Entry row ||
            row is not ({ Source: Row, Thread: not null } or { Source: DraftRow { HasCc: true } }))
            return () => [];
        var origin = (mail, AccountId, place, Query);
        return () => !closing && origin == (mail, AccountId, place, Query) && MailShown &&
            listPane.Visibility == Visibility.Visible && results.Matches(mail, accounts, AccountId, Query) &&
            ReferenceEquals(item.ContentTemplateRoot, cell) && ReferenceEquals(list.ItemFromContainer(item), row) &&
            Scope.Any(account => account.Id == row.Key.Account) && Rows.Any(current => ReferenceEquals(current, row))
                ? [CurrentFlags(row)] : [];
    }

    private (CancellationTokenSource Request, DraftRow Draft)? readingCc;

    // A row button targets its own draft without selecting it. In split view
    // selecting a draft would also load the message and open the editor.
    private Func<Task>? DraftCcCommand(Entry entry, bool selected)
    {
        if (entry.Source is not DraftRow { HasCc: true } row || entry.Key != (row.AccountId, row.Id)) return null;
        var store = mail;
        var origin = (accounts, AccountId, place, results.Generation, results.SelectionVersion, panes, detail, composer);
        bool Here() => !closing && !finishing && MailShown && stage.Children.Contains(desk) && !OverlayOpen &&
            listPane.Visibility == Visibility.Visible && place.Kind == Kind.Drafts && Query == "" && store == mail &&
            origin == (accounts, AccountId, place, results.Generation, results.SelectionVersion, panes, detail, composer) &&
            results.Matches(store, accounts, AccountId, Query) && Scope.Any(a => a.Id == row.AccountId) &&
            (!selected || list.SelectedItems.Count == 1 && ReferenceEquals(Selected, entry)) &&
            (composer?.Session.Current is not Draft editing || (editing.AccountId, editing.Id) != entry.Key || editing.Revision == row.Revision) &&
            Rows.Any(r => ReferenceEquals(r, entry)) && Seen(row.AccountId, row.Id, row.Revision) == row.Revision;
        return Here() ? ShowCc : null;

        async Task ShowCc()
        {
            if (dialog != null || !Here()) return;
            var source = draftReads.Start();
            readingCc = (source, row);
            var visibility = UIElement.VisibilityProperty;
            var mailbox = split.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
            var pane = listPane.RegisterPropertyChangedCallback(visibility, (_, _) => source.Cancel());
            bool Current() => draftReads.Active(source) && Here();
            try
            {
                var cc = await store.DraftCc(row, source.Token);
                if (!Current() || dialog != null) return;
                var context = Theme.Text(DraftLine.CcContext(row, mailboxEmails.GetValueOrDefault(row.AccountId), entry.Spoken));
                var text = Theme.Text(cc);
                context.TextWrapping = text.TextWrapping = TextWrapping.Wrap;
                text.IsTextSelectionEnabled = true;
                var body = new StackPanel { Spacing = 12, Children = { context, text } };
                var form = new ContentDialog { Title = "Cc", Content = body, CloseButtonText = "Close" };
                using var cancel = source.Token.Register(() => { if (dialog == form) form.Hide(); });
                await Show(form);
            }
            catch (Exception) when (!Current()) { }
            finally
            {
                split.UnregisterPropertyChangedCallback(visibility, mailbox);
                listPane.UnregisterPropertyChangedCallback(visibility, pane);
                if (readingCc?.Request == source) readingCc = null;
                draftReads.Finish(source);
            }
        }
    }

    private Button Quick(string glyph, string name, Func<Entry[], Task> run)
    {
        // Keyboard shortcuts act on the selection, so omit them from row-only tooltips.
        var button = IconButton(glyph, name);
        button.MinWidth = button.MinHeight = 0;
        button.Padding = new(0);
        ((FontIcon)button.Content).FontSize = 14;
        // The row keeps the keyboard focus.
        (button.Width, button.Height, button.IsTabStop, button.AllowFocusOnInteraction) = (32, 28, false, false);
        // The same buttons move between rows. A press must not follow the strip
        // to a different conversation or a new action while the pointer is down.
        HoverActions? pressed = null;
        button.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, _) => pressed = hover), true);
        button.AddHandler(UIElement.PointerCanceledEvent, new PointerEventHandler((_, _) => pressed = null), true);
        button.Click += async (_, _) =>
        {
            var expected = pressed ?? hover;
            pressed = null;
            if (QuickRows(expected) is { Length: 1 } rows) await Run(() => run(rows));
        };
        return button;
    }

    private Entry[] QuickRows(HoverActions? expected)
    {
        RefreshQuickActions();
        if (hover is not { } current || !ReferenceEquals(current, expected) ||
            !ReferenceEquals(current.Item.ContentTemplateRoot, current.Cell) ||
            !ReferenceEquals(list.ItemFromContainer(current.Item), current.Row) ||
            !MailShown || listPane.Visibility != Visibility.Visible || !results.Matches(mail, accounts, AccountId, Query) ||
            !Scope.Any(account => account.Id == current.Row.Key.Account) ||
            !Rows.Any(row => ReferenceEquals(row, current.Row))) return [];
        return [current.Target];
    }

    private void RefreshQuickActions()
    {
        if (hover is not { } current) return;
        var target = CurrentFlags(current.Row);
        if (target.Starred == current.Target.Starred && target.Unread == current.Target.Unread) return;
        hover = current with { Target = target };
        LabelQuickActions(target);
    }

    private void LabelQuickActions(Entry target)
    {
        Name(quickStar, StarLabel([target]), "");
        ((FontIcon)quickStar.Content).Glyph = target.Starred ? "\uE735" : "\uE734";
        Name(quickRead, ReadLabel([target]), "");
    }

    // Touch has no hover. A long press opens the same actions as a menu.
    private void Hover(object sender, PointerRoutedEventArgs e)
    {
        if (e.Pointer.PointerDeviceType == PointerDeviceType.Touch || e.Pointer.IsInContact) return;
        if (Equals(hover?.Item, sender)) RefreshQuickActions();
        else Reveal(sender as ListViewItem);
    }

    private void Unhover(object sender, PointerRoutedEventArgs e)
    {
        if (Equals(hover?.Item, sender)) Reveal(null);
    }

    // Replace the timestamp and indicators on hover. The mailbox stays
    // visible when deciding which conversation to archive or trash.
    private void Reveal(ListViewItem? item)
    {
        if (hover is { } previous)
        {
            hover = null;
            previous.Cell.Children.Remove(quickSelect);
            ((UIElement)previous.Cell.FindName("UnreadMark")).Opacity = 1;
            quickSelect.ClearValue(CheckBox.IsCheckedProperty);
            previous.Slot.Children.Clear();
            previous.End.Opacity = 1;
        }
        if (item?.ContentTemplateRoot is not Grid cell || list.ItemFromContainer(item) is not Entry { Source: Row { FollowUp: null } } row) return;
        var next = new HoverActions(item, cell, (Grid)cell.FindName("Slot"), (UIElement)cell.FindName("End"), row, CurrentFlags(row));
        LabelQuickActions(next.Target);
        // The list owns selection, including changes made through the checkbox.
        quickSelect.SetBinding(CheckBox.IsCheckedProperty, new Binding
        {
            Source = item, Path = new PropertyPath(nameof(ListViewItem.IsSelected)), Mode = BindingMode.TwoWay
        });
        // The checkbox replaces the dot in the same gutter without moving the sender.
        ((UIElement)cell.FindName("UnreadMark")).Opacity = 0;
        cell.Children.Add(quickSelect);
        SizeActions(cell);
        next.Slot.Children.Add(strip);
        next.End.Opacity = 0;
        hover = next;
    }

    private void SizeActions(Grid cell)
    {
        // Use the width already reserved by the template or ArrangeStack.
        // Never let the buttons widen the column at the expense of the sender.
        bool narrow = cell.ColumnDefinitions[^1].MinWidth < 128;
        strip.Spacing = narrow ? 4 : 0;
        quickStar.Visibility = quickTrash.Visibility = Shown(!narrow);
    }

    private void ShowRowMenu(UIElement sender, ContextRequestedEventArgs e)
    {
        var element = e.OriginalSource as DependencyObject;
        while (element is not (null or ListViewItem)) element = VisualTreeHelper.GetParent(element);
        if (element is not ListViewItem item || list.ItemFromContainer(item) is not Entry row) return;
        e.Handled = true;
        // Selecting an unopened draft in split view would fetch the full draft
        // before the person could choose Show Cc. Keep this menu on its row.
        bool unselected = !list.SelectedItems.Contains(row);
        bool direct = unselected && panes && row.Source is DraftRow { HasCc: true };
        if (unselected && !direct) Choose(row);
        var flyout = RowMenu(row, direct);
        if (e.TryGetPosition(item, out var point)) flyout.ShowAt(item, point);
        else flyout.ShowAt(item);
    }

    private MenuFlyout RowMenu(Entry row, bool direct = false)
    {
        var flyout = new MenuFlyout();
        void Add(params MenuFlyoutItemBase[] items)
        {
            if (flyout.Items.Count > 0) flyout.Items.Add(new MenuFlyoutSeparator());
            foreach (var item in items) flyout.Items.Add(item);
        }
        var rows = Targets;
        MenuChoice item;
        if (direct)
        {
            var check = CheckSelection(rows);
            rows = [row];
            item = ForSelection(() => check() && MailShown && listPane.Visibility == Visibility.Visible &&
                Rows.Any(r => ReferenceEquals(r, row)));
        }
        else item = ForRows(rows);
        if (rows.Length == 1)
        {
            var open = item("Open", () => Rows.FirstOrDefault(r => r.Key == row.Key) is Entry current
                ? OpenEntry(current) : Task.CompletedTask, direct || ReadingConversation ? "" : "Enter");
            if (DraftCcCommand(row, selected: !direct) is { } showCc) Add(open, item("Show Cc", showCc));
            else if (DraftCommand(rows) is { } draft) Add(open, item("Open draft", draft));
            else Add(open);
        }
        if (direct) Add(item("Discard draft", () => Trash(rows)));
        else if (rows.All(r => r.Source is DraftRow)) Add(item(rows.Length == 1 ? "Discard draft" : "Discard drafts", Trash, "Delete"));
        if (rows is [{ Source: Row { FollowUp: not null } }]) Add(item(FollowUp.StopLabel, StopFollowUp), Submenu("Later", LaterChoices(item)));
        if (rows.All(r => r.Thread == null)) return flyout;
        if (rows.Length == 1)
        {
            var reply = item(ReplyLabel(rows, compact: false), ComposeCommand(ComposeMode.Reply), ReadingConversation ? "Enter or R" : "R");
            var forward = item("Forward", ComposeCommand(ComposeMode.Forward), "F");
            if (!ReadingConversation || replyAllThread == rows[0].Thread)
                Add(reply, item(ReplyLabel(rows, all: true, compact: false), ComposeCommand(ComposeMode.ReplyAll), "A or Shift+R"), forward);
            else Add(reply, forward);
        }
        if (CanFinish(rows)) Add(item("Done", OnMenuRows(rows, Archive), "E"));
        else if (rows.Any(row => row.Source is Row { InInbox: false })) Add(item("Move to Inbox", OnMenuRows(rows, ToInbox)));
        Add(item(StarLabel(rows), OnMenuRows(rows, ToggleStar), "S"), item(ReadLabel(rows), OnMenuRows(rows, ToggleRead), "U"),
            item("Move or label…", MoveOrLabel, "V or L"),
            Submenu("Snooze", SnoozeChoices(item)), Submenu("Category", CategoryChoices(item)), Submenu("Label", LabelChoices(item)));
        if (rows.Length == 1) Add(item("Sender cleanup…", CleanupSender));
        Add(item("Move to trash", OnMenuRows(rows, Trash), "Delete"));
        return flyout;
    }
}
