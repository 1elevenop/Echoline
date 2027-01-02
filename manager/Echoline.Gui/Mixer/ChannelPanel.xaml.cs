using System.Windows;
using System.Windows.Controls;
using Echoline.Core.Mixer;
using Microsoft.Win32;
using System.IO;
using System.Text.Json;

namespace Echoline.Gui.Mixer;

/// <summary>The details of the selected channel.</summary>
public partial class ChannelPanel : UserControl
{
    public event Action? CloseAsked;

    public ChannelPanel() => InitializeComponent();

    /// <summary>The apps of the selected app input.</summary>
    public AppList? Apps { set => AppsPart.DataContext = value; }

    private void Close_Click(object sender, RoutedEventArgs e) => CloseAsked?.Invoke();

    private ChannelPreset? _copy;
    private const string Filter = "Echoline preset (*.json)|*.json";

    private async Task RunPreset(Func<Channel, bool, Task<string>> action)
    {
        if (DataContext is not Channel channel) return;
        PresetActions.IsEnabled = false;
        PresetResult.Text = "";
        try
        {
            var result = await action(channel, OnlyEq.IsChecked == true);
            if (DataContext == channel) PresetResult.Text = result;
        }
        catch (Exception e) when (e is EngineException or IOException or UnauthorizedAccessException or JsonException)
        {
            PresetResult.Text = e.Message;
        }
        finally { PresetActions.IsEnabled = true; }
    }

    private async void Copy_Click(object sender, RoutedEventArgs e) => await RunPreset(async (channel, eq) =>
    {
        _copy = await channel.CaptureAsync(eq);
        return $"Copied from {channel.Label}.";
    });

    private async void Paste_Click(object sender, RoutedEventArgs e) => await RunPreset(async (channel, eq) =>
    {
        await channel.RestoreAsync(eq, _copy ?? throw new EngineException("Copy a preset first."));
        return "Preset applied.";
    });

    private async void Reset_Click(object sender, RoutedEventArgs e) => await RunPreset(async (channel, eq) =>
    {
        await channel.RestoreAsync(eq, null);
        return "Defaults restored.";
    });

    private async void Save_Click(object sender, RoutedEventArgs e) => await RunPreset(async (channel, eq) =>
    {
        var dialog = new SaveFileDialog { Filter = Filter, DefaultExt = ".json" };
        if (dialog.ShowDialog() != true) return "";
        var preset = await channel.CaptureAsync(eq);
        await File.WriteAllTextAsync(dialog.FileName, JsonSerializer.Serialize(preset));
        return "Preset saved.";
    });

    private async void Load_Click(object sender, RoutedEventArgs e) => await RunPreset(async (channel, eq) =>
    {
        var dialog = new OpenFileDialog { Filter = Filter };
        if (dialog.ShowDialog() != true) return "";
        await using var file = File.OpenRead(dialog.FileName);
        if (file.Length > 65536) throw new EngineException("Preset exceeds 64 KiB.");
        var preset = await JsonSerializer.DeserializeAsync<ChannelPreset>(file)
            ?? throw new EngineException("Empty preset.");
        await channel.RestoreAsync(eq, preset);
        return "Preset loaded.";
    });
    private void AsioPanel_Click(object sender, RoutedEventArgs e) => (DataContext as Channel)?.OpenAsioPanel();
}
