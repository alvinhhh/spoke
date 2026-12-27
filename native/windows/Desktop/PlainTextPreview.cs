using System.Text.RegularExpressions;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace Spoke.Desktop;

// A small text file over the message it came with. The text stays in memory, and nothing in it is a link or a command.
// Only one dialog can be open, and files are listed inside dialogs too, so this is a flyout.
internal static class PlainTextPreview
{
    // Without text, the note says why. The flyout goes when the row that opened it does.
    public static Flyout Show(FrameworkElement opener, string name, string? text, string note, double scale)
    {
        var host = opener.XamlRoot;
        var focus = opener is Control { FocusState: FocusState.Keyboard } ? FocusState.Keyboard : FocusState.Programmatic;
        var flyout = new Flyout
        {
            Placement = FlyoutPlacementMode.Full, ShouldConstrainToRootBounds = true, LightDismissOverlayMode = LightDismissOverlayMode.On
        };

        // Show where a filename contains line breaks or direction overrides without changing the attachment.
        var displayName = Regex.Replace(name, @"[\p{Cc}\p{Zl}\p{Zp}\u061C\u200E\u200F\u202A-\u202E\u2066-\u206F]", "\uFFFD");
        var heading = Theme.Text(displayName, Theme.Strong);
        heading.TextWrapping = TextWrapping.NoWrap;
        heading.TextTrimming = TextTrimming.CharacterEllipsis;
        ToolTipService.SetToolTip(heading, new TextBlock { Text = displayName, TextWrapping = TextWrapping.Wrap, MaxWidth = 420 });
        var title = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        title.Children.Add(heading);
        // The window and a dialog below can each have a button named Close as well.
        var close = new Button
        {
            Content = "Close", VerticalAlignment = VerticalAlignment.Center,
            UseSystemFocusVisuals = true, FocusVisualMargin = new(0)
        };
        AutomationProperties.SetName(close, "Close preview");
        AutomationProperties.SetAcceleratorKey(close, "Esc");
        ToolTipService.SetToolTip(close, "Close preview (Esc)");
        close.Click += (_, _) => flyout.Hide();

        FrameworkElement body;
        Control first = close;
        if (string.IsNullOrEmpty(text))
        {
            var reason = text == null ? note : "This file is empty.";
            body = Theme.Text(reason);
            // The focus starts on the button, so a screen reader hears the reason with it.
            AutomationProperties.SetHelpText(close, reason);
        }
        else
        {
            title.Children.Add(Theme.Text(note, Theme.Secondary));
            // A read-only field can be selected and scrolled with the keyboard. It must accept line breaks before it gets the text.
            var box = new TextBox
            {
                AcceptsReturn = true, IsReadOnly = true, TextWrapping = TextWrapping.Wrap, IsSpellCheckEnabled = false,
                IsTextPredictionEnabled = false, FontFamily = new FontFamily("Consolas"), Padding = new(12, 10, 12, 10), MinHeight = 120
            };
            ScrollViewer.SetVerticalScrollBarVisibility(box, ScrollBarVisibility.Auto);
            AutomationProperties.SetName(box, "Text of " + displayName);
            box.Text = text;
            body = box;
            first = box;
        }

        var page = new Grid { ColumnSpacing = 12, RowSpacing = 12 };
        page.ColumnDefinitions.Add(new());
        page.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        page.RowDefinitions.Add(new() { Height = GridLength.Auto });
        page.RowDefinitions.Add(new());
        Grid.SetColumn(close, 1);
        Grid.SetRow(body, 1);
        Grid.SetColumnSpan(body, 2);
        page.Children.Add(title);
        page.Children.Add(body);
        page.Children.Add(close);
        // Tab goes from the text to the button.
        flyout.Content = page;

        // Stays inside the window and below its title bar. A smaller window shrinks it, a larger one leaves it as it is.
        (double Width, double Height) Room() =>
            (Math.Clamp(host.Size.Width - 80, 200, 640 * scale), Math.Clamp(host.Size.Height - 112, 160, 560 * scale));
        var most = Room();
        void Fit()
        {
            var room = Room();
            (page.Width, page.MaxHeight) = (Math.Min(most.Width, room.Width), Math.Min(most.Height, room.Height));
        }
        Fit();
        // The standard flyout is narrower than a line of text. The extra room is its padding and border.
        var presenter = new Style(typeof(FlyoutPresenter)) { BasedOn = Theme.Get<Style>("DefaultFlyoutPresenterStyle") };
        presenter.Setters.Add(new Setter(FrameworkElement.MaxWidthProperty, most.Width + 40));
        presenter.Setters.Add(new Setter(FrameworkElement.MaxHeightProperty, most.Height + 40));
        presenter.Setters.Add(new Setter(AutomationProperties.NameProperty, "Text preview, " + displayName));
        flyout.FlyoutPresenterStyle = presenter;

        void Resized(XamlRoot sender, XamlRootChangedEventArgs e) => Fit();
        void Gone(object sender, RoutedEventArgs e) => flyout.Hide();
        flyout.Opened += (_, _) => first.Focus(focus);
        flyout.Closed += (_, _) =>
        {
            host.Changed -= Resized;
            opener.Unloaded -= Gone;
        };
        host.Changed += Resized;
        opener.Unloaded += Gone;
        flyout.ShowAt(opener);
        return flyout;
    }
}
