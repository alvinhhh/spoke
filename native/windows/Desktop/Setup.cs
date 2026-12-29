using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;

namespace Spoke.Desktop;

// What fills the window while there is no mailbox to show.
internal sealed partial class Workspace
{
    private const string MailAccess = "Spoke reads, organizes and sends mail, and keeps a copy on this device.";
    private const double SetupWidth = 400, SignInWidth = 328, LetterWidth = 400;
    // Lines up the label of a button without a visible edge with the text above it.
    private static readonly Thickness QuietEdge = new(-12, 0, 0, 0);

    private ScrollViewer StartPage(string name, StackPanel page, double width = SetupWidth)
    {
        timer.Stop();
        page.MaxWidth = width * display.TextScaleFactor;
        page.Margin = new(24);
        page.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetLandmarkType(page, AutomationLandmarkType.Main);
        stage.Children.Clear();
        UpdateSidebarButtons();
        RefreshContextSidebar(false);
        PlaceGuide();
        var view = new ScrollViewer { Content = page, IsTabStop = true };
        AutomationProperties.SetName(view, name);
        stage.Children.Add(view);
        Title = "Spoke";
        // As in Settings, the page takes the focus as a whole. Tab goes on to its first action.
        Enter(view);
        return view;
    }

    private void Recover(Exception problem)
    {
        const string title = "Couldn’t open mail on this device";
        var again = Action("Try again", Start);
        again.Style = Theme.Get<Style>("AccentButtonStyle");
        StartPage(title, Column(16, Theme.Text(title, Theme.Heading), Theme.Text(Explain(problem)),
            Line(again)));
    }

    // Artwork is part of the executable. First launch never downloads any.
    private static Image Art(string file, double size)
    {
        var image = new Image { Width = size, Height = size };
        AutomationProperties.SetAccessibilityView(image, AccessibilityView.Raw);
        _ = Fill();
        return image;

        async Task Fill()
        {
            try
            {
                using var art = typeof(Workspace).Assembly.GetManifestResourceStream("Spoke." + file);
                if (art == null) return;
                using var stream = art.AsRandomAccessStream();
                if (file.EndsWith(".svg", StringComparison.Ordinal))
                {
                    // Drawn once, large enough to stay sharp at every display scale.
                    var drawing = new SvgImageSource { RasterizePixelWidth = 4 * size, RasterizePixelHeight = 4 * size };
                    if (await drawing.SetSourceAsync(stream) == SvgImageSourceLoadStatus.Success) image.Source = drawing;
                }
                else
                {
                    var picture = new BitmapImage { DecodePixelHeight = (int)size, DecodePixelType = DecodePixelType.Logical };
                    await picture.SetSourceAsync(stream);
                    image.Source = picture;
                }
            }
            // Its place stays empty. No page depends on a picture to be understood.
            catch (Exception) { }
        }
    }

