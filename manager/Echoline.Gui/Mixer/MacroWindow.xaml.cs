using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Echoline.Core.Mixer;
using Microsoft.Win32;

namespace Echoline.Gui.Mixer;

public partial class MacroWindow : Window
{
    private readonly MacroBank _bank;
    private readonly MacroPad _pad;
    private readonly Brush[] _colors = [Brushes.DimGray, Brushes.SteelBlue, Brushes.SeaGreen, Brushes.Firebrick, Brushes.DarkOrange, Brushes.MediumPurple];
    private int _editing;
    private string _image = "";

    public MacroWindow(MacroBank bank, MacroPad pad)
    {
        InitializeComponent();
        _bank = bank;
        _pad = pad;
        ColorChoice.ItemsSource = MacroBank.Colors;
        Shortcut.ItemsSource = new[] { "No key" }.Concat(Enumerable.Range(1, 24).Select(k => $"Ctrl+F{k}")).ToList();
        for (int i = 0; i < MacroBank.Count; i++)
        {
            int slot = i;
            var b = new Button { Margin = new Thickness(2), Height = 63, Padding = new Thickness(3) };
            b.PreviewMouseRightButtonUp += (_, e) => { e.Handled = true; Edit(slot); };
            b.PreviewMouseLeftButtonDown += (_, e) =>
            {
                e.Handled = true;
                if (_bank[slot] == null) { Edit(slot); return; }
                if (b.CaptureMouse()) _pad.Press(slot);
            };
            b.PreviewMouseLeftButtonUp += (_, _) => b.ReleaseMouseCapture();
            b.LostMouseCapture += (_, _) => _pad.Release(slot);
            b.Click += (_, _) => { if (_bank[slot] == null) Edit(slot); else { _pad.Press(slot); _pad.Release(slot); } };
            Pads.Children.Add(b);
            Draw(slot);
        }
        Edit(0);
        _pad.Changed += Draw;
        _pad.Error += ShowError;
        Closed += (_, _) => { _pad.Changed -= Draw; _pad.Error -= ShowError; _pad.ReleaseAll(); };
        Deactivated += (_, _) => { for (int i = 0; i < MacroBank.Count; i++) _pad.Release(i); };
    }

    private void ShowError(string message) => Result.Text = message;

    private static BitmapImage? Picture(string path)
    {
        if (string.IsNullOrWhiteSpace(path)) return null;
        if (!Path.IsPathFullyQualified(path) || path.StartsWith(@"\\", StringComparison.Ordinal))
            throw new EngineException("Select a local picture.");
        using var input = File.OpenRead(path);
        if (input.Length > 4 * 1024 * 1024) throw new EngineException("Picture exceeds 4 MiB.");
        var image = new BitmapImage();
        image.BeginInit();
        image.CacheOption = BitmapCacheOption.OnLoad;
        image.DecodePixelWidth = 60;
        image.StreamSource = input;
        image.EndInit();
        image.Freeze();
        return image;
    }

    private void Draw(int i)
    {
        var b = (Button)Pads.Children[i];
        var m = _bank[i];
        b.BorderBrush = _colors[m?.Color ?? 0];
        b.BorderThickness = new Thickness(1, 1, 1, 4);
        b.Background = _pad.IsOn(i) ? b.BorderBrush : Brushes.Transparent;
        string title = m?.Label ?? $"{i + 1:00}  +";
        b.ToolTip = title + (m is { Shortcut: > 0 } ? $" · Ctrl+F{m.Shortcut}" : "");
        var panel = new StackPanel();
        if (m is { Image.Length: > 0 })
        {
            try { panel.Children.Add(new Image { Source = Picture(m.Image), Height = 26 }); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or NotSupportedException or EngineException or ArgumentException)
            { Result.Text = ex.Message; }
        }
        panel.Children.Add(new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis, HorizontalAlignment = HorizontalAlignment.Center });
        b.Content = panel;
        System.Windows.Automation.AutomationProperties.SetName(b, title);
    }

    private void Edit(int i)
    {
        var m = _bank[i];
        _editing = i;
        TitleText.Text = $"Button {i + 1:00}";
        Label.Text = m?.Label ?? "";
        ColorChoice.SelectedIndex = m?.Color ?? 0;
        ToggleMode.IsChecked = m?.Toggle ?? false;
        Shortcut.SelectedIndex = m?.Shortcut ?? 0;
        Down.Text = m?.Press ?? "";
        Up.Text = m?.Release ?? "";
        _image = m?.Image ?? "";
        ImageLabel.Text = Path.GetFileName(_image);
    }

    private void Picture_Click(object sender, RoutedEventArgs e)
    {
        var file = new OpenFileDialog { Filter = "Local image|*.png;*.jpg;*.jpeg;*.bmp" };
        if (file.ShowDialog(this) != true) return;
        _image = file.FileName;
        ImageLabel.Text = Path.GetFileName(_image);
    }

    private async Task WriteAsync(MacroButton? value)
    {
        int i = _editing;
        Editor.IsEnabled = false;
        Pads.IsEnabled = false;
        try
        {
            if (value != null) Picture(value.Image);
            _pad.Release(i, true);
            await _bank.SaveAsync(i, value);
            Draw(i);
            Edit(i);
            Result.Text = value == null ? "Button cleared." : "Button saved.";
        }
        catch (Exception ex) when (ex is EngineException or IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException)
        { Result.Text = ex.Message; }
        finally { Editor.IsEnabled = true; Pads.IsEnabled = true; }
    }

    private async void Save_Click(object sender, RoutedEventArgs e) =>
        await WriteAsync(new MacroButton(Label.Text.Trim(), ColorChoice.SelectedIndex, ToggleMode.IsChecked == true,
            Shortcut.SelectedIndex, Down.Text.Trim(), Up.Text.Trim(), _image));

    private async void Clear_Click(object sender, RoutedEventArgs e)
    {
        if (MessageBox.Show(this, $"Clear button {_editing + 1}?", "Echoline", MessageBoxButton.YesNo) == MessageBoxResult.Yes)
            await WriteAsync(null);
    }
}
