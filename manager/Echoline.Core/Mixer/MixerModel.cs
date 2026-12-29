using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.CompilerServices;

namespace Echoline.Core.Mixer;

public abstract class Observable : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;
    protected void Raise([CallerMemberName] string? name = null) => PropertyChanged?.Invoke(this, new(name));
    protected bool Change<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return false;
        field = value;
        Raise(name);
        return true;
    }
}

/// <summary>One setting of the engine, for binding. Setting <see cref="Value"/> sends it.</summary>
public sealed class Param(string name, double start, Action<Param> changed) : Observable
{
    /// <summary>After a change here, older values from the engine are ignored for this long.</summary>
    private const double QuietSeconds = 0.8;

    private double _value = start;
    private long _touched;

    public string Name { get; } = name;

    public double Value
    {
        get => _value;
        set
        {
            if (!double.IsFinite(value) || value == _value) return;
            _touched = Stopwatch.GetTimestamp();
            Show(value);
            changed(this);
        }
    }

    /// <summary>The value as a switch.</summary>
    public bool On { get => _value != 0; set => Value = value ? 1 : 0; }

    /// <summary>For lists.</summary>
    public int Index { get => (int)_value; set { if (value >= 0) Value = value; } }

    internal void Show(double v)
    {
        _value = v;
        Raise(nameof(Value));
        Raise(nameof(On));
        Raise(nameof(Index));
    }

    /// <summary>Takes a value from the engine. False if the user is changing it right now.</summary>
    public bool FromEngine(double v)
    {
        if (v == _value) return true;
        if (_touched != 0 && Stopwatch.GetElapsedTime(_touched).TotalSeconds < QuietSeconds) return false;
        Show(v);
        return true;
    }
}

/// <summary>A bus button or submix level of one strip.</summary>
public sealed record BusParam(string Bus, Param Param);

/// <summary>One output channel of a bus mapped to an ASIO output channel.</summary>
public sealed record AsioOutRow(string Label, Param Param);

/// <summary>An entry in a device list. A null id is "No device".</summary>
public sealed record DeviceItem(string? Id, string Name, bool IsAsio = false)
{
    /// <summary>The text in a closed list, and for screen readers.</summary>
    public override string ToString() => Name;
}

/// <summary>Left and right level of one channel, for a meter.</summary>
public sealed class StereoLevel
{
    private readonly MeterBallistics _left = new(), _right = new();
    public event Action? Changed;
    public (double Bar, double Hold) Left { get; private set; }
    public (double Bar, double Hold) Right { get; private set; }

    /// <param name="peaks">8 channels. Centre and LFE count for both sides, the others for their side.</param>
    public void Update(ReadOnlySpan<float> peaks, double elapsed)
    {
        float both = Math.Max(peaks[2], peaks[3]);
        _left.Update(Math.Max(both, Math.Max(peaks[0], Math.Max(peaks[4], peaks[6]))), elapsed);
        _right.Update(Math.Max(both, Math.Max(peaks[1], Math.Max(peaks[5], peaks[7]))), elapsed);
        var (l, r) = ((_left.Bar, _left.Hold), (_right.Bar, _right.Hold));
        if (l == Left && r == Right) return;
        Left = l;
        Right = r;
        Changed?.Invoke();
    }
}

public enum ChannelKind { Hardware, App, Bus }

