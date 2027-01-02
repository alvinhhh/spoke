using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using Windows.Graphics.Imaging;
using Windows.Storage.Streams;

namespace Spoke.Desktop;

// Attached pictures appear locally. Remote pictures also require the current message policy or a one-time request.
internal sealed partial class Workspace
{
    // Read a few files at a time, but decode one after another, because a small file can hold a large picture.
    private readonly SemaphoreSlim pictureReads = new(3), pictureDecodes = new(1);
    private readonly PictureBudget pictureMemory = new(96L * 1024 * 1024);
    // The last conversation with pictures that the person opened.
    private ThreadKey? picturesOpened;
    private bool windowActive, picturesActive;

    // Belongs to one full view of a message, and goes away with it.
    private sealed class LetterPictures(MessagePictures layout)
    {
        public MessagePictures Layout { get; } = layout;
        public PictureSlot[] Slots { get; } = [.. layout.Items.Select(item => new PictureSlot(item))];
        // Where each picture went in the text, for the search highlight.
        public List<int> Placed { get; } = [];
        public TextBlock? Privacy { get; set; }
        public ImageOffer? Offer { get; set; }
        // Null until the engine answers. Everything remote stays blocked until then, and nothing lasting is offered.
        public ReaderImagePolicy? Policy { get; set; }
        public bool PolicyFailed { get; set; }
        public CancellationTokenSource? Loading { get; set; }
        public bool Again { get; set; }
        public bool Deferred { get; set; }
        public PictureRequest Request { get; } = new();
        public bool Stale { get; set; }
        public int RemoteShown => Slots.Count(slot => slot.Item.Remote && slot.Shown);

        public void Leave()
        {
            Loading?.Cancel();
            Request.End();
        }
    }

    private sealed record ImageOffer(StackPanel Panel, TextBlock Disclosure, Flow Choices, Button? Sender, TextBlock? Sites, Button Always,
        TextBlock Status, Button Retry);

    // A picture in the text, or its description until it is there.
    private sealed class PictureSlot
    {
        private readonly TextBlock label;
        private Image? image;
        private SoftwareBitmapSource? source;
        private PictureFit fit;
        private PictureTone ink;
        private double room = double.PositiveInfinity;

        public PictureSlot(MessagePicture item)
        {
            Item = item;
            label = Theme.Text("", Theme.Secondary);
            label.TextWrapping = TextWrapping.Wrap;
            Host.Children.Add(label);
            Describe("");
        }

        public MessagePicture Item { get; }
        public (int Width, int? Height) DeclaredSize { get; set; } = (1024, null);
        public Grid Host { get; } = new();
        public bool Shown => image != null;
        public bool Failed { get; set; }
        // The engine doesn't load this one even when the person asks, so trying again is no use.
        public bool Refused { get; set; }
        private string? description;
        public bool Waiting => description != null && !Shown && !Failed && !Refused;
        public void Place(string text) => Describe(description = text);
        public string? Caption => string.IsNullOrEmpty(description) ? null : Item.Alt?.Trim();
        public void Retry()
        {
            Failed = false;
            Describe(description ?? "");
        }

        public void Describe(string text)
        {
            label.Text = text;
            label.Visibility = Workspace.Shown(text.Length > 0);
        }

        public void Show(SoftwareBitmapSource next, PictureFit size, PictureTone tone)
        {
            (source, fit) = (next, size);
            image = new Image { Source = next, Stretch = Stretch.Uniform, MaxHeight = size.Height, HorizontalAlignment = HorizontalAlignment.Left };
            AutomationProperties.SetName(image, Item.Alt?.Trim() is { Length: > 0 } alt ? alt : "Image");
            label.Visibility = Visibility.Collapsed;
            Host.Children.Add(image);
            Fit(room);
            if (tone != PictureTone.None)
            {
                ink = tone;
                Host.ActualThemeChanged += UpdateBackdrop;
                UpdateBackdrop(Host, null);
            }
        }

