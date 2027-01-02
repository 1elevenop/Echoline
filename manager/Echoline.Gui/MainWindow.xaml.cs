using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Threading;
using Echoline.Core;
using Echoline.Core.Mixer;
using Echoline.Gui.Controls;
using Echoline.Gui.Mixer;

namespace Echoline.Gui;

/// <summary>
/// Cables, Settings and About. Levels are polled 20 times a second; the counters and (on a worker
/// thread) the apps on each cable every 2 seconds. The cable list is read again when Windows says a
/// device changed, and every 10 seconds in case a message is missed. A hidden or minimized window
/// polls nothing. Device changes run on a worker thread too (they can take seconds).
/// </summary>
public partial class MainWindow : Window
{
    private readonly ObservableCollection<CableRow> _rows = [];
    private readonly DispatcherTimer _meterTimer = new() { Interval = TimeSpan.FromMilliseconds(50) };
    private readonly DispatcherTimer _listTimer = new() { Interval = TimeSpan.FromSeconds(2) };
    /// <summary>Runs once, shortly after the last of a burst of device messages.</summary>
    private readonly DispatcherTimer _deviceTimer = new() { Interval = TimeSpan.FromMilliseconds(300) };
    private readonly DispatcherTimer _spinTimer = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _lastPoll, _lastSecond;
    private bool _busy, _scanning, _loadingSettings, _polling;
    private int _spin, _ticks;

    /// <summary>Set by the app when the user picks Exit in the tray, so closing really closes.</summary>
    public bool ReallyClose { get; set; }

    /// <summary>EcholineManager.exe --preview: shows made-up cables (no devices touched), to check the layout.</summary>
    public bool Preview { get; set; }
    /// <summary>How changes are made: directly when elevated, through the Echoline service otherwise (M9).</summary>
    public Echoline.Core.Service.ICableChanges Changes { get; set; } = Echoline.Core.Service.CableChanges.For();

    public AppSettings Settings { get; }

    public MainWindow(AppSettings settings)
    {
        Settings = settings;
        Topmost = settings.PinMixer;
        InitializeComponent();
        CableList.ItemsSource = _rows;
        FitToScreen();

        string version = Assembly.GetExecutingAssembly().GetName().Version?.ToString(3) ?? "";
        VersionText.Text = $"v{version}";
        AboutVersion.Text = $"Version {version}";
        UpdateStatus.Text = $"Version {version}. Not checked yet.";
        LoadSettingsUi();

        _meterTimer.Tick += (_, _) => PollMeters();
        _listTimer.Tick += (_, _) =>
        {
            // A cable that just started may not answer yet: keep trying until its meters work.
            if (!_busy && (++_ticks % 5 == 0 || _rows.Any(r => r.WaitsForMonitor))) Reload();
            else foreach (var r in _rows) r.RefreshCounters();
            ScanApps();
        };
        _deviceTimer.Tick += (_, _) => { _deviceTimer.Stop(); _mixerPage?.DevicesChanged(); if (_polling && !_busy) Reload(); };
        _spinTimer.Tick += (_, _) => StatusSpinner.Text = "[" + @"-\|/"[_spin++ % 4] + "]";
        SourceInitialized += (_, _) =>
        {
            ThemeManager.ApplyTitleBar(this);
            HwndSource.FromHwnd(new WindowInteropHelper(this).Handle)?.AddHook(OnMessage);
        };
        Loaded += (_, _) =>
        {
            PreviewBadge.Visibility = Preview ? Visibility.Visible : Visibility.Collapsed;
            // Without the engine's file (an older release folder) there is no mixer.
            NavMixer.Visibility = Preview || EngineProcess.Exists ? Visibility.Visible : Visibility.Collapsed;
            UpdatePolling();
        };
        IsVisibleChanged += (_, _) => UpdatePolling();
        StateChanged += (_, _) => UpdatePolling();
    }

    /// <summary>Polls only while somebody can see the window; catches up at once when it is shown again.</summary>
    private void UpdatePolling()
    {
        bool seen = IsLoaded && IsVisible && WindowState != WindowState.Minimized;
        _mixerPage?.SetActive(seen && NavMixer.IsChecked == true);
        if (seen == _polling) return;
        _polling = seen;
        if (seen)
        {
            _lastPoll = 0;
            if (!_busy) Reload();
            ScanApps();
            _meterTimer.Start();
            _listTimer.Start();
        }
        else
        {
            _meterTimer.Stop();
            _listTimer.Stop();
        }
    }