/// <summary>A strip or a bus.</summary>
public sealed class Channel : Observable
{
    public static readonly string[] BusNames = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];
    /// <summary>In the order of the engine's "mode" values.</summary>
    public static readonly string[] BusModes =
        ["Normal", "Mix down A", "Mix down B", "Stereo repeat", "Composite", "Up mix TV", "Up mix 2.1", "Up mix 4.1", "Up mix 6.1",
         "Left only", "Right only", "Center only", "LFE only", "Rear only"];
    public static readonly string[] StripModes =
        ["Normal", "Mono", "Repeat mono", "Stereo repeat", "Mix down A", "Mix down B", "Up mix TV", "Up mix 2.1", "Up mix 4.1", "Up mix 6.1",
         "Left only", "Right only", "Center only", "LFE only", "Rear only"];
    public static readonly string[] BusMonoChoices = ["Stereo", "Mono", "Swap left and right"];

    private readonly MixerModel _model;
    private readonly List<Param> _all = [];
    private string _label = "";
    private DeviceItem _device = MixerModel.NoDevice;
    private readonly List<Param> _delays = [];
    private double? _periodMs;
    private int? _asioRate, _asioFrames;
    private bool _exclusive, _selected;
    private SlotState? _state;

    internal Channel(MixerModel model, ChannelKind kind, int index)
    {
        _model = model;
        Kind = kind;
        Slot = kind == ChannelKind.Bus ? $"Bus[{index}]" : $"Strip[{index}]";
        DefaultLabel = kind switch
        {
            ChannelKind.Bus => BusNames[index],
            ChannelKind.App => $"Apps {index - 4}",
            _ => $"Input {index + 1}",
        };
        Param P(string name, double start = 0)
        {
            var p = new Param($"{Slot}.{name}", start, model.Send);
            _all.Add(p);
            return p;
        }
        Param PatchParam(string name, double start = 0)
        {
            var p = new Param(name, start, model.Send);
            _all.Add(p);
            return p;
        }
        Gain = P("Gain");
        Mute = P("Mute");
        Mono = P("Mono");
        Arm = new Param(kind == ChannelKind.Bus ? $"Recorder.ArmBus[{index}]" : $"Recorder.ArmStrip[{index}]", 0, model.Send);
        _all.Add(Arm);
        Limit = P("Limit", kind == ChannelKind.Bus ? 0 : 12);
        if (!IsApp) Eq = new Equalizer(Slot, model.Send, _delays);
        if (kind == ChannelKind.Bus)
        {
            Mode = P("mode");
            Reverb = P("ReturnReverb");
            Delay = P("ReturnDelay");
            if (index > 0) Monitor = P("Monitor");
            for (int c = 0; c < 8; c++)
                _delays.Add(new Param($"{Slot}.EQ.channel[{c}].Delay", 0, p =>
                {
                    model.Send(p);
                    ValuesRead();
                }));
            _all.AddRange(_delays);
            OutputDelay = new Param("Delay", 0, d =>
            {
                foreach (var p in _delays) p.Value = d.Value;
                Raise(nameof(DelayDiffers));
            });
            if (index < 5)
                AsioOutRows = Enumerable.Range(0, 8)
                    .Select(c => new AsioOutRow($"Ch {c + 1}", PatchParam($"Patch.OutA{index + 1}[{c}]", index == 0 ? c + 1 : 0)))
                    .ToList();
            return;
        }
        Solo = P("Solo");
        PanX = P("Pan_x");
        Buses = BusNames.Select((b, i) => new BusParam(b, P(b, i == 0 ? 1 : 0))).ToList();
        Layers = BusNames.Select((b, i) => new BusParam(b, P($"GainLayer[{i}]"))).ToList();
        if (kind == ChannelKind.Hardware)
        {
            Gate = P("Gate");
            Comp = P("Comp");
            Reverb = P("Reverb");
            Delay = P("Delay");
            PostReverb = P("PostReverb", 1);
            PostDelay = P("PostDelay", 1);
            AsioInLeft = PatchParam($"Patch.asio[{2 * index}]", 2 * index + 1);
            AsioInRight = PatchParam($"Patch.asio[{2 * index + 1}]", 2 * index + 2);
        }
        else
        {
            Bass = P("EQGain1");
            Middle = P("EQGain2");
            Treble = P("EQGain3");
            Mode = P("Mode");
            MuteCenter = P("MC");
            PanY = P("Pan_y");
        }
    }

    public ChannelKind Kind { get; }
    public string Slot { get; }
    public string DefaultLabel { get; }
    public bool IsBus => Kind == ChannelKind.Bus;
    public bool IsApp => Kind == ChannelKind.App;
    public bool IsHardware => Kind == ChannelKind.Hardware;

    public Param Gain { get; }
    public Param Mute { get; }
    public Param Mono { get; }
    public Param Arm { get; }
    public Param Limit { get; }
    public Param? Solo { get; }
    public Param? PanX { get; }
    public Param? PanY { get; }
    public Param? Gate { get; }
    public Param? Comp { get; }
    /// <summary>Send of a strip, return of a bus.</summary>
    public Param? Reverb { get; }
    public Param? Delay { get; }
    public Param? PostReverb { get; }
    public Param? PostDelay { get; }
    public Param? AsioInLeft { get; }
    public Param? AsioInRight { get; }
    public IReadOnlyList<AsioOutRow> AsioOutRows { get; } = [];
    public static IReadOnlyList<string> AsioChannelNames { get; } = ["Off", .. Enumerable.Range(1, 64).Select(i => $"Ch {i}")];
    public IReadOnlyList<string> AsioChannelChoices => AsioChannelNames;
    public bool ShowAsioInPatch => IsHardware && _model.IsAsioActive;
    public bool ShowAsioOutPatch => AsioOutRows.Count > 0 && _model.IsAsioActive;
    internal void RaisePatch() { Raise(nameof(ShowAsioInPatch)); Raise(nameof(ShowAsioOutPatch)); }
    public Param? Bass { get; }
    public Param? Middle { get; }
    public Param? Treble { get; }
    public Param? Mode { get; }
    public Param? MuteCenter { get; }
    /// <summary>"Listen": A1 plays only this bus. A1 itself has none.</summary>
    public Param? Monitor { get; }
    public bool CanListen => Monitor != null;
    /// <summary>The delay of a bus in ms, for all its channels together.</summary>
    public Param? OutputDelay { get; }
    public Equalizer? Eq { get; }
    /// <summary>Another program gave the channels different delays. They stay until the user moves the control.</summary>
    public bool DelayDiffers => _delays.Exists(p => p.Value != _delays[0].Value);

    /// <summary>New values came from the engine.</summary>
    internal void ValuesRead()
    {
        OutputDelay?.FromEngine(_delays.Max(p => p.Value));
        Raise(nameof(DelayDiffers));
    }
    public IReadOnlyList<BusParam> Buses { get; } = [];
    public IReadOnlyList<BusParam> Layers { get; } = [];
    public IReadOnlyList<Param> AllParams => _all;
    public IReadOnlyList<string> ModeNames => IsBus ? BusModes : StripModes;
    public IReadOnlyList<string> MonoNames => BusMonoChoices;
    public string KindText => Kind switch { ChannelKind.Bus => "Output bus", ChannelKind.App => "App input", _ => "Input" };

    public StereoLevel Level { get; } = new();

    /// <summary>The name shown; an empty name goes back to the default.</summary>
    public string Label
    {
        get => _label.Length > 0 ? _label : DefaultLabel;
        set
        {
            string v = value.Trim();
            if (v == DefaultLabel) v = "";
            if (v == _label) return;
            _label = v;
            Raise();
            _model.Do(e => e.Label(Slot, v));
        }
    }

    public bool IsSelected { get => _selected; internal set => Change(ref _selected, value); }

    // ---------------------------------------------------------------- device
    public IReadOnlyList<DeviceItem> DeviceItems { get; private set; } = [MixerModel.NoDevice];

    public DeviceItem Device
    {
        get => _device;
        set
        {
            // A combo box sets null while its list is replaced.
            if (value == null || value == _device) return;
            _device = value;
            RaiseDevice();
            Reopen();
        }
    }

    /// <summary>Only the mixer can use the device, with less delay.</summary>
    public bool Exclusive
    {
        get => _exclusive;
        set { if (Change(ref _exclusive, value) && _device.Id != null) Reopen(); }
    }

    private static readonly double?[] Buffers = [null, 3, 5, 10, 20];
    public static readonly string[] BufferNames = ["Shortest", "3 ms", "5 ms", "10 ms", "20 ms"];
    public IReadOnlyList<string> BufferChoices => BufferNames;

    /// <summary>The device's buffer size, as an index of <see cref="BufferNames"/>; -1 = another size, set by a script.</summary>
    public int BufferIndex
    {
        get => Array.IndexOf(Buffers, _periodMs);
        set
        {
            if (value < 0 || value == BufferIndex) return;      // a combo box sets -1 while it loads
            _periodMs = Buffers[value];
            Raise();
            if (_device.Id != null) Reopen();
        }
    }

    public bool IsAsioDevice => _device.IsAsio;
    public bool IsWasapiDevice => !_device.IsAsio;

    private static readonly int?[] AsioRates = [null, 44100, 48000, 88200, 96000, 176400, 192000];
    public static readonly string[] AsioRateNames = ["Driver default", "44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz", "176.4 kHz", "192 kHz"];
    public IReadOnlyList<string> AsioRateChoices => AsioRateNames;

    public int AsioRateIndex
    {
        get => Array.IndexOf(AsioRates, _asioRate);
        set
        {
            if (value < 0 || value == AsioRateIndex) return;
            _asioRate = AsioRates[value];
            Raise();
            if (_device.Id != null && _device.IsAsio) Reopen();
        }
    }

    private static readonly int?[] AsioBuffers = [null, 32, 64, 96, 128, 192, 256, 384, 512, 1024, 2048];
    public static readonly string[] AsioBufferNames =
        ["Driver default", "32 frames", "64 frames", "96 frames", "128 frames", "192 frames", "256 frames", "384 frames", "512 frames", "1024 frames", "2048 frames"];
    public IReadOnlyList<string> AsioBufferChoices => AsioBufferNames;

    public int AsioBufferIndex
    {
        get => Array.IndexOf(AsioBuffers, _asioFrames);
        set
        {
            if (value < 0 || value == AsioBufferIndex) return;
            _asioFrames = AsioBuffers[value];
            Raise();
            if (_device.Id != null && _device.IsAsio) Reopen();
        }
    }

    public void OpenAsioPanel()
    {
        if (_device.Id != null && _device.IsAsio) _model.Do(e => e.OpenAsioPanel());
    }

    /// <summary>Under the channel's name: the device, or that there is none.</summary>
    public string DeviceText => _device.Id == null ? "No device" : _device.Name;
    public bool HasDeviceProblem => _device.Id != null && _state is { IsRunning: false } s && s.DeviceId == _device.Id;
    public string DeviceDetail =>
        _device.Id == null ? "" :
        _state == null || _state.DeviceId != _device.Id ? "Connecting…" :
        _state.IsRunning ? $"Running, {_state.LatencyMs:0.0} ms, {_state.Dropouts} dropouts" :
        char.ToUpperInvariant(_state.State[0]) + _state.State[1..];

    private void Reopen()
    {
        var (id, exclusive, period, asio, rate, frames) = (_device.Id, _exclusive, _periodMs, _device.IsAsio, _asioRate, _asioFrames);
        _state = null;
        RaiseDevice();
        _model.Do(e => e.Open(Slot, id, exclusive, period, asio, rate, frames));
    }

    private void RaiseDevice()
    {
        foreach (var p in new[] { nameof(Device), nameof(DeviceText), nameof(DeviceDetail), nameof(HasDeviceProblem), nameof(IsAsioDevice), nameof(IsWasapiDevice) }) Raise(p);
        if (Slot == "Bus[0]") _model.RaiseAsioPatch();
    }

    internal void Take(EngineStatus s, IReadOnlyList<DeviceItem> items, bool labels)
    {
        if (labels)
        {
            _label = s.Labels.GetValueOrDefault(Slot, "");
            Raise(nameof(Label));
        }
        _state = s.Devices.FirstOrDefault(d => d.Slot == Slot);
        string? id = _state?.DeviceId;
        bool asio = _state?.IsAsio ?? false;
        var item = items.FirstOrDefault(i => i.Id == id && i.IsAsio == asio);
        if (item == null)       // unplugged: keep it in the list, or it would look like "No device"
        {
            item = new DeviceItem(id, _device.Id == id && _device.IsAsio == asio ? _device.Name : "Device not connected", asio);
            items = [.. items, item];
        }
        if (!items.SequenceEqual(DeviceItems))
        {
            DeviceItems = items;
            Raise(nameof(DeviceItems));
        }
        _device = item;
        Change(ref _exclusive, _state?.Exclusive ?? _exclusive, nameof(Exclusive));
        if (_state != null)
        {
            Change(ref _periodMs, _state.PeriodMs, nameof(BufferIndex));
            Change(ref _asioRate, _state.AsioRate, nameof(AsioRateIndex));
            Change(ref _asioFrames, _state.AsioFrames, nameof(AsioBufferIndex));
        }
        RaiseDevice();
    }
}

