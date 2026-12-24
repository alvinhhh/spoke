using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage.Pickers;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private sealed record Editing(DraftSession Session, Account Account, ScrollViewer Pane, TextBox Body, DispatcherTimer Autosave,
        Action ShowDetails);
    private Editing? composer;
    private bool preparing, finishing;

    private Task Compose(ComposeMode mode) => Compose(mode, false);
    private async Task Compose(ComposeMode mode, bool chooseSender)
    {
        if (preparing || accounts.Length == 0) return;
        preparing = true;
        try
        {
            var key = mode == ComposeMode.New || list.SelectedItems.Count != 1 ? null : Selected?.Thread;
            if (mode != ComposeMode.New && key == null) return;
            if (settings.Visibility == Visibility.Visible) await Go(place);
            var account = key != null ? Owner(key.AccountId) : Scope.Count() == 1 ? Scope.Single() : null;
            string? sender = null;
            if (account == null || chooseSender)
            {
                var addresses = Scope.SelectMany(a => a.Aliases.Prepend(a.Email).Select(e => new Tuple<Account, string>(a, e))).ToArray();
                if (await Pick("Send from", addresses, a => a.Item2, "Continue") is not (var owner, var address)) return;
                account = owner;
                sender = address == owner.Email ? null : address;
            }
            var draft = await Composition.Start(mail, account, mode, key?.ThreadId, sender, ChooseSender);
            // The selection may have moved while the draft was prepared.
            if (draft == null || (key != null && Selected?.Thread != key)) return;
            await Edit(draft);
        }
        finally { preparing = false; }
    }

    private Task<string?> ChooseSender(string[] addresses) =>
        Pick("This conversation uses more than one of your addresses. Send from", addresses, a => a, "Continue");

    // Opened from the list, the composer leaves the focus there. Otherwise writing starts at once.
    private async Task Edit(Draft draft, CancellationTokenSource? source = null)
    {
        var open = mail;
        var session = await DraftSession.Open(mail, draft);
        if (open != mail || (source != null && !threads.Active(source)) || !await Leave()) return;
        var account = Owner(draft.AccountId);
        bool wasShown = draft.ThreadId != null && shown?.Thread == new ThreadKey(draft.AccountId, draft.ThreadId);

        var form = new Grid { RowSpacing = 8, ColumnSpacing = 12, Padding = new(20, 4, 20, 12) };
        form.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        form.ColumnDefinitions.Add(new());
        for (int i = 0; i < 9; i++) form.RowDefinitions.Add(new() { Height = i == 5 ? new(1, GridUnitType.Star) : GridLength.Auto });
        var state = Theme.Text(draft.Revision == 0 ? "" : "Saved", Theme.Secondary);
        state.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLiveSetting(state, AutomationLiveSetting.Polite);

        TextBlock Name(string text, int row)
        {
            var label = Theme.Text(text, Theme.Secondary);
            label.VerticalAlignment = VerticalAlignment.Center;
            Place(form, label, row);
            return label;
        }
        TextBox Field(string name, int row, Func<Draft, string> get, Func<Draft, string, Draft> set, bool lines = false)
        {
            var box = new TextBox { AcceptsReturn = lines, TextWrapping = lines ? TextWrapping.Wrap : TextWrapping.NoWrap };
            AutomationProperties.SetName(box, name);
            session.Bind(() => box.Text, value => box.Text = value, get, set, lines);
            box.TextChanged += (_, _) => session.Capture();
            Place(form, box, row, lines ? 0 : 1, lines ? 2 : 1);
            return box;
        }
        Name("From", 0);
        Place(form, Theme.Text(session.Sender, Theme.MailboxStyle(account)), 0, 1);
        Name("To", 1);
        var to = Field("To", 1, d => d.To, (d, v) => d with { To = v });
        TextBlock ccName = Name("Cc", 2), bccName = Name("Bcc", 3);
        var cc = Field("Cc", 2, d => d.Cc, (d, v) => d with { Cc = v });
        var bcc = Field("Bcc", 3, d => d.Bcc, (d, v) => d with { Bcc = v });
        Name("Subject", 4);
        Field("Subject", 4, d => d.Subject, (d, v) => d with { Subject = v });
        var body = Field("Message", 5, d => d.Body, (d, v) => d with { Body = v }, lines: true);
        body.MinHeight = 160;
        foreach (var box in new[] { to, cc, bcc }) box.IsSpellCheckEnabled = false;
        void Copies(bool show) { foreach (var item in new FrameworkElement[] { ccName, cc, bccName, bcc }) item.Visibility = Shown(show); }
        Copies(draft.Cc.Length + draft.Bcc.Length > 0);

        var files = Column(4);
        var timing = Theme.Text("", Theme.Secondary);
        Place(form, files, 6, 0, 2);
        Place(form, timing, 7, 0, 2);
        void ShowDetails()
        {
            ShowFiles(session, files);
            var now = session.Current;
            SetNote(timing, string.Join(' ', new[]
            {
                now.SendAt is long send ? $"Sends {When(send)}." : null, now.RemindAt is long remind ? $"Reminds you {When(remind)} if nobody replies." : null,
                now.SendAt != null || now.RemindAt != null ? "Spoke must be open and online." : null
            }.OfType<string>()));
        }
        ShowDetails();

        var autosave = new DispatcherTimer();
        async Task Keep()
        {
            autosave.Stop();
            try
            {
                await session.Flush();
                if (!session.Dirty) state.Text = "Saved";
            }
            catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
            {
                state.Text = "Not saved. Trying again…";
                autosave.Interval = TimeSpan.FromSeconds(5);
                autosave.Start();
            }
        }
        autosave.Tick += async (_, _) => await Keep();
        session.Changed += () =>
        {
            state.Text = "Saving…";
            autosave.Stop();
            // Every save carries the attachments, so large drafts are saved less often.
            autosave.Interval = TimeSpan.FromMilliseconds(Attachments.Size(session.Current) > 1_000_000 ? 3000 : 350);
            autosave.Start();
        };
        session.Copied += () => Notify("This draft was changed or removed somewhere else. Your text continues here as a separate draft.", InfoBarSeverity.Warning);

        var bar = new CommandBar { DefaultLabelPosition = CommandBarDefaultLabelPosition.Right };
        var send = Action(account.Sample ? "Simulate sending" : "Send", Send, true);
        ToolTipService.SetToolTip(send, "Send (Ctrl+Enter)");
        var status = Line(send, state);
        status.Margin = new(20, 8, 0, 8);
        bar.Content = status;
        bar.PrimaryCommands.Add(Command("Attach files", "\uE723", "", Attach));
        bar.PrimaryCommands.Add(Command("Suggest text", "\uEA80", "", Suggest));
        bar.PrimaryCommands.Add(Command("Save and close", "\uE711", "Esc", SaveAndClose));
        bar.SecondaryCommands.Add(Command("Add Cc and Bcc", "\uE8FA", "", () => { Copies(true); cc.Focus(FocusState.Programmatic); return Task.CompletedTask; }));
        bar.SecondaryCommands.Add(Command("Schedule sending…", "\uE787", "", () => Schedule("Send at", (d, at) => d with { SendAt = at })));
        bar.SecondaryCommands.Add(Command("Remind me if nobody replies…", "\uEA8F", "", () => Schedule("Remind me at", (d, at) => d with { RemindAt = at })));
        bar.SecondaryCommands.Add(Command("Clear times", "\uE894", "", () =>
        {
            session.Edit(d => d with { SendAt = null, RemindAt = null });
            ShowDetails();
            return Task.CompletedTask;
        }));
        bar.SecondaryCommands.Add(Command("Insert a snippet…", "\uE70B", "", InsertSnippet));
        bar.SecondaryCommands.Add(new AppBarSeparator());
        bar.SecondaryCommands.Add(Command("Discard draft", "\uE74D", "", Discard));

        // The message box takes the free height and scrolls itself. The pane scrolls only when the window is too small for the form.
        var layout = new Grid();
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new());
        Place(layout, bar, 0);
        Place(layout, form, 1);
        var pane = new ScrollViewer { Content = layout };
        pane.SizeChanged += (_, e) => (layout.MinHeight, body.MaxHeight) = (e.NewSize.Height, Math.Max(160, e.NewSize.Height));
        AutomationProperties.SetName(pane, "Message editor");
        composer = new(session, account, pane, body, autosave, ShowDetails);
        Place(readerPane, pane, 1);
        if (source == null) ShowDetail(true);
        else ArrangeComposer();
        if (source == null) (draft.To.Length == 0 ? to : body).Focus(FocusState.Programmatic);
        if (draft.ThreadId is string thread && !wasShown) await ShowBehind(new(draft.AccountId, thread));
    }

    // The conversation being answered stays readable below the reply.
    private async Task ShowBehind(ThreadKey key)
    {
        var current = composer;
        try
        {
            var messages = await mail.Thread(key);
            if (composer == current) ShowThread(key, messages, "");
        }
        catch (MailException) { reader.Children.Clear(); }
    }

    private void ArrangeComposer()
    {
        bool open = composer != null;
        bool thread = open && composer!.Session.Current.ThreadId != null && !narrow && root.ActualHeight >= 720 * display.TextScaleFactor;
        commands.Visibility = Shown(!open);
        reading.Visibility = Shown(!open || thread);
        composeRow.Height = open ? new(3, GridUnitType.Star) : new(0);
        readingRow.Height = !open || thread ? new(open ? 2 : 1, GridUnitType.Star) : new(0);
    }

    // Text is saved while it is typed, so leaving a draft keeps it. False means it could not be saved and stays open.
    private async Task<bool> Leave()
    {
        if (composer is not Editing open) return true;
        if (finishing) return false;
        try { await open.Session.Flush(); }
        catch (Exception e) when (e is not (OperationCanceledException or ObjectDisposedException))
        {
            Notify("This draft couldn’t be saved, so it stays open. " + Explain(e), InfoBarSeverity.Error);
            return false;
        }
        if (composer == open) CloseComposer();
        return true;
    }

    private void CloseComposer()
    {
        suggestions.Cancel();
        composer!.Autosave.Stop();
        readerPane.Children.Remove(composer.Pane);
        composer = null;
        shown = null;
        reader.Children.Clear();
        ArrangeComposer();
    }

    private async Task Finish(string? message = null)
    {
        // Selecting nothing keeps the draft that was just closed from opening again.
        if (place.Kind == Kind.Drafts) list.SelectedItem = null;
        ShowDetail(false);
        FocusList();
        await Load(reread: true);
        await CountOutbox();
        if (message != null) Notify(message);
    }

    private async Task SaveAndClose()
    {
        bool kept = composer is { Session: var session } && (session.Dirty || session.Saved > 0);
        if (await Leave()) await Finish(kept ? "Draft saved." : null);
    }

    private async Task Send()
    {
        if (finishing || composer is not Editing open) return;
        open.Session.Capture();
        var draft = open.Session.Current;
        Attachments.Check(draft);
        var summary = Column(4, Theme.Text("From " + open.Session.Sender), Theme.Text("To " + draft.To));
        if (draft.Cc.Length > 0) summary.Children.Add(Theme.Text("Cc " + draft.Cc));
        if (draft.Bcc.Length > 0) summary.Children.Add(Theme.Text("Bcc " + draft.Bcc));
        summary.Children.Add(Theme.Text("Subject " + Named(draft.Subject)));
        foreach (var file in draft.Attachments) summary.Children.Add(Theme.Text("Attached " + file.Name));
        summary.Children.Add(Theme.Text(draft.SendAt is long at ? $"Sends {When(at)}." : "You can undo this for a few seconds.", Theme.Secondary));
        if (!await Ask(open.Account.Sample ? "Simulate sending this message?" : "Send this message?", summary, open.Account.Sample ? "Simulate" : "Send")) return;
        if (composer != open) return;
        finishing = true;
        open.Pane.IsEnabled = false;
        Outgoing item;
        try { item = await open.Session.Queue(draft); }
        catch
        {
            open.Pane.IsEnabled = true;
            open.Body.Focus(FocusState.Programmatic);
            throw;
        }
        finally { finishing = false; }
        CloseComposer();
        await Finish();
        Offer($"{(open.Account.Sample ? "Simulated message" : "Message")} waiting in Outbox. It leaves {(draft.SendAt != null ? When(item.Due)
            : DateTimeOffset.FromUnixTimeSeconds(item.Due).ToLocalTime().ToString("T"))}.", () => Reopen(item), item.Due);
    }

    private async Task Discard()
    {
        if (finishing || composer is not Editing open) return;
        open.Session.Capture();
        var (lost, sender) = (open.Session.Current, open.Session.Sender);
        finishing = true;
        try { await open.Session.Discard(); }
        finally { finishing = false; }
        CloseComposer();
        await Finish();
        Offer("Draft discarded.", async () => await Edit(await DraftSession.Recreate(mail, lost, sender)));
    }

    private void ShowFiles(DraftSession session, StackPanel files)
    {
        files.Children.Clear();
        files.Visibility = Shown(session.Current.Attachments.Length > 0);
        foreach (var file in session.Current.Attachments)
        {
            var remove = IconButton("\uE711", "Remove " + file.Name);
            remove.Click += (_, _) =>
            {
                session.Edit(d => d with { Attachments = d.Attachments.Where(f => !ReferenceEquals(f, file)).ToArray() });
                ShowFiles(session, files);
                composer?.Body.Focus(FocusState.Programmatic);
            };
            var row = Line(remove, Theme.Text(file.Name), Theme.Text(Size(Attachments.Size(file)), Theme.Secondary));
            foreach (var text in row.Children.OfType<TextBlock>()) text.VerticalAlignment = VerticalAlignment.Center;
            files.Children.Add(row);
        }
        files.Children.Add(Theme.Text($"{Size(Attachments.Size(session.Current))} of {Size(Attachments.Limit)}", Theme.Secondary));
    }

    private static string Size(long bytes) => bytes < 1_000_000 ? $"{Math.Max(1, bytes / 1000)} KB" : $"{bytes / 1_000_000.0:0.#} MB";

    private async Task Attach()
    {
        if (composer is not Editing open) return;
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add("*");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        try
        {
            foreach (var file in await picker.PickMultipleFilesAsync())
            {
                // Refuse a file that is too large before reading it.
                var size = (await file.GetBasicPropertiesAsync()).Size;
                Attachments.Check(open.Session.Current, size > (ulong)Attachments.Limit ? Attachments.Limit + 1 : (long)size);
                var data = await Task.Run(async () =>
                {
                    using var input = await file.OpenStreamForReadAsync();
                    using var bytes = new MemoryStream();
                    await input.CopyToAsync(bytes);
                    return Convert.ToBase64String(bytes.GetBuffer(), 0, (int)bytes.Length);
                });
                if (composer != open) return;
                open.Session.Attach(new(file.Name, string.IsNullOrEmpty(file.ContentType) ? "application/octet-stream" : file.ContentType, data));
            }
        }
        finally { if (composer == open) open.ShowDetails(); }
    }

    private async Task<long?> ChooseTime(string title)
    {
        var date = new CalendarDatePicker { Header = "Date", Date = DateTimeOffset.Now.AddDays(1), MinDate = DateTimeOffset.Now.Date };
        var time = new TimePicker { Header = "Time", Time = TimeSpan.FromHours(9) };
        if (!await Ask(title, Column(12, date, time), "Set") || date.Date is not DateTimeOffset day) return null;
        var local = day.Date.Add(time.Time);
        if (local > DateTime.Now && !TimeZoneInfo.Local.IsInvalidTime(local) && !TimeZoneInfo.Local.IsAmbiguousTime(local))
            return new DateTimeOffset(local).ToUnixTimeSeconds();
        Notify("Choose a later time. A time that a clock change skips or repeats can’t be used.", InfoBarSeverity.Warning);
        return null;
    }

    private async Task Schedule(string title, Func<Draft, long, Draft> set)
    {
        if (composer is not Editing open || await ChooseTime(title) is not long at) return;
        open.Session.Edit(d => set(d, at));
        open.ShowDetails();
    }

    private async Task InsertSnippet()
    {
        if (composer is not Editing open) return;
        var (id, useSample) = (open.Account.Id, sample);
        var snippets = await Task.Run(() => vault.Snippets(id, useSample));
        if (snippets.Length == 0) { Notify("No snippets for this mailbox. Add one in Settings."); return; }
        if (await Pick("Insert a snippet", snippets, s => s.ReplaceLineEndings(" "), "Insert") is not string snippet || composer != open) return;
        open.Body.SelectedText = snippet;
        open.Body.Focus(FocusState.Programmatic);
    }
}
