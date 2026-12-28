using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// Read receipts and tracked images in mail that goes out. Remote images in received mail stay blocked whatever is chosen here.
internal sealed partial class Workspace
{
    private const string LoadLimits = "A load doesn’t show who opened the message or whether it was read. " +
        "Blocked or cached images, scanners and mail privacy proxies change the result.";
    private readonly QuerySlot images = new();

    private static string OnOff(bool on) => on ? "on" : "off";

    private async Task<Grid> TrackingSetting(Account account)
    {
        string summary;
        try
        {
            var now = await mail.Tracking(account).Status();
            summary = $"Receipt requests {OnOff(now.Receipt)} · " + (account.Sample ? $"Sample opens {OnOff(now.Pixel)}"
                : now.Origin == null ? "No image service" : $"Tracked images {OnOff(now.Pixel)}\n{now.Origin}");
        }
        catch (MailException) { summary = "Unavailable"; }
        var title = account.Sample ? "Sample opens and read receipts" : "Image loads and read receipts";
        return Setting(title, summary, Action("Manage", "Manage " + title.ToLowerInvariant() + " for " + account.Email, async () =>
        {
            await OpenTool(ShowTracking, account);
            if (!closing && !MailShown && accounts.Contains(account)) await ShowSettings();
        }));
    }

    private async Task ShowTracking(MailboxTool tool)
    {
        var client = tool.Store.Tracking(tool.Account);
        var saved = await client.Status();
        if (tool.Account.Sample)
        {
            await ShowSampleTracking(tool, client, saved);
            return;
        }
        bool history = saved.Origin != null || (await client.Events()).Items.Length > 0;
        bool activityEnabled = false;
        try { activityEnabled = (await tool.Store.OpenActivity(tool.Id, statusOnly: true)).Enabled; }
        catch (MailException) { }
        if (!tool.Current()) return;

        var receipt = new CheckBox { Content = "Ask for a read receipt", IsChecked = saved.Receipt };
        var address = Input("Image service address (optional)");
        (address.Text, address.PlaceholderText, address.IsSpellCheckEnabled) = (saved.Origin ?? "", "https://", false);
        var selection = new TrackingSelection(saved);
        var image = new CheckBox { Content = "Add a tracked image by default" };
        var limits = Theme.Text(LoadLimits, Theme.Secondary);
        void UpdateImage()
        {
            selection.EditAddress(address.Text);
            image.IsChecked = selection.Pixel;
            image.IsEnabled = selection.Origin != null;
            image.Visibility = limits.Visibility = Shown(!string.IsNullOrWhiteSpace(address.Text));
        }
        address.TextChanged += (_, _) => UpdateImage();
        image.Checked += (_, _) => selection.ChooseImage(true);
        image.Unchecked += (_, _) => selection.ChooseImage(false);
        UpdateImage();
        var note = DialogNote();
        bool showRecent = false;
        var options = Column(10, Theme.Text(tool.Email, Theme.Strong),
            Theme.Text("These defaults apply to drafts without their own choices."),
            receipt, Theme.Text("Recipients can decline. Receipt requests don’t need an image service.", Theme.Secondary),
            address, Theme.Text("Use a service you trust. Clear the address to remove it.", Theme.Secondary),
            image, limits);
        var form = new ContentDialog
        {
            Title = "Image loads and read receipts", PrimaryButtonText = "Save", SecondaryButtonText = history ? "Tracked images…" : "", CloseButtonText = "Cancel",
            Content = Column(8, ModelPage(options), note)
        };
        if (activityEnabled)
            options.Children.Add(Action("Recent opens", Do(() => { showRecent = true; form.Hide(); }), quiet: true));
        var next = saved;
        Accept(form, async () =>
        {
            next = selection.Settings(address.Text, receipt.IsChecked == true);
            // Another service, or none, has a confirmation of its own.
            if (next.Origin == saved.Origin) await client.Configure(next, confirmed: true);
        }, problem =>
        {
            Say(note, Explain(problem), InfoBarSeverity.Error);
            if (problem is MailException { Code: "trackingAddress" }) address.Focus(FocusState.Programmatic);
        });
        while (tool.Current())
        {
            var result = await Show(form);
            if (showRecent && tool.Current()) { await ShowRecentOpens(tool.Account); return; }
            if (result == ContentDialogResult.None || !tool.Current()) return;
            if (result == ContentDialogResult.Secondary) { await ShowImages(tool); continue; }
            if (next.Origin != saved.Origin && !await ConfirmService(tool, client, saved, next)) continue;
            ResetOpenActivity();
            RefreshOpenActivityScope();
            // A draft that is open meanwhile shows its problems itself.
            if (composer is Editing open && open.Account.Id == tool.Id)
                try { await open.Session.Tracking.Reload(); }
                catch (MailException) { }
            Notify(next.DefaultSummary());
            return;
        }
    }