public enum MixerState { Off, Starting, Running, Stopped }

/// <summary>
/// The mixer page without its window: the 16 channels, kept equal to the engine. All engine calls
/// run on worker threads; changes come back through <c>post</c> (the UI thread).
/// </summary>
public sealed class MixerModel : Observable, IDisposable
{
    public static readonly DeviceItem NoDevice = new(null, "No device");

    private readonly IEngine _engine;
    private readonly IEngineLevels _levels;
    private readonly Action _startEngine;
    private readonly Action<Action> _post;
    private readonly ValueSender _sender;
    private readonly LevelsSnapshot _snapshot = new();
    private readonly SemaphoreSlim _calls = new(1, 1);
    private MixerState _state = MixerState.Off;
    private string _message = "";
    private long _seen = -1;
    private (Equalizer? Eq, int Channel) _lastEq;
    private int _pendingCalls;
    private bool _refreshing;
    private IReadOnlyList<EngineDevice> _devices = [];

    public MixerModel(IEngine engine, IEngineLevels levels, Action startEngine, Action<Action> post)
    {
        (_engine, _levels, _startEngine, _post) = (engine, levels, startEngine, post);
        _sender = new ValueSender(engine.Set, Failed);
        Strips = Enumerable.Range(0, 8).Select(i => new Channel(this, i < 5 ? ChannelKind.Hardware : ChannelKind.App, i)).ToList();
        Buses = Enumerable.Range(0, 8).Select(i => new Channel(this, ChannelKind.Bus, i)).ToList();
        Channels = [.. Strips, .. Buses];
        Recorder = new RecorderModel(this);
        AllParams = [.. Channels.SelectMany(c => c.AllParams), .. Recorder.AllParams];
    }

