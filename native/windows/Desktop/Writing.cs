using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// How a mailbox writes, and the replies it has ready. Both are part of local suggestions, which every mailbox turns on for itself.
internal sealed partial class Workspace
{
    private enum Reviewed { Used, Kept, Stale }

    private readonly QuerySlot prepared = new();
    // Asks again for the reply that is open. New mail and the settings below can change what is ready for it.
    private Func<Task>? prepareAgain;

    // The switch for local suggestions, and what depends on it.
    private async Task<StackPanel> WritingSettings(Account account, bool local)
    {
        var rows = Column(8);
        Button Manage(string subject, Func<MailboxTool, Task> show) => Action("Manage", $"Manage {subject} for {account.Email}", async () =>
        {
            await OpenTool(show, account);
            if (!closing && !MailShown && accounts.Contains(account)) await ShowSettings();
        });

        // Only the rows are replaced, so the switch keeps the focus. The pause button gets it back.
        async Task Fill(bool enter = false)
        {
            WritingState? now = null;
            try { now = await mail.Writing(account).State(); }
            catch (MailException) { }
            string style = "Unavailable", replies = "Unavailable";
            List<Control> actions = [Manage("prepared replies", ShowPreparedReplies)];
            if (now != null)
            {
                var rules = now.Rules;
                style = now.Styles switch { [] => "None", [var only] => Audience(only), var all => $"{all.Length} saved" };
                replies = !rules.Enabled ? "Off" : rules.Paused ? "Paused" : $"{now.Used} of {rules.DailyLimit} today";
                string label = rules.Paused ? "Resume" : "Pause";
                if (rules.Enabled) actions.Insert(0, Action(label, $"{label} prepared replies for {account.Email}", async () =>
                {
                    await mail.Writing(account).Pause(!rules.Paused);
                    await Fill(enter: true);
                }));
            }
            rows.Children.Clear();
            rows.Children.Add(Setting("Writing style", style, Manage("writing style", ShowStyle)));
            rows.Children.Add(Setting("Prepared replies", replies, [.. actions]));
            if (enter) Enter(actions[0]);
        }

        await Fill();
        return Column(8, Toggle("Local suggestions", local, async on =>
        {
            await SetLocal(account, on);
            await Fill();
        }, "Reads the open conversation and draft text on this device. No attachments, no cloud model."), rows);
    }

    // Turning suggestions off erases what was learned, so it asks first. A refusal puts the switch back.
    private async Task SetLocal(Account account, bool on)
    {
        if (!on)
        {
            var now = await mail.Writing(account).State();
            if ((now.Styles.Length > 0 || now.Rules.Enabled) && !await Ask("Turn off local suggestions?",
                $"This erases the writing style of {account.Email} and turns off prepared replies.", "Turn off", safe: false))
                throw new OperationCanceledException();
            suggestions.Cancel();
        }
        await mail.SetLocalAI(account.Id, on);
    }

    private static string Audience(WritingStyle style) => style.Recipient ?? "Everyone";

    private static string Describe(WritingStyle style)
    {
        var start = style.Greeting == Greeting.None ? "No greeting"
            : $"“{style.Greeting},” " + (style.ParagraphBreak ? "and a blank line" : "on the same line");
        return $"{start} · Examples: {style.Learned}";
    }

    private static string StyleProblem(Exception problem) => problem is MailException { Code: "unavailable" or "wrongAccount" or "conflict" }
        ? "The messages or the saved style changed. Cancel and choose again." : Explain(problem);

