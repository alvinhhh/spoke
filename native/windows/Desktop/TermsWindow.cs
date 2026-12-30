using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed class TermsWindow : Window
{
    internal TermsWindow(MicrosoftTerms? terms, Action openWorkspace)
    {
        Title = "Spoke";
        const string components = "Windows SDK, Windows App SDK and .NET Library License";
        var panel = new Grid
        {
            Style = Theme.Get<Style>("WindowStyle"), Padding = new Thickness(24), RowSpacing = 16
        };
        Content = panel;
        panel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        panel.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        panel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        var heading = Theme.Text("Microsoft component terms", Theme.Heading);
        heading.TextWrapping = TextWrapping.Wrap;
        AutomationProperties.SetLiveSetting(heading, AutomationLiveSetting.Assertive);
        panel.Children.Add(heading);

        var actions = new StackPanel
        {
            Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 12
        };
        Grid.SetRow(actions, 2);
        panel.Children.Add(actions);
        var exit = new Button { Content = terms == null ? "Exit" : "Decline and exit" };
        exit.Click += (_, _) => Close();
        actions.Children.Add(exit);
        if (terms == null)
        {
            var error = Theme.Text("Couldn’t read the Microsoft terms. Reinstall Spoke or extract the full ZIP and try again.");
            error.TextWrapping = TextWrapping.Wrap;
            Grid.SetRow(error, 1);
            panel.Children.Add(error);
            return;
        }

        var reader = new TextBox
        {
            Header = components, IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            MaxLength = 0, MaxWidth = 880, HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch, Text = terms.Text
        };
        ScrollViewer.SetVerticalScrollBarVisibility(reader, ScrollBarVisibility.Auto);
        ScrollViewer.SetHorizontalScrollBarVisibility(reader, ScrollBarVisibility.Disabled);
        AutomationProperties.SetName(reader, components);
        Grid.SetRow(reader, 1);
        panel.Children.Add(reader);
        var accept = new Button { Content = "Accept", IsEnabled = false };
        actions.Children.Add(accept);
        reader.Loaded += (_, _) =>
        {
            // A multiline Windows text control can normalize line endings.
            accept.IsEnabled = reader.Text.ReplaceLineEndings("\n") == terms.Text.ReplaceLineEndings("\n");
            if (!accept.IsEnabled) heading.Text = "Couldn’t display the full Microsoft terms.";
            reader.Focus(FocusState.Programmatic);
        };
        accept.Click += (_, _) =>
        {
            if (!terms.Accept())
            {
                heading.Text = "Couldn’t save the decision. Check local storage and try again.";
                FrameworkElementAutomationPeer.FromElement(heading)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
                return;
            }
            accept.IsEnabled = false;
            openWorkspace();
            Close();
        };
    }
}