    public IReadOnlyList<Channel> Strips { get; }
    public IReadOnlyList<Channel> Buses { get; }
    public IReadOnlyList<Channel> Channels { get; }
    public RecorderModel Recorder { get; }
    public IReadOnlyList<Param> AllParams { get; }

    public MixerState State { get => _state; private set { if (Change(ref _state, value)) { Raise(nameof(IsRunning)); Raise(nameof(StateText)); } } }
    public bool IsRunning => State == MixerState.Running;
    /// <summary>The last problem, or empty.</summary>
    public string Message { get => _message; private set => Change(ref _message, value); }
    public string VirtualSummary { get; private set; } = "";
    public string VirtualClients { get; private set; } = "";
    public string StateText => State switch
    {
        MixerState.Running => $"{Rate / 1000.0:0.###} kHz" + (InternalClock ? "  ·  no A1 device" : ""),
        MixerState.Starting => "Starting…",
        MixerState.Stopped => "The audio engine stopped",
        _ => "Off",
    };
    public int Rate { get; private set; } = 48000;
    public bool InternalClock { get; private set; }
    public long Dropouts { get; private set; }

    public Channel? Selected
    {
        get => Channels.FirstOrDefault(c => c.IsSelected);
        set
        {
            foreach (var c in Channels) c.IsSelected = c == value;
            Raise();
        }
    }

