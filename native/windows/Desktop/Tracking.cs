using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// Read receipts, tracked images and the “Sent with Spoke” link in mail that goes out.
// Remote images in received mail stay blocked whatever is chosen here.
internal sealed partial class Workspace
{
    private const string LoadLimits = "A load doesn’t show who opened the message or whether it was read. " +
        "Blocked or cached images, scanners and mail privacy proxies change the result.";
    private const string FooterNote = "Links to spoke.alvinhua.ng without a tracking ID. " +
        "Queued mail and drafts with a custom footer setting keep it.";
    private readonly QuerySlot images = new();

    private static string OnOff(bool on) => on ? "on" : "off";

    private async Task<Grid> TrackingSetting(Account account)
    {
        string summary;
        try
        {
            var now = await mail.Tracking(account).Status();
            summary = $"Receipt requests {OnOff(now.Receipt)} · " + (account.Sample ? $"Sample opens {OnOff(now.Pixel)}"
                : now.Origin == null ? "No image service" : $"Tracked images {OnOff(now.Pixel)}\n{now.Origin}") +
                $"\nSent with Spoke {OnOff(now.SpokeFooter)}";
        }
        catch (MailException) { summary = "Unavailable"; }
        const string title = "Delivery options";
        return Setting(title, summary, Action("Manage", "Manage " + title.ToLowerInvariant() + " for " + account.Email, async () =>
        {
            await OpenTool(ShowTracking, account);
            if (!closing && !MailShown && accounts.Contains(account)) await ShowSettings();
        }));
    }

