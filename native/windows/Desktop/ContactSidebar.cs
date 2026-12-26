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
    private readonly ScrollViewer contactScroll = new() { HorizontalScrollMode = ScrollMode.Disabled };
    private readonly QuerySlot contactReads = new(), contactOpens = new();
    private (ThreadKey Key, ContentDialog? Viewer)? contactPreview;
    private bool contactVisible;
    private ContactVisit? contactVisit;
    private (long Generation, long Selection, ThreadKey Key)? contactFocus;

    private sealed class ContactVisit(Mail store, CancellationToken lifetime, long generation, Row row, ContactSpeaker? speaker)
    {
        public readonly Mail Store = store;
        public readonly CancellationToken Lifetime = lifetime;
        public readonly long Generation = generation;
        public readonly Row Row = row;
        public readonly ContactSpeaker? Speaker = speaker;
        public string? PresentedEmail;
        public ContactProfile? Profile;
        public FollowUp[]? Reminders;
        public bool Editable, ShowReply;
    }

    private FrameworkElement MakeContextSidebar(Action collapse)
    {
        var panel = new Grid { Style = Theme.Get<Style>("WindowStyle") };
        panel.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        panel.ColumnDefinitions.Add(new());
        panel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        panel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        panel.RowDefinitions.Add(new());
        AutomationProperties.SetName(panel, "Contact and history");
        var edge = new Rectangle { Style = Theme.Get<Style>("LineStyle"), Height = double.NaN, Width = 1 };
        Grid.SetRowSpan(edge, 3);
        Place(panel, edge, 0);

        var header = new Grid { MinHeight = 48, Padding = new(8, 0, 16, 0), ColumnSpacing = 6 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new());
        var hide = IconButton("\uE76C", HideContext, "Ctrl+.");
        hide.Width = 32;
        hide.Click += (_, _) => collapse();
        var title = Theme.Text("Contact", Theme.Strong);
        title.VerticalAlignment = VerticalAlignment.Center;
        Place(header, hide, 0);
        Place(header, title, 0, 1);
        Place(panel, header, 0, 1);
        Place(panel, new Rectangle { Style = Theme.Get<Style>("LineStyle") }, 1, 1);
        Place(panel, contactScroll, 2, 1);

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

    private ContactSpeaker? DisplayedSpeaker(Row row)
    {
        bool readingThread = (panes || detail) && shown?.Thread == row.Key && (!panes || list.SelectedItems.Count <= 1);
        return ContactSpeaker.From(Owner(row.AccountId), row, readingThread ? ContactMessages() : null);
    }

    private bool OnContact(ContactVisit visit) => contactVisit == visit && visit.Store == mail &&
        !visit.Lifetime.IsCancellationRequested && visit.Generation == results.Generation &&
        ReferenceEquals(ContactRow(), visit.Row) && DisplayedSpeaker(visit.Row) == visit.Speaker;

    private void RefreshContextSidebar(bool visible)
    {
        if (!visible && !contactVisible) return;
        contactVisible = visible;
        var row = ContactRow();
        var speaker = row == null ? null : DisplayedSpeaker(row);
        string? presentedEmail = null;
        if (row != null && contactVisit is { } current && current.Store == mail && !current.Lifetime.IsCancellationRequested &&
            current.Generation == results.Generation && current.Row.Key == row.Key && current.Speaker == speaker)
        {
            if (ReferenceEquals(current.Row, row))
            {
                if (current.Reminders != null && (current.Editable != (Conversation == row.Key) ||
                    current.ShowReply != (!panes && !detail))) DrawContact(current);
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
        if (row == null)
        {
            contactScroll.Content = visible && composer == null ? ContactNote("Select a conversation to see contact details.") : null;
            return;
        }
        contactVisit = new(mail, work.Token, results.Generation, row, speaker) { PresentedEmail = presentedEmail };
        contactScroll.Content = null;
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
            if (visit.Profile?.Email != profile?.Email) CloseContactPreview();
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
        label.Margin = new(8, 0, 8, 5);
        label.TextTrimming = TextTrimming.CharacterEllipsis;
        label.TextWrapping = TextWrapping.NoWrap;
        ToolTipService.SetToolTip(label, heading);
        AutomationProperties.SetHeadingLevel(label, AutomationHeadingLevel.Level3);
        return Column(2, label);
    }

    private void DrawContact(ContactVisit visit)
    {
        var content = Column(18);
        content.Margin = new(10, 18, 10, 24);
        var mailbox = compactLabels.GetValueOrDefault(visit.Row.AccountId, Owner(visit.Row.AccountId).Email);
        if (visit.Profile is { } profile)
        {
            content.Children.Add(ContactIdentity(visit, profile, mailbox));
        }
        else
        {
            var empty = Theme.Text("No contact address for this conversation.", Theme.Secondary);
            empty.Margin = new(8, 0, 8, 0);
            empty.TextWrapping = TextWrapping.Wrap;
            content.Children.Add(empty);
        }

        var rows = Targets;
        visit.Editable = rows is [{ Thread: ThreadKey key }] && key == visit.Row.Key;
        visit.ShowReply = !panes && !detail;
        if (visit.Reminders is { Length: > 0 } reminders)
        {
            content.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle"), Margin = new(8, 0, 8, 0) });
            var section = ContactSection("Follow-ups");
            foreach (var reminder in reminders) section.Children.Add(ContactReminder(visit, reminder));
            if (!visit.Editable)
                section.Children.Add(Action("Open reminders", () =>
                {
                    if (!OnContact(visit)) return Task.CompletedTask;
                    CloseSidebarOverlays();
                    return OpenReminders(visit.Row.AccountId);
                }, quiet: true));
            content.Children.Add(section);
        }
        if (visit.Profile is { Recent.Length: > 0 } sender)
        {
            var history = ContactSection("Recent in " + mailbox);
            foreach (var item in sender.Recent) history.Children.Add(ContactHistoryRow(visit, item));
            content.Children.Add(history);
        }
        if (visit.Editable && visit.Profile != null)
        {
            var actions = Column(0);
            if (visit.ShowReply)
                actions.Children.Add(Shortcut(ReplyLabel(rows), "\uE97A", "R", () => Compose(ComposeMode.Reply)));
            actions.Children.Add(Shortcut("Summarize", "\uE8D2", "", Summarize));
            content.Children.Add(new Rectangle { Style = Theme.Get<Style>("LineStyle"), Margin = new(8, 0, 8, -7) });
            content.Children.Add(actions);
        }
        contactScroll.Content = content;

        Button Shortcut(string label, string glyph, string keyHint, Func<Task> invoke)
        {
            var button = Action(label, () =>
            {
                // Ctrl+arrow may have moved focus without changing the selected conversation.
                if (!OnContact(visit) || Conversation != visit.Row.Key || visit.Profile == null) return Task.CompletedTask;
                CloseSidebarOverlays();
                return invoke();
            }, quiet: true);
            var line = new Grid { ColumnSpacing = 9 };
            line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            line.ColumnDefinitions.Add(new());
            line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            var icon = Theme.Icon(glyph);
            icon.FontSize = 15;
            Place(line, icon, 0);
            var text = Theme.Text(label);
            text.TextTrimming = TextTrimming.CharacterEllipsis;
            text.TextWrapping = TextWrapping.NoWrap;
            Place(line, text, 0, 1);
            if (keyHint.Length != 0)
            {
                var hint = Theme.Text(keyHint, Theme.Secondary);
                hint.VerticalAlignment = VerticalAlignment.Center;
                Place(line, hint, 0, 2);
            }
            button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            button.Padding = new(7, 4, 7, 4);
            button.Content = line;
            Name(button, label, keyHint);
            return button;
        }
    }

    private FrameworkElement ContactIdentity(ContactVisit visit, ContactProfile profile, string mailbox)
    {
        string name = Flat(profile.Name);
        bool hasName = name.Length > 0 && !name.Equals(profile.Email, StringComparison.OrdinalIgnoreCase);
        var words = (hasName ? name : profile.Email).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        string initial = StringInfo.GetNextTextElement(words[0]);
        if (words.Length > 1) initial += StringInfo.GetNextTextElement(words[^1]);
        var avatar = new PersonPicture { Initials = initial.ToUpperInvariant(), Width = 36, Height = 36 };
        AutomationProperties.SetAccessibilityView(avatar, AccessibilityView.Raw);
        var label = Theme.Text(hasName ? name : profile.Email, Theme.Strong);
        label.FontSize = hasName ? 16 : 14;
        label.MaxLines = hasName ? 2 : 1;
        label.TextWrapping = hasName ? TextWrapping.WrapWholeWords : TextWrapping.NoWrap;
        label.TextTrimming = TextTrimming.CharacterEllipsis;
        var identity = Column(2, label);
        identity.VerticalAlignment = VerticalAlignment.Center;
        if (hasName)
        {
            var address = Theme.Text(profile.Email, Theme.Secondary);
            address.TextTrimming = TextTrimming.CharacterEllipsis;
            address.TextWrapping = TextWrapping.NoWrap;
            identity.Children.Add(address);
        }
        ToolTipService.SetToolTip(identity, hasName ? name + "\n" + profile.Email : profile.Email);
        var person = new Grid { ColumnSpacing = 10, Margin = new(8, 0, 8, 0) };
        person.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        person.ColumnDefinitions.Add(new());
        Place(person, avatar, 0);
        Place(person, identity, 0, 1);
        var compose = Action("Compose", () => ComposeContact(visit, profile), quiet: true);
        compose.HorizontalAlignment = compose.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        compose.Padding = new(7, 4, 4, 4);
        var write = Theme.Text("Write from " + mailbox);
        write.TextWrapping = TextWrapping.NoWrap;
        write.TextTrimming = TextTrimming.CharacterEllipsis;
        var action = new Grid { ColumnSpacing = 7 };
        action.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        action.ColumnDefinitions.Add(new());
        Place(action, Theme.Icon("\uE70F"), 0);
        Place(action, write, 0, 1);
        compose.Content = action;
        Name(compose, "Compose to " + profile.Email, "");
        string from = "Write from " + Owner(visit.Row.AccountId).Email;
        AutomationProperties.SetHelpText(compose, from);
        ToolTipService.SetToolTip(compose, from + " to " + profile.Email);
        var copy = IconButton("\uE8C8", "Copy email address");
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
        var actions = new Grid { Margin = new(0, 0, 6, 0) };
        actions.ColumnDefinitions.Add(new());
        actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(actions, compose, 0);
        Place(actions, copy, 0, 1);
        return Column(7, person, actions);
    }

    private async Task ComposeContact(ContactVisit visit, ContactProfile profile)
    {
        if (preparing || !OnContact(visit) || visit.Profile != profile) return;
        var account = Owner(visit.Row.AccountId);
        bool Here() => OnContact(visit) && visit.Profile?.Email == profile.Email && accounts.Contains(account);
        preparing = true;
        draftReads.Cancel();
        try
        {
            string? sender = null;
            async Task<string?> ChooseAddress(string[] choices)
            {
                if (!Here()) return null;
                var address = choices.Length == 1 ? choices[0] : await ChooseSender(choices);
                return Here() ? sender = address : null;
            }
            if (account.LooksUpSenders && await ChooseAddress((await visit.Store.SenderOptions(account)).Addresses) == null) return;
            var draft = await Composition.Start(visit.Store, account, ComposeMode.New, null, sender, ChooseAddress);
            if (draft == null || !Here()) return;
            await Edit(draft with { To = profile.Email }, Under, here: Here, stored: false, sender: sender);
            if (composer?.Session.Current.Id == draft.Id && visit.Store == mail) CloseSidebarOverlays();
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
        var culture = CultureInfo.CurrentCulture;
        var date = Theme.Text(Timeline.Local(item.At, culture) is DateTime at
            ? at.ToString(at.Date == DateTime.Today ? "t" : at.Year == DateTime.Today.Year
                ? culture.DateTimeFormat.MonthDayPattern.Replace("MMMM", "MMM") : "d", culture) : "", Theme.Secondary);
        date.VerticalAlignment = VerticalAlignment.Top;
        var line = new Grid { ColumnSpacing = 8 };
        line.ColumnDefinitions.Add(new());
        line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(line, subject, 0);
        Place(line, date, 0, 1);
        var button = Action(title, () => OpenContactThread(visit, item), quiet: true);
        button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        button.Padding = new(7, 6, 7, 6);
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

    private async Task OpenContactThread(ContactVisit visit, ContactThread item)
    {
        if (visit.Profile is not { } profile) return;
        bool Here() => OnContact(visit) && ReferenceEquals(visit.Profile, profile) && profile.Owns(item);
        if (!Here() || dialog != null) return;
        var owner = Owner(visit.Row.AccountId);
        if (owner.Email.Equals(profile.Email, StringComparison.OrdinalIgnoreCase) ||
            owner.Aliases.Contains(profile.Email, StringComparer.OrdinalIgnoreCase)) return;
        // Even a listed conversation is a preview. Keep the reader and selection in place.
        var source = contactOpens.Start();
        var target = new ThreadKey(visit.Row.AccountId, item.ThreadId);
        contactPreview = (target, null);
        using var read = CancellationTokenSource.CreateLinkedTokenSource(source.Token, visit.Lifetime);
        bool Current() => contactOpens.Active(source) && OnContact(visit) && visit.Profile?.Email == profile.Email;
        try
        {
            var messages = await visit.Store.RelatedMessages(visit.Row.Key, profile, item, read.Token);
            if (!Current() || dialog != null) return;
            var content = Column(8);
            for (int i = 0; i < messages.Length; i++)
                content.Children.Add(ConversationRow(messages[i], i == 0, Current));
            if (messages.Length == 0) content.Children.Add(Theme.Text("No messages to show on this device.", Theme.Secondary));
            var viewer = new ContentDialog { Title = Named(item.Subject), Content = SourcePage(content, "Conversation, newest message first"),
                CloseButtonText = "Close conversation", DefaultButton = ContentDialogButton.Close };
            viewer.Opened += (_, _) => { if (!Current()) viewer.Hide(); };
            viewer.Closing += (_, _) =>
            {
                if (contactPreview?.Viewer == viewer) contactPreview = null;
            };
            contactPreview = (target, viewer);
            await Show(viewer);
        }
        catch (Exception) when (!Current()) { }
        finally
        {
            if (contactOpens.Active(source)) contactPreview = null;
            contactOpens.Finish(source);
        }
    }

    private FrameworkElement ContactReminder(ContactVisit visit, FollowUp reminder)
    {
        var due = Theme.Text(ReminderTime(reminder.Due));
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
        var done = Action("Done", () => Change(null));
        var menu = new MenuFlyout();
        foreach (var option in LaterChoices(Choice, Change)) menu.Items.Add(option);
        var later = new Button { Content = "Later", Flyout = menu };
        Name(done, "Complete reminder · " + reminder.To + " · " + due.Text, "");
        Name(later, "Reschedule reminder · " + reminder.To + " · " + due.Text, "");
        row.Children.Add(Line(done, later));
        return row;
    }
}
