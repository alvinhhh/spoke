using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;

namespace Spoke.Desktop;

internal static class Theme
{
    // WinUI looks here before its own accent colors, so standard controls follow. High Contrast keeps the person's colors.
    // Text sizes come from the built-in styles and follow the Windows text size setting.
    internal const string Xaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <Color x:Key="SystemAccentColor">#007C7A</Color>
              <Color x:Key="SystemAccentColorDark1">#006361</Color>
              <Color x:Key="SystemAccentColorDark2">#005553</Color>
              <Color x:Key="SystemAccentColorDark3">#003F3E</Color>
              <Color x:Key="SystemAccentColorLight1">#2F9B98</Color>
              <Color x:Key="SystemAccentColorLight2">#5CBDB9</Color>
              <Color x:Key="SystemAccentColorLight3">#8ED8D4</Color>
              <SolidColorBrush x:Key="PersonalMailboxBrush" Color="#44618C" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Color x:Key="SystemAccentColor">#007C7A</Color>
              <Color x:Key="SystemAccentColorDark1">#006361</Color>
              <Color x:Key="SystemAccentColorDark2">#005553</Color>
              <Color x:Key="SystemAccentColorDark3">#003F3E</Color>
              <Color x:Key="SystemAccentColorLight1">#2F9B98</Color>
              <Color x:Key="SystemAccentColorLight2">#5CBDB9</Color>
              <Color x:Key="SystemAccentColorLight3">#8ED8D4</Color>
              <SolidColorBrush x:Key="PersonalMailboxBrush" Color="#9DB8DC" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="PersonalMailboxBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
          <Style x:Key="SecondaryTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorSecondaryBrush}" />
          </Style>
          <Style x:Key="WorkMailboxTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource AccentTextFillColorPrimaryBrush}" />
          </Style>
          <Style x:Key="PersonalMailboxTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource PersonalMailboxBrush}" />
          </Style>
          <Style x:Key="WindowStyle" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource SolidBackgroundFillColorBaseBrush}" />
          </Style>
          <Style x:Key="LineStyle" TargetType="Rectangle">
            <Setter Property="Height" Value="1" />
            <Setter Property="Fill" Value="{ThemeResource DividerStrokeColorDefaultBrush}" />
          </Style>
          <Style x:Key="DividerStyle" TargetType="Thumb">
            <Setter Property="IsTabStop" Value="True" />
            <Setter Property="UseSystemFocusVisuals" Value="True" />
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="Thumb">
                  <Grid Background="Transparent">
                    <Rectangle Width="1" HorizontalAlignment="Center" Fill="{ThemeResource DividerStrokeColorDefaultBrush}" />
                  </Grid>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>
          <Style x:Key="EntryStyle" TargetType="ListViewItem" BasedOn="{StaticResource DefaultListViewItemStyle}">
            <Setter Property="Padding" Value="8,0,12,0" />
          </Style>
          <DataTemplate x:Key="EntryTemplate">
            <Grid ColumnSpacing="6">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="8" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" />
              </Grid.ColumnDefinitions>
              <Grid.RowDefinitions>
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
              </Grid.RowDefinitions>
              <Ellipse x:Name="Unread" Width="6" Height="6" VerticalAlignment="Center" Fill="{ThemeResource AccentTextFillColorPrimaryBrush}" />
              <TextBlock x:Name="From" Grid.Column="1" Style="{StaticResource BodyTextBlockStyle}" TextWrapping="NoWrap" />
              <TextBlock x:Name="Time" Grid.Column="2" VerticalAlignment="Center" Style="{StaticResource SecondaryTextStyle}" TextWrapping="NoWrap" />
              <TextBlock x:Name="Subject" Grid.Row="1" Grid.Column="1" Style="{StaticResource BodyTextBlockStyle}" TextWrapping="NoWrap" />
              <TextBlock x:Name="Marks" Grid.Row="1" Grid.Column="2" VerticalAlignment="Center" HorizontalAlignment="Right"
                         Style="{StaticResource SecondaryTextStyle}" FontFamily="{ThemeResource SymbolThemeFontFamily}" AutomationProperties.AccessibilityView="Raw" />
              <TextBlock x:Name="Preview" Grid.Row="2" Grid.Column="1" Grid.ColumnSpan="2" Style="{StaticResource SecondaryTextStyle}" TextWrapping="NoWrap" />
              <TextBlock x:Name="Mailbox" Grid.Row="3" Grid.Column="1" Grid.ColumnSpan="2" TextWrapping="NoWrap" />
            </Grid>
          </DataTemplate>
        </ResourceDictionary>
        """;

    public const string Body = "BodyTextBlockStyle", Strong = "BodyStrongTextBlockStyle", Heading = "SubtitleTextBlockStyle",
        Secondary = "SecondaryTextStyle";

    public static void Apply(ResourceDictionary resources)
    {
        resources.MergedDictionaries.Add(new XamlControlsResources());
        resources.MergedDictionaries.Add((ResourceDictionary)XamlReader.Load(Xaml));
    }

    public static T Get<T>(string key) => (T)Application.Current.Resources[key];

    public static TextBlock Text(string text, string style = Body)
    {
        var block = new TextBlock { Text = text, Style = Get<Style>(style) };
        if (style == Heading) AutomationProperties.SetHeadingLevel(block, AutomationHeadingLevel.Level1);
        else if (style == Strong) AutomationProperties.SetHeadingLevel(block, AutomationHeadingLevel.Level2);
        return block;
    }

    public static FontIcon Icon(string glyph) => new() { Glyph = glyph };

    // An address is always written out. Color only helps the eye, and never carries the identity alone.
    public static string MailboxStyle(Account account) => Personal(account) ? "PersonalMailboxTextStyle" : "WorkMailboxTextStyle";

    private static readonly HashSet<string> Consumer = new(StringComparer.OrdinalIgnoreCase)
    {
        "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com"
    };
    private static bool Personal(Account account) => account.Sample
        ? account.Id == "personal" : Consumer.Contains(account.Email[(account.Email.LastIndexOf('@') + 1)..]);
}