    private async Task ShowSampleTracking(MailboxTool tool, Mail.MailboxTracking client, TrackingSettings saved)
    {
        if (!tool.Current()) return;
        var opens = new CheckBox { Content = "Show sample opens", IsChecked = saved.Pixel };
        var receipt = new CheckBox { Content = "Ask for a read receipt", IsChecked = saved.Receipt };
        var note = DialogNote();
        bool showRecent = false;
        var options = Column(10, Theme.Text(tool.Email, Theme.Strong), opens,
            Theme.Text("Sample activity stays on this device.", Theme.Secondary), receipt);
        var form = new ContentDialog
        {
            Title = "Sample opens and read receipts", PrimaryButtonText = "Save", CloseButtonText = "Cancel",
            Content = Column(8, ModelPage(options), note)
        };
        if (saved.Pixel)
            options.Children.Add(Action("Recent opens", Do(() => { showRecent = true; form.Hide(); }), quiet: true));
        Accept(form, () => client.Configure(saved.SampleOpens(opens.IsChecked == true) with { Receipt = receipt.IsChecked == true },
            confirmed: true), problem => Say(note, Explain(problem), InfoBarSeverity.Error));
        var result = await Show(form);
        if (!tool.Current()) return;
        if (showRecent) { await ShowRecentOpens(tool.Account); return; }
        if (result != ContentDialogResult.Primary) return;
        ResetOpenActivity();
        RefreshOpenActivityScope();
        if (composer is Editing open && open.Account.Id == tool.Id)
            try { await open.Session.Tracking.Reload(); }
            catch (MailException) { }
        Notify("Sample settings saved.");
    }