    // ---------------------------------------------------------------- engine on and off
    /// <summary>Starts the engine if it does not run, and reads everything.</summary>
    public async Task StartAsync()
    {
        if (State is MixerState.Starting or MixerState.Running) return;
        State = MixerState.Starting;
        Message = "";
        try
        {
            await Task.Run(_startEngine).ConfigureAwait(false);
            await RefreshAsync(devices: true).ConfigureAwait(false);
        }
        catch (EngineException e) { _post(() => { Message = e.Message; State = MixerState.Stopped; }); }
    }

    /// <summary>Stops the engine; the sound ends. Changes on their way are saved first.</summary>
    public void StopEngine(TimeSpan limit)
    {
        State = MixerState.Off;
        var t = Task.Run(() =>
        {
            _sender.Flush(limit);
            try { _engine.Stop(); } catch (EngineException) { }     // it does not run: fine
        });
        t.Wait(limit + limit);
    }

    // ---------------------------------------------------------------- engine to page
    /// <summary>Call it about twice a second while the page can be seen.</summary>
    public async Task RefreshAsync(bool devices = false)
    {
        if (_refreshing || State is MixerState.Off or MixerState.Stopped) return;
        _refreshing = true;
        try
        {
            // Read "pending" first: a call that ends in between only costs one more round.
            bool quiet = Volatile.Read(ref _pendingCalls) == 0;
            // Read only the visible EQ channel. All 74 channels together exceed the pipe limit.
            var eq = Selected?.Eq;
            var focus = (Eq: eq, Channel: eq?.ChannelIndex ?? 0);
            int revision = eq?.Revision ?? 0;
            bool switching = eq?.Switching == true;
            var parameters = eq?.Parameters.ToArray() ?? [];
            var (status, list, values, curve) = await Task.Run(() =>
            {
                bool pending = switching && !_sender.Flush(TimeSpan.FromMilliseconds(250));
                var s = _engine.Status();
                var d = devices || _devices.Count == 0 ? _engine.Devices() : _devices;
                if (pending || (!switching && s.Changes == _seen && focus == _lastEq && s.Rate == Rate))
                    return (s, d, (double[]?)null, (double[]?)null);
                var names = AllParams.Select(p => p.Name).ToList();
                names.AddRange(parameters.Select(p => p.Name));
                var settings = _engine.Get(names);
                return (s, d, settings, eq == null ? null : _engine.EqCurve(eq.Slot, focus.Channel));
            }).ConfigureAwait(false);
            _post(() =>
            {
                if (revision != (eq?.Revision ?? 0))
                {
                    _seen = -1;
                    return;
                }
                if (curve != null && values != null && eq != null)
                {
                    if (switching || eq.Memory.Value != values[AllParams.Count + 1])
                    {
                        // Bus delays are shared with the main panel and also swap with A/B.
                        for (int i = 0; i < AllParams.Count; i++)
                            if (eq.OwnsDelay(AllParams[i])) AllParams[i].Show(values[i]);
                    }
                    quiet &= eq.Apply(values.AsSpan(AllParams.Count), curve);
                }
                _lastEq = focus;
                Take(status, list, values, quiet);
            });
        }
        catch (EngineException e) { Failed(e); }
        finally { _refreshing = false; }
    }