    private async Task ShowTracking(MailboxTool tool)
    {
        var client = tool.Store.Tracking(tool.Account);
        var (saved, offersSpoke) = await client.Options();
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
        var footer = new CheckBox { Content = "Add “Sent with Spoke” by default", IsChecked = saved.SpokeFooter };
        var address = Input("Image service address (optional)");
        (address.Text, address.PlaceholderText, address.IsSpellCheckEnabled) = (saved.Origin ?? "", "https://", false);
        var selection = new TrackingSelection(saved, offersSpoke);
        var image = new CheckBox { Content = "Add a tracked image by default" };
        var limits = Theme.Text(LoadLimits, Theme.Secondary);
        // Only fills in the address. Saving it asks for confirmation like any other service.
        var change = Action("", Do(() =>
        {
            address.Text = selection.Switch(address.Text);
            address.Focus(FocusState.Programmatic);
        }));
        void UpdateImage()
        {
            selection.EditAddress(address.Text);
            change.Content = selection.SwitchLabel;
            change.Visibility = Shown(selection.SwitchLabel != null);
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
            address, change, Theme.Text("Use a service you trust. Clear the address to remove it.", Theme.Secondary),
            image, limits, footer, Theme.Text(FooterNote, Theme.Secondary));
        var form = new ContentDialog
        {
            Title = "Delivery options", PrimaryButtonText = "Save", SecondaryButtonText = history ? "Tracked images…" : "", CloseButtonText = "Cancel",
            Content = Column(8, ModelPage(options), note)
        };
        if (activityEnabled)
            options.Children.Add(Action("Recent opens", Do(() => { showRecent = true; form.Hide(); }), quiet: true));
        var next = saved;
        Accept(form, async () =>
        {
            next = selection.Settings(address.Text, receipt.IsChecked == true) with { SpokeFooter = footer.IsChecked == true };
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
            Notify(next.DefaultSummary() + " " + next.FooterSummary());
            return;
        }
    }

    private async Task ShowSampleTracking(MailboxTool tool, Mail.MailboxTracking client, TrackingSettings saved)
    {
        if (!tool.Current()) return;
        var opens = new CheckBox { Content = "Show sample opens", IsChecked = saved.Pixel };
        var receipt = new CheckBox { Content = "Ask for a read receipt", IsChecked = saved.Receipt };
        var footer = new CheckBox { Content = "Add “Sent with Spoke” by default", IsChecked = saved.SpokeFooter };
        var note = DialogNote();
        bool showRecent = false;
        var options = Column(10, Theme.Text(tool.Email, Theme.Strong), opens,
            Theme.Text("Sample activity stays on this device.", Theme.Secondary), receipt,
            footer, Theme.Text(FooterNote, Theme.Secondary));
        var form = new ContentDialog
        {
            Title = "Delivery options", PrimaryButtonText = "Save", CloseButtonText = "Cancel",
            Content = Column(8, ModelPage(options), note)
        };
        if (saved.Pixel)
            options.Children.Add(Action("Recent opens", Do(() => { showRecent = true; form.Hide(); }), quiet: true));
        Accept(form, () => client.Configure(saved.SampleOpens(opens.IsChecked == true) with
            { Receipt = receipt.IsChecked == true, SpokeFooter = footer.IsChecked == true }, confirmed: true), problem => Say(note, Explain(problem), InfoBarSeverity.Error));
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
        if (next.SpokeFooter != saved.SpokeFooter) Add(next.FooterSummary());
        if (next.Origin != null)
        {
            Add(next.ServiceDisclosure());
            Add(LoadLimits);
        }
        if (saved.Origin == null)
            Add("Messages in the Outbox and drafts with their own choices keep their settings.");
        else
        {
            Add("Messages in the Outbox and drafts with their own choices will send without a tracked image. Their receipt settings won’t change.");
            Add($"Existing links through {saved.Origin} stay active until they expire. To stop one sooner, open Tracked images.");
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

    private static string ImageLabel(ImageEvent item) => item.Label(Named(item.Subject), When);

    // Results as this device knows them. Only Check now and Revoke ask the service, once each.
    private async Task ShowImages(MailboxTool tool)
    {
        var history = new ImageHistory(tool.Store.Tracking(tool.Account));
        await history.Load();
        string feedback = "";
        while (tool.Current())
        {
            ImageEvent? doomed = null;
            bool busy = false, filling = false, loading = false, closed = false;
            var rows = ToolList("Tracked images");
            ImageEvent[] displayed = [];
            var note = DialogNote();
            var window = new ContentDialog { Title = "Tracked images", CloseButtonText = "Done" };
            Button check = null!, revoke = null!, more = null!;
            // Keep button actions tied to the copy on screen even if a late check replaces Items.
            ImageEvent? Chosen() => displayed.ElementAtOrDefault(rows.SelectedIndex);

            void Describe(Button button, string action, ImageEvent? item)
            {
                AutomationProperties.SetName(button, item?.ActionName(action) ?? action);
                AutomationProperties.SetHelpText(button, item == null ? "" : $"{Named(item.Subject)} · {item.Added(When)}");
            }

            void Select()
            {
                if (filling) return;
                var item = Chosen();
                if (item != null) history.Selected = item;
                (check.IsEnabled, revoke.IsEnabled) = (item?.Checkable(Now) == true, item?.Revocable == true);
                Describe(check, "Check now", item);
                string action = (item?.StopAction ?? "Stop tracking") + "…";
                revoke.Content = action;
                Describe(revoke, action, item);
            }

            void Fill(bool enter = false)
            {
                var keep = history.Selected;
                bool inside = HasFocus(rows), acting = HasFocus(check) || HasFocus(revoke);
                // The buttons keep their state, and so the focus, while the rows are replaced.
                filling = true;
                rows.Items.Clear();
                displayed = history.Items;
                foreach (var (item, index) in displayed.Select((e, i) => (e, i)))
                    rows.Items.Add(ToolRow(Named(item.Subject), string.Join(" · ", new[]
                    {
                        item.Audience,
                        item.Added(When), item.Result(When), item.Live(Now) ? "Expires " + When(item.ExpiresAt) : null,
                        history.Old(item) ? "last request failed, so this result is old" : null
                    }.OfType<string>()), index));
                rows.SelectedIndex = history.Position(keep);
                filling = false;
                Select();
                if ((inside || enter) && rows.SelectedItem is Control row)
                {
                    rows.ScrollIntoView(row);
                    rows.UpdateLayout();
                    row.Focus(FocusState.Programmatic);
                }
                // The selected image is gone. The next one has to be chosen.
                else if ((inside || acting) && rows.SelectedItem == null) rows.Focus(FocusState.Programmatic);
                more.Visibility = Shown(history.More);
            }

            async Task Check(ImageEvent? seen)
            {
                if (busy || seen == null) return;
                busy = true;
                var source = images.Start();
                Say(note, $"{ImageLabel(seen)}: asking {seen.Origin} once…");
                try
                {
                    var latest = await history.Check(seen, source.Token);
                    if (!images.Active(source)) return;
                    Fill();
                    Say(note, $"{ImageLabel(latest)}: {latest.Result(When)}.");
                }
                catch (MailException e) when (images.Active(source))
                {
                    Fill();
                    Button? again = e.Code is "imageGone" or "imageChanged" || history.Current(seen)?.Checkable(Now) != true
                        ? null : Action("Try again", () => Check(seen), quiet: true);
                    if (again != null) Describe(again, "Try again", seen);
                    Say(note, $"{ImageLabel(seen)}: {e.Message}", InfoBarSeverity.Error, again);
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
                if (loading) return;
                loading = true;
                var before = history.Selected;
                var tail = displayed.LastOrDefault();
                try
                {
                    await history.LoadMore();
                    if (closed || !tool.Current()) return;
                    bool advance = history.ContinueAfter(before, tail);
                    Fill(enter: advance);
                    if (!busy) Say(note, "");
                }
                catch (MailException e)
                {
                    if (closed || !tool.Current()) return;
                    Fill();
                    Say(note, e.Message, InfoBarSeverity.Error, Action("Try again", More, quiet: true));
                }
                finally { loading = false; }
            }

            void HistoryChanged()
            {
                // Check and More redraw when they finish and manage their own focus.
                if (!busy && !loading && tool.Current()) Fill();
            }

            check = Action("Check now", () => Check(Chosen()));
            revoke = Action("Stop tracking…", Do(() => { doomed = Chosen(); window.Hide(); }));
            more = Action("Load more", More, quiet: true);
            rows.SelectionChanged += (_, _) => Select();
            var intro = Column(6, Theme.Text(tool.Email, Theme.Strong),
                Theme.Text("Images that haven’t expired, newest first, with the time of their first load. " + LoadLimits, Theme.Secondary));
            var footer = Column(8, note);
            if (history.Items.Length > 0) footer.Children.Insert(0, Line(check, revoke, more));
            else intro.Children.Add(Theme.Text(tool.Account.Sample ? "No tracked images. Sample mail never contacts an image service." : "No tracked images."));
            window.Content = ToolContent(intro, rows, footer);
            Fill();
            if (feedback.Length > 0) Say(note, feedback);
            window.Opened += (_, _) => { if (rows.SelectedItem != null) rows.ScrollIntoView(rows.SelectedItem); };

            history.Changed += HistoryChanged;
            try { await Show(window); }
            finally
            {
                closed = true;
                history.Changed -= HistoryChanged;
                images.Cancel();
            }
            if (doomed == null || !tool.Current()) return;
            feedback = await RevokeImage(history, doomed) ? $"{ImageLabel(doomed)}: the service confirmed the deletion." : "";
        }
    }

    private async Task<bool> RevokeImage(ImageHistory history, ImageEvent item)
    {
        var note = DialogNote();
        var form = new ContentDialog
        {
            Title = item.State == "removing" ? "Retry deleting this image’s history?" :
                item.RecipientCount > 1 ? "Stop tracking for everyone?" : "Stop tracking this image?",
            PrimaryButtonText = item.StopAction, CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close,
            Content = Column(10, Theme.Text(item.Label(Named(item.Subject), When, "\n"), Theme.Strong),
                Theme.Text($"Spoke will ask {item.Origin} to delete this image’s history and stop recording loads. " +
                    (item.State is "reserved" or "unavailable" ? "If the message is sent again, it goes out without an image. " : "") +
                    (item.Origin == TrackingSettings.SpokeService ? "Cloudflare recovery copies can last up to 7 more days. " : "") +
                    "This doesn’t recall the message and can’t be undone."), note)
        };
        // The button is part of the dialog's template, which exists once it is open.
        form.Opened += (_, _) =>
        {
            if (TemplatePart(form, "PrimaryButton") is { } confirm) AutomationProperties.SetName(confirm, item.ActionName(item.StopAction));
        };
        Accept(form, () => history.Revoke(item), problem =>
        {
            if (history.Current(item) is not { Revocable: true } current) form.IsPrimaryButtonEnabled = false;
            else if (current.State == "removing")
            {
                form.Title = "Retry deleting this image’s history?";
                form.PrimaryButtonText = current.StopAction;
                if (TemplatePart(form, "PrimaryButton") is { } retry) AutomationProperties.SetName(retry, current.ActionName(current.StopAction));
            }
            Say(note, Explain(problem), InfoBarSeverity.Error);
        });
        return await Show(form) == ContentDialogResult.Primary;
    }

    // Null if that cannot be read.
    private async Task<int?> LiveImages(Account account)
    {
        try { return (await mail.Tracking(account).Events(int.MaxValue)).Items.Count(e => e.Live(Now)); }
        catch (MailException) { return null; }
    }

    // Show the footer below the draft even when tracking is off.
    private (StackPanel Row, Action Open) DraftChoices(DraftTracking tracking)
    {
        CheckBox receipt = new() { Content = "Ask for a read receipt" }, image = new() { Content = "Add a tracked image" },
            footer = new() { Content = "Add “Sent with Spoke”" };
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
        var row = Column(4, Line(receipt, image, footer), note, again);

        void Render()
        {
            var now = tracking.Current;
            bool stuck = tracking.Problem != null && (tracking.Unsaved || now == null);
            row.Visibility = Shown(opened || tracking.Problem != null || now != null);
            footer.Visibility = Shown(now != null);
            receipt.Visibility = Shown(now != null && (opened || now is { Origin: not null } or { Receipt: true }));
            receipt.IsEnabled = image.IsEnabled = footer.IsEnabled = now != null;
            (receipt.IsChecked, image.IsChecked, footer.IsChecked) = (now?.Receipt == true, now?.Pixel == true, now?.SpokeFooter == true);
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
        Connect(footer, s => s.SpokeFooter, on => tracking.Choose(footer: on));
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
        if (asks?.SpokeFooter == true) yield return "Adds “Sent with Spoke” at the end";
    }
}
