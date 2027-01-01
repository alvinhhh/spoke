using System.Globalization;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Rectangle = Microsoft.UI.Xaml.Shapes.Rectangle;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private readonly ScrollViewer contactScroll = new()
    {
        HorizontalScrollMode = ScrollMode.Disabled, HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Top
    };
    private readonly QuerySlot contactReads = new(), contactOpens = new();
    private readonly SelectorBar contextTabs = new();
    private readonly SelectorBarItem contactTab = new() { Text = "Contact" }, opensTab = new() { Text = "Opens", Visibility = Visibility.Collapsed };
    private (ThreadKey Key, ContactThread Item, ContentDialog? Viewer)? contactPreview;
    private bool contactVisible;
    private ContactVisit? contactVisit;
    private (long Generation, long Selection, ThreadKey Key)? contactFocus;

    private sealed class ContactVisit(Mail store, CancellationToken lifetime, long generation, Row row, ContactSpeaker? speaker, ContactView view)
    {
        public readonly Mail Store = store;
        public readonly CancellationToken Lifetime = lifetime;
        public readonly long Generation = generation;
        public readonly Row Row = row;
        public readonly ContactSpeaker? Speaker = speaker;
        public ContactView View = view;
        public string? PresentedEmail;
        public ContactProfile? Profile;
        public FollowUp[]? Reminders;
        public bool Editable;
    }

    private FrameworkElement MakeContextSidebar(Action collapse)
    {
        var panel = new Grid { Style = Theme.Get<Style>("SidebarStyle") };
        panel.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        panel.ColumnDefinitions.Add(new());
        panel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        panel.RowDefinitions.Add(new());
        AutomationProperties.SetName(panel, "Contact and history");
        var edge = new Rectangle { Style = Theme.Get<Style>("LineStyle"), Height = double.NaN, Width = 1 };
        Grid.SetRowSpan(edge, 2);
        Place(panel, edge, 0);

        var header = new Grid { MinHeight = 48, Padding = new(8, 0, 16, 0), ColumnSpacing = 6 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new());
        var hide = IconButton("\uE76C", HideContext, "Ctrl+.");
        hide.Width = 32;
        hide.Click += (_, _) => collapse();
        contextTabs.Items.Add(contactTab);
        contextTabs.Items.Add(opensTab);
        contextTabs.SelectedItem = contactTab;
        contextTabs.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetName(contextTabs, "Context sidebar tabs");
        contextTabs.SelectionChanged += (_, _) => SelectContextTab();
        recentOpens.Changed += DrawOpenActivity;
        Place(header, hide, 0);
        Place(header, contextTabs, 0, 1);
        Place(panel, header, 0, 1);
        Place(panel, contactScroll, 1, 1);
        Place(panel, opensScroll, 1, 1);

        // Ctrl+arrow can move focus without changing selection. Keep that row
        // while the person tabs into the sidebar to act on it.
        list.GotFocus += (_, _) =>
        {
            if (FocusedRow?.Thread is not ThreadKey key) return;
            contactFocus = (results.Generation, results.SelectionVersion, key);
            if (contactVisible) RefreshContextSidebar(true);
        };
        return panel;
    }

    private Row? ContactRow()
    {
        if (!contactVisible || closing || work.IsCancellationRequested || !MailShown || composer != null ||
            !results.Matches(mail, accounts, AccountId, Query)) return null;
        Entry? entry;
        if (!panes && detail) entry = shown;
        else
        {
            entry = Selected;
            if (contactFocus is { } focus && focus.Generation == results.Generation && focus.Selection == results.SelectionVersion &&
                entry?.Thread != focus.Key)
                entry = Rows.FirstOrDefault(item => item.Thread == focus.Key) ?? entry;
            entry ??= FocusedRow ?? Rows.FirstOrDefault();
        }
        return entry?.Source is Row row && Scope.Any(a => a.Id == row.AccountId) ? row : null;
    }

    private IEnumerable<Message> ContactMessages()
    {
        for (int i = reader.Children.Count - 1; i >= 0; i--)
        {
            if (reader.Children[i] is Letter letter) yield return letter.Message;
            else if (reader.Children[i] is History history)
                for (int j = history.Earlier.Length - 1; j >= 0; j--) yield return history.Earlier[j];
        }
    }

    private bool ReadingContact(Row row) =>
        (panes || detail) && shown?.Thread == row.Key && (!panes || list.SelectedItems.Count <= 1);

    private ContactSpeaker? DisplayedSpeaker(Row row) =>
        ContactSpeaker.From(Owner(row.AccountId), row, ReadingContact(row) ? ContactMessages() : null);

    private bool OnContact(ContactVisit visit) => contactVisit == visit && visit.Store == mail &&
        !visit.Lifetime.IsCancellationRequested && visit.Generation == results.Generation &&
        ReferenceEquals(ContactRow(), visit.Row) && DisplayedSpeaker(visit.Row) == visit.Speaker;

    private void RefreshContextSidebar(bool visible)
    {
        bool wasVisible = contactVisible;
        if (!visible && !contactVisible) return;
        contactVisible = visible;
        if (OpensSelected)
        {
            contactReads.Cancel();
            CloseContactPreview();
            contactVisit = null;
            contactScroll.Content = null;
            if (!visible) recentOpens.Leave();
            else if (!wasVisible) _ = Run(recentOpens.Cached);
            return;
        }
        var row = ContactRow();
        var speaker = row == null ? null : DisplayedSpeaker(row);
        ContactView? view = null;
        string? presentedEmail = null;
        if (row != null && contactVisit is { } current && current.Store == mail && !current.Lifetime.IsCancellationRequested &&
            current.Generation == results.Generation && current.Row.Key == row.Key && current.Speaker == speaker)
        {
            view = current.View.Continue(row, speaker, results.Generation, results.SelectionVersion, ReadingContact(row));
            if (view != current.View) CloseContactPreview();
            current.View = view;
            if (ReferenceEquals(current.Row, row))
            {
                if (current.Reminders != null && current.Editable != (Conversation == row.Key)) DrawContact(current);
                return;
            }
            // Replacing a name-only list row (e.g. a flag change) is not
            // evidence that the same name now belongs to another mailbox.
            presentedEmail = current.PresentedEmail;
        }

        contactReads.Cancel();
        CloseContactPreview();
        contactVisit = null;
        if (contactScroll.VerticalOffset > 0) contactScroll.ChangeView(null, 0, null, true);
        contactScroll.Content = null;
        if (row == null) return;
        view ??= new(row, speaker, results.Generation, results.SelectionVersion, ReadingContact(row));
        contactVisit = new(mail, work.Token, results.Generation, row, speaker, view) { PresentedEmail = presentedEmail };
        InvalidateContactContext();
    }

    private void InvalidateContactContext()
    {
        if (contactVisit is not { } visit || !OnContact(visit)) return;
        var source = contactReads.Start();
        _ = Run(() => LoadContact(visit, source));
    }

    private async Task LoadContact(ContactVisit visit, CancellationTokenSource source)
    {
        using var read = CancellationTokenSource.CreateLinkedTokenSource(source.Token, visit.Lifetime);
        bool Current() => contactReads.Active(source) && OnContact(visit);
        try
        {
            // Let keyboard repeats pass before asking the store for history.
            await Task.Delay(75, read.Token);
            if (!Current()) return;
            var profile = await visit.Store.ContactContext(visit.Row.Key, read.Token);
            if (!Current()) return;
            var reminders = profile?.FollowUps ?? await visit.Store.FollowUps(visit.Row.Key, read.Token);
            if (!Current()) return;
            // A poll can see a new reply before either view presents it.
            // Reminders belong to the thread, even when its contact changed.
            if (profile != null && visit.Speaker?.Matches(profile, visit.PresentedEmail) != true) profile = null;
            visit.PresentedEmail ??= profile?.Email;
            if (visit.Reminders != null && visit.Reminders.SequenceEqual(reminders) &&
                visit.Profile?.Email == profile?.Email && visit.Profile?.Name == profile?.Name &&
                (visit.Profile == null || visit.Profile.Recent.SequenceEqual(profile!.Recent))) return;
            if (visit.Profile?.Email != profile?.Email ||
                contactPreview is { } preview && profile?.Recent.Contains(preview.Item) != true) CloseContactPreview();
            (visit.Profile, visit.Reminders) = (profile, reminders);
            DrawContact(visit);
        }
        catch (Exception) when (!Current()) { }
        catch (Exception)
        {
            CloseContactPreview();
            visit.Profile = null;
            visit.Reminders = null;
            var retry = Action("Try again", Do(() => { if (OnContact(visit)) InvalidateContactContext(); }), quiet: true);
            // Its label lines up with the note.
            retry.Margin = new(7, 0, 0, 0);
            contactScroll.Content = Column(6, ContactNote("Couldn’t load contact details."), retry);
        }
        finally { contactReads.Finish(source); }
    }

    private static TextBlock ContactNote(string text)
    {
        var note = Theme.Text(text, Theme.Secondary);
        note.Margin = new(18, 16, 18, 0);
        note.TextWrapping = TextWrapping.Wrap;
        return note;
    }

    private static StackPanel ContactSection(string heading)
    {
        var label = Theme.Text(heading, Theme.Secondary);
        label.FontWeight = FontWeights.SemiBold;
        label.Margin = new(8, 0, 8, 4);
        label.TextTrimming = TextTrimming.CharacterEllipsis;
        label.TextWrapping = TextWrapping.Wrap;
        label.MaxLines = 2;
        ToolTipService.SetToolTip(label, heading);
        AutomationProperties.SetHeadingLevel(label, AutomationHeadingLevel.Level3);
        return Column(2, label);
    }

    private string ContactMailbox(ContactVisit visit) =>
        compactLabels.GetValueOrDefault(visit.Row.AccountId, Owner(visit.Row.AccountId).Email);

    private void DrawContact(ContactVisit visit)
    {
        var content = Column(16);
        content.Margin = new(10, 8, 10, 24);
        void AddSection(UIElement section)
        {
            if (content.Children.Count > 0)
                content.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle"), Margin = new(8, 0, 8, 0) });
            content.Children.Add(section);
        }
        if (visit.Profile is { } profile)
        {
            content.Children.Add(ContactIdentity(visit, profile));
        }
        else if (visit.Reminders is not { Length: > 0 })
        {
            var empty = Theme.Text("No contact address", Theme.Secondary);
            empty.Margin = new(8, 0, 8, 0);
            empty.TextWrapping = TextWrapping.Wrap;
            content.Children.Add(empty);
        }

        var rows = Targets;
        visit.Editable = rows is [{ Thread: ThreadKey key }] && key == visit.Row.Key;
        if (visit.Reminders is { Length: > 0 } reminders)
        {
            var section = ContactSection("Follow-ups");
            foreach (var reminder in reminders) section.Children.Add(ContactReminder(visit, reminder));
            if (!visit.Editable)
                section.Children.Add(Action("Open reminders", () =>
                {
                    if (!OnContact(visit)) return Task.CompletedTask;
                    CloseSidebarOverlays();
                    return OpenReminders(visit.Row.AccountId);
                }, quiet: true));
            AddSection(section);
        }
        if (visit.Profile is { Recent.Length: > 0 } sender)
        {
            var history = ContactSection("Recent in " + ContactMailbox(visit));
            foreach (var item in sender.Recent) history.Children.Add(ContactHistoryRow(visit, item));
            AddSection(history);
        }
        contactScroll.Content = content;
    }

    private static void StyleContactButton(Button button)
    {
        button.UseSystemFocusVisuals = true;
        button.FocusVisualMargin = new(0);
        button.CornerRadius = new(6);
        button.MinHeight = 34;
    }

    private FrameworkElement ContactIdentity(ContactVisit visit, ContactProfile profile)
    {
        string name = Flat(profile.Name);
        bool hasName = name.Length > 0 && !name.Equals(profile.Email, StringComparison.OrdinalIgnoreCase);
        var words = (hasName ? name : profile.Email).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        string initial = StringInfo.GetNextTextElement(words[0]);
        if (words.Length > 1) initial += StringInfo.GetNextTextElement(words[^1]);
        var avatar = new PersonPicture
        {
            Initials = initial.ToUpperInvariant(), Width = 56, Height = 56, Margin = new(0, 0, 0, 10),
            HorizontalAlignment = HorizontalAlignment.Center, Resources = Theme.Portrait(profile.Email)
        };
        AutomationProperties.SetAccessibilityView(avatar, AccessibilityView.Raw);
        var label = Theme.Text(hasName ? name : profile.Email, Theme.Strong);
        label.FontSize = hasName ? 16 : 14;
        label.MaxLines = hasName ? 2 : 3;
        var identity = Column(2, label);
        if (hasName)
        {
            var address = Theme.Text(profile.Email, Theme.Secondary);
            address.MaxLines = 3;
            identity.Children.Add(address);
        }
        foreach (var line in identity.Children.OfType<TextBlock>())
        {
            line.TextAlignment = TextAlignment.Center;
            line.TextWrapping = TextWrapping.Wrap;
            line.TextTrimming = TextTrimming.CharacterEllipsis;
        }
        ToolTipService.SetToolTip(identity, hasName ? name + "\n" + profile.Email : profile.Email);

        var compose = Action("Compose", () => ComposeContact(visit, profile));
        compose.Resources = Theme.Raised();
        StyleContactButton(compose);
        compose.Padding = new(11, 4, 13, 4);
        var write = Theme.Text(accounts.Length > 1 && AccountId == null
            ? "New message · " + ContactMailbox(visit) : "New message");
        write.FontSize = 13;
        write.TextWrapping = TextWrapping.Wrap;
        write.MaxLines = 2;
        write.TextTrimming = TextTrimming.CharacterEllipsis;
        write.VerticalAlignment = VerticalAlignment.Center;
        var pencil = Theme.Icon("\uE70F");
        pencil.FontSize = 14;
        var action = new Grid { ColumnSpacing = 8 };
        action.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        action.ColumnDefinitions.Add(new());
        Place(action, pencil, 0);
        Place(action, write, 0, 1);
        compose.Content = action;
        Name(compose, "Compose to " + profile.Email, "");
        string from = "New message from " + Owner(visit.Row.AccountId).Email;
        AutomationProperties.SetHelpText(compose, from);
        ToolTipService.SetToolTip(compose, from + " to " + profile.Email);
        var copy = IconButton("\uE8C8", "Copy email address");
        StyleContactButton(copy);
        copy.Width = copy.Height = 34;
        ((FontIcon)copy.Content).FontSize = 14;
        copy.Click += (_, _) =>
        {
            if (!OnContact(visit) || visit.Profile != profile) return;
            var data = new DataPackage();
            data.SetText(profile.Email);
            try
            {
                if (Clipboard.SetContentWithOptions(data, new() { IsAllowedInHistory = false, IsRoamable = false }))
                {
                    Notify("Email address copied.");
                    return;
                }
            }
            catch (Exception) { }
            Notify("Couldn’t copy the email address.", InfoBarSeverity.Error);
        };
        // Centered as a pair. The label wraps before the copy button leaves a narrow pane.
        var actions = new Grid { ColumnSpacing = 4, Margin = new(0, 12, 0, 0), HorizontalAlignment = HorizontalAlignment.Center };
        actions.ColumnDefinitions.Add(new());
        actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(actions, compose, 0);
        Place(actions, copy, 0, 1);
        var person = Column(0, avatar, identity, actions);
        person.Margin = new(8, 0, 8, 4);
        return person;
    }

    private async Task ComposeContact(ContactVisit visit, ContactProfile profile)
    {
        if (preparing || !OnContact(visit) || visit.Profile != profile) return;
        var account = Owner(visit.Row.AccountId);
        var view = visit.View;
        var place = (results.Generation, results.SelectionVersion, panes, detail);
        // A new read or star state replaces the visit, but not its view.
        bool Here() => contactVisit is { } now && now.View == view && OnContact(now) && accounts.Contains(account) &&
            place == (results.Generation, results.SelectionVersion, panes, detail);
        bool Ready() => Here() && contactReads.IsIdle && contactVisit?.Profile?.Email == profile.Email;
        // Until it is read again, a refreshed contact is neither confirmed nor changed.
        async Task<bool> Confirmed() => await contactReads.WaitForIdle(Here) && Ready();
        bool declined = false;
        preparing = true;
        draftReads.Cancel();
        try
        {
            string? sender = null;
            async Task<string?> ChooseAddress(string[] choices)
            {
                if (!Here()) return null;
                var address = choices.Length == 1 ? choices[0] : await ChooseSender(choices);
                declined = address == null;
                return Here() ? sender = address : null;
            }
            Draft? draft = null;
            if (!account.LooksUpSenders || await ChooseAddress((await visit.Store.SenderOptions(account)).Addresses) != null)
                draft = await Composition.Start(visit.Store, account, ComposeMode.New, null, sender, ChooseAddress);
            if (draft != null && await Confirmed())
            {
                await Edit(draft with { To = profile.Email }, Under, here: Ready, stored: false, sender: sender, confirm: Confirmed, isNew: true);
                if (composer?.Session.Current.Id == draft.Id && visit.Store == mail)
                {
                    CloseSidebarOverlays();
                    return;
                }
            }
            // Leaving or canceling needs no explanation. A contact that changed or failed to load does.
            if (!declined && Here())
                Notify("Couldn’t confirm this contact. Try again.");
        }
        finally { preparing = false; }
    }

    private Button ContactHistoryRow(ContactVisit visit, ContactThread item)
    {
        string title = Named(item.Subject);
        var subject = Theme.Text(title);
        if (item.Unread) subject.FontWeight = FontWeights.SemiBold;
        subject.TextWrapping = TextWrapping.Wrap;
        subject.TextTrimming = TextTrimming.CharacterEllipsis;
        subject.MaxLines = 2;
        subject.FontSize = 13;
        subject.VerticalAlignment = VerticalAlignment.Top;
        var culture = CultureInfo.CurrentCulture;
        var date = Theme.Text(Timeline.Local(item.At, culture) is DateTime at
            ? at.ToString(at.Date == DateTime.Today ? "t" : at.Year == DateTime.Today.Year
                ? culture.DateTimeFormat.MonthDayPattern.Replace("MMMM", "MMM") : "d", culture) : "", Theme.Secondary);
        date.VerticalAlignment = VerticalAlignment.Top;
        var line = new Grid { ColumnSpacing = 8 };
        line.ColumnDefinitions.Add(new());
        line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        line.RowDefinitions.Add(new() { Height = GridLength.Auto });
        line.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Place(line, subject, 0);
        Place(line, date, 0, 1);
        line.SizeChanged += (_, e) =>
        {
            bool below = e.NewSize.Width < 168 * display.TextScaleFactor;
            Grid.SetRow(date, below ? 1 : 0);
            Grid.SetColumn(date, below ? 0 : 1);
            Grid.SetColumnSpan(date, below ? 2 : 1);
            Grid.SetColumnSpan(subject, below ? 2 : 1);
        };
        var button = Action(title, () => OpenContactThread(visit, item), quiet: true);
        StyleContactButton(button);
        button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        button.Padding = new(7);
        button.Content = line;
        Name(button, (item.Unread ? "Unread · " : "") + title + " · " + When(item.At), "");
        return button;
    }

    private void CloseContactPreview()
    {
        if (contactPreview is not { } preview) return;
        contactPreview = null;
        contactOpens.Cancel();
        if (preview.Viewer is { } viewer && dialog == viewer) viewer.Hide();
    }

    private ContentDialog ContactConversation(string subject, string mailbox, Message[] messages, bool canOpen, Func<bool> current)
    {
        var viewer = new ContentDialog();
        if (canOpen) viewer.PrimaryButtonText = "Open conversation";
        AutomationProperties.SetName(viewer, subject);
        var close = IconButton("\uE711", "Close conversation", "Esc");
        close.Click += (_, _) => viewer.Hide();
        var title = Theme.Text(subject, Theme.Heading);
        title.VerticalAlignment = VerticalAlignment.Center;
        title.IsTextSelectionEnabled = true;
        title.TextWrapping = TextWrapping.Wrap;
        title.MaxLines = 2;
        title.TextTrimming = TextTrimming.CharacterEllipsis;
        ToolTipService.SetToolTip(title, subject);
        var account = Theme.Text("Mailbox · " + mailbox, Theme.Secondary);
        AutomationProperties.SetName(account, "Mailbox " + mailbox);
        account.TextWrapping = TextWrapping.Wrap;
        account.MaxLines = 2;
        account.TextTrimming = TextTrimming.CharacterEllipsis;
        ToolTipService.SetToolTip(account, mailbox);

        var layout = new Grid { ColumnSpacing = 12, RowSpacing = 12 };
        layout.ColumnDefinitions.Add(new());
        layout.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new());
        Place(layout, close, 0, 1);
        Place(layout, Column(2, title, account), 0);
        var content = Column(8);
        if (messages.Length == 0) content.Children.Add(Theme.Text("No messages to show on this device.", Theme.Secondary));
        for (int i = 0; i < messages.Length; i++)
        {
            if (i > 0) content.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle") });
            content.Children.Add(ContactMessage(messages[i], subject, messages.Length > 1, i == 0, current));
        }
        Place(layout, SourcePage(content, "Conversation, newest message first"), 1, 0, 2);
        viewer.Content = layout;
        return viewer;
    }

    private StackPanel ContactMessage(Message message, string subject, bool foldable, bool newest, Func<bool> current)
    {
        var head = Head(message, Soon(message.At));
        var details = Column(4);
        string actual = Named(message.Subject);
        if (actual != subject) details.Children.Add(ModelText(actual));
        if (message.To.Length > 0) details.Children.Add(ReaderMetadata("To " + string.Join(", ", message.To)));
        if (message.Cc.Length > 0) details.Children.Add(ReaderMetadata("Cc " + string.Join(", ", message.Cc)));
        // Keep the preview selectable and plain text, independent of the active reader's links and actions.
        if (message.Labels.Contains("spoke:body-unavailable")) details.Children.Add(Theme.Text("Part of this message is unavailable."));
        var body = ModelText(message.Body.Length == 0 ? "(Empty)" : message.Body);
        body.FontSize = 15;
        body.LineHeight = 24;
        body.Margin = new(0, 10, 0, 4);
        details.Children.Add(body);
        foreach (var attachment in AttachmentRows(message, current)) details.Children.Add(attachment);
        if (!foldable) return Column(4, head, details);

        var fold = new Disclosure { Expanded = newest, Margin = new(0), Padding = new(4) };
        AutomationProperties.SetHeadingLevel(fold, AutomationHeadingLevel.Level2);
        AutomationProperties.SetHeadingLevel(head.Children[0], AutomationHeadingLevel.None);
        var preview = Theme.Text(actual != subject ? actual : Excerpt(message.Body), Theme.Secondary);
        preview.TextWrapping = TextWrapping.NoWrap;
        preview.TextTrimming = TextTrimming.CharacterEllipsis;
        var label = Column(2, head, preview);
        void Update()
        {
            details.Visibility = Shown(fold.Expanded);
            bool show = !fold.Expanded && preview.Text.Length > 0;
            preview.Visibility = Shown(show);
            string name = $"{Sender(message)}, {When(message.At)}";
            AutomationProperties.SetName(fold, show ? $"{name}, {preview.Text}" : name);
        }
        fold.Show(label, Sender(message));
        Update();
        fold.Click += (_, _) =>
        {
            if (!current()) return;
            if (HasFocus(details)) fold.Focus(FocusState.Programmatic);
            fold.Expanded = !fold.Expanded;
            Update();
        };
        return Column(4, fold, details);
    }

    private async Task OpenContactThread(ContactVisit visit, ContactThread item)
    {
        if (visit.Profile is not { } profile) return;
        bool Here() => OnContact(visit) && ReferenceEquals(visit.Profile, profile) && profile.Owns(item);
        if (!Here() || dialog != null) return;
        var owner = Owner(visit.Row.AccountId);
        if (owner.Email.Equals(profile.Email, StringComparison.OrdinalIgnoreCase) ||
            owner.Aliases.Contains(profile.Email, StringComparer.OrdinalIgnoreCase)) return;
        // Only the explicit Open action should move the selection or mark mail read.
        var source = contactOpens.Start();
        var target = new ThreadKey(visit.Row.AccountId, item.ThreadId);
        contactPreview = (target, item, null);
        using var read = CancellationTokenSource.CreateLinkedTokenSource(source.Token, visit.Lifetime);
        bool Current() => contactOpens.Active(source) && OnContact(visit) && visit.Profile?.Email == profile.Email;
        bool opening = false;
        try
        {
            var messages = await visit.Store.RelatedMessages(visit.Row.Key, profile, item, read.Token);
            if (!Current() || dialog != null) return;
            var latest = messages.FirstOrDefault(message => message.Folder is not ("drafts" or "outbox"));
            var viewer = ContactConversation(Named(item.Subject), ContactMailbox(visit), messages, latest != null, Current);
            viewer.Opened += (_, _) => { if (!Current()) viewer.Hide(); };
            viewer.Closing += (_, _) =>
            {
                // Keep listening for invalidation until the reader takes over.
                if (contactPreview?.Viewer == viewer) contactPreview = (target, item, null);
            };
            contactPreview = (target, item, viewer);
            if (await Show(viewer) == ContentDialogResult.Primary && latest != null)
            {
                mailKeys.ClaimActivation(ConsoleKey.Enter);
                var input = navigationInput;
                bool OwnsPreview() => Current() && !preparing && input == navigationInput && dialog == null;
                if (!await contactReads.WaitForIdle(OwnsPreview)) return;
                opening = true;
                await OpenSidebarConversation(target, OwnsPreview,
                    ct => visit.Store.OpenContactConversation(visit.Row.Key, profile, item, latest, ct), fromPreview: true);
                return;
            }
            // WinUI restores focus to the history button. Give keyboard triage
            // back to the original row only while it is still the active inbox.
            if (Current() && !detail && !panes && dialog == null && composer == null &&
                Selected?.Thread == visit.Row.Key && listPane.Visibility == Visibility.Visible)
                FocusList(tryRealized: true);
        }
        catch (Exception) when (!opening && !Current()) { }
        finally
        {
            if (contactOpens.Active(source)) contactPreview = null;
            contactOpens.Finish(source);
        }
    }

    private FrameworkElement ContactReminder(ContactVisit visit, FollowUp reminder)
    {
        string time = ReminderTime(reminder.Due);
        var due = Theme.Text(reminder.Timing(Now, time));
        due.TextWrapping = TextWrapping.Wrap;
        // A reminder can become due while this contact stays open without a mail change.
        void UpdateTime(object? sender, object args)
        {
            if (reminder.Due > Now) return;
            due.Text = time;
            timer.Tick -= UpdateTime;
        }
        due.Loaded += (_, _) =>
        {
            if (reminder.Due > Now) timer.Tick += UpdateTime;
            else due.Text = time;
        };
        due.Unloaded += (_, _) => timer.Tick -= UpdateTime;
        due.FontWeight = FontWeights.SemiBold;
        ToolTipService.SetToolTip(due, When(reminder.Due));
        bool oneRecipient = visit.Reminders?.Length == 1 && visit.Profile != null;
        var detail = Theme.Text(oneRecipient ? Named(visit.Row.Subject) : reminder.To, Theme.Secondary);
        detail.TextTrimming = TextTrimming.CharacterEllipsis;
        detail.TextWrapping = oneRecipient ? TextWrapping.Wrap : TextWrapping.NoWrap;
        detail.MaxLines = oneRecipient ? 2 : 1;
        ToolTipService.SetToolTip(detail, reminder.To);
        var row = Column(5, due, detail);
        row.Margin = new(8, 0, 8, 6);
        if (!visit.Editable) return row;
        async Task Change(long? at)
        {
            if (!OnContact(visit) || visit.Reminders?.Contains(reminder) != true || Conversation != visit.Row.Key) return;
            await EditFollowUp(visit.Row with { FollowUp = reminder }, at);
            if (OnContact(visit)) InvalidateContactContext();
        }
        var stop = Action(FollowUp.StopLabel, () => Change(null));
        var menu = new MenuFlyout();
        foreach (var option in LaterChoices(Choice, Change)) menu.Items.Add(option);
        var later = new Button { Content = "Later", Flyout = menu };
        Name(stop, FollowUp.StopLabel + " · " + reminder.To + " · " + time, "");
        Name(later, "Reschedule reminder · " + reminder.To + " · " + time, "");
        row.Children.Add(Line(stop, later));
        return row;
    }
}