    // Everything that is saved about the style. The list, the examples and the form take turns, because Windows shows one dialog at a time.
    private async Task ShowStyle(MailboxTool tool)
    {
        if (!await AllowLocal(tool.Id) || !tool.Current()) return;
        var client = tool.Store.Writing(tool.Account);
        string? person = null;
        string feedback = "";
        while (tool.Current())
        {
            var styles = (await client.State()).Styles;
            if (!tool.Current()) return;
            var rows = ToolList("Saved styles");
            for (int i = 0; i < styles.Length; i++) rows.Items.Add(ToolRow(Audience(styles[i]), Describe(styles[i]), i));
            rows.SelectedIndex = styles.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(styles, s => s.Recipient == person));
            var form = new ContentDialog { Title = "Writing style", PrimaryButtonText = "Choose sent messages…", CloseButtonText = "Done" };
            void Select() => form.SecondaryButtonText = rows.SelectedIndex < 0 ? "" : "Edit";
            Select();
            rows.SelectionChanged += (_, _) => Select();
            bool clear = false;
            var note = DialogNote();
            var intro = Column(6, Theme.Text(tool.Email, Theme.Strong),
                Theme.Text("Suggestions begin the way you do. Spoke keeps the greeting and spacing, not the messages.", Theme.Secondary));
            var footer = Column(8, note);
            if (styles.Length == 0) intro.Children.Add(Theme.Text("Nothing learned yet."));
            else footer.Children.Insert(0, Action("Clear style…", Do(() => { clear = true; form.Hide(); }), quiet: true));
            form.Content = ToolContent(intro, rows, footer);
            form.Opened += (_, _) =>
            {
                if (rows.SelectedItem != null) rows.ScrollIntoView(rows.SelectedItem);
                Say(note, feedback);
            };
            var result = await Show(form);
            if (!tool.Current()) return;
            feedback = "";
            if (clear)
            {
                if (!await Ask("Clear the writing style?",
                    $"This erases every greeting saved for {tool.Email}, and any suggestions waiting for review.", "Clear", safe: false)) continue;
                if (!tool.Current()) return;
                await client.Erase();
                feedback = "Writing style cleared.";
            }
            else
            {
                if (result == ContentDialogResult.None) return;
                var selected = styles.ElementAtOrDefault(rows.SelectedIndex);
                person = selected?.Recipient;
                WritingStyle? saved = null;
                if (result == ContentDialogResult.Primary) saved = await ChooseExamples(tool, client, styles);
                else if (selected != null) saved = await EditStyle(tool, client, selected);
                if (saved == null) continue;
                person = saved.Recipient;
                feedback = $"Saved for {saved.Recipient ?? "everyone"}.";
            }
            RenewPrepared(tool.Id);
        }
    }

    private async Task<WritingStyle?> EditStyle(MailboxTool tool, Mail.MailboxWriting client, WritingStyle style)
    {
        var greeting = new ComboBox
        {
            Header = "Greeting", ItemsSource = new[] { "None", "Hi,", "Hello,", "Hey," }, SelectedIndex = (int)style.Greeting,
            HorizontalAlignment = HorizontalAlignment.Stretch
        };
        var gap = new CheckBox { Content = "Blank line after the greeting", IsChecked = style.ParagraphBreak };
        void Select() => gap.IsEnabled = greeting.SelectedIndex > 0;
        greeting.SelectionChanged += (_, _) => Select();
        Select();
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = "Edit writing style", PrimaryButtonText = "Save", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary,
            Content = Column(8, ModelPage(Column(10, Theme.Text(tool.Email, Theme.Secondary), Theme.Text(Audience(style), Theme.Strong), greeting, gap,
                Theme.Text("Examples: " + style.Learned, Theme.Secondary))), note)
        };
        WritingStyle? saved = null;
        Accept(form, async () =>
        {
            saved = await client.Edit(style with { Greeting = (Greeting)greeting.SelectedIndex, ParagraphBreak = gap.IsChecked == true });
        }, problem => Say(note, StyleProblem(problem), InfoBarSeverity.Error));
        await Show(form);
        return saved;
    }

    // Shows what the engine would read of each message. Nothing is learned until the button that says so, which is the consent.
    private async Task<WritingStyle?> ChooseExamples(MailboxTool tool, Mail.MailboxWriting client, WritingStyle[] saved)
    {
        var examples = new List<WritingExample>();
        var loading = new QuerySlot();
        int next = 0;
        string? person = null;
        WritingStyle? learned = null;
        var rows = ToolList("Sent messages", multi: true);
        var count = Theme.Text("", "InkTextStyle");
        AutomationProperties.SetLiveSetting(count, AutomationLiveSetting.Polite);
        var audience = new ComboBox
        {
            Header = "Use for", ItemsSource = new[] { "Everyone" }, SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch
        };
        var replaces = Theme.Text("", Theme.Secondary);
        var note = DialogNote();
        var form = new ContentDialog { Title = "Choose sent messages", PrimaryButtonText = "Learn style", CloseButtonText = "Cancel" };
        Button older = null!;

        WritingExample[] Chosen() => [.. rows.SelectedItems.Cast<ListViewItem>().Select(row => examples[(int)row.Tag])];
        string? Whose() => audience.SelectedIndex == 1 ? person : null;
        void Warn() => SetNote(replaces, saved.Any(s => s.Recipient == Whose()) ? $"Replaces what is saved for {Whose() ?? "everyone"}." : "");

        void Update()
        {
            var chosen = Chosen();
            if (WritingExample.Together(chosen) is var together && together != person)
            {
                // A style for one person can only come from messages to that person alone. For others it starts with everyone again.
                person = together;
                audience.ItemsSource = person == null ? new[] { "Everyone" } : new[] { "Everyone", "Only " + person };
                audience.SelectedIndex = 0;
            }
            count.Text = chosen.Length > WritingExample.Most ? $"{chosen.Length} selected, {WritingExample.Most} at most"
                : $"{chosen.Length} of {examples.Count} selected";
            form.IsPrimaryButtonEnabled = chosen.Length is > 0 and <= WritingExample.Most;
            FrameworkElementAutomationPeer.FromElement(count)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }

        // Continues at the first of the rows that were added.
        async Task More(bool enter)
        {
            var source = loading.Start();
            try
            {
                var page = await client.Sent(next, source.Token);
                if (!loading.Active(source)) return;
                int first = examples.Count;
                // Whatever was sent meanwhile moves the rest down, so a message can come twice.
                foreach (var item in page.Items.Where(e => examples.All(known => known.Id != e.Id)))
                {
                    var text = Flat(item.Text);
                    rows.Items.Add(ToolRow(text.Length > 200 ? text[..200] + "…" : text, $"To {item.To} · {When(item.At)}", examples.Count));
                    examples.Add(item);
                }
                next = page.Next;
                Say(note, examples.Count == 0 ? "No sent messages on this device." : "");
                Update();
                if (enter && rows.Items.ElementAtOrDefault(first) is Control row)
                {
                    rows.ScrollIntoView(row);
                    rows.UpdateLayout();
                    row.Focus(FocusState.Programmatic);
                }
                older.Visibility = Shown(page.More);
            }
            catch (MailException e) when (loading.Active(source))
            {
                Say(note, e.Message, InfoBarSeverity.Error, Action("Try again", () => More(enter), quiet: true));
            }
            finally { loading.Finish(source); }
        }

        older = Action("Older messages", () => More(enter: true), quiet: true);
        rows.SelectionChanged += (_, _) => Update();
        audience.SelectionChanged += (_, _) => Warn();
        var intro = Column(6, Theme.Text(tool.Email, Theme.Strong),
            Theme.Text("Spoke reads the messages you choose on this device, without signatures and quoted text. It keeps only how they begin.",
                Theme.Secondary), count);
        var choices = Line(Action("Select all shown", Do(rows.SelectAll), quiet: true),
            Action("Clear selection", Do(rows.SelectedItems.Clear), quiet: true), older);
        form.Content = ToolContent(intro, rows, Column(8, choices, audience, replaces, note));
        Accept(form, async () => { learned = await client.Learn(Chosen(), Whose(), consent: true); },
            problem => Say(note, StyleProblem(problem), InfoBarSeverity.Error));
        Update();
        Warn();
        await More(enter: false);
        if (!tool.Current()) return null;
        await Show(form);
        loading.Cancel();
        return learned;
    }

    private async Task ShowPreparedReplies(MailboxTool tool)
    {
        if (!await AllowLocal(tool.Id) || !tool.Current()) return;
        var client = tool.Store.Writing(tool.Account);
        var now = await client.State();
        if (!tool.Current()) return;
        int most = now.Rules.DailyLimit > 0 ? now.Rules.DailyLimit : 10;
        int[] limits = [.. new[] { 5, 10, 20, 50, 100, most }.Distinct().Order()];
        var prepare = new CheckBox { Content = "Prepare replies", IsChecked = now.Rules.Enabled };
        var pause = new CheckBox { Content = "Pause", IsChecked = now.Rules.Paused };
        var limit = new ComboBox
        {
            Header = "Daily limit", ItemsSource = limits.Select(n => n.ToString()).ToArray(), SelectedIndex = Array.IndexOf(limits, most)
        };
        var excluded = Input("Excluded senders, one address or domain per line", lines: true);
        (excluded.Text, excluded.IsSpellCheckEnabled) = (string.Join('\n', now.Rules.ExcludedSenders), false);
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = "Prepared replies", PrimaryButtonText = "Save", CloseButtonText = "Cancel",
            Content = Column(8, ModelPage(Column(10, Theme.Text(tool.Email, Theme.Strong),
                Theme.Text("When you reply to a message that asks for something, a short answer waits above the text. " +
                    "It is made on this device and used only after your review."), prepare, pause, limit,
                Theme.Text($"{now.Used} prepared today. The count starts over at {now.Resets.ToLocalTime():t}.", Theme.Secondary), excluded)), note)
        };
        var next = now.Rules;
        Accept(form, () =>
        {
            next = new(prepare.IsChecked == true, pause.IsChecked == true, limits[limit.SelectedIndex], PreparedRules.Entries(excluded.Text));
            return client.Configure(next);
        }, problem =>
        {
            bool list = problem is MailException { Code: "invalid" };
            Say(note, !list ? Explain(problem) : next.Unreadable is string entry ? $"“{entry}” isn’t an address or a domain."
                : "Exclude up to 500 senders.", InfoBarSeverity.Error);
            if (list) excluded.Focus(FocusState.Programmatic);
        });
        if (await Show(form) != ContentDialogResult.Primary || !tool.Current()) return;
        Notify(!next.Enabled ? "Prepared replies are off." : next.Paused ? "Prepared replies are paused." : "Prepared replies are on.");
        RenewPrepared(tool.Id);
    }

    // What an open reply of this mailbox shows can be different now.
    private void RenewPrepared(string accountId)
    {
        if (composer?.Account.Id == accountId && prepareAgain is Func<Task> ask) _ = Run(ask);
    }

    // New mail overtakes a prepared reply, or is the first that asks for one.
    private void RenewPrepared(Changes changes)
    {
        if (composer is Editing open && open.Session.Current.ThreadId is string thread &&
            changes.AffectsMessages(new ThreadKey(open.Account.Id, thread))) RenewPrepared(open.Account.Id);
    }

    // The reply that is ready for the message being answered, above the fields. Writing never waits for it, it leaves the focus where it is,
    // and nothing of it gets into the draft without a review.
    private Task OfferPrepared(Editing open)
    {
        prepareAgain = null;
        if (open.Session.Current.ThreadId == null) return Task.CompletedTask;
        PreparedReply? ready = null;
        var bar = DialogNote();
        bar.Title = "Prepared reply";

        void Put(PreparedReply? next)
        {
            // Showing the same words again would make a screen reader repeat them.
            bool same = next != null && bar.IsOpen && ready?.Message == next.Message;
            ready = next;
            if (same) return;
            bool inside = HasFocus(bar);
            Say(bar, next?.Message ?? "");
            if (inside && next == null) Enter(open.Body);
        }

        async Task Fetch()
        {
            if (composer != open) return;
            var source = prepared.Start();
            // This event comes late. By then the question can belong to an editor that was opened since.
            void Stop(object sender, RoutedEventArgs e) { if (prepared.Active(source)) prepared.Cancel(); }
            open.Pane.Unloaded += Stop;
            try
            {
                PreparedReply? next = null;
                try { next = await mail.Writing(open.Account).Offer(open.Session, source.Token); }
                catch (MailException) { }
                if (composer == open && prepared.Active(source)) Put(next);
            }
            finally
            {
                open.Pane.Unloaded -= Stop;
                prepared.Finish(source);
            }
        }

        // The draft can have a new revision by now, and the conversation a new message. The engine counts a reply only once.
        async Task Examine()
        {
            await Fetch();
            if (composer != open) return;
            if (ready is not PreparedReply reply) { Stale(); return; }
            var source = suggestions.Start();
            try
            {
                var outcome = await ReviewText(open, reply.Proposal, source.Token, preparedReply: true);
                if (outcome == Reviewed.Kept) return;
                Put(null);
                if (outcome == Reviewed.Stale) Stale();
            }
            finally { suggestions.Finish(source); }
        }

        // The engine does not offer a reply to this message again.
        async Task Dismiss()
        {
            if (ready is not PreparedReply reply) return;
            prepared.Cancel();
            Put(null);
            await open.Session.Reject(reply.Proposal);
        }

        var actions = Line(Action("Review", "Review the prepared reply", Examine), Action("Dismiss", "Dismiss the prepared reply", Dismiss));
        actions.Margin = new(0, 0, 16, 12);
        bar.Content = actions;
        // A row of its own after the toolbar and before the fields, on screen and for the Tab key.
        foreach (var item in open.Layout.Children.OfType<FrameworkElement>())
            if (Grid.GetRow(item) > 1) Grid.SetRow(item, Grid.GetRow(item) + 1);
        open.Layout.RowDefinitions.Insert(2, new() { Height = GridLength.Auto });
        Grid.SetRow(bar, 2);
        open.Layout.Children.Insert(open.Layout.Children.IndexOf(open.ModelProgress) + 1, bar);

        // Whoever starts to write or changes the recipients answers without it. Subject, files and times make no difference.
        open.Session.Changed += () =>
        {
            if (ready == null) return;
            Draft offered = ready.Proposal.Original, now = open.Session.Current;
            if ((offered.To, offered.Cc, offered.Bcc, offered.Body) != (now.To, now.Cc, now.Bcc, now.Body)) Put(null);
        };
        prepareAgain = Fetch;
        return Fetch();
    }

    private static string WarningLine(ModelWarning warning)
    {
        var detail = warning.Kind switch
        {
            "amount" => "amount", "attachment" => "attachment", "commitment" => "commitment",
            "link" => "link or address", "placeholder" => "placeholder",
            "originalDetail" => "original detail", _ => "detail"
        };
        return $"Check {detail} · {warning.Text}";
    }

    // The one way a suggestion gets into a draft. Both the draft and the conversation are checked before the review and when it is accepted.
    private async Task<Reviewed> ReviewText(Editing open, Proposal proposal, CancellationToken ct, bool preparedReply = false)
    {
        if (composer != open || !await open.Session.IsCurrent(proposal, ct)) return Reviewed.Stale;
        var text = Input("Suggested message", lines: true);
        text.Text = proposal.Message;
        text.MaxHeight = 220;
        var items = new List<UIElement> { text };
        if (proposal.Retained is { Length: > 0 } retained)
            items.Add(Column(4, Theme.Text("Retained text", Theme.Strong), ModelText(retained)));
        items.Add(Column(4, Theme.Text("Current message", Theme.Strong),
            ModelText(proposal.Original.Body.Length == 0 ? "(Empty)" : proposal.Original.Body)));

        // Keep warnings above the buttons while the editor and source messages scroll independently.
        var page = ReviewContent(Review.Sources(proposal.Result, proposal.Thread), [.. items]);
        var note = DialogNote();
        var layout = new Grid { MinWidth = DialogWidth, MaxHeight = Math.Clamp(root.ActualHeight - 260, 160, 540) };
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        var warnings = new ScrollViewer { Content = note, MaxHeight = layout.MaxHeight * .4 };
        Grid.SetRow(warnings, 1);
        layout.Children.Add(page);
        layout.Children.Add(warnings);
        var form = new ContentDialog
        {
            Title = "Review the suggestion", Content = layout, PrimaryButtonText = "Replace message",
            CloseButtonText = "Keep current", DefaultButton = ContentDialogButton.Close, IsPrimaryButtonEnabled = false
        };
        await Dispatched();
        if (composer != open || ct.IsCancellationRequested) return Reviewed.Stale;
        string Message() => text.Text.Replace("\r\n", "\n").Replace('\r', '\n');
        var offered = Message();
        var checks = new QuerySlot();
        string? reviewed = null;
        async Task Check()
        {
            checks.Cancel();
            form.IsPrimaryButtonEnabled = false;
            reviewed = null;
            var message = Message();
            if (string.IsNullOrWhiteSpace(message) || Proposal.TooLong(message))
            {
                Say(note, "Enter a message of up to 16,384 characters.", InfoBarSeverity.Warning);
                return;
            }
            var source = checks.Start();
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, source.Token);
            try
            {
                var found = proposal.Result.Warnings;
                // Prepared replies were made without the draft, so the attachment check may have changed.
                if (found != null && (message != offered || preparedReply))
                {
                    if (note.Message != "Checking message…") Say(note, "Checking message…");
                    if (message != offered) await Task.Delay(250, linked.Token);
                    found = await open.Session.SuggestionWarnings(proposal, message, linked.Token);
                }
                if (!checks.Active(source) || linked.IsCancellationRequested || composer != open || Message() != message) return;
                Say(note, string.Join("\n", (found ?? []).Select(WarningLine)), InfoBarSeverity.Warning);
                reviewed = message;
                form.IsPrimaryButtonEnabled = true;
            }
            catch (OperationCanceledException) { }
            catch (Exception problem)
            {
                if (!checks.Active(source) || linked.IsCancellationRequested) return;
                Say(note, problem is MailException { Code: "changed" or "conflict" or "wrongAccount" or "unavailable" }
                    ? "This suggestion is out of date. Keep the current message and ask for a new suggestion."
                    : Explain(problem), InfoBarSeverity.Error);
            }
            finally { checks.Finish(source); }
        }

        async void Changed(object sender, TextChangedEventArgs args) => await Check();
        text.TextChanged += Changed;
        form.PrimaryButtonClick += (_, e) =>
        {
            // A click can arrive before TextChanged, even though the control already holds the new value.
            e.Cancel = reviewed != Message() || ct.IsCancellationRequested || composer != open;
            if (!e.Cancel) form.IsPrimaryButtonEnabled = false;
        };
        _ = Check();
        ContentDialogResult choice;
        try { choice = await Show(form); }
        finally
        {
            text.TextChanged -= Changed;
            checks.Cancel();
        }
        if (choice != ContentDialogResult.Primary || composer != open || reviewed != Message()) return Reviewed.Kept;
        var edited = reviewed == offered ? null : reviewed;
        if (!await open.Session.Apply(proposal, edited, ct)) return Reviewed.Stale;
        OfferText(open, proposal.Original.Body);
        open.Body.Focus(FocusState.Programmatic);
        return Reviewed.Used;
    }
}