    private void Take(EngineStatus s, IReadOnlyList<EngineDevice> devices, double[]? values, bool quiet)
    {
        if (State is MixerState.Off or MixerState.Stopped) return;
        _devices = devices;
        bool all = true;
        if (values != null)
        {
            int i = 0;
            foreach (var p in AllParams) all &= p.FromEngine(values[i++]);
            foreach (var c in Buses) c.ValuesRead();
            Recorder.ValuesRead();
            RaiseListening();
        }
        Recorder.Take(s);
        // Names and devices that the user just changed may still be on their way to the engine.
        quiet &= Volatile.Read(ref _pendingCalls) == 0;
        if (quiet)
        {
            List<DeviceItem> Items(bool input) =>
                [NoDevice, .. devices.Where(d => !d.IsAsio && d.IsInput == input).Select(d => new DeviceItem(d.Id, d.Name))];
            var (inputs, outputs) = (Items(true), Items(false));
            List<DeviceItem> a1Outputs = [.. outputs, .. devices.Where(d => d.IsAsio).Select(d => new DeviceItem(d.Id, d.Name, true))];
            foreach (var c in Channels) c.Take(s, c == Buses[0] ? a1Outputs : c.IsBus ? outputs : inputs, labels: values != null);
        }
        // Something was skipped: read again next time.
        _seen = all && quiet ? s.Changes : -1;
        Rate = s.Rate;
        InternalClock = s.InternalClock;
        var clients = s.VirtualAsio ?? [];
        VirtualSummary = clients.Count == 0 ? "" : $"Virtual ASIO · {clients.Count} connected · {clients.Sum(c => c.Late)} late";
        VirtualClients = string.Join(Environment.NewLine, clients.Select(c =>
            $"Virtual {c.Device} · PID {c.Pid} · {c.Frames} frames · {1000.0 * c.Delay / Math.Max(1, s.Rate):0.##} ms · {c.Late} late"))
            + Environment.NewLine + "Route a strip to B1, B2 or B3 to send audio to the matching virtual input.";
        Raise(nameof(VirtualSummary));
        Raise(nameof(VirtualClients));
        Dropouts = s.Devices.Sum(d => d.Dropouts);
        Raise(nameof(Dropouts));
        if (s.Problem != null) Message = s.Problem;
        State = MixerState.Running;
        Raise(nameof(StateText));
    }

