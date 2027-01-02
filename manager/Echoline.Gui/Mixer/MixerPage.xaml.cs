using System.ComponentModel;
using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Threading;
using Echoline.Core;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

/// <summary>
/// The mixer: 8 inputs above 8 buses, and the details of the selected channel at the side. Levels
/// are read 30 times a second and the engine's state twice a second, only while the page is seen.
/// </summary>
public partial class MixerPage : UserControl
{
    /// <summary>Below this width the details lie over the channels instead of beside them.</summary>
    private const double WideFrom = 940;

    private readonly MixerModel _model;
    private readonly AppList _apps;
    private readonly DispatcherTimer _appTimer = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly DispatcherTimer _levels = new(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
    private readonly DispatcherTimer _refresh = new() { Interval = TimeSpan.FromMilliseconds(500) };
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _last;
    private bool _active, _settingUp;

    /// <summary>The user switched the mixer on (true) or off.</summary>
    public event Action<bool>? PowerChanged;
    public event Action? OptionsRequested;
    private void Options_Click(object sender, RoutedEventArgs e) => OptionsRequested?.Invoke();
    /// <summary>Text for the window's status line: text, ok, still working.</summary>
    public event Action<string, bool, bool>? Status;
    /// <summary>"Set up app inputs"; null in the preview.</summary>
    public MixCables? Cables { get; init; }

    public MixerPage(MixerModel model, IAppVolumes volumes)
    {
        _model = model;
        _bankLoad = _bank.ReadBankAsync();
        _buttons = new MacroPad(_macros, RunMacroAsync);
        _buttons.Error += message => Status?.Invoke(message, false, false);
        _macroLoad = LoadMacros();
        Loaded += (_, _) =>
        {
            _host = Window.GetWindow(this);
            if (_host != null)
            {
                _host.PreviewKeyDown += SceneKey;
                _host.PreviewKeyUp += KeyReleased;
                _host.Deactivated += HostLostFocus;
            }
        };
        Unloaded += (_, _) =>
        {
            if (_host == null) return;
            _host.PreviewKeyDown -= SceneKey;
            _host.PreviewKeyUp -= KeyReleased;
            _host.Deactivated -= HostLostFocus;
            _buttons.ReleaseAll();
        };
        _apps = new AppList(volumes, a => Dispatcher.BeginInvoke(a));
        InitializeComponent();
        Panel.Apps = _apps;
        Recorder.DataContext = model.Recorder;
        _appTimer.Tick += (_, _) => RefreshApps();
        DataContext = model;
        AddHandler(ChannelView.ChosenEvent, new RoutedEventHandler(Channel_Chosen));
        Panel.CloseAsked += () => Select(null);
        Recorder.CloseAsked += () => ShowRecorder(false);
        SizeChanged += (_, _) => PlacePanel();
        _levels.Tick += (_, _) =>
        {
            double now = _clock.Elapsed.TotalSeconds;
            _model.PollLevels(Math.Min(0.25, now - _last));
            _last = now;
        };
        _refresh.Tick += async (_, _) => await _model.RefreshAsync();
        model.PropertyChanged += Model_Changed;
        ShowState();
    }

    /// <summary>Whether somebody can see the page now.</summary>
    public void SetActive(bool active)
    {
        if (active == _active) return;
        _active = active;
        if (!active) _effects?.Close();
        if (!active) _network?.Close();
        if (!active) _scenes?.Close();
        if (!active) _streamer?.Close();
        if (!active) { _buttons.ReleaseAll(); _macroWindow?.Close(); }
        if (!active) _midi?.Close();
        if (active)
        {
            _last = _clock.Elapsed.TotalSeconds;
            _levels.Start();
            _refresh.Start();
            _appTimer.Start();
            RefreshApps();
            _ = _model.RefreshAsync(devices: true);
        }
        else
        {
            _levels.Stop();
            _refresh.Stop();
            _appTimer.Stop();
        }
    }

    private void RefreshApps()
    {
        if (_model.Selected is { IsApp: true } c) _ = _apps.RefreshAsync(AppList.CableOf(c.Device.Name));
    }

    /// <summary>A device came or went: read the lists again.</summary>
    public void DevicesChanged() { if (_active) _ = _model.RefreshAsync(devices: true); }

    private void Model_Changed(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MixerModel.State)) ShowState();
    }

    private void ShowState()
    {
        bool off = _model.State is MixerState.Off or MixerState.Stopped;
        OffCard.Visibility = off ? Visibility.Visible : Visibility.Collapsed;
        Channels.Opacity = off ? 0.25 : 1;
        bool stopped = _model.State == MixerState.Stopped;
        OffTitle.Text = stopped ? "The audio engine stopped" : "The mixer is off";
        OffText.Text = stopped
            ? "No sound goes through the mixer now. Your settings are safe."
            : "Mix microphones and apps, and send the result to your headphones, a recording or a call.";
        StartButton.Content = stopped ? "Start again" : "Turn on";
        PowerSwitch.IsEnabled = _model.State != MixerState.Starting;
        if (off) { Select(null); ShowRecorder(false); }
    }

    // ---------------------------------------------------------------- details
    private void Channel_Chosen(object sender, RoutedEventArgs e)
    {
        // In a small window the details cover other channels: moving a fader must not open them.
        if (e is ChosenArgs { ByName: false } && ActualWidth < WideFrom && _model.Selected == null) return;
        Select((e.OriginalSource as ChannelView)?.DataContext as Channel);
    }

    /// <summary>Shows a channel's details; null closes them. The screenshots use it too.</summary>
    public void Select(Channel? c)
    {
        if (c != null) ShowRecorder(false);
        if (c != null && c == _model.Selected) return;
        _model.Selected = c;
        Panel.DataContext = c;
        Panel.Visibility = c != null ? Visibility.Visible : Visibility.Collapsed;
        PlacePanel();
        if (_active) RefreshApps();
    }

    /// <summary>Shows or hides the recorder and player panel.</summary>
    public void ShowRecorder(bool on)
    {
        if (on) Select(null);
        RecorderButton.IsChecked = on;
        Recorder.Visibility = on ? Visibility.Visible : Visibility.Collapsed;
        PlacePanel();
    }

    private void Recorder_Click(object sender, RoutedEventArgs e) => ShowRecorder(RecorderButton.IsChecked == true);

    private void PlacePanel()
    {
        bool wide = ActualWidth >= WideFrom;
        var lift = wide ? null : TryFindResource("Effect.Lift") as System.Windows.Media.Effects.Effect;
        Grid.SetColumn(Panel, wide ? 1 : 0);
        Grid.SetColumnSpan(Panel, wide ? 1 : 2);
        // Over the channels, it goes to the side where the selected channel is not.
        bool rightHalf = _model.Selected is { } c && (_model.Strips.Contains(c) ? _model.Strips : _model.Buses).ToList().IndexOf(c) >= 4;
        Panel.HorizontalAlignment = wide ? HorizontalAlignment.Stretch : rightHalf ? HorizontalAlignment.Left : HorizontalAlignment.Right;
        Panel.Effect = lift;

        Grid.SetColumn(Recorder, wide ? 1 : 0);
        Grid.SetColumnSpan(Recorder, wide ? 1 : 2);
        Recorder.HorizontalAlignment = wide ? HorizontalAlignment.Stretch : HorizontalAlignment.Right;
        Recorder.Effect = lift;
    }

    // ---------------------------------------------------------------- on and off
    private void Start_Click(object sender, RoutedEventArgs e) => PowerChanged?.Invoke(true);

    private void Power_Click(object sender, RoutedEventArgs e)
    {
        bool on = PowerSwitch.IsChecked == true;
        PowerSwitch.SetCurrentValue(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty, _model.IsRunning);
        PowerChanged?.Invoke(on);
    }

    // ---------------------------------------------------------------- app inputs
    private EffectsWindow? _effects;
    private NetworkWindow? _network;
    private StreamerWindow? _streamer;

    private void Views_Click(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        button.ContextMenu.PlacementTarget = button;
        button.ContextMenu.Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom;
        button.ContextMenu.IsEnabled = _model.IsRunning;
        button.ContextMenu.IsOpen = true;
    }

    private void Streamer_Click(object sender, RoutedEventArgs e)
    {
        if (_streamer != null) { _streamer.Activate(); return; }
        _streamer = new StreamerWindow { Owner = Window.GetWindow(this), DataContext = _model };
        _streamer.Closed += (_, _) => _streamer = null;
        _streamer.Show();
    }
    private Window? _host;
    private readonly MacroBank _macros = new(System.IO.Path.Combine(SceneBank.DefaultDirectory, "macros.json"));
    private readonly MacroPad _buttons;
    private readonly Task<string?> _macroLoad;
    private MacroWindow? _macroWindow;
    private MidiWindow? _midi;
    private void Midi_Click(object sender, RoutedEventArgs e)
    {
        if (_midi != null) { _midi.Activate(); return; }
        _midi = new MidiWindow(_model) { Owner = Window.GetWindow(this) };
        _midi.Closed += (_, _) => _midi = null;
        _midi.Show();
    }

    private async Task RunMacroAsync(string script, CancellationToken cancellation)
    {
        await _model.RunMacroAsync(script, cancellation);
        if (System.Text.RegularExpressions.Regex.IsMatch(script, @"\bSave\s*\(", System.Text.RegularExpressions.RegexOptions.IgnoreCase))
            await _bank.ReadBankAsync();
    }

    private async Task<string?> LoadMacros()
    {
        try { await _macros.LoadAsync(); return null; }
        catch (Exception e) when (e is EngineException or System.IO.IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
        { return e.Message; }
    }

    private void HostLostFocus(object? sender, EventArgs e)
    {
        for (int i = 0; i < MacroBank.Count; i++) _buttons.Release(i);
    }

    private void KeyReleased(object sender, KeyEventArgs e)
    {
        int index = _macros.KeySlot(e.Key - Key.F1 + 1);
        if (index >= 0 && _buttons.IsOn(index)) _buttons.Release(index);
    }

    private async void Macros_Click(object sender, RoutedEventArgs e)
    {
        string? error = await _macroLoad;
        if (error != null) { Status?.Invoke(error, false, false); return; }
        if (!_active) return;
        if (_macroWindow != null) { _macroWindow.Activate(); return; }
        _macroWindow = new MacroWindow(_macros, _buttons) { Owner = Window.GetWindow(this) };
        _macroWindow.Closed += (_, _) => _macroWindow = null;
        _macroWindow.Show();
    }
    private ScenesWindow? _scenes;
    private readonly SceneBank _bank = new(SceneBank.DefaultDirectory);
    private readonly Task<List<string>> _bankLoad;
    private bool _recalling;

    private async void SceneKey(object sender, KeyEventArgs e)
    {
        if (_active && _model.IsRunning && _macroLoad.IsCompletedSuccessfully && !e.Handled &&
            Keyboard.Modifiers == ModifierKeys.Control && e.Key is >= Key.F1 and <= Key.F24 &&
            Keyboard.FocusedElement is not TextBox && _macros.KeySlot(e.Key - Key.F1 + 1) is int i && i >= 0)
        {
            e.Handled = true;
            if (!e.IsRepeat) _buttons.Press(i);
            return;
        }
        if (!_active || !_model.IsRunning || !_bankLoad.IsCompletedSuccessfully || e.Handled ||
            Keyboard.Modifiers != ModifierKeys.None || e.Key < Key.F1 || e.Key > Key.F24 ||
            Keyboard.FocusedElement is TextBox) return;
        int slot = _bank.FindKey(e.Key - Key.F1 + 1);
        if (slot < 0 || _bank[slot] is not { } scene) return;
        e.Handled = true;
        if (e.IsRepeat || _recalling) return;
        _recalling = true;
        try
        {
            await _model.RecallSceneAsync(scene);
            Status?.Invoke($"Recalled {scene.Name}", true, false);
        }
        catch (EngineException ex) { Status?.Invoke(ex.Message, false, false); }
        finally { _recalling = false; }
    }

    private async void Scenes_Click(object sender, RoutedEventArgs e)
    {
        var problems = await _bankLoad;
        if (!_active) return;
        if (_scenes != null) { _scenes.Activate(); return; }
        _scenes = new ScenesWindow(_model, _bank, problems) { Owner = Window.GetWindow(this) };
        _scenes.Closed += (_, _) => _scenes = null;
        _scenes.Show();
    }

    private void Network_Click(object sender, RoutedEventArgs e)
    {
        if (_network != null) { _network.Activate(); return; }
        _network = new NetworkWindow(_model) { Owner = Window.GetWindow(this) };
        _network.Closed += (_, _) => _network = null;
        _network.Show();
    }

    private void Effects_Click(object sender, RoutedEventArgs e)
    {
        if (_effects != null) { _effects.Activate(); return; }
        _effects = new EffectsWindow { Owner = Window.GetWindow(this), DataContext = _model.Effects };
        _effects.Closed += (_, _) => _effects = null;
        _effects.Show();
    }

    private async void SetUp_Click(object sender, RoutedEventArgs e)
    {
        if (_settingUp) return;
        if (Cables == null) { Status?.Invoke("Preview: would add the cables Mix In 1-3 and Mix Out 1-3.", true, false); return; }
        IReadOnlyList<string> missing;
        try { missing = await Task.Run(Cables.Missing); }
        catch (CableException x) { Status?.Invoke(x.Message, false, false); return; }
        string body = (missing.Count == 0
                ? "The six mixer cables exist already. "
                : $"Echoline adds {missing.Count} cable{(missing.Count == 1 ? "" : "s")}: {string.Join(", ", missing)}. ") +
            "Apps play into Mix In 1-3, which come in on inputs 6-8. Calls and recorders take buses B1-B3 from Mix Out 1-3. " +
            "This replaces the devices chosen on those six channels.";
        var ask = new ConfirmDialog("Set up app inputs?", body, "Set up") { Owner = Window.GetWindow(this) };
        if (ask.ShowDialog() != true) return;
        _settingUp = true;
        SetUpButton.Visibility = Visibility.Hidden;
        try
        {
            var notes = await Task.Run(() => Cables.SetUp(t => Dispatcher.BeginInvoke(() => Status?.Invoke(t, true, true))));
            await _model.RefreshAsync(devices: true);
            // Behind the progress texts that are still in the queue.
            _ = Dispatcher.BeginInvoke(() => Status?.Invoke(
                notes.Count == 0 ? "App inputs are ready. Choose Input (Mix In 1) as the playback device of an app." : string.Join("  ", notes), notes.Count == 0, false));
        }
        catch (Exception x) when (x is CableException or EngineException)
        {
            _ = Dispatcher.BeginInvoke(() => Status?.Invoke(x.Message, false, false));
        }
        finally
        {
            _settingUp = false;
            SetUpButton.Visibility = Visibility.Visible;
        }
    }
}