        // The slot is inline or aligned to the picture inside the formatted reader.
        private void UpdateBackdrop(FrameworkElement sender, object? args) =>
            Host.Background = PictureSample.Backdrop(ink, Host.ActualTheme == ElementTheme.Dark) switch
            {
                PictureTone.Light => new SolidColorBrush(Microsoft.UI.Colors.White),
                PictureTone.Dark => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 32, 33, 36)),
                _ => null
            };

        // Text gives what is inside it no width of its own.
        public void Fit(double width)
        {
            room = width;
            Host.MaxWidth = width;
            if (image != null) image.MaxWidth = Math.Min(fit.Width, width);
        }

        public void Clear(PictureBudget memory)
        {
            if (image == null) return;
            if (ink != PictureTone.None)
            {
                Host.ActualThemeChanged -= UpdateBackdrop;
                Host.Background = null;
                ink = PictureTone.None;
            }
            Host.Children.Remove(image);
            image.Source = null;
            image = null;
            source?.Dispose();
            source = null;
            memory.Return(fit.Bytes);
            label.Visibility = Workspace.Shown(label.Text.Length > 0);
        }
    }

    private IEnumerable<Letter> Letters =>
        reader.Children.OfType<Letter>().Concat(reader.Children.OfType<History>().SelectMany(history => history.Rows));

    // The message is on screen as something to read, not behind the list, the settings or a draft.
    private bool ShowsPictures(Letter row, LetterPictures set) =>
        !closing && MailShown && composer == null && readerPane.Visibility == Visibility.Visible && (!panes || ReaderMatchesSelection) &&
        row.Pictures == set && row.Body?.IsLoaded == true && shown?.Thread is ThreadKey key &&
        key.AccountId == row.Message.AccountId && key.ThreadId == row.Message.ThreadId && Scope.Any(a => a.Id == key.AccountId);

    // Beside the list, a message can be shown only because its neighbor left. Nothing remote may load for that, not even when a
    // narrower window then turns it into a page. A page the person did open stays open while they write a reply.
    // Mail that arrives in an open conversation waits too.
    private bool OpenedByPerson(Letter row)
    {
        var key = new ThreadKey(row.Message.AccountId, row.Message.ThreadId);
        if (viewed.Reads(key)) picturesOpened = key;
        else if (panes) picturesOpened = null;
        if (picturesOpened == key && PicturesActive) viewed.IncludeHydrated(ReaderLocation(), row.Message);
        return picturesOpened == key && viewed.Includes(key, row.Message);
    }

    // Nothing remote is requested while the person can't be reading. Attached pictures still appear.
    private bool PicturesActive => windowActive && !closed &&
        AppWindow.Presenter is not OverlappedPresenter { State: OverlappedPresenterState.Minimized };

    // Coming back continues with what is still missing.
    private void UpdatePicturesActive()
    {
        bool active = PicturesActive;
        if (active == picturesActive) return;
        picturesActive = active;
        if (active) RefreshPictures();
    }

    private void WatchPictures()
    {
        void Changed(DependencyObject sender, DependencyProperty property)
        {
            if (MailShown && readerPane.Visibility == Visibility.Visible) RefreshPictures();
            else
            {
                // Going back to the list ends the visit. The settings only cover it, and a reply keeps it.
                if (readerPane.Visibility != Visibility.Visible && composer == null) picturesOpened = null;
                foreach (var row in Letters) row.Pictures?.Leave();
            }
        }
        split.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, Changed);
        readerPane.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, Changed);
        Activated += (_, e) =>
        {
            windowActive = e.WindowActivationState != WindowActivationState.Deactivated;
            UpdatePicturesActive();
        };
        // A window can be activated before it is no longer minimized.
        AppWindow.Changed += (_, _) => UpdatePicturesActive();
    }

    private void RefreshPictures()
    {
        ResumeHtml();
        foreach (var row in Letters.ToArray())
            if (row.Pictures is { } set) _ = Run(() => LoadPictures(row, set));
    }

    private void ResumeVisibleLoads()
    {
        if (!PicturesActive || !MailShown || composer != null) return;
        ResumeHtml();
        foreach (var row in Letters.ToArray())
            if (row.Pictures is { Deferred: true } set && VisibleLetter(row))
                _ = Run(() => LoadPictures(row, set));
    }

    private RichTextBlock PictureBody(Letter row, LetterPictures set, out ReaderLinks? links, ReaderBody? prepared)
    {
        var body = new RichTextBlock { IsTextSelectionEnabled = true, TextWrapping = TextWrapping.Wrap };
        var message = row.Message;
        body.FontSize = BodySize;
        body.LineHeight = BodyLine;
        body.Margin = BodyMargin;
        var text = new Paragraph();
        body.Blocks.Add(text);
        Hyperlink? link = null;
        int? previous = null;
        int offset = 0;
        var parts = ReaderBody.PartsFor(message, true, prepared, out bool canReview);
        links = canReview ? new(message) : null;
        foreach (var (part, style, index, picture) in PictureLayout.Place(set.Layout, parts))
        {
            if (picture is int at)
            {
                var slot = set.Slots[at];
                slot.Place(slot.Item.Description(message.Body));
                text.Inlines.Add(new InlineUIContainer { Child = slot.Host });
                set.Placed.Add(offset);
                continue;
            }
            if (index != previous)
            {
                previous = index;
                link = index is int i ? ReviewLink(row, body, links!, i) : null;
                if (link != null) text.Inlines.Add(link);
            }
            (link?.Inlines ?? text.Inlines).Add(BodyPart(part, style));
            offset += part.Length;
        }

        double width = 0;
        body.SizeChanged += (_, e) =>
        {
            if (e.NewSize.Width <= 0 || e.NewSize.Width == width) return;
            width = e.NewSize.Width;
            foreach (var slot in set.Slots) slot.Fit(width);
        };
        return body;
    }

    private void WatchPictureBody(Letter row, LetterPictures set, FrameworkElement body)
    {
        body.Loaded += (_, _) => _ = Run(() => LoadPictures(row, set));
        // Folding the message or leaving the conversation frees its pictures.
        body.Unloaded += (_, _) =>
        {
            if (body.IsLoaded) return;
            set.Leave();
            foreach (var slot in set.Slots) slot.Clear(pictureMemory);
        };
    }

    private async Task LoadPictures(Letter row, LetterPictures set)
    {
        // Whatever asked for this again is noticed when the pictures under way are done.
        if (set.Loading is { IsCancellationRequested: false })
        {
            set.Again = true;
            return;
        }
        if (!ShowsPictures(row, set)) return;
        // Remote pictures on screen are checked again too, because their permission can be gone.
        if (set.Stale || !set.Slots.Any(slot => slot.Waiting || slot.Item.Remote && slot.Shown))
        {
            UpdateOffer(row, set, loading: false);
            return;
        }
        var store = mail;
        var message = row.Message;
        var source = set.Loading = new CancellationTokenSource();
        var ct = source.Token;
        bool Current() => set.Loading == source && !ct.IsCancellationRequested && store == mail && ShowsPictures(row, set) &&
            row.Message.AccountId == message.AccountId && row.Message.Id == message.Id && row.Message.Pictures?.Version == set.Layout.Version;
        List<PictureSlot> denied = [];
        try
        {
            do
            {
                set.Again = false;
                denied.Clear();
                if (set.Offer != null)
                {
                    await ReadPolicy();
                    if (!Current()) return;
                }
                // A click during this pass counts for the next one.
                bool once = set.Request.Once;
                bool allowed = set.Request.Loads(set.Policy, OpenedByPerson(row));
                bool remote = allowed && VisibleLetter(row);
                set.Deferred = allowed && !remote && set.Slots.Any(slot => slot.Item.Remote && slot.Waiting);
                var waiting = Enumerable.Range(0, set.Slots.Length).Where(i => set.Slots[i] is { Waiting: true } slot &&
                    (!slot.Item.Remote || remote)).ToArray();
                UpdateOffer(row, set, waiting.Any(i => set.Slots[i].Item.Remote));
                await Task.WhenAll(set.Layout.LoadGroups(waiting).Select(group => Load(group, once)));
                if (!Current()) return;
                if (denied.Count == 0) continue;
                // Either the permission was withdrawn in the meantime, and the choices come back, or these images are never loaded.
                await ReadPolicy();
                if (!Current()) return;
                if (once || set.Policy?.LoadsByItself == true)
                    foreach (var slot in denied)
                    {
                        slot.Refused = true;
                        slot.Describe(slot.Caption is { Length: > 0 } alt ? $"{alt} (image blocked)" : "Image blocked");
                    }
            }
            while (set.Again);
            UpdateOffer(row, set, loading: false);
        }
        catch (Exception) when (!Current()) { }
        finally
        {
            if (set.Loading == source) set.Loading = null;
            source.Dispose();
        }

        async Task ReadPolicy()
        {
            ReaderImagePolicy? policy = null;
            try { policy = await store.ImagePolicy(message, ct); }
            catch (MailException e) when (e.Code == "conflict") { if (Current()) set.Stale = true; }
            // Without an answer, everything remote stays blocked. Attached pictures don't need one.
            catch (Exception) { }
            if (Current())
            {
                set.Policy = policy;
                set.PolicyFailed = policy == null && !set.Stale;
                if (!set.Request.Keeps(policy))
                    foreach (var slot in set.Slots.Where(slot => slot.Item.Remote)) slot.Clear(pictureMemory);
            }
        }

        async Task Load(IGrouping<int, int> group, bool once)
        {
            bool remote = set.Slots[group.First()].Item.Remote;
            try
            {
                await pictureReads.WaitAsync(ct);
                try
                {
                    if (!Current() || set.Stale) return;
                    // The person can have left the window while this one waited. It stays blocked until they come back.
                    if (remote)
                    {
                        bool visible = VisibleLetter(row);
                        if (!visible) set.Deferred = true;
                        if (!set.Request.Sends(set.Policy, OpenedByPerson(row), visible)) return;
                    }
                    // Hold one read permit for the lifetime of the file. Each placement owns its bitmap and budget.
                    await store.LoadReaderImageGroup(message, group, once, Show, ct);
                }
                finally { pictureReads.Release(); }
            }
            catch (Exception) when (!Current()) { }
            catch (MailException e) when (e.Code == "denied" && remote) { denied.AddRange(group.Select(i => set.Slots[i])); }
            catch (MailException e) when (e.Code == "conflict") { set.Stale = true; }
            catch (Exception) { foreach (int at in group) Failed(set.Slots[at]); }
        }

        async Task Show(int index, byte[] data)
        {
            if (!Current() || set.Stale) return;
            var slot = set.Slots[index];
            try
            {
                var (bitmap, fit, ink) = await DecodePicture(data, root.XamlRoot?.RasterizationScale ?? 1, slot.DeclaredSize, ct);
                SoftwareBitmapSource? next = null;
                bool kept = false;
                try
                {
                    using (bitmap)
                    {
                        next = new SoftwareBitmapSource();
                        await next.SetBitmapAsync(bitmap);
                    }
                    if (!Current() || set.Stale) return;
                    slot.Show(next, fit, ink);
                    kept = true;
                }
                finally
                {
                    if (!kept)
                    {
                        next?.Dispose();
                        pictureMemory.Return(fit.Bytes);
                    }
                }
            }
            catch (Exception) when (!Current()) { }
            catch (Exception) { Failed(slot); }
        }

        static void Failed(PictureSlot slot)
        {
            slot.Failed = true;
            slot.Describe(slot.Caption is { Length: > 0 } alt ? $"{alt} (image unavailable)" : "Image unavailable");
        }
    }

    // Shows the first frame only. The header is checked before anything is decoded.
    private async Task<(SoftwareBitmap Bitmap, PictureFit Fit, PictureTone Ink)> DecodePicture(byte[] data, double scale,
        (int Width, int? Height) declared, CancellationToken ct)
    {
        await pictureDecodes.WaitAsync(ct);
        try
        {
            return await Task.Run(async () =>
            {
                using var stream = new InMemoryRandomAccessStream();
                await stream.WriteAsync(data.AsBuffer()).AsTask(ct);
                stream.Seek(0);
                var decoder = await BitmapDecoder.CreateAsync(stream).AsTask(ct);
                // The decoder scales before it turns a photo upright.
                bool turned = decoder.OrientedPixelWidth != decoder.PixelWidth;
                foreach (double detail in new[] { scale, 1 })
                {
                    if (PictureFit.For(decoder.OrientedPixelWidth, decoder.OrientedPixelHeight, detail,
                        declared.Width, declared.Height) is not { } fit) break;
                    if (!pictureMemory.TryTake(fit.Bytes)) continue;
                    try
                    {
                        var transform = new BitmapTransform
                        {
                            ScaledWidth = (uint)(turned ? fit.PixelHeight : fit.PixelWidth),
                            ScaledHeight = (uint)(turned ? fit.PixelWidth : fit.PixelHeight),
                            InterpolationMode = BitmapInterpolationMode.Fant
                        };
                        var bitmap = await decoder.GetSoftwareBitmapAsync(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied, transform,
                            ExifOrientationMode.RespectExifOrientation, ColorManagementMode.ColorManageToSRgb).AsTask(ct);
                        return (bitmap, fit, SampleInk(bitmap));
                    }
                    catch
                    {
                        pictureMemory.Return(fit.Bytes);
                        throw;
                    }
                }
                throw new MailException("unavailable");
            }, ct);
        }
        finally { pictureDecodes.Release(); }
    }

    private static PictureTone SampleInk(SoftwareBitmap bitmap)
    {
        try
        {
            using var buffer = bitmap.LockBuffer(BitmapBufferAccessMode.Read);
            var plane = buffer.GetPlaneDescription(0);
            using var reference = buffer.CreateReference();
            if (!WindowsRuntimeMarshal.TryGetDataUnsafe(reference, out var data, out var capacity) || data == IntPtr.Zero)
                return PictureTone.None;

            // Only read while the buffer is locked. Sample the center of each grid cell.
            var sample = new PictureSample();
            int columns = Math.Min(64, plane.Width), rows = Math.Min(64, plane.Height);
            for (int row = 0; row < rows; row++)
            {
                long y = (2L * row + 1) * plane.Height / (2 * rows);
                long start = plane.StartIndex + y * plane.Stride;
                for (int column = 0; column < columns; column++)
                {
                    long x = (2L * column + 1) * plane.Width / (2 * columns);
                    long offset = start + 4 * x;
                    if (offset < 0 || offset > int.MaxValue || offset + 4 > capacity) return PictureTone.None;
                    sample.Add(unchecked((uint)Marshal.ReadInt32(data, (int)offset)));
                }
            }
            return sample.Ink;
        }
        catch (Exception) { return PictureTone.None; }
    }

    private StackPanel OfferImages(Letter row, LetterPictures set)
    {
        var disclosure = Theme.Text("Loading remote images can tell the sender that you opened this message, and when. " +
            "Spoke can’t recognize every tracker.", Theme.Secondary);
        disclosure.TextWrapping = TextWrapping.Wrap;
        var status = Theme.Text("", Theme.Secondary);
        status.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);

        // A click that arrives after the reader moved on must not allow anything.
        Button Choice(string label, string id, Func<Task> run)
        {
            var button = Action(label, () => ShowsPictures(row, set) ? run() : Task.CompletedTask, quiet: true);
            AutomationProperties.SetAutomationId(button, id);
            return button;
        }
        async Task Allow(Func<Mail, Task<ReaderImageSettings>> save)
        {
            var store = mail;
            // Ask before saving, so that leaving in the meantime ends it.
            set.Request.AskAllowed();
            await save(store);
            if (closing || store != mail) return;
            // Other messages in this conversation can have the same sender.
            RefreshPictures();
        }
        var once = Choice("Load images once", "LoadImagesOnce", () =>
        {
            set.Request.AskOnce();
            return LoadPictures(row, set);
        });
        Button? sender = null;
        TextBlock? sites = null;
        if (set.Layout.Sender is string address)
        {
            sender = Choice("Always load from sender", "AlwaysLoadImagesFromSender", () => Allow(store => store.AllowImageSender(row.Message)));
            string scope = $"“Always load from sender” covers {address} and only the sites used in this message.";
            AutomationProperties.SetHelpText(sender, scope);
            ToolTipService.SetToolTip(sender, scope);
            sites = Theme.Text(scope, Theme.Secondary);
            sites.TextWrapping = TextWrapping.Wrap;
        }
        var always = Choice("Always load in this account", "AlwaysLoadImagesInAccount",
            () => Allow(store => store.AlwaysLoadImages(row.Message.AccountId, true)));
        var retry = Choice("Try again", "RetryImages", () =>
        {
            if (set.PolicyFailed)
            {
                set.PolicyFailed = false;
                UpdateOffer(row, set, loading: false);
                return LoadPictures(row, set);
            }
            foreach (var slot in set.Slots.Where(slot => slot.Item.Remote && slot.Failed))
                slot.Retry();
            set.Request.AskAllowed();
            return LoadPictures(row, set);
        });
        var choices = sender == null ? Line(once, always) : Line(once, sender, always);
        var panel = sites == null ? Column(4, disclosure, choices, status, retry) : Column(4, disclosure, choices, sites, status, retry);
        AutomationProperties.SetName(panel, "Remote images");
        set.Offer = new(panel, disclosure, choices, sender, sites, always, status, retry);
        UpdateOffer(row, set, loading: false);
        return panel;
    }

    private void UpdateOffer(Letter row, LetterPictures set, bool loading)
    {
        if (set.Offer is not { } offer) return;
        int waiting = set.Slots.Count(slot => slot.Item.Remote && slot.Waiting);
        int failed = set.Slots.Count(slot => slot.Item.Remote && slot.Failed);
        bool focused = HasFocus(offer.Panel);
        bool ask = waiting > 0 && !loading && !set.Stale && set.Policy != null && PicturesActive &&
            set.Request.OffersLoad(set.Policy, OpenedByPerson(row));
        // Keep read-receipt requests visible. Pictures waiting for a
        // policy decision or an automatic download are not yet blocked.
        int pending = ask || set.Stale || set.PolicyFailed ? 0 : waiting;
        if (set.Privacy is { } privacy) SetNote(privacy, row.Message.PrivacyNotice(set.RemoteShown, pending));
        offer.Disclosure.Visibility = offer.Choices.Visibility = Shown(ask);
        // Loading once is enough when this message is already allowed but nobody opened it yet, and the only choice in spam and trash.
        bool lasting = set.Policy?.OffersLasting == true;
        offer.Always.Visibility = Shown(lasting);
        if (offer.Sender != null) offer.Sender.Visibility = Shown(lasting);
        if (offer.Sites != null) offer.Sites.Visibility = Shown(lasting && ask);
        SetNote(offer.Status, set.Stale ? "This message changed. Reopen the conversation to load its images." : loading ? "Loading images…"
            : set.PolicyFailed ? "Couldn’t check image permissions."
            : failed == 0 ? "" : failed == 1 ? "One image couldn’t be loaded." : $"{failed} images couldn’t be loaded.");
        offer.Retry.Visibility = Shown((set.PolicyFailed || failed > 0) && !loading && !set.Stale);
        offer.Panel.Visibility = Shown(ask || offer.Status.Text.Length > 0);
        // The button that was used can be gone now.
        if (focused && !HasFocus(offer.Panel)) Enter(reading);
    }

    private Button FormatSenderButton(Letter row, ThreadKey key, string address)
    {
        var store = mail;
        string label = $"Always format mail from {address}";
        Button button = null!;
        button = Action(label, async () =>
        {
            if (!ReadingThread(store, key) || !MailShown || Conversation != key || readerPane.Visibility != Visibility.Visible ||
                !button.IsLoaded || !row.Children.Contains(button) || !Letters.Contains(row) ||
                Mail.FormattingAddress(key, row.Message) != address) return;
            var message = row.Message;
            var visit = ReaderLocation();
            await store.SetFormattedSender(key.AccountId, address, allowed: true);
            if (visit == ReaderLocation() && ReadingThread(store, key) && MailShown)
                viewed.RequestHtml(visit, message, senderRule: true);
            await RefreshFormatting(store, key.AccountId);
            ResumeHtml();
        }, quiet: true);
        button.Content = new TextBlock { Text = label, TextWrapping = TextWrapping.Wrap };
        button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        AutomationProperties.SetName(button, label);
        AutomationProperties.SetAutomationId(button, "AlwaysFormatFromSender");
        return button;
    }

    private async Task RefreshFormatting(Mail store, string accountId)
    {
        bool Current() => !closing && store == mail && shown?.Thread?.AccountId == accountId;
        if (!Current()) return;
        if (!MailShown) rereadAfterSettings = true;
        else await pages.RefreshWhenIdle(() => Current() && MailShown, () => Load(reread: true));
    }

    private async Task<UIElement> ImageSettings(Account account)
    {
        const string always = "Always load remote images", detail =
            "Remote images can reveal when you open mail. Spam and Trash always ask first.";
        var store = mail;
        ReaderImageSettings saved;
        try { saved = await store.ReaderImages(account.Id); }
        catch (MailException e) { return SettingGroup("Email display", Setting("Display settings unavailable", Explain(e))); }

        var formatting = new ToggleSetting(saved.Formatted, async on =>
        {
            await store.SetFormatted(account.Id, on);
            await RefreshFormatting(store, account.Id);
        });
        var images = new ToggleSetting(saved.Always, on => store.AlwaysLoadImages(account.Id, on));
        var hint = Theme.Text("To add an exception, open a message from that sender.", Theme.Secondary);
        void UpdateHint() => hint.Visibility = formatting.Saved && images.Saved
            ? Visibility.Collapsed : Visibility.Visible;
        UpdateHint();
        var group = SettingGroup("Email display",
            Toggle("Show formatted email", formatting, "", _ => UpdateHint()),
            Toggle(always, images, detail, _ => UpdateHint()), hint);
        if (saved.FormattedSenders is { Length: > 0 } addresses)
        {
            var formatted = Column(12);
            foreach (var address in addresses.Order(StringComparer.OrdinalIgnoreCase))
            {
                var remove = Action("Remove", "Remove formatting rule for " + address, async () =>
                {
                    if (store != mail || closing || MailShown) return;
                    await store.SetFormattedSender(account.Id, address, allowed: false);
                    await RefreshFormatting(store, account.Id);
                    if (store == mail && !closing && !MailShown) await ShowSettings();
                });
                AutomationProperties.SetAutomationId(remove, "RemoveFormattedSender");
                formatted.Children.Add(Setting(address, "", remove));
            }
            group.Children.Add(Column(8, Theme.Text("Formatting exceptions"),
                new ScrollViewer { Content = formatted, MaxHeight = 320, Padding = new(0, 0, 16, 0) }));
        }
        if (saved.Senders.Length == 0) return group;
        var senders = Column(12);
        foreach (var address in saved.Senders.Order(StringComparer.OrdinalIgnoreCase))
            senders.Children.Add(Setting(address, "", Action("Remove", "Remove image exception for " + address, async () =>
            {
                if (store != mail || closing || MailShown) return;
                await store.RemoveImageSender(account.Id, address);
                if (store == mail && !closing && !MailShown) await ShowSettings();
            })));
        group.Children.Add(Column(8, Theme.Text("Remote image exceptions"),
            Theme.Text("Each exception covers only the image sites you approved for that sender.", Theme.Secondary),
            new ScrollViewer { Content = senders, MaxHeight = 320, Padding = new(0, 0, 16, 0) }));
        return group;
    }
}
