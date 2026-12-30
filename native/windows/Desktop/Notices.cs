using System.IO;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private async Task ShowNotices()
    {
        var content = new Grid
        {
            Width = Math.Max(160, Math.Min(640, root.ActualWidth - 96)),
            Height = Math.Max(120, Math.Min(560, root.ActualHeight - 200))
        };
        var progress = new ProgressRing { IsActive = true, Width = 32, Height = 32 };
        AutomationProperties.SetName(progress, "Loading notices");
        content.Children.Add(progress);
        var viewer = new ContentDialog
        {
            Title = "Third-party notices", Content = content,
            CloseButtonText = "Close", DefaultButton = ContentDialogButton.Close
        };
        using var cancellation = new CancellationTokenSource();
        viewer.Opened += async (_, _) =>
        {
            try
            {
                var text = await Task.Run(() => File.ReadAllTextAsync(
                    Path.Combine(AppContext.BaseDirectory, "ThirdPartyNotices.txt"), cancellation.Token), cancellation.Token);
                if (cancellation.IsCancellationRequested) return;
                if (text.Length == 0) throw new IOException();
                var box = new TextBox
                {
                    Text = $"{App.CopyrightNotice}\r\n\r\n{text}", IsReadOnly = true, AcceptsReturn = true,
                    TextWrapping = TextWrapping.Wrap, MaxLength = 0,
                    HorizontalAlignment = HorizontalAlignment.Stretch,
                    VerticalAlignment = VerticalAlignment.Stretch
                };
                ScrollViewer.SetVerticalScrollBarVisibility(box, ScrollBarVisibility.Auto);
                ScrollViewer.SetHorizontalScrollBarVisibility(box, ScrollBarVisibility.Disabled);
                AutomationProperties.SetName(box, "Third-party notices");
                content.Children.Clear();
                content.Children.Add(box);
                box.Focus(FocusState.Programmatic);
            }
            catch (OperationCanceledException) { }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                if (cancellation.IsCancellationRequested) return;
                content.Children.Clear();
                content.Children.Add(Theme.Text("Couldn’t open the bundled notices. Reinstall Spoke and try again."));
            }
        };
        try { await Show(viewer); }
        finally { cancellation.Cancel(); }
    }
}