    /// <summary>Call it about 30 times a second while the page can be seen.</summary>
    public void PollLevels(double elapsed)
    {
        if (!IsRunning || !_levels.Read(_snapshot))
        {
            Array.Clear(_snapshot.StripOut);
            Array.Clear(_snapshot.Bus);
        }
        for (int i = 0; i < 8; i++)
        {
            Strips[i].Level.Update(_snapshot.StripOut.AsSpan(i * 8, 8), elapsed);
            Buses[i].Level.Update(_snapshot.Bus.AsSpan(i * 8, 8), elapsed);
        }
    }

    // ---------------------------------------------------------------- page to engine
    internal void Send(Param p)
    {
        _sender.Queue(p.Name, p.Value);
        if (!Buses.Any(b => b.Monitor == p)) return;
        // The engine switches the others off itself; show it at once.
        if (p.On) foreach (var b in Buses) if (b.Monitor is { } m && m != p) m.Show(0);
        RaiseListening();
    }

    /// <summary>The bus that A1 plays instead of its own mix, or null.</summary>
    public Channel? Listening => Buses.FirstOrDefault(b => b.Monitor is { On: true });
    public bool IsListening => Listening != null;
    public bool IsAsioActive => Buses[0].IsAsioDevice;
    internal void RaiseAsioPatch()
    {
        Raise(nameof(IsAsioActive));
        foreach (var c in Channels) c.RaisePatch();
    }
    private void RaiseListening() { Raise(nameof(Listening)); Raise(nameof(IsListening)); }

    /// <summary>Runs one engine call on a worker thread, in order.</summary>
    internal void Do(Action<IEngine> call)
    {
        Interlocked.Increment(ref _pendingCalls);
        _ = Task.Run(async () =>
        {
            await _calls.WaitAsync().ConfigureAwait(false);
            try { call(_engine); }
            catch (EngineException e) { Failed(e); }
            finally
            {
                _calls.Release();
                Interlocked.Decrement(ref _pendingCalls);
            }
        });
    }

    private void Failed(Exception e) => _post(() =>
    {
        if (State == MixerState.Off) return;
        // Not running any more: say so, and wait for the user. Restarting by itself could loop forever.
        if (e is EngineUnavailableException)
        {
            _seen = -1;
            (_levels as IDisposable)?.Dispose();
            State = MixerState.Stopped;
        }
        else _seen = -1;        // refused: show the engine's real value again
        Message = e.Message;
    });

    public void Dispose()
    {
        _sender.Dispose();
        (_levels as IDisposable)?.Dispose();
        (_engine as IDisposable)?.Dispose();
    }
}
