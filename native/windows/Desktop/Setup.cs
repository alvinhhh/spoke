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
    private const double SetupWidth = 400, SignInWidth = 316;
    // Lines up the label of a button without a visible edge with the text above it.
    private static readonly Thickness QuietEdge = new(-12, 0, 0, 0);

    private void StartPage(string name, StackPanel page, double width = SetupWidth)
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
            // Its place stays empty. The label beside it says the same.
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
        StartPage("Sign in", Column(30, Column(10, Art("icon.svg", 64), name), connect, waiting), SignInWidth);
    }
}
