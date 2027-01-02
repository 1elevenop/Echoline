using System.IO;
using System.Text.Json;
using System.Windows;
using System.Windows.Controls;
using Echoline.Core.Mixer;
using Microsoft.Win32;

namespace Echoline.Gui.Mixer;

public partial class ScenesWindow : Window
{
    private const string Filter = "Echoline scene (*.json)|*.json";
    private readonly MixerModel _model;
    private readonly SceneBank _bank;

    public ScenesWindow(MixerModel model, SceneBank bank, List<string> errors)
    {
        _bank = bank;
        _model = model;
        InitializeComponent();
        Shortcut.ItemsSource = new[] { "None" }.Concat(Enumerable.Range(1, 24).Select(n => $"F{n}")).ToList();
        ListSlots(0);
        Result.Text = string.Join(Environment.NewLine, errors);
    }

    private void ListSlots(int selected)
    {
        Slots.ItemsSource = Enumerable.Range(0, SceneBank.Count).Select(i =>
            $"{i + 1:00}   {_bank[i]?.Name ?? "Empty"}" + (_bank[i] is { Key: > 0 } s ? $"   F{s.Key}" : "")).ToList();
        Slots.SelectedIndex = selected;
    }

    private void SelectSlot(object sender, SelectionChangedEventArgs e)
    {
        if (Slots.SelectedIndex < 0) return;
        var s = _bank[Slots.SelectedIndex];
        SceneName.Text = s?.Name ?? "";
        Comment.Text = s?.Comment ?? "";
        Shortcut.SelectedIndex = s?.Key ?? 0;
        Result.Text = "";
    }

    private async Task Run(Func<int, Task<string>> action)
    {
        int slot = Slots.SelectedIndex;
        if (slot < 0) return;
        Controls.IsEnabled = false;
        try { Result.Text = await action(slot); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or EngineException or JsonException)
        {
            Result.Text = e.Message;
        }
        finally { Controls.IsEnabled = true; }
    }

    private Scene Current(int slot) => _bank[slot] ?? throw new EngineException("This slot is empty.");
    private bool Overwrite(int slot) => !_bank.Occupied(slot) ||
        MessageBox.Show(this, $"Replace scene {slot + 1}?", "Echoline", MessageBoxButton.YesNo, MessageBoxImage.Question) == MessageBoxResult.Yes;

    private async void Store_Click(object sender, RoutedEventArgs e) => await Run(async slot =>
    {
        if (!Overwrite(slot)) return "";
        var scene = new Scene(SceneName.Text.Trim(), Comment.Text, Shortcut.SelectedIndex, await _model.CaptureSceneAsync());
        await _bank.SaveAsync(slot, scene);
        ListSlots(slot);
        return "Mix stored.";
    });

    private async void Edit_Click(object sender, RoutedEventArgs e) => await Run(async slot =>
    {
        await _bank.SaveAsync(slot, new Scene(SceneName.Text.Trim(), Comment.Text, Shortcut.SelectedIndex, Current(slot).Mix));
        ListSlots(slot);
        return "Details saved.";
    });

    private async void Recall_Click(object sender, RoutedEventArgs e) => await Run(async slot =>
    {
        var scene = Current(slot);
        await _model.RecallSceneAsync(scene);
        return $"Recalled {scene.Name}.";
    });

    private async void Clear_Click(object sender, RoutedEventArgs e) => await Run(slot =>
    {
        if (MessageBox.Show(this, $"Clear scene {slot + 1}?", "Echoline", MessageBoxButton.YesNo,
                MessageBoxImage.Question) != MessageBoxResult.Yes) return Task.FromResult("");
        _bank.Clear(slot);
        ListSlots(slot);
        return Task.FromResult("Slot cleared.");
    });

    private async void Import_Click(object sender, RoutedEventArgs e) => await Run(async slot =>
    {
        var dialog = new OpenFileDialog { Filter = Filter };
        if (dialog.ShowDialog(this) != true || !Overwrite(slot)) return "";
        var scene = await SceneBank.ReadAsync(dialog.FileName);
        await _bank.SaveAsync(slot, scene with { Key = 0 });
        ListSlots(slot);
        return "Imported. Assign a recall key here.";
    });

    private async void Export_Click(object sender, RoutedEventArgs e) => await Run(async slot =>
    {
        var scene = Current(slot);
        var dialog = new SaveFileDialog { Filter = Filter, DefaultExt = ".json" };
        if (dialog.ShowDialog(this) != true) return "";
        await SceneBank.ExportAsync(dialog.FileName, scene);
        return "Scene exported.";
    });
}
