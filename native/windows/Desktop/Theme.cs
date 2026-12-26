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
              <Color x:Key="SystemAccentColor">#53514D</Color>
              <Color x:Key="SystemAccentColorDark1">#403F3C</Color>
              <Color x:Key="SystemAccentColorDark2">#31312F</Color>
              <Color x:Key="SystemAccentColorDark3">#212220</Color>
              <Color x:Key="SystemAccentColorLight1">#9C9A96</Color>
              <Color x:Key="SystemAccentColorLight2">#C4C3BF</Color>
              <Color x:Key="SystemAccentColorLight3">#EBEAE6</Color>
              <SolidColorBrush x:Key="CanvasBrush" Color="#FFFEFC" />
              <SolidColorBrush x:Key="InkBrush" Color="#A72D38" />
              <SolidColorBrush x:Key="UnreadBrush" Color="#B3402E" />
              <SolidColorBrush x:Key="StarBrush" Color="#AC6800" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Color x:Key="SystemAccentColor">#53514D</Color>
              <Color x:Key="SystemAccentColorDark1">#403F3C</Color>
              <Color x:Key="SystemAccentColorDark2">#31312F</Color>
              <Color x:Key="SystemAccentColorDark3">#212220</Color>
              <Color x:Key="SystemAccentColorLight1">#9C9A96</Color>
              <Color x:Key="SystemAccentColorLight2">#C4C3BF</Color>
              <Color x:Key="SystemAccentColorLight3">#EBEAE6</Color>
              <SolidColorBrush x:Key="CanvasBrush" Color="#191A1B" />
              <SolidColorBrush x:Key="InkBrush" Color="#FF9B9F" />
              <SolidColorBrush x:Key="UnreadBrush" Color="#FF9077" />
              <SolidColorBrush x:Key="StarBrush" Color="#EEC069" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="CanvasBrush" Color="{ThemeResource SystemColorWindowColor}" />
              <SolidColorBrush x:Key="InkBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
              <SolidColorBrush x:Key="UnreadBrush" Color="{ThemeResource SystemColorWindowTextColor}" />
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
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorSecondaryBrush}" />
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
              <Thickness x:Key="RowFocusOuter">1</Thickness>
              <Thickness x:Key="RowFocusInner">0</Thickness>
              <Thickness x:Key="RowFocusMargin">-1</Thickness>
              <SolidColorBrush x:Key="ListViewItemFocusVisualPrimaryBrush" Color="#90000000" />
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">True</x:Boolean>
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorBrush" Color="#9E392D" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPointerOverBrush" Color="#9E392D" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPressedBrush" Color="#9E392D" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelected" Color="#17755237" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPointerOver" Color="#21755237" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPressed" Color="#2E755237" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="Dark">
              <Thickness x:Key="RowFocusOuter">1</Thickness>
              <Thickness x:Key="RowFocusInner">0</Thickness>
              <Thickness x:Key="RowFocusMargin">-1</Thickness>
              <SolidColorBrush x:Key="ListViewItemFocusVisualPrimaryBrush" Color="#90FFFFFF" />
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">True</x:Boolean>
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorBrush" Color="#FFAD95" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPointerOverBrush" Color="#FFAD95" />
              <SolidColorBrush x:Key="ListViewItemSelectionIndicatorPressedBrush" Color="#FFAD95" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelected" Color="#23FFE1C2" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPointerOver" Color="#2DFFE1C2" />
              <SolidColorBrush x:Key="ListViewItemBackgroundSelectedPressed" Color="#37FFE1C2" />
            </ResourceDictionary>
            <ResourceDictionary x:Key="HighContrast">
              <Thickness x:Key="RowFocusOuter">2</Thickness>
              <Thickness x:Key="RowFocusInner">1</Thickness>
              <Thickness x:Key="RowFocusMargin">-3</Thickness>
              <x:Boolean x:Key="ListViewItemSelectionIndicatorVisualEnabled">True</x:Boolean>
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
          <CornerRadius x:Key="ListViewItemCornerRadius">0</CornerRadius>
          <CornerRadius x:Key="ListViewItemSelectionIndicatorCornerRadius">0</CornerRadius>
          <Style x:Key="RowStyle" TargetType="ListViewItem" BasedOn="{StaticResource DefaultListViewItemStyle}">
            <Setter Property="Padding" Value="16,0,16,0" />
            <Setter Property="FocusVisualPrimaryThickness" Value="{ThemeResource RowFocusOuter}" />
            <Setter Property="FocusVisualSecondaryThickness" Value="{ThemeResource RowFocusInner}" />
            <Setter Property="FocusVisualMargin" Value="{ThemeResource RowFocusMargin}" />
          </Style>
          <Style x:Key="RowTextStyle" TargetType="TextBlock" BasedOn="{StaticResource BodyTextBlockStyle}">
            <Setter Property="TextWrapping" Value="NoWrap" />
            <Setter Property="VerticalAlignment" Value="Center" />
          </Style>
          <Style x:Key="RowNoteStyle" TargetType="TextBlock" BasedOn="{StaticResource SecondaryTextStyle}">
            <Setter Property="TextWrapping" Value="NoWrap" />
            <Setter Property="VerticalAlignment" Value="Center" />
          </Style>
          <Style x:Key="RowMarkStyle" TargetType="TextBlock" BasedOn="{StaticResource RowNoteStyle}">
            <Setter Property="FontFamily" Value="{ThemeResource SymbolThemeFontFamily}" />
            <Setter Property="AutomationProperties.AccessibilityView" Value="Raw" />
          </Style>
          <Style x:Key="DayStyle" TargetType="ListViewHeaderItem">
            <Setter Property="Padding" Value="32,20,16,6" />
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
            <TextBlock x:Name="SearchPassage" TextTrimming="WordEllipsis" Style="{StaticResource RowNoteStyle}"><Run /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource TextFillColorPrimaryBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource TextFillColorPrimaryBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource TextFillColorPrimaryBrush}" /><Run
              /><Run FontWeight="SemiBold" Foreground="{ThemeResource TextFillColorPrimaryBrush}" /><Run /></TextBlock>
          </DataTemplate>
          <ItemsPanelTemplate x:Key="RowsPanel">
            <ItemsStackPanel AreStickyGroupHeadersEnabled="False" CacheLength="2" />
          </ItemsPanelTemplate>
          <DataTemplate x:Key="LineTemplate">
            <Grid ColumnSpacing="10">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="6" />
                <ColumnDefinition Width="138" />
                <ColumnDefinition Width="Auto" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" MinWidth="100" />
              </Grid.ColumnDefinitions>
              <Ellipse x:Name="Unread" Width="6" Height="6" VerticalAlignment="Center" Fill="{ThemeResource UnreadBrush}" />
              <TextBlock x:Name="From" Grid.Column="1" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" FontWeight="SemiBold" Grid.Column="2" Width="56" TextAlignment="Left"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <TextBlock x:Name="Subject" TextTrimming="WordEllipsis" Grid.Column="3" Style="{StaticResource RowTextStyle}"><Run /><Run FontWeight="Normal" Foreground="{ThemeResource TextFillColorSecondaryBrush}" /></TextBlock>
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
                <ColumnDefinition Width="138" />
                <ColumnDefinition Width="Auto" />
                <ColumnDefinition Width="*" />
                <ColumnDefinition Width="Auto" MinWidth="100" />
              </Grid.ColumnDefinitions>
              <Grid.RowDefinitions>
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
              </Grid.RowDefinitions>
              <Ellipse x:Name="Unread" Width="6" Height="6" VerticalAlignment="Center" Fill="{ThemeResource UnreadBrush}" />
              <TextBlock x:Name="From" Grid.Column="1" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" FontWeight="SemiBold" Grid.Column="2" Width="56" TextAlignment="Left"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <TextBlock x:Name="Subject" TextTrimming="WordEllipsis" Grid.Column="3" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Preview" TextTrimming="WordEllipsis" Grid.Column="3" Grid.Row="1" Grid.ColumnSpan="2" Style="{StaticResource RowNoteStyle}" />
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
                <RowDefinition Height="Auto" />
                <RowDefinition Height="Auto" />
              </Grid.RowDefinitions>
              <Ellipse x:Name="Unread" Width="6" Height="6" VerticalAlignment="Center" Fill="{ThemeResource UnreadBrush}" />
              <TextBlock x:Name="From" Grid.Column="1" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Mailbox" FontWeight="SemiBold" Grid.Column="2" MinWidth="52" MaxWidth="96" TextAlignment="Left"
                         Style="{StaticResource RowNoteStyle}" TextTrimming="CharacterEllipsis" />
              <StackPanel x:Name="End" Grid.Column="3" Orientation="Horizontal" Spacing="8" HorizontalAlignment="Right">
                <TextBlock x:Name="Marks" Style="{StaticResource RowMarkStyle}" Text="&#xE723;" />
                <TextBlock x:Name="Star" Style="{StaticResource RowMarkStyle}" Foreground="{ThemeResource StarBrush}" Text="&#xE735;" />
                <TextBlock x:Name="Time" Style="{StaticResource RowNoteStyle}" TextAlignment="Right" Typography.NumeralAlignment="Tabular" />
              </StackPanel>
              <TextBlock x:Name="Subject" TextTrimming="WordEllipsis" Grid.Row="1" Grid.Column="1" Grid.ColumnSpan="3" Style="{StaticResource RowTextStyle}" />
              <TextBlock x:Name="Preview" TextTrimming="WordEllipsis" Grid.Row="2" Grid.Column="1" Grid.ColumnSpan="3" Style="{StaticResource RowNoteStyle}" />
              <Grid x:Name="Slot" Grid.Column="3" Margin="0,-5,0,-5" HorizontalAlignment="Right" VerticalAlignment="Center" />
            </Grid>
          </DataTemplate>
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
