using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.System;

namespace Spoke.Desktop;

// What fills the window while there is no mailbox to show.
internal sealed partial class Workspace
{
    private const string MailAccess = "Spoke reads, organizes and sends mail, and keeps a copy on this device.";
    private const double SetupWidth = 400, SignInWidth = 328;
    // Lines up the label of a button without a visible edge with the text above it.
    private static readonly Thickness QuietEdge = new(-12, 0, 0, 0);

    private ScrollViewer StartPage(string name, FrameworkElement page, double width = SetupWidth, Control? focus = null)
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
        Enter(focus ?? view);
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
        var image = new Image { Width = size, Height = size, IsHitTestVisible = false };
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

    private (StackPanel Fields, StackPanel Waiting, TextBox Address) AccountForm(Action? cancel = null, StackPanel? intro = null)
    {
        var owner = mail;
        var lookup = new QuerySlot();
        // Back keeps only the reviewed destinations and password choice for this address.
        ServerReview? reviewed = null;
        var address = Input("Email address");
        AutomationProperties.SetName(address, "Email address");
        address.IsSpellCheckEnabled = address.IsTextPredictionEnabled = false;
        address.InputScope = new() { Names = { new InputScopeName(InputScopeNameValue.EmailSmtpAddress) } };
        var next = new Button
        {
            Content = "Continue", Style = Theme.Get<Style>("AccentButtonStyle"),
            HorizontalAlignment = HorizontalAlignment.Stretch, IsEnabled = false
        };
        var note = DialogNote();
        var entry = Column(12, address, next, note);
        if (intro != null)
        {
            address.MinHeight = 46;
            address.CornerRadius = next.CornerRadius = new(8);
            address.FontSize = next.FontSize = 16;
            next.MinHeight = 46;
            next.FontWeight = FontWeights.SemiBold;
            next.Resources = WelcomeButton();
        }
        var connect = Column(12);
        connect.Visibility = Visibility.Collapsed;
        var choices = Column(0, entry, connect);
        if (cancel != null) entry.Children.Add(Action("Cancel", Do(() => { lookup.Cancel(); cancel(); }), quiet: true));
        bool Current() => choices.IsLoaded && CanConnect(owner) && (cancel == null || !MailShown);
        choices.Unloaded += (_, _) => lookup.Cancel();
        address.TextChanging += (_, _) =>
        {
            lookup.Cancel();
            if (reviewed?.Email != address.Text.Trim()) reviewed = null;
            note.IsOpen = false;
            next.IsEnabled = !string.IsNullOrWhiteSpace(address.Text);
        };
        async Task Continue()
        {
            if (!Current() || !next.IsEnabled || Removing()) return;
            var request = lookup.Start();
            next.IsEnabled = false;
            note.IsOpen = false;
            AccountSetup route;
            try
            {
                route = await AccountSetup.Find(owner, address.Text, Accounts.Configured, request.Token);
                if (!lookup.Active(request) || !Current()) return;
            }
            catch (Exception problem)
            {
                if (lookup.Active(request) && Current())
                {
                    Say(note, Explain(problem), InfoBarSeverity.Error);
                    Enter(address);
                }
                return;
            }
            finally
            {
                if (lookup.Active(request)) next.IsEnabled = !string.IsNullOrWhiteSpace(address.Text);
                lookup.Finish(request);
            }
            if (!route.ServersOnly) Providers(route);
            if (route.ServersOnly || route.ReviewServers) await Servers(route);
        }

        void Back()
        {
            connect.Children.Clear();
            connect.Visibility = Visibility.Collapsed;
            if (intro != null) intro.Visibility = Visibility.Visible;
            entry.Visibility = Visibility.Visible;
            Enter(address);
        }

        async Task Servers(AccountSetup route)
        {
            if (!Current() || !route.Manual) return;
            if (route.ServersOnly) entry.Visibility = Visibility.Collapsed;
            try
            {
                if (address.Text.Trim() != route.Email) return;
                if (reviewed?.Email != route.Email)
                    reviewed = new ServerReview(route.Found.Settings ?? MailServerSettings.Blank(route.Email), route.Found.Pop3Settings);
                await ConnectServers(owner, reviewed);
            }
            finally
            {
                if (Current())
                {
                    if (route.ServersOnly) Back();
                    else if (connect.Children.OfType<Button>().FirstOrDefault() is { } first) Enter(first);
                }
            }
        }

        var progress = new ProgressBar();
        AutomationProperties.SetName(progress, "In progress");
        var access = Theme.Text(MailAccess, Theme.Secondary);
        access.TextAlignment = TextAlignment.Center;
        var waiting = Column(12, progress, access);
        (waiting.Visibility, waiting.VerticalAlignment) = (Visibility.Collapsed, VerticalAlignment.Top);
        next.Click += async (_, _) => await Run(Continue);
        address.PreviewKeyDown += async (_, e) =>
        {
            if (e.Key != VirtualKey.Enter) return;
            e.Handled = true;
            if (!e.KeyStatus.WasKeyDown) await Run(Continue);
        };
        // Holding Return in the field must never activate the newly focused sign-in button.
        connect.PreviewKeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Enter && e.KeyStatus.WasKeyDown) e.Handled = true;
        };
        Button Option(string label, string key, FrameworkElement mark, Func<Task> run, bool browser = true)
        {
            Button button = null!;
            button = Action(label, async () =>
            {
                if (!Current()) return;
                if (!browser) { await run(); return; }
                // The active button keeps focus. Cancel remains available in the sign-in notice.
                void Busy(bool busy)
                {
                    progress.IsIndeterminate = busy;
                    waiting.Visibility = Shown(busy);
                    foreach (var sibling in connect.Children.OfType<Button>())
                        if (sibling != button) sibling.IsEnabled = !busy;
                }
                Busy(true);
                try
                {
                    if (cancel == null) await run();
                    else await FindAddress(run);
                }
                finally
                {
                    Busy(false);
                    if (Current() && button.IsLoaded && !HasFocus(stage)) Enter(button);
                }
            });
            if (browser) AutomationProperties.SetHelpText(button, MailAccess);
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

        void Providers(AccountSetup route, bool all = false)
        {
            if (intro != null) intro.Visibility = Visibility.Collapsed;
            entry.Visibility = Visibility.Collapsed;
            connect.Visibility = Visibility.Visible;
            connect.Children.Clear();
            var email = Theme.Text(route.Email);
            if (intro != null) AutomationProperties.SetHeadingLevel(email, AutomationHeadingLevel.Level1);
            email.TextWrapping = TextWrapping.Wrap;
            email.TextAlignment = TextAlignment.Center;
            connect.Children.Add(email);
            if (route.Offers(Provider.Gmail, all))
                connect.Children.Add(Option("Sign in with Google", "G", Art("GoogleSignIn.png", 20),
                    () => SignIn(Provider.Gmail, email: route.Email)));
            if (route.Offers(Provider.Graph, all))
                connect.Children.Add(Option("Sign in with Microsoft", "M", Art("Microsoft.svg", 20),
                    () => SignIn(Provider.Graph, email: route.Email)));
            if (route.Manual)
            {
                var envelope = Theme.Icon("\uE715");
                AutomationProperties.SetAccessibilityView(envelope, AccessibilityView.Raw);
                var other = Option("Use IMAP or POP3", "I", envelope, () => Servers(route), browser: false);
                AutomationProperties.SetHelpText(other, "IMAP or POP3 with SMTP");
                ToolTipService.SetToolTip(other, "IMAP or POP3 with SMTP");
                connect.Children.Add(other);
            }
            if (route.CanOverride && !all)
                connect.Children.Add(Action("Choose another provider", Do(() => Providers(route, true)), quiet: true));
            connect.Children.Add(Action("Back", Do(Back), quiet: true));
            Enter(connect.Children.OfType<Button>().First());
        }

        return (choices, waiting, address);
    }

    // Keep the system template, keyboard focus ring and contrast theme. These
    // colors only apply to Continue on the opening page.
    private static ResourceDictionary WelcomeButton()
    {
        const string palette = """
            <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
              <SolidColorBrush x:Key="AccentButtonBackground" Color="#D23E20" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPointerOver" Color="#BC351A" />
              <SolidColorBrush x:Key="AccentButtonBackgroundPressed" Color="#A32F19" />
              <SolidColorBrush x:Key="AccentButtonBackgroundDisabled" Color="#B74B34" />
              <SolidColorBrush x:Key="AccentButtonForeground" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundPointerOver" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundPressed" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonForegroundDisabled" Color="#FFFFFF" />
              <SolidColorBrush x:Key="AccentButtonBorderBrush" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPointerOver" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushPressed" Color="Transparent" />
              <SolidColorBrush x:Key="AccentButtonBorderBrushDisabled" Color="Transparent" />
            </ResourceDictionary>
            """;
        var colors = new ResourceDictionary();
        colors.ThemeDictionaries["Light"] = (ResourceDictionary)XamlReader.Load(palette);
        colors.ThemeDictionaries["Dark"] = (ResourceDictionary)XamlReader.Load(palette);
        colors.ThemeDictionaries["HighContrast"] = new ResourceDictionary();
        return colors;
    }

    private const string WelcomeXaml = """
        <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
              xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <Grid.Resources>
            <ResourceDictionary>
              <ResourceDictionary.ThemeDictionaries>
                <ResourceDictionary x:Key="Light">
                  <SolidColorBrush x:Key="WelcomePaper" Color="#FFFFFF" />
                  <SolidColorBrush x:Key="WelcomePeriod" Color="#D23E20" />
                  <Color x:Key="FadeStart">#00FFFFFF</Color>
                  <Color x:Key="FadeEnd">#FFFFFF</Color>
                  <x:Double x:Key="PreviewOpacity">1</x:Double>
                </ResourceDictionary>
                <ResourceDictionary x:Key="Dark">
                  <SolidColorBrush x:Key="WelcomePaper" Color="#080808" />
                  <SolidColorBrush x:Key="WelcomePeriod" Color="#FF6341" />
                  <Color x:Key="FadeStart">#00080808</Color>
                  <Color x:Key="FadeEnd">#080808</Color>
                  <x:Double x:Key="PreviewOpacity">1</x:Double>
                </ResourceDictionary>
                <ResourceDictionary x:Key="HighContrast">
                  <SolidColorBrush x:Key="WelcomePaper" Color="{ThemeResource SystemColorWindowColor}" />
                  <SolidColorBrush x:Key="WelcomePeriod" Color="{ThemeResource SystemColorWindowTextColor}" />
                  <Color x:Key="FadeStart">Transparent</Color>
                  <Color x:Key="FadeEnd">Transparent</Color>
                  <x:Double x:Key="PreviewOpacity">0</x:Double>
                </ResourceDictionary>
              </ResourceDictionary.ThemeDictionaries>
            </ResourceDictionary>
          </Grid.Resources>
          <Border Background="{ThemeResource WelcomePaper}" />
          <Grid x:Name="Preview" IsHitTestVisible="False" AutomationProperties.AccessibilityView="Raw"
                Opacity="{ThemeResource PreviewOpacity}" Visibility="Collapsed">
            <Canvas>
              <Border x:Name="DesktopFrame" CornerRadius="14" BorderBrush="#52FFFFFF"
                      BorderThickness="1" RenderTransformOrigin="0.5,0.5">
                <Border.RenderTransform><RotateTransform Angle="-4.6" /></Border.RenderTransform>
              </Border>
              <Border x:Name="PhoneFrame" CornerRadius="26" BorderBrush="#70FFFFFF" Background="#080808"
                      BorderThickness="1" Padding="4" RenderTransformOrigin="0.5,0.5">
                <Border.RenderTransform><RotateTransform Angle="6" /></Border.RenderTransform>
              </Border>
            </Canvas>
            <Border>
              <Border.Background>
                <LinearGradientBrush StartPoint="0.80,0" EndPoint="1,0">
                  <GradientStop Offset="0" Color="{ThemeResource FadeStart}" />
                  <GradientStop Offset="1" Color="{ThemeResource FadeEnd}" />
                </LinearGradientBrush>
              </Border.Background>
            </Border>
            <Border>
              <Border.Background>
                <LinearGradientBrush StartPoint="0,0.68" EndPoint="0,1">
                  <GradientStop Offset="0" Color="{ThemeResource FadeStart}" />
                  <GradientStop Offset="1" Color="{ThemeResource FadeEnd}" />
                </LinearGradientBrush>
              </Border.Background>
            </Border>
          </Grid>
          <StackPanel x:Name="Form" VerticalAlignment="Center" Spacing="28">
            <StackPanel x:Name="Wordmark" Orientation="Horizontal" Spacing="9" />
            <StackPanel x:Name="Intro" Spacing="16">
              <TextBlock x:Name="Headline" FontSize="56" FontWeight="Bold" CharacterSpacing="-36"
                         TextAlignment="Left" TextWrapping="Wrap" AutomationProperties.HeadingLevel="Level1"
                         AutomationProperties.Name="Set up email.">
                <Run Text="Set up email"/><Run Text="." Foreground="{ThemeResource WelcomePeriod}"/>
              </TextBlock>
              <TextBlock FontSize="17" Foreground="{ThemeResource MutedBrush}" TextWrapping="Wrap"
                         x:Name="Services" />
            </StackPanel>
          </StackPanel>
        </Grid>
        """;

    private void Welcome()
    {
        var page = (Grid)XamlReader.Load(WelcomeXaml);
        var form = (StackPanel)page.FindName("Form");
        var wordmark = (StackPanel)page.FindName("Wordmark");
        var intro = (StackPanel)page.FindName("Intro");
        var headline = (TextBlock)page.FindName("Headline");
        ((TextBlock)page.FindName("Services")).Text = AccountSetup.SupportedMail(Accounts.Configured);
        var name = Theme.Text("Spoke");
        (name.FontSize, name.FontWeight, name.VerticalAlignment) = (21, FontWeights.SemiBold, VerticalAlignment.Center);
        wordmark.Children.Add(Art("icon.svg", 32));
        wordmark.Children.Add(name);
        var (fields, waiting, address) = AccountForm(intro: intro);
        form.Children.Add(fields);
        form.Children.Add(waiting);

        var preview = (Grid)page.FindName("Preview");
        var desktop = (Border)page.FindName("DesktopFrame");
        var phone = (Border)page.FindName("PhoneFrame");
        var view = StartPage("Sign in", page, double.PositiveInfinity, address);
        page.Margin = new(0);
        page.VerticalAlignment = VerticalAlignment.Stretch;
        view.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        view.SizeChanged += (_, _) => Fit();
        form.SizeChanged += (_, _) =>
        {
            Fit();
            if (form.ActualHeight + 48 > view.ActualHeight && address.FocusState != FocusState.Unfocused)
                address.StartBringIntoView();
        };
        preview.RegisterPropertyChangedCallback(UIElement.OpacityProperty, (_, _) => Fit());
        Fit();

        static Image Screen(string file, int resolution)
        {
            var image = Art(file, resolution);
            image.Width = image.Height = double.NaN;
            return image;
        }

        // The canvas never contributes to the form's measurement. In a short
        // window only the form scrolls, with focus still on the address.
        void Fit()
        {
            double width = view.ActualWidth, height = view.ActualHeight, scale = display.TextScaleFactor;
            if (width <= 0 || height <= 0) return;
            page.MinHeight = height;
            bool compact = height < 510 * scale;
            form.Width = Math.Min(406 * scale, Math.Max(0, width - 48));
            form.Spacing = compact ? 16 : 28;
            intro.Spacing = compact ? 8 : 16;
            headline.FontSize = Math.Clamp(form.Width / scale / 7.1, 30, compact ? 40 : 56);
            // Use native line metrics when Windows enlarges the text.
            headline.LineHeight = scale > 1 ? 0 : headline.FontSize * 1.08;
            headline.LineStackingStrategy = scale > 1 ? LineStackingStrategy.MaxHeight : LineStackingStrategy.BaselineToBaseline;

            double inset = Math.Max(width * 0.08, (width - 1320) / 2);
            double sideRoom = width - inset - form.Width - Math.Clamp(width * 0.055, 40, 96);
            double below = Math.Min(width * 0.61, height - form.ActualHeight - 88);
            bool room = preview.Opacity > 0 && form.ActualHeight > 0 && height >= form.ActualHeight + 48;
            bool side = room && sideRoom >= 400 && height >= 440;
            bool stack = room && !side && width >= 440 && below >= 245;
            form.HorizontalAlignment = side ? HorizontalAlignment.Left : HorizontalAlignment.Center;
            form.Margin = side ? new(inset, 24, 0, 24) : new(24, 24, 24, stack ? below + 64 : 24);
            preview.Visibility = Shown(side || stack);
            if (!side && !stack) return;

            desktop.Child ??= Screen("mac-inbox-dark.png", 720);
            phone.Child ??= Screen("android-thread-dark.png", 620);
            double w = preview.Width = Math.Min(930, side ? sideRoom : width);
            double h = preview.Height = side ? Math.Min(height - 24, w * 0.91) : below;
            preview.Margin = new(0, 0, side ? sideRoom - w : 0, 0);
            preview.HorizontalAlignment = side ? HorizontalAlignment.Right : HorizontalAlignment.Center;
            preview.VerticalAlignment = side && h < height * 0.7 ? VerticalAlignment.Center : VerticalAlignment.Bottom;
            preview.Clip = new RectangleGeometry { Rect = new(0, 0, w, h) };
            desktop.Width = Math.Max(w * 1.23, h * 1.58);
            desktop.Height = desktop.Width * 1544 / 2432;
            Canvas.SetLeft(desktop, w * 0.045);
            Canvas.SetTop(desktop, desktop.Width * 0.065);
            phone.Width = Math.Min(w * 0.335, h * 0.48);
            phone.Height = (phone.Width - 10) * 2338 / 1078 + 10;
            Canvas.SetLeft(phone, w * 0.54);
            Canvas.SetTop(phone, h * 0.30);
        }
    }
}