    /// <summary>Windows sends WM_DEVICECHANGE / DBT_DEVNODES_CHANGED to every window when a device comes, goes or changes.</summary>
    private IntPtr OnMessage(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        // Block only user-initiated move and resize. Windows can still reposition
        // the app when a display goes away, and the tray can still restore it.
        if (Settings.LockWindow && msg == 0x0112 && (wParam.ToInt32() & 0xfff0) is 0xf000 or 0xf010)
        {
            handled = true;
            return IntPtr.Zero;
        }
        if (msg == 0x0319 && _mixer is { IsRunning: true } model && Settings.VolumeBus is >= 0 and < 8)
        {
            int command = (int)((lParam.ToInt64() >> 16) & 0xfff);
            if (command is 8 or 9 or 10)
            {
                var channel = model.Buses[Settings.VolumeBus];
                if (command == 8) channel.Mute.On = !channel.Mute.On;
                else channel.Gain.Value = Math.Clamp(channel.Gain.Value + (command == 10 ? 1 : -1), -60, 12);
                handled = true;
                return new IntPtr(1);
            }
        }
        if (msg == 0x0219 && wParam == 7)
        {
            _deviceTimer.Stop();
            _deviceTimer.Start();
        }
        return IntPtr.Zero;
    }

    /// <summary>Starts at a size that fits the screen (1366x768 laptops included).</summary>
    private void FitToScreen()
    {
        var area = SystemParameters.WorkArea;
        Width = Math.Max(MinWidth, Math.Min(Width, area.Width - 40));
        Height = Math.Max(MinHeight, Math.Min(Height, area.Height - 40));
    }

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        if (!ReallyClose && Settings.CloseToTray)
        {
            e.Cancel = true;        // closing the window keeps the app in the tray
            Hide();
            return;
        }
        _meterTimer.Stop();
        _listTimer.Stop();
        _deviceTimer.Stop();
        foreach (var r in _rows) r.Dispose();
        base.OnClosing(e);
        if (!ReallyClose) Dispatcher.BeginInvoke(() => ((App)Application.Current).Quit());   // tray off: closing quits
    }

    // ---------------------------------------------------------------- polling
    private void PollMeters()
    {
        double now = _clock.Elapsed.TotalSeconds;
        double dt = _lastPoll == 0 ? 0.05 : now - _lastPoll;
        _lastPoll = now;
        foreach (var r in _rows) r.PollLevels(dt);
        if (now - _lastSecond >= 1)
        {
            _lastSecond = now;
            foreach (var r in _rows) r.UpdateUptime();
        }
        UpdateTotals();
    }

    private void UpdateTotals()
    {
        int live = _rows.Count(r => r.Live);
        TotalCables.Text = _rows.Count.ToString();
        TotalLive.Text = live.ToString();
        LiveDot.Visibility = live > 0 ? Visibility.Visible : Visibility.Hidden;
        ulong drops = 0;
        foreach (var r in _rows) drops += r.Dropouts;
        TotalDrops.Text = drops.ToString("N0");
        TotalDrops.Foreground = (System.Windows.Media.Brush)FindResource(drops > 0 ? "Bad" : "Text.Primary");
        NavCountText.Text = _rows.Count.ToString();
    }

    private void Reload()
    {
        if (Preview)
        {
            if (_rows.Count == 0) AddPreviewRows();
            EmptyState.Visibility = Visibility.Collapsed;
            DriverText.Text = "Preview mode";
            UpdateTotals();
            return;
        }
        IReadOnlyList<CableInfo> cables;
        try { cables = CableManager.List(); }
        catch (CableException e)
        {
            Status(e.Message, ok: false);
            DriverDot.Fill = (System.Windows.Media.Brush)FindResource("Bad");
            DriverText.Text = "Cannot read the cables";
            return;
        }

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
        EmptyState.Visibility = _rows.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        int running = cables.Count(c => c.State == CableState.Running);
        DriverDot.Fill = (System.Windows.Media.Brush)FindResource(cables.Count == running ? "Ok" : "Warn");
        DriverText.Text = cables.Count == 0 ? "No cables installed" : $"{running} of {cables.Count} cables running";
        UpdateTotals();
    }

    private void AddPreviewRows()
    {
        var now = DateTime.UtcNow;
        var a = new CableRow(new CableInfo(@"ROOT\MEDIA\0000", CableConfig.Default("CABLE"), CableState.Running, 0), preview: true);
        a.PreviewExtras(["Spotify"], ["Discord"], 0, now.AddHours(-2).AddMinutes(-14));
        var b = new CableRow(new CableInfo(@"ROOT\MEDIA\0001", new CableConfig("Game", 96000, 24, 6, 97), CableState.Running, 0), preview: true);
        b.PreviewExtras(["Forza Horizon 5"], ["OBS Studio"], 128, now.AddMinutes(-47));
        var c = new CableRow(new CableInfo(@"ROOT\MEDIA\0002", new CableConfig("Stream mix", 48000, 32, 2, 2), CableState.Running, 0), preview: true);
        c.PreviewExtras([], [], 0, now.AddDays(-1).AddHours(-3));
        var d = new CableRow(new CableInfo(@"ROOT\MEDIA\0003", new CableConfig("Mic loop", 44100, 16, 1, 46), CableState.Disabled, 0), preview: true);
        foreach (var r in new[] { a, b, c, d }) _rows.Add(r);
    }

    /// <summary>Finds the apps on each cable's Input and Output, off the UI thread.</summary>
    private async void ScanApps()
    {
        if (Preview || _scanning || !_polling) return;
        _scanning = true;
        var targets = _rows.Where(r => r.IsRunning).Select(r => (Row: r, r.Name)).ToList();
        try
        {
            var found = await Task.Run(() => targets.Select(t =>
            {
                var (inId, outId) = AudioSessions.FindEndpoints(t.Name);
                return (t.Row,
                        In: inId == null ? (IReadOnlyList<AudioApp>)[] : AudioSessions.AppsOn(inId),
                        Out: outId == null ? (IReadOnlyList<AudioApp>)[] : AudioSessions.AppsOn(outId));
            }).ToList());
            foreach (var f in found)
                if (_rows.Contains(f.Row)) f.Row.SetApps(f.In, f.Out);
        }
        finally { _scanning = false; }
    }

    // ---------------------------------------------------------------- status line
    private void Status(string text, bool ok = true, bool working = false)
    {
        StatusBar.Visibility = string.IsNullOrEmpty(text) ? Visibility.Collapsed : Visibility.Visible;
        StatusText.Text = text;
        StatusSpinner.Visibility = working ? Visibility.Visible : Visibility.Collapsed;
        StatusIcon.Visibility = working ? Visibility.Collapsed : Visibility.Visible;
        StatusIcon.Data = (System.Windows.Media.Geometry)FindResource(ok ? "Icon.CircleCheck" : "Icon.CircleAlert");
        StatusIcon.SetResourceReference(Controls.Icon.ForegroundProperty, ok ? "Ok" : "Bad");
        if (working) _spinTimer.Start(); else _spinTimer.Stop();
    }

    /// <summary>Runs a device change off the UI thread, then reloads.</summary>
    private async void Run(string doing, Func<Echoline.Core.Service.OpResult> action, string done, CableRow? row = null)
    {
        _busy = true;
        AddButton.IsEnabled = false;
        if (row != null) row.Busy = true;
        Status(doing, working: true);
        try
        {
            var result = await Task.Run(action);
            string msg = done;
            if (result.Warning is string w) msg += "  Warning: " + w;
            if (result.NeedsReboot) msg += "  Windows needs a restart to finish (the cable was in use).";
            Status(msg, ok: result.Warning == null && !result.NeedsReboot);
        }
        catch (CableException e) { Status(e.Message, ok: false); }
        finally
        {
            _busy = false;
            AddButton.IsEnabled = true;
            if (row != null) row.Busy = false;
            row?.ResetSwitch();
            Reload();
        }
    }

    private static CableRow? RowOf(object sender) => (sender as FrameworkElement)?.DataContext as CableRow;

    // ---------------------------------------------------------------- cable actions
    private void Add_Click(object sender, RoutedEventArgs e)
    {
        if (_busy) return;
        var dlg = new CableDialog(CableConfig.Default(NextFreeName()), isNew: true) { Owner = this };
        if (dlg.ShowDialog() != true) return;
        var cfg = dlg.Result!;
        if (Preview) { Status($"Preview: would add '{cfg.Name}'."); return; }
        Run($"Adding '{cfg.Name}'…", () => Changes.Add(cfg), $"Added '{cfg.Name}'.");
    }

    private void Edit_Click(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is not CableRow row || _busy) return;
        var dlg = new CableDialog(row.Info.Config, isNew: false) { Owner = this };
        if (dlg.ShowDialog() != true || dlg.Result == row.Info.Config) return;
        var info = row.Info;
        var cfg = dlg.Result!;
        if (Preview) { Status($"Preview: would update '{cfg.Name}'."); return; }
        Run($"Applying the new settings to '{info.Config.Name}'. It restarts…", () => Changes.Change(info, cfg), $"Updated '{cfg.Name}'.", row);
    }

    private void Restart_Click(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is not CableRow row || _busy) return;
        string id = row.Info.InstanceId, name = row.Name;
        if (Preview) { Status($"Preview: would restart '{name}'."); return; }
        Run($"Restarting '{name}'…", () => Changes.Restart(id), $"Restarted '{name}'.", row);
    }

    private void Switch_Click(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is not CableRow row) return;
        if (_busy || Preview)
        {
            row.ResetSwitch();
            if (Preview) Status($"Preview: would switch '{row.Name}' {(row.IsOn ? "off" : "on")}.");
            return;
        }
        string id = row.Info.InstanceId, name = row.Name;
        bool on = !row.IsOn;
        Run(on ? $"Switching '{name}' on…" : $"Switching '{name}' off…", () => Changes.SetEnabled(id, on),
            on ? $"Switched '{name}' on." : $"Switched '{name}' off. Its devices are hidden until you switch it on.", row);
    }

    private void Remove_Click(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is not CableRow row || _busy) return;
        string id = row.Info.InstanceId, name = row.Name;
        var dlg = new ConfirmDialog($"Remove {name}?",
            $"Input ({name}) and Output ({name}) disappear from Windows. Apps using them lose their audio device. You can add the cable again later.",
            "Remove cable") { Owner = this };
        if (dlg.ShowDialog() != true) return;
        if (Preview) { Status($"Preview: would remove '{name}'."); return; }
        Run($"Removing '{name}'…", () => Changes.Remove(id), $"Removed '{name}'.", row);
    }

    private string NextFreeName()
    {
        var used = new HashSet<string>(_rows.Select(r => r.Name), StringComparer.OrdinalIgnoreCase);
        if (!used.Contains(CableConfig.DefaultName)) return CableConfig.DefaultName;
        for (int i = 2; ; i++) if (!used.Contains($"Cable {i}")) return $"Cable {i}";
    }

    // ---------------------------------------------------------------- navigation
    private void Nav_Checked(object sender, RoutedEventArgs e)
    {
        if (CablesPage == null) return;     // during InitializeComponent
        if (NavMixer.IsChecked == true) OpenMixer();
        MixerHost.Visibility = NavMixer.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        UpdatePolling();
        CablesPage.Visibility = NavCables.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SettingsPage.Visibility = NavSettings.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        AboutPage.Visibility = NavAbout.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>Scrolls the cable list to its end; used by the screenshot tool.</summary>
    public void ScrollCablesToEnd() => CablesPage.ScrollToEnd();

    /// <summary>Shows a page by name ("Cables", "Mixer", "Settings", "About"); used by the screenshot tool.</summary>
    public void ShowPage(string page) =>
        (page switch { "Mixer" => NavMixer, "Settings" => NavSettings, "About" => NavAbout, _ => NavCables }).IsChecked = true;

    // ---------------------------------------------------------------- mixer
    private MixerModel? _mixer;
    private MixerPage? _mixerPage;

    private MixerModel Mixer()
    {
        if (_mixer != null) return _mixer;
        void Post(Action a) => Dispatcher.BeginInvoke(a);
        if (Preview)
        {
            var made = new PreviewEngine();
            _appVolumes = made;
            return _mixer = new MixerModel(made, made, () => { }, Post);
        }
        var client = new EngineClient();
        _engine = client;
        return _mixer = new MixerModel(client, new EngineLevels(), () => EngineProcess.Start(client), Post);
    }
    private EngineClient? _engine;
    private IAppVolumes _appVolumes = new WindowsAppVolumes();

    /// <summary>Starts the engine with the app if the mixer was on last time, also when the app starts in the tray.</summary>
    public void StartMixerIfOn()
    {
        if (!Preview && Settings.MixerOn && EngineProcess.Exists) _ = Mixer().StartAsync();
    }

    private void OpenMixer()
    {
        if (_mixerPage != null) return;
        var model = Mixer();
        _mixerPage = new MixerPage(model, _appVolumes)
        {
            Cables = Preview ? null : new MixCables(Changes, CableManager.List, AudioSessions.FindEndpoints, _engine!),
        };
        _mixerPage.Status += (text, ok, working) => Status(text, ok, working);
        _mixerPage.PowerChanged += SetMixerPower;
        _mixerPage.OptionsRequested += () =>
        {
            var window = new MixerOptionsWindow(Settings, model, Preview) { Owner = this };
            if (window.ShowDialog() != true) return;
            Topmost = Settings.PinMixer;
            SaveSettings();
        };
        MixerHost.Content = _mixerPage;
        // The first visit turns the mixer on; after that the user's choice counts.
        if (Preview || !Settings.MixerWasOpened) SetMixerPower(true);
    }

    private void SetMixerPower(bool on)
    {
        if (on) _ = Mixer().StartAsync();
        else StopMixer();
        if (Preview) return;
        Settings.MixerOn = on;
        Settings.MixerWasOpened = true;
        SaveSettings();
    }

    /// <summary>Stops the engine and with it the sound.</summary>
    public void StopMixer() => _mixer?.StopEngine(TimeSpan.FromSeconds(2));

    /// <summary>Shows the details of a channel (0-7 inputs, 8-15 buses, -1 none); used by the screenshot tool.</summary>
    public void ShowMixerChannel(int index) => _mixerPage?.Select(index < 0 ? null : _mixer!.Channels[index]);

    /// <summary>Shows or hides the mixer's recorder and player panel; used by the screenshot tool.</summary>
    public void ShowMixerRecorder(bool on) => _mixerPage?.ShowRecorder(on);

    /// <summary>Opens the streamer view on the mixer; used by the screenshot tool.</summary>
    public StreamerWindow ShowStreamer()
    {
        var window = new StreamerWindow
        {
            DataContext = Mixer(), Owner = this, WindowStartupLocation = WindowStartupLocation.Manual,
            Left = -20000, Top = 0, ShowActivated = false,
        };
        window.Show();
        return window;
    }

    // ---------------------------------------------------------------- settings
    private void LoadSettingsUi()
    {
        _loadingSettings = true;
        (Settings.Theme switch { "Light" => ThemeLight, "Midnight" => ThemeMidnight, _ => ThemeSystem }).IsChecked = true;
        ReduceMotionBox.IsChecked = Settings.ReduceMotion;
        FadersJumpBox.IsChecked = Settings.FadersJump;
        FadersJumpRow.Visibility = Preview || EngineProcess.Exists ? Visibility.Visible : Visibility.Collapsed;
        CloseToTrayBox.IsChecked = Settings.CloseToTray;
        CheckUpdatesBox.IsChecked = Settings.CheckForUpdates;
        SettingsPath.Text = "Saved in " + System.IO.Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Echoline", "settings.json");
        _loadingSettings = false;
    }

    private void Theme_Checked(object sender, RoutedEventArgs e)
    {
        if (_loadingSettings) return;
        Settings.Theme = ThemeLight.IsChecked == true ? "Light" : ThemeMidnight.IsChecked == true ? "Midnight" : "System";
        ThemeManager.Apply(Settings.Theme);
        SaveSettings();
    }

    private void Setting_Click(object sender, RoutedEventArgs e)
    {
        Settings.ReduceMotion = ReduceMotionBox.IsChecked == true;
        Settings.CloseToTray = CloseToTrayBox.IsChecked == true;
        Settings.CheckForUpdates = CheckUpdatesBox.IsChecked == true;
        Settings.FadersJump = FadersJumpBox.IsChecked == true;
        Motion.Set(Settings.ReduceMotion);
        Controls.RangeControl.Jump = Settings.FadersJump;
        SaveSettings();
    }

    // ---------------------------------------------------------------- updates
    private Updater? _updater;

    /// <summary>Shows the updater's state on the Settings page (no updater in preview mode: the buttons hide).</summary>
    public void AttachUpdater(Updater updater)
    {
        _updater = updater;
        updater.Changed += () => Dispatcher.BeginInvoke(ShowUpdateState);
        ShowUpdateState();
    }

    private void ShowUpdateState()
    {
        if (_updater == null) return;
        UpdateStatus.Text = _updater.StatusText.Length > 0 ? _updater.StatusText
            : $"Version {_updater.Current.ToString(3)}. Not checked yet.";
        InstallUpdateButton.Visibility = _updater.Available != null ? Visibility.Visible : Visibility.Collapsed;
        if (_updater.Available is { } r) InstallUpdateButton.Content = $"Install {r.Version.ToString(3)}";
        InstallUpdateButton.IsEnabled = CheckUpdateButton.IsEnabled = !_updater.Busy;
    }

    private async void CheckUpdate_Click(object sender, RoutedEventArgs e)
    {
        if (_updater != null) await _updater.CheckAsync(manual: false);
    }

    private async void InstallUpdate_Click(object sender, RoutedEventArgs e)
    {
        if (_updater != null) await _updater.InstallAsync();
    }

    private void SaveSettings()
    {
        if (Settings.Save() is string err) Status(err, ok: false);
    }
}
