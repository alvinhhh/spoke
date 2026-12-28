using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;

namespace Spoke.Desktop;

internal static class Theme
{
    // WinUI looks here before its own accent colors, so standard controls follow. High Contrast keeps the person's colors.
    // Text uses effective pixels and follows the Windows text size setting.
    internal const string Xaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <Color x:Key="SystemAccentColor">#12665F</Color>
              <Color x:Key="SystemAccentColorDark1">#105B55</Color>
              <Color x:Key="SystemAccentColorDark2">#0E504B</Color>
              <Color x:Key="SystemAccentColorDark3">#093F3B</Color>
              <Color x:Key="SystemAccentColorLight1">#40938A</Color>
              <Color x:Key="SystemAccentColorLight2">#90C6BF</Color>
              <Color x:Key="SystemAccentColorLight3">#E4F1EF</Color>
              <SolidColorBrush x:Key="CanvasBrush" Color="#FFFFFF" />
              <SolidColorBrush x:Key="SidebarBrush" Color="#F6F8FA" />
              <SolidColorBrush x:Key="InkBrush" Color="#202630" />
              <SolidColorBrush x:Key="MutedBrush" Color="#626D79" />
              <SolidColorBrush x:Key="StarBrush" Color="#AC6800" />
              <SolidColorBrush x:Key="AccentBrush" Color="#12665F" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Color x:Key="SystemAccentColor">#74D4C8</Color>
              <Color x:Key="SystemAccentColorDark1">#50B7A9</Color>
              <Color x:Key="SystemAccentColorDark2">#328D83</Color>
              <Color x:Key="SystemAccentColorDark3">#226C65</Color>
              <Color x:Key="SystemAccentColorLight1">#96E1D7</Color>
              <Color x:Key="SystemAccentColorLight2">#BCECE6</Color>
              <Color x:Key="SystemAccentColorLight3">#D9F6F2</Color>
              <SolidColorBrush x:Key="CanvasBrush" Color="#15191F" />
              <SolidColorBrush x:Key="SidebarBrush" Color="#1B2129" />
              <SolidColorBrush x:Key="InkBrush" Color="#EDF1F6" />
              <SolidColorBrush x:Key="MutedBrush" Color="#AAB6C3" />
              <SolidColorBrush x:Key="StarBrush" Color="#EEC069" />
              <SolidColorBrush x:Key="AccentBrush" Color="#74D4C8" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="CanvasBrush" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="InkBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="SidebarBrush" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="MutedBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="AccentBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="StarBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
          <Style x:Key="WindowStyle" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource CanvasBrush}" />
          </Style>
          <Style x:Key="InkTextStyle" TargetType="TextBlock" BasedOn="{StaticResource BodyStrongTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource InkBrush}" />
          </Style>
          <Style x:Key="SecondaryTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource MutedBrush}" />
          </Style>
          <Style x:Key="LineStyle" TargetType="Rectangle">
            <Setter Property="Height" Value="1" />
            <Setter Property="Fill" Value="{ThemeResource DividerStrokeColorDefaultBrush}" />
          </Style>
          <Style x:Key="FieldStyle" TargetType="TextBox" BasedOn="{StaticResource DefaultTextBoxStyle}">
            <Setter Property="Background" Value="Transparent" />
            <Setter Property="BorderBrush" Value="{ThemeResource DividerStrokeColorDefaultBrush}" />
            <Setter Property="BorderThickness" Value="0,0,0,1" />
            <Setter Property="CornerRadius" Value="0" />
            <Setter Property="Padding" Value="0,8,0,8" />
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
        </ResourceDictionary>
        """;

    // The native presenter paints selection, including when a container is reused.
    // Keyboard focus has its own outline: Ctrl+arrow can move it without changing the command targets.
    // High Contrast keeps the system selection mark and window colors so secondary text stays readable.
    internal const string RowsXaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <Thickness x:Key="RowFocusOuter">2</Thickness>
              <Thickness x:Key="RowFocusInner">0</Thickness>
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">False</x:Boolean>
              <SolidColorBrush x:Key="RowMutedBrush" Color="#596572" />
              <SolidColorBrush x:Key="ListViewItemFocusVisualPrimaryBrush" Color="#12665F" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPointerOver" Color="#F2F5F7" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPressed" Color="#E7ECF0" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelected" Color="#E4F1EF" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPointerOver" Color="#DBEDE9" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPressed" Color="#D1E6E2" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Thickness x:Key="RowFocusOuter">2</Thickness>
              <Thickness x:Key="RowFocusInner">0</Thickness>
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">False</x:Boolean>
              <SolidColorBrush x:Key="RowMutedBrush" Color="#AAB6C3" />
              <SolidColorBrush x:Key="ListViewItemFocusVisualPrimaryBrush" Color="#74D4C8" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPointerOver" Color="#212830" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPressed" Color="#2A333D" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelected" Color="#203B3B" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPointerOver" Color="#254342" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPressed" Color="#2A4A48" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <Thickness x:Key="RowFocusOuter">2</Thickness>
              <Thickness x:Key="RowFocusInner">1</Thickness>
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">True</x:Boolean>
              <SolidColorBrush x:Key="RowMutedBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemFocusVisualPrimaryBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemFocusVisualSecondaryBrush" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPointerOver" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemBackgroundPressed" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelected" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPointerOver" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPressed" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="ListViewItemForeground" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemForegroundPointerOver" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemForegroundPressed" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemForegroundSelected" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemForegroundSelectedPointerOver" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemForegroundSelectedPressed" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorBrush" Color="{ThemeResource SystemColorHighlightColor}" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPointerOverBrush" Color="{ThemeResource SystemColorHighlightColor}" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPressedBrush" Color="{ThemeResource SystemColorHighlightColor}" />
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>
          <CornerRadius x:Key="ListViewItemCornerRadius">6</CornerRadius>
          <CornerRadius x:Key="ListViewItemSelectionIndicatorCornerRadius">0</CornerRadius>
          <Style x:Key="RowStyle" TargetType="ListViewItem" BasedOn="{StaticResource DefaultListViewItemStyle}">
            <Setter Property="Padding" Value="16,0,16,0" />
            <Setter Property="VerticalContentAlignment" Value="Center" />
            <Setter Property="FocusVisualPrimaryThickness" Value="{ThemeResource RowFocusOuter}" />
            <Setter Property="FocusVisualSecondaryThickness" Value="{ThemeResource RowFocusInner}" />
            <Setter Property="FocusVisualMargin" Value="2,1" />
          </Style>
          <Style x:Key="RowTextStyle" TargetType="TextBlock" BasedOn="{StaticResource BodyTextBlockStyle}">
            <Setter Property="Foreground" Value="{ThemeResource InkBrush}" />
            <Setter Property="FontSize" Value="14" />
            <Setter Property="TextWrapping" Value="NoWrap" />
            <Setter Property="VerticalAlignment" Value="Center" />
          </Style>
          <Style x:Key="RowNoteStyle" TargetType="TextBlock" BasedOn="{StaticResource SecondaryTextStyle}">
            <Setter Property="Foreground" Value="{ThemeResource RowMutedBrush}" />
            <Setter Property="FontSize" Value="12" />
            <Setter Property="TextWrapping" Value="NoWrap" />
            <Setter Property="VerticalAlignment" Value="Center" />
          </Style>
          <Style x:Key="RowPreviewStyle" TargetType="TextBlock" BasedOn="{StaticResource RowNoteStyle}">
            <Setter Property="FontSize" Value="13" />
          </Style>
          <Style x:Key="RowMarkStyle" TargetType="TextBlock" BasedOn="{StaticResource RowNoteStyle}">
            <Setter Property="FontFamily" Value="{ThemeResource SymbolThemeFontFamily}" />
            <Setter Property="AutomationProperties.AccessibilityView" Value="Raw" />
          </Style>
          <Style x:Key="DayStyle" TargetType="ListViewHeaderItem">
            <Setter Property="Padding" Value="32,12,16,6" />
            <Setter Property="IsTabStop" Value="False" />
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="ListViewHeaderItem">
                  <ContentPresenter x:Name="ContentPresenter" Margin="{TemplateBinding Padding}" Content="{TemplateBinding Content}"
                                    ContentTemplate="{TemplateBinding ContentTemplate}" />
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>
          <DataTemplate x:Key="DayTemplate">
            <TextBlock Text="{Binding Name}" Style="{StaticResource SecondaryTextStyle}" FontWeight="SemiBold"
                       AutomationProperties.HeadingLevel="Level2" />
          </DataTemplate>
          <!-- Joins a row that has a match to show. After the context, literal text and hits take turns. -->
          <DataTemplate x:Key="MatchTemplate">
            <TextBlock x:Name="SearchPassage" TextTrimming="WordEllipsis" Style="{StaticResource RowPreviewStyle}"><Run /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource InkBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource InkBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource InkBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource InkBrush}" /><Run /></TextBlock>
          </DataTemplate>
          <ItemsPanelTemplate x:Key="RowsPanel">
            <ItemsStackPanel AreStickyGroupHeadersEnabled="False" CacheLength="2" />
          </ItemsPanelTemplate>
          <!-- The leading gutter holds the hover checkbox. The trailing column
               fits all four actions without displacing the mailbox or subject. -->
          <DataTemplate x:Key="LineTemplate">
            <Grid ColumnSpacing="10">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="6" />
                <ColumnDefinition Width="152" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" />
                <ColumnDefinition Width="Auto" MinWidth="128" />
              </Grid.ColumnDefinitions>
              <Ellipse x:Name="UnreadMark" Width="6" Height="6" Fill="{ThemeResource ListViewItemFocusVisualPrimaryBrush}"
                       VerticalAlignment="Center" Visibility="Collapsed" IsHitTestVisible="False" AutomationProperties.AccessibilityView="Raw" />
              <TextBlock x:Name="From" Grid.Column="1" Margin="0,0,6,0" TextTrimming="CharacterEllipsis" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" Grid.Column="3" TextAlignment="Right"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <TextBlock x:Name="Subject" TextTrimming="CharacterEllipsis" Grid.Column="2" Style="{StaticResource RowTextStyle}"><Run /><Run FontWeight="Normal" FontSize="13" Foreground="{ThemeResource RowMutedBrush}" /></TextBlock>
              <StackPanel x:Name="End" Grid.Column="4" Orientation="Horizontal" Spacing="8" HorizontalAlignment="Right">
                <TextBlock x:Name="Marks" Style="{StaticResource RowMarkStyle}" Text="&#xE723;" />
                <TextBlock x:Name="Star" Style="{StaticResource RowMarkStyle}" Foreground="{ThemeResource StarBrush}" Text="&#xE735;" />
                <TextBlock x:Name="Time" Style="{StaticResource RowNoteStyle}" TextAlignment="Right" Typography.NumeralAlignment="Tabular" />
              </StackPanel>
              <Grid x:Name="Slot" Grid.Column="4" HorizontalAlignment="Right" VerticalAlignment="Center" />
            </Grid>
          </DataTemplate>
          <DataTemplate x:Key="PreviewTemplate">
            <Grid ColumnSpacing="10">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="6" />
                <ColumnDefinition Width="152" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" />
                <ColumnDefinition Width="Auto" MinWidth="128" />
              </Grid.ColumnDefinitions>
              <Grid.RowDefinitions>
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
              </Grid.RowDefinitions>
              <Ellipse x:Name="UnreadMark" Width="6" Height="6" Fill="{ThemeResource ListViewItemFocusVisualPrimaryBrush}"
                       VerticalAlignment="Center" Visibility="Collapsed" IsHitTestVisible="False" AutomationProperties.AccessibilityView="Raw" />
              <TextBlock x:Name="From" Grid.Column="1" Margin="0,0,6,0" TextTrimming="CharacterEllipsis" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" Grid.Column="3" TextAlignment="Right"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <TextBlock x:Name="Subject" TextTrimming="CharacterEllipsis" Grid.Column="2" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Preview" TextTrimming="WordEllipsis" Grid.Column="2" Grid.Row="1" Grid.ColumnSpan="3"
                         Margin="0,3,0,0" Style="{StaticResource RowPreviewStyle}" />
              <StackPanel x:Name="End" Grid.Column="4" Orientation="Horizontal" Spacing="8" HorizontalAlignment="Right">
                <TextBlock x:Name="Marks" Style="{StaticResource RowMarkStyle}" Text="&#xE723;" />
                <TextBlock x:Name="Star" Style="{StaticResource RowMarkStyle}" Foreground="{ThemeResource StarBrush}" Text="&#xE735;" />
                <TextBlock x:Name="Time" Style="{StaticResource RowNoteStyle}" TextAlignment="Right" Typography.NumeralAlignment="Tabular" />
              </StackPanel>
              <Grid x:Name="Slot" Grid.Column="4" Margin="0,-5,0,-5" HorizontalAlignment="Right" VerticalAlignment="Center" />
            </Grid>
          </DataTemplate>
          <DataTemplate x:Key="StackTemplate">
            <Grid ColumnSpacing="10">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="6" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" />
                <ColumnDefinition Width="Auto" />
              </Grid.ColumnDefinitions>
              <Grid.RowDefinitions>
                <RowDefinition Height="Auto" />
                <!-- At large text sizes the account and time can move below the sender. -->
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
              </Grid.RowDefinitions>
              <Ellipse x:Name="UnreadMark" Width="6" Height="6" Fill="{ThemeResource ListViewItemFocusVisualPrimaryBrush}"
                       VerticalAlignment="Center" Visibility="Collapsed" IsHitTestVisible="False" AutomationProperties.AccessibilityView="Raw" />
              <TextBlock x:Name="From" Grid.Column="1" TextTrimming="CharacterEllipsis" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" Grid.Column="2" TextAlignment="Right"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <!-- A timestamp on its own line still reserves the strip's measured height. -->
              <StackPanel x:Name="End" Grid.Column="3" MinHeight="18" Orientation="Horizontal" Spacing="8" HorizontalAlignment="Right">
                <TextBlock x:Name="Marks" Style="{StaticResource RowMarkStyle}" Text="&#xE723;" />
                <TextBlock x:Name="Star" Style="{StaticResource RowMarkStyle}" Foreground="{ThemeResource StarBrush}" Text="&#xE735;" />
                <TextBlock x:Name="Time" Style="{StaticResource RowNoteStyle}" TextAlignment="Right" Typography.NumeralAlignment="Tabular" />
              </StackPanel>
              <TextBlock x:Name="Subject" TextTrimming="CharacterEllipsis" HorizontalAlignment="Left"
                         Grid.Row="2" Grid.Column="1" Grid.ColumnSpan="3" Margin="0,3,0,0" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Preview" TextTrimming="CharacterEllipsis" Grid.Row="3" Grid.Column="1" Grid.ColumnSpan="3" Style="{StaticResource RowPreviewStyle}" />
              <Grid x:Name="Slot" Grid.Column="3" Margin="0,-5,0,-5" HorizontalAlignment="Right" VerticalAlignment="Center" />
            </Grid>
          </DataTemplate>
        </ResourceDictionary>
        """;

    // A standard button drawn as an outline on the canvas. The edge is the muted text color, stronger under the pointer.
    // The button keeps its own text colors and focus mark. High Contrast keeps the whole system button.
    private const string OutlineXaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <SolidColorBrush x:Key="ButtonBackground" Color="Transparent" />
              <SolidColorBrush x:Key="ButtonBackgroundPointerOver" Color="#F2F5F7" />
              <SolidColorBrush x:Key="ButtonBackgroundPressed" Color="#E7ECF0" />
              <SolidColorBrush x:Key="ButtonBorderBrush" Color="#54626D79" />
              <SolidColorBrush x:Key="ButtonBorderBrushPointerOver" Color="#99626D79" />
              <SolidColorBrush x:Key="ButtonBorderBrushPressed" Color="#99626D79" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <SolidColorBrush x:Key="ButtonBackground" Color="Transparent" />
              <SolidColorBrush x:Key="ButtonBackgroundPointerOver" Color="#212830" />
              <SolidColorBrush x:Key="ButtonBackgroundPressed" Color="#2A333D" />
              <SolidColorBrush x:Key="ButtonBorderBrush" Color="#54AAB6C3" />
              <SolidColorBrush x:Key="ButtonBorderBrushPointerOver" Color="#99AAB6C3" />
              <SolidColorBrush x:Key="ButtonBorderBrushPressed" Color="#99AAB6C3" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast" />
          </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>
        """;

    public const string Body = "BodyTextBlockStyle", Strong = "BodyStrongTextBlockStyle", Heading = "SubtitleTextBlockStyle",
        Secondary = "SecondaryTextStyle", Subtle = "SubtleButtonStyle";

    public static void Apply(ResourceDictionary resources)
    {
        resources.MergedDictionaries.Add(new XamlControlsResources());
        resources.MergedDictionaries.Add((ResourceDictionary)XamlReader.Load(Xaml));
    }

    // Refers to the styles above, so it loads after Apply.
    public static ResourceDictionary Rows() => (ResourceDictionary)XamlReader.Load(RowsXaml);

    // Each button needs a dictionary of its own.
    public static ResourceDictionary Outline() => (ResourceDictionary)XamlReader.Load(OutlineXaml);

    public static T Get<T>(string key) => (T)Application.Current.Resources[key];

    public static TextBlock Text(string text, string style = Body)
    {
        var block = new TextBlock { Text = text, Style = Get<Style>(style) };
        if (style == Heading) AutomationProperties.SetHeadingLevel(block, AutomationHeadingLevel.Level1);
        else if (style == Strong) AutomationProperties.SetHeadingLevel(block, AutomationHeadingLevel.Level2);
        return block;
    }

    public static FontIcon Icon(string glyph) => new() { Glyph = glyph, FontSize = 16 };
}