    // The only place that accepts a service. It shows the address as it will be stored, and Enter does not agree to it.
    private async Task<bool> ConfirmService(MailboxTool tool, Mail.MailboxTracking client, TrackingSettings saved, TrackingSettings next)
    {
        var named = ModelText(next.Origin ?? saved.Origin!);
        named.Style = Theme.Get<Style>(Theme.Strong);
        var body = Column(10, Theme.Text(tool.Email), named);
        void Add(string text) => body.Children.Add(Theme.Text(text));
        Add(next.DefaultSummary());
        if (next.Origin != null)
        {
            Add("When you send a tracked image, Spoke registers it here. The service sees the time and IP address of registration and each load. " +
                "Spoke sends no account details, message text or recipient address to the service.");
            Add(LoadLimits);
        }
        if (saved.Origin == null)
            Add("Messages in the Outbox and drafts with their own choices keep their settings.");
        else
        {
            Add("Messages in the Outbox and drafts with their own choices will send without a tracked image. Their receipt settings won’t change.");
            Add($"Images already sent through {saved.Origin} stay active until you revoke them under Tracked images or they expire within 14 days.");
        }
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = next.Origin != null ? "Use this image service?" : "Remove this image service?", Content = Column(8, ModelPage(body), note),
            PrimaryButtonText = next.Origin != null ? "Use service" : "Remove service", CloseButtonText = "Back", DefaultButton = ContentDialogButton.Close
        };
        Accept(form, () => client.Configure(next, confirmed: true), problem => Say(note, Explain(problem), InfoBarSeverity.Error));
        return await Show(form) == ContentDialogResult.Primary;
    }

    // Results as this device knows them. Only Check now and Revoke ask the service, once each.
    private async Task ShowImages(MailboxTool tool)
    {
        var history = new ImageHistory(tool.Store.Tracking(tool.Account));
        await history.Load();
        string? current = null;
        string feedback = "";
        while (tool.Current())
        {
            ImageEvent? doomed = null;
            bool busy = false;
            var rows = ToolList("Tracked images");
            var note = DialogNote();
            var window = new ContentDialog { Title = "Tracked images", CloseButtonText = "Done" };
            Button check = null!, revoke = null!, more = null!;
            ImageEvent? Chosen() => history.Items.ElementAtOrDefault(rows.SelectedIndex);

            void Select()
            {
                var item = Chosen();
                current = item?.EventId ?? current;
                (check.IsEnabled, revoke.IsEnabled) = (item?.Checkable(Now) == true, item?.Revocable == true);
            }

            void Fill(bool enter = false)
            {
                var keep = current;
                bool inside = HasFocus(rows);
                rows.Items.Clear();
                foreach (var (item, index) in history.Items.Select((e, i) => (e, i)))
                    rows.Items.Add(ToolRow(Named(item.Subject), string.Join(" · ", new[]
                    {
                        When(item.CreatedAt), item.Result(When), item.Live(Now) ? "expires " + When(item.ExpiresAt) : null,
                        history.Old(item) ? "last request failed, so this result is old" : null
                    }.OfType<string>()), index));
                rows.SelectedIndex = history.Items.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(history.Items, e => e.EventId == keep));
                Select();
                if ((inside || enter) && rows.SelectedItem is Control row)
                {
                    rows.ScrollIntoView(row);
                    rows.UpdateLayout();
                    row.Focus(FocusState.Programmatic);
                }
                more.Visibility = Shown(history.More);
            }

            async Task Check(ImageEvent? seen)
            {
                if (busy || seen == null) return;
                busy = true;
                var source = images.Start();
                Say(note, $"Asking {seen.Origin} once…");
                try
                {
                    var latest = await history.Check(seen, source.Token);
                    if (!images.Active(source)) return;
                    Fill();
                    Say(note, $"{Named(latest.Subject)}: {latest.Result(When)}.");
                }
                catch (MailException e) when (images.Active(source))
                {
                    Fill();
                    Say(note, e.Message, InfoBarSeverity.Error, e.Code == "imageGone" ? null : Action("Try again", () => Check(seen), quiet: true));
                }
                // The dialog closed. The list shows what was stored the next time it opens.
                catch (Exception) when (!images.Active(source)) { }
                finally
                {
                    images.Finish(source);
                    busy = false;
                }
            }

            // Continues at the first of the rows that were added.
            async Task More()
            {
                int before = history.Items.Length;
                try
                {
                    await history.LoadMore();
                    current = history.Items.ElementAtOrDefault(before)?.EventId ?? current;
                    Fill(enter: true);
                    if (!busy) Say(note, "");
                }
                catch (MailException e) { Say(note, e.Message, InfoBarSeverity.Error, Action("Try again", More, quiet: true)); }
            }

            check = Action("Check now", () => Check(Chosen()));
            revoke = Action("Revoke…", Do(() => { doomed = Chosen(); window.Hide(); }));
            more = Action("Load more", More, quiet: true);
            rows.SelectionChanged += (_, _) => Select();
            var intro = Column(6, Theme.Text(tool.Email, Theme.Strong),
                Theme.Text("Images of the last 14 days, newest first, with the time of their first load. " + LoadLimits, Theme.Secondary));
            var footer = Column(8, note);
            if (history.Items.Length > 0) footer.Children.Insert(0, Line(check, revoke, more));
            else intro.Children.Add(Theme.Text(tool.Account.Sample ? "No tracked images. Sample mail never contacts an image service." : "No tracked images."));
            window.Content = ToolContent(intro, rows, footer);
            Fill();
            if (feedback.Length > 0) Say(note, feedback);
            window.Opened += (_, _) => { if (rows.SelectedItem != null) rows.ScrollIntoView(rows.SelectedItem); };

            await Show(window);
            images.Cancel();
            if (doomed == null || !tool.Current()) return;
            feedback = await RevokeImage(history, doomed) ? $"{Named(doomed.Subject)}: the service confirmed the deletion." : "";
        }
    }

    private async Task<bool> RevokeImage(ImageHistory history, ImageEvent item)
    {
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = "Revoke this tracked image?", PrimaryButtonText = "Revoke", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close,
            Content = Column(10, Theme.Text(Named(item.Subject), Theme.Strong),
                Theme.Text($"Spoke asks {item.Origin} to delete its record of this image, including the time of the first load. Later loads aren’t recorded. " +
                    (item.State is "reserved" or "unavailable" ? "If the message is sent again, it goes out without an image. " : "") +
                    "This doesn’t recall the message and can’t be undone."), note)
        };
        Accept(form, () => history.Revoke(item), problem => Say(note, Explain(problem), InfoBarSeverity.Error));
        return await Show(form) == ContentDialogResult.Primary;
    }

    // Null if that cannot be read.
    private async Task<int?> LiveImages(Account account)
    {
        try { return (await mail.Tracking(account).Events(int.MaxValue)).Items.Count(e => e.Live(Now)); }
        catch (MailException) { return null; }
    }

    // The choices of one draft, below its text. They stay out of the way until the mailbox has a service, the draft asks for a receipt
    // or the menu opens them.
    private (StackPanel Row, Action Open) DraftChoices(DraftTracking tracking)
    {
        CheckBox receipt = new() { Content = "Ask for a read receipt" }, image = new() { Content = "Add a tracked image" };
        var note = Theme.Text("", Theme.Secondary);
        AutomationProperties.SetLiveSetting(note, AutomationLiveSetting.Polite);
        bool opened = false;

        // The row itself says what went wrong.
        async Task Try(Func<Task> work)
        {
            try { await work(); }
            catch (MailException) { }
        }
        var again = Action("Try again", () => Try(tracking.Unsaved ? tracking.Flush : tracking.Load), quiet: true);
        var row = Column(4, Line(receipt, image), note, again);

        void Render()
        {
            var now = tracking.Current;
            bool stuck = tracking.Problem != null && (tracking.Unsaved || now == null);
            row.Visibility = Shown(opened || tracking.Problem != null || now is { Origin: not null } or { Receipt: true });
            receipt.IsEnabled = image.IsEnabled = now != null;
            (receipt.IsChecked, image.IsChecked) = (now?.Receipt == true, now?.Pixel == true);
            image.Content = now?.Sample == true ? "Show sample opens" : "Add a tracked image";
            image.Visibility = Shown(now?.Origin != null);
            again.Visibility = Shown(stuck);
            var text = string.Join(' ', new[]
            {
                tracking.Problem?.Message,
                tracking.Unsaved && stuck ? "The message can’t be sent before that." : null,
                now is { Receipt: true } ? "Recipients can decline the receipt." : null,
                now is { Pixel: true, Sample: true } ? "Sample activity stays on this device."
                    : now is { Pixel: true } ? $"The image comes from {now.Origin}. {LoadLimits}" : null,
                opened && now is { Origin: null, Sample: true } ? "Turn on Show sample opens in Settings."
                    : opened && now is { Origin: null } ? "Tracked images need an image service. You can add one for this mailbox in Settings." : null
            }.OfType<string>());
            if (note.Text != text || text.Length == 0) SetNote(note, text);
        }

        // Each box answers only for itself and only to a difference, so showing the stored choices never counts as making one.
        void Connect(CheckBox box, Func<TrackingSettings, bool> get, Func<bool, Task> choose)
        {
            async void Toggled(object sender, RoutedEventArgs e)
            {
                bool on = box.IsChecked == true;
                if (tracking.Current is TrackingSettings now && get(now) != on) await Run(() => Try(() => choose(on)));
            }
            box.Checked += Toggled;
            box.Unchecked += Toggled;
        }
        Connect(receipt, s => s.Receipt, on => tracking.Choose(receipt: on));
        Connect(image, s => s.Pixel, on => tracking.Choose(pixel: on));
        tracking.Changed += Render;
        Render();
        return (row, () =>
        {
            opened = true;
            Render();
            Enter(receipt.IsEnabled ? receipt : again);
        });
    }

    // What the confirmation says besides the recipients and files.
    private static IEnumerable<string> Requests(TrackingSettings? asks)
    {
        if (asks == null) yield return new MailException("trackingUnknown").Message;
        if (asks?.Receipt == true) yield return asks.Pixel || asks.Sample ? "Asks for a read receipt" : "Asks for a read receipt without a tracked image";
        if (asks is { Pixel: true, Sample: true }) yield return "Shows sample opens";
        else if (asks?.Pixel == true) yield return "Adds a tracked image from " + asks.Origin;
    }
}
