using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Windows;
using System.Windows.Threading;
using Echoline.Core;

namespace Echoline.Gui;

/// <summary>
/// The cable list with live meters. Levels are polled 20 times a second; the list, states and
/// counters every 2 seconds. Device changes run on a worker thread (they can take seconds).
/// </summary>
public partial class MainWindow : Window
{
    private readonly ObservableCollection<CableRow> _rows = [];
    private readonly DispatcherTimer _meterTimer = new() { Interval = TimeSpan.FromMilliseconds(50) };
    private readonly DispatcherTimer _listTimer = new() { Interval = TimeSpan.FromSeconds(2) };
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _lastPoll;
    private bool _busy;

    /// <summary>Set by the app when the user picks Exit in the tray, so closing really closes.</summary>
    public bool ReallyClose { get; set; }

    public MainWindow()
    {
        InitializeComponent();
        CableList.ItemsSource = _rows;
        _meterTimer.Tick += (_, _) => PollMeters();
        _listTimer.Tick += (_, _) => { if (!_busy) Reload(); };
        Loaded += (_, _) => { Reload(); _meterTimer.Start(); _listTimer.Start(); };
        UpdateButtons();
    }

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        if (!ReallyClose)
        {
            e.Cancel = true;        // closing the window keeps the app in the tray
            Hide();
            return;
        }
        _meterTimer.Stop();
        _listTimer.Stop();
        foreach (var r in _rows) r.Dispose();
        base.OnClosing(e);
    }

    private void PollMeters()
    {
        double now = _clock.Elapsed.TotalSeconds;
        double dt = _lastPoll == 0 ? 0.05 : now - _lastPoll;
        _lastPoll = now;
        if (!IsVisible) return;      // hidden in the tray: no polling work
        foreach (var r in _rows) r.PollLevels(dt);
    }

    /// <summary>EcholineManager.exe --preview: shows made-up cables (no devices touched), to check the layout.</summary>
    public bool Preview { get; set; }

    private void Reload()
    {
        if (Preview)
        {
            if (_rows.Count == 0)
            {
                _rows.Add(new CableRow(new CableInfo(@"ROOT\MEDIA\0000", CableConfig.Default("CABLE"), CableState.Running, 0), preview: true));
                _rows.Add(new CableRow(new CableInfo(@"ROOT\MEDIA\0001", new CableConfig("Game", 96000, 24, 6, 97), CableState.Running, 0), preview: true));
                _rows.Add(new CableRow(new CableInfo(@"ROOT\MEDIA\0002", new CableConfig("Mic loop", 44100, 16, 1, 46), CableState.Disabled, 0), preview: true));
            }
            EmptyText.Visibility = Visibility.Collapsed;
            return;
        }
        IReadOnlyList<CableInfo> cables;
        try { cables = CableManager.List(); }
        catch (CableException e) { Status(e.Message); return; }

        var keep = new HashSet<string>(cables.Select(c => c.InstanceId), StringComparer.OrdinalIgnoreCase);
        foreach (var gone in _rows.Where(r => !keep.Contains(r.Info.InstanceId)).ToList())
        {
            gone.Dispose();
            _rows.Remove(gone);
        }
        for (int i = 0; i < cables.Count; i++)
        {
            var row = _rows.FirstOrDefault(r => r.Info.InstanceId.Equals(cables[i].InstanceId, StringComparison.OrdinalIgnoreCase));
            if (row == null) _rows.Insert(Math.Min(i, _rows.Count), new CableRow(cables[i]));
            else row.Refresh(cables[i]);
        }
        EmptyText.Visibility = _rows.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        UpdateButtons();
    }

    private CableRow? Selected => CableList.SelectedItem as CableRow;

    private void UpdateButtons()
    {
        bool sel = Selected != null && !_busy;
        AddButton.IsEnabled = !_busy;
        EditButton.IsEnabled = RemoveButton.IsEnabled = RestartButton.IsEnabled = sel;
    }

    private void Status(string text) => StatusText.Text = text;

    /// <summary>Runs a device change off the UI thread, then reloads.</summary>
    private async void Run(string doing, Func<bool> action, string done)
    {
        _busy = true;
        UpdateButtons();
        Status(doing);
        try
        {
            bool reboot = await Task.Run(action);
            string msg = done;
            if (CableManager.LastWarning is string w) msg += "  Warning: " + w;
            if (reboot) msg += "  Windows needs a reboot to finish (the cable was in use).";
            Status(msg);
        }
        catch (CableException e) { Status(e.Message); }
        finally
        {
            _busy = false;
            Reload();
        }
    }

    private void Add_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new CableDialog(CableConfig.Default(NextFreeName()), isNew: true) { Owner = this };
        if (dlg.ShowDialog() != true) return;
        var cfg = dlg.Result!;
        Run($"Adding '{cfg.Name}'…", () => CableManager.Add(cfg).NeedsReboot, $"Added '{cfg.Name}'.");
    }

    private void Edit_Click(object sender, RoutedEventArgs e)
    {
        if (Selected is not CableRow row || _busy) return;
        var dlg = new CableDialog(row.Info.Config, isNew: false) { Owner = this };
        if (dlg.ShowDialog() != true || dlg.Result == row.Info.Config) return;
        var info = row.Info;
        var cfg = dlg.Result!;
        Run($"Applying the new settings to '{info.Config.Name}' (it restarts)…", () => CableManager.Change(info, cfg), $"Updated '{cfg.Name}'.");
    }

    private void Restart_Click(object sender, RoutedEventArgs e)
    {
        if (Selected is not CableRow row) return;
        string id = row.Info.InstanceId, name = row.Name;
        Run($"Restarting '{name}'…", () => CableManager.Restart(id), $"Restarted '{name}'.");
    }

    private void Remove_Click(object sender, RoutedEventArgs e)
    {
        if (Selected is not CableRow row) return;
        string id = row.Info.InstanceId, name = row.Name;
        if (MessageBox.Show(this, $"Remove the cable '{name}'? Apps using it lose their audio device.", "Remove cable",
                            MessageBoxButton.OKCancel, MessageBoxImage.Warning) != MessageBoxResult.OK) return;
        Run($"Removing '{name}'…", () => CableManager.Remove(id), $"Removed '{name}'.");
    }

    private void CableList_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e) => UpdateButtons();

    private string NextFreeName()
    {
        var used = new HashSet<string>(_rows.Select(r => r.Name), StringComparer.OrdinalIgnoreCase);
        if (!used.Contains(CableConfig.DefaultName)) return CableConfig.DefaultName;
        for (int i = 2; ; i++) if (!used.Contains($"Cable {i}")) return $"Cable {i}";
    }
}
