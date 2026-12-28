using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Shapes;

namespace Spoke.Desktop;

// What fills the window while there is no mailbox to show.
internal sealed partial class Workspace
{
    private const string MailAccess = "Spoke reads, organizes and sends mail, and keeps a copy on this device.";
    private const double SetupWidth = 400;
    // Lines up the label of a button without a visible edge with the text above it.
    private static readonly Thickness QuietEdge = new(-12, 0, 0, 0);

    private void StartPage(string name, StackPanel page)
    {
        timer.Stop();
        page.MaxWidth = SetupWidth * display.TextScaleFactor;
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
            Line(again, vault.UsingSample ? Action("Open connected mail", () => Open(false), quiet: true)
                : Action("Try sample inbox", () => Open(true), quiet: true))));
    }

    private static async Task ShowMark(Image image)
    {
        // The mark is part of the executable. First launch never downloads artwork.
        try
        {
            using var icon = typeof(Workspace).Assembly.GetManifestResourceStream("Spoke.icon.svg");
            if (icon == null) return;
            using var stream = icon.AsRandomAccessStream();
            var source = new SvgImageSource();
            if (await source.SetSourceAsync(stream) == SvgImageSourceLoadStatus.Success)
                image.Source = source;
        }
        catch (Exception) { image.Visibility = Visibility.Collapsed; }
    }

    private void Welcome()
    {
        // Takes the place of the dividing line, so nothing moves when work starts or ends.
        var divider = new Rectangle { Style = Theme.Get<Style>("LineStyle"), VerticalAlignment = VerticalAlignment.Center };
        var progress = new ProgressBar { Visibility = Visibility.Collapsed, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(progress, "In progress");
        int working = 0;
        void Busy(int change)
        {
            working += change;
            progress.IsIndeterminate = working > 0;
            progress.Visibility = Shown(working > 0);
            divider.Visibility = Shown(working == 0);
        }

        Button Option(string label, Func<Task> run, bool primary = false, bool quiet = false, bool form = false)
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
            }, quiet);
            if (primary) button.Style = Theme.Get<Style>("AccentButtonStyle");
            if (quiet) return button;
            // Without a style of its own, the text keeps the button's color in every state and contrast theme.
            button.Content = new TextBlock { Text = label, TextWrapping = TextWrapping.Wrap, TextAlignment = TextAlignment.Center };
            AutomationProperties.SetName(button, label);
            button.HorizontalAlignment = HorizontalAlignment.Stretch;
            button.MinHeight = 44;
            return button;
        }

        bool google = Accounts.Configured(Provider.Gmail), microsoft = Accounts.Configured(Provider.Graph);
        // Google and Microsoft look the same. Neither is the suggested one.
        var connect = Column(8);
        if (google) connect.Children.Add(Option("Connect Google", () => SignIn(Provider.Gmail), primary: true));
        if (microsoft) connect.Children.Add(Option("Connect Microsoft", () => SignIn(Provider.Graph), primary: true));
        connect.Children.Add(Option("Connect by email address", ConnectOther, primary: !google && !microsoft, form: true));
        connect.Children.Add(Theme.Text("For IMAP and POP mailboxes." + (google, microsoft) switch
        {
            (true, true) => "",
            (true, false) => " Microsoft sign-in is unavailable in this build.",
            (false, true) => " Google sign-in is unavailable in this build.",
            _ => " Google and Microsoft sign-in are unavailable in this build."
        }, Theme.Secondary));

        const string about = "Fictional mail. Sending is disabled.";
        var trial = Option("Try sample inbox", () => Open(true), quiet: true);
        trial.Margin = QuietEdge;
        AutomationProperties.SetHelpText(trial, about);

        var icon = new Image { Width = 32, Height = 32 };
        AutomationProperties.SetAccessibilityView(icon, AccessibilityView.Raw);
        var name = Theme.Text("Spoke");
        (name.FontSize, name.FontWeight, name.VerticalAlignment) = (20, FontWeights.SemiBold, VerticalAlignment.Center);
        var brand = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10, Children = { icon, name } };

        const string title = "Connect a mailbox";
        var heading = Theme.Text(title, Theme.Heading);
        heading.FontSize = 28;
        var access = Theme.Text(MailAccess, Theme.Secondary);
        access.FontSize = 14;

        StartPage(title, Column(24, brand, Column(8, heading, access), connect,
            new Grid { MinHeight = 4, Children = { divider, progress } },
            Column(2, trial, Theme.Text(about, Theme.Secondary)), HelpLinks()));
        _ = ShowMark(icon);
    }
}