    private void Welcome()
    {
        var progress = new ProgressBar();
        AutomationProperties.SetName(progress, "In progress");
        var access = Theme.Text(MailAccess, Theme.Secondary);
        access.TextAlignment = TextAlignment.Center;
        var waiting = Column(12, progress, access);
        (waiting.Visibility, waiting.VerticalAlignment) = (Visibility.Collapsed, VerticalAlignment.Top);
        int working = 0;
        void Busy(int change)
        {
            working += change;
            progress.IsIndeterminate = working > 0;
            waiting.Visibility = Shown(working > 0);
        }

        Button Option(string label, string key, FrameworkElement mark, Func<Task> run, bool form = false)
        {
            Button button = null!;
            button = Action(label, async () =>
            {
                // A form shows its own state.
                if (!form) Busy(1);
                try { await run(); }
                finally
                {
                    if (!form) Busy(-1);
                    // Canceling from the notice removes the button that had the focus. Continue where this started.
                    if (button.IsLoaded && !HasFocus(stage)) Enter(button);
                }
            });
            button.Resources = Theme.Outline();
            // Without a style of its own, the text keeps the button's color in every state and contrast theme.
            var text = new TextBlock
            {
                Text = label, FontSize = 15, TextWrapping = TextWrapping.Wrap, TextAlignment = TextAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            var content = new Grid { ColumnSpacing = 10 };
            content.ColumnDefinitions.Add(new() { Width = GridLength.Auto, MinWidth = 20 });
            content.ColumnDefinitions.Add(new());
            content.ColumnDefinitions.Add(new() { Width = new(20) });
            Place(content, mark, 0);
            Place(content, text, 0, 1);
            button.Content = content;
            AutomationProperties.SetName(button, label);
            button.AccessKey = key;
            (button.HorizontalAlignment, button.HorizontalContentAlignment) = (HorizontalAlignment.Stretch, HorizontalAlignment.Stretch);
            button.MinHeight = 46;
            button.Padding = new(14, 10, 14, 10);
            button.CornerRadius = new(8);
            return button;
        }

        // Only the sign-ins this copy of Spoke is registered for. A mailbox with its own servers always works.
        bool google = Accounts.Configured(Provider.Gmail), microsoft = Accounts.Configured(Provider.Graph);
        var connect = Column(12);
        if (google) connect.Children.Add(Option("Sign in with Google", "G", Art("GoogleSignIn.png", 20), () => SignIn(Provider.Gmail)));
        if (microsoft) connect.Children.Add(Option("Sign in with Microsoft", "M", Art("Microsoft.svg", 20), () => SignIn(Provider.Graph)));
        // The browser opens at once, so a screen reader hears this on the button too.
        foreach (var provider in connect.Children) AutomationProperties.SetHelpText(provider, MailAccess);
        var envelope = Theme.Icon("\uE715");
        AutomationProperties.SetAccessibilityView(envelope, AccessibilityView.Raw);
        var other = Option(google || microsoft ? "Other email account" : "Add email account", "I", envelope, ConnectOther, form: true);
        AutomationProperties.SetHelpText(other, "IMAP or POP3 with SMTP");
        ToolTipService.SetToolTip(other, "IMAP or POP3 with SMTP");
        connect.Children.Add(other);

        var name = Theme.Text("Spoke", Theme.Heading);
        (name.FontSize, name.FontWeight, name.TextAlignment) = (28, FontWeights.SemiBold, TextAlignment.Center);
        var choices = Column(30, name, connect);
        var form = Column(30, choices, waiting);
        form.VerticalAlignment = VerticalAlignment.Center;
        var letter = Art("WelcomeLetter.png", LetterWidth);
        letter.Visibility = Visibility.Collapsed;
        var page = Column(0, letter, form);
        var view = StartPage("Sign in", page, double.PositiveInfinity);
        page.HorizontalAlignment = HorizontalAlignment.Center;
        view.SizeChanged += (_, _) => Fit();
        choices.SizeChanged += (_, _) => Fit();
        Fit();

        // The letter gets only the room the choices leave. It stands beside them, then above them, then not at all.
        void Fit()
        {
            double scale = display.TextScaleFactor;
            double width = view.ActualWidth - page.Margin.Left - page.Margin.Right;
            double height = view.ActualHeight - page.Margin.Top - page.Margin.Bottom;
            if (width <= 0 || height <= 0) return;
            // The same in every arrangement, so moving the letter never changes the height measured here.
            form.Width = Math.Min(SignInWidth * scale, width);
            // Room for the progress is always kept. The letter must not move or leave when a sign-in starts.
            double needed = choices.ActualHeight + 90 * scale;
            double gap = Math.Clamp(view.ActualWidth * 0.06, 50, 80);
            double beside = Math.Min(Math.Min(LetterWidth, view.ActualWidth * 0.36), Math.Min(height, width - form.Width - gap));
            double above = Math.Min(Math.Min(240, width), height - needed - 20);
            bool side = beside >= 300 && needed <= height;
            double size = side ? beside : above;
            // Any smaller, the letter is only clutter.
            bool shown = choices.ActualHeight > 0 && size >= 140;
            letter.Visibility = Shown(shown);
            if (shown) letter.Width = letter.Height = size;
            page.Orientation = side ? Orientation.Horizontal : Orientation.Vertical;
            page.Spacing = side ? gap : 20;
        }
    }
}
