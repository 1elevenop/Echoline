using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using Echoline.Core;

namespace Echoline.Gui;

public abstract class Notifier : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;
    protected bool Set<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return false;
        field = value;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
        return true;
    }
    protected void Raise(string name) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}

/// <summary>One channel's meter on screen.</summary>
public sealed class MeterChannel(string label) : Notifier
{
    private readonly MeterBallistics _ballistics = new();
    private double _bar, _hold;
    private string _db = "−∞";

    public string Label { get; } = label;
    public double Bar { get => _bar; private set => Set(ref _bar, value); }
    public double Hold { get => _hold; private set => Set(ref _hold, value); }
    /// <summary>Current level in dBFS, rounded; "−∞" when silent.</summary>
    public string Db { get => _db; private set => Set(ref _db, value); }

    public void Update(float peak, double elapsed)
    {
        _ballistics.Update(peak, elapsed);
        Bar = _ballistics.Bar;
        Hold = _ballistics.Hold;
        Db = double.IsNegativeInfinity(_ballistics.LevelDb) ? "−∞" : $"{_ballistics.LevelDb:0}";
    }
}

/// <summary>What a cable is doing, for the status pill and the route line.</summary>
public enum CableStatus { Streaming, Connected, Idle, Disabled, Problem, Stopped }

/// <summary>One cable card: its settings, state, the apps on it, counters and live meters.</summary>
public sealed class CableRow : Notifier, IDisposable
{
    private static readonly string[][] ChannelNames =
    [
        [], ["M"], ["L", "R"], [], ["FL", "FR", "BL", "BR"], [], ["FL", "FR", "C", "LFE", "BL", "BR"], [],
        ["FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"],
    ];

    private CableInfo _info;
    private CableMonitor? _monitor;
    private CableCounters? _counters;
    private IReadOnlyList<AudioApp> _inputApps = [], _outputApps = [];
    private CableStatus _status;
    private double _sinceSignal = double.PositiveInfinity;
    private bool _busy;
    private string _uptime = "—";

    private readonly bool _preview;
    private double _t;

    /// <param name="preview">Layout preview (EcholineManager.exe --preview): no device; levels, apps and counters are made up.</param>
    public CableRow(CableInfo info, bool preview = false)
    {
        _info = info;
        _preview = preview;
        BuildMeters();
        if (!preview) OpenMonitor();
        UpdateStatus();
        UpdateUptime();
    }

    public CableInfo Info => _info;
    public string InstanceId => _info.InstanceId;
    public string Name => _info.Config.Name;
    public string InputName => $"Input ({Name})";
    public string OutputName => $"Output ({Name})";

    public string FormatText
    {
        get
        {
            var c = _info.Config;
            string rate = c.SampleRate % 1000 == 0 ? $"{c.SampleRate / 1000} kHz" : $"{c.SampleRate / 1000.0:0.0} kHz";
            string bits = c.BitsPerSample == 32 ? "32-bit float" : $"{c.BitsPerSample}-bit";
            string ch = c.Channels switch { 1 => "Mono", 2 => "Stereo", 4 => "Quad", 6 => "5.1", 8 => "7.1", _ => $"{c.Channels} ch" };
            return $"{rate}   {bits}   {ch}";
        }
    }

    /// <summary>The delay the cable adds: its safety gap between Input and Output.</summary>
    public string LatencyText => $"+{_info.Config.SafetyFrames * 1000.0 / _info.Config.SampleRate:0.00} ms";
    public string LatencyDetail =>
        $"Output runs {_info.Config.SafetyFrames} frames ({_info.Config.SafetyFrames * 1000.0 / _info.Config.SampleRate:0.00} ms) behind Input. " +
        "Change it in the cable's settings.";

    public ObservableCollection<MeterChannel> Meters { get; } = [];

    // ---------------------------------------------------------------- state
    public CableStatus Status
    {
        get => _status;
        private set
        {
            if (!Set(ref _status, value)) return;
            Raise(nameof(StatusText));
            Raise(nameof(Live));
        }
    }
    public string StatusText => Status switch
    {
        CableStatus.Streaming => "Streaming",
        CableStatus.Connected => "Connected",
        CableStatus.Idle => "Idle",
        CableStatus.Disabled => "Disabled",
        CableStatus.Problem => $"Problem {_info.ProblemCode}",
        _ => "Not started",
    };
    /// <summary>Audio is moving through the cable now.</summary>
    public bool Live => Status == CableStatus.Streaming;
    public bool IsRunning => _info.State == CableState.Running;
    /// <summary>The enable switch: on unless the cable is disabled.</summary>
    public bool IsOn => _info.State != CableState.Disabled;
    /// <summary>A short reason shown on cards that cannot carry audio; empty otherwise.</summary>
    public string Note => _info.State switch
    {
        CableState.Disabled => "Switched off. Windows hides Input and Output until you switch the cable on.",
        CableState.Problem => $"Windows reports problem code {_info.ProblemCode} for this cable. Try Restart, or open Device Manager.",
        CableState.NotStarted => "Windows has not started this cable. Try Restart.",
        _ => "",
    };
    public bool HasNote => Note.Length > 0;

    /// <summary>A change to this cable is running (restart, switch, settings).</summary>
    public bool Busy { get => _busy; set => Set(ref _busy, value); }

    /// <summary>Puts the switch back to the cable's real state (after a refused change).</summary>
    public void ResetSwitch() => Raise(nameof(IsOn));

    // ---------------------------------------------------------------- apps
    public string InputApps => AppsText(_inputApps, "No app plays into it");
    public string OutputApps => AppsText(_outputApps, "No app records from it");
    public bool InputHasApps => _inputApps.Count > 0;
    public bool OutputHasApps => _outputApps.Count > 0;

    private string AppsText(IReadOnlyList<AudioApp> apps, string none) =>
        !IsRunning ? "Not available" : apps.Count == 0 ? none : string.Join(", ", apps.Select(a => a.Name));

    /// <summary>Takes the apps found on the cable's endpoints (from a worker thread's scan).</summary>
    public void SetApps(IReadOnlyList<AudioApp> input, IReadOnlyList<AudioApp> output)
    {
        _inputApps = input;
        _outputApps = output;
        foreach (var p in new[] { nameof(InputApps), nameof(OutputApps), nameof(InputHasApps), nameof(OutputHasApps) }) Raise(p);
        UpdateStatus();
    }

    // ---------------------------------------------------------------- counters
    /// <summary>Frames lost to underruns and skips since the cable started (0 if unknown).</summary>
    public ulong Dropouts => _counters == null ? 0 : _counters.UnderrunFrames + _counters.RenderSkippedFrames;
    public bool HasDropouts => Dropouts > 0;
    public string DropoutsText => _counters == null ? "—" : $"{Dropouts:N0}";
    public string DropoutsDetail => _counters == null
        ? (IsRunning ? "The driver's counters are not available (older driver)." : "The cable is not running.")
        : $"Frames lost since the cable started.\nUnderrun: {_counters.UnderrunFrames:N0}   Skipped: {_counters.RenderSkippedFrames:N0}\n" +
          $"Refused streams: {_counters.BusyRejects:N0}   Detached streams: {_counters.DetachedStreams:N0}";

    public string Uptime { get => _uptime; private set => Set(ref _uptime, value); }
    public string UptimeDetail => _info.StartedUtc is DateTime s && IsRunning
        ? $"Running since {s.ToLocalTime():g} (when Windows last started the cable)."
        : "Windows does not report a start time for this cable.";

    /// <summary>Recomputes the uptime text (call about once a second).</summary>
    public void UpdateUptime()
    {
        if (_info.StartedUtc is not DateTime start || !IsRunning) { Uptime = "—"; return; }
        var d = DateTime.UtcNow - start;
        if (d < TimeSpan.Zero) d = TimeSpan.Zero;
        Uptime = d.TotalDays >= 1 ? $"{(int)d.TotalDays}d {d.Hours}h"
               : d.TotalHours >= 1 ? $"{(int)d.TotalHours}h {d.Minutes:00}m"
               : d.TotalMinutes >= 1 ? $"{d.Minutes}m {d.Seconds:00}s"
               : $"{d.Seconds}s";
    }

    // ---------------------------------------------------------------- updates
    /// <summary>Takes new settings/state from a fresh list; reopens the monitor if the format or state changed.</summary>
    public void Refresh(CableInfo info)
    {
        bool formatChanged = info.Config.Channels != _info.Config.Channels || info.Config.SampleRate != _info.Config.SampleRate ||
                             info.Config.BitsPerSample != _info.Config.BitsPerSample;
        bool stateChanged = info.State != _info.State;
        _info = info;
        foreach (var p in new[] { nameof(Name), nameof(InputName), nameof(OutputName), nameof(FormatText), nameof(LatencyText),
                                  nameof(LatencyDetail), nameof(StatusText), nameof(IsRunning), nameof(IsOn), nameof(Note), nameof(HasNote),
                                  nameof(InputApps), nameof(OutputApps), nameof(UptimeDetail) }) Raise(p);
        if (formatChanged) BuildMeters();
        if (!_preview && (formatChanged || stateChanged || _monitor == null)) OpenMonitor();
        else if (!_preview) ReadCounters();
        UpdateStatus();
        UpdateUptime();
    }

    /// <summary>The cable runs, but its meters and counters could not be opened yet.</summary>
    public bool WaitsForMonitor => !_preview && IsRunning && _monitor == null;

    /// <summary>Reads the glitch counters again; the rest of the row changes only with the device.</summary>
    public void RefreshCounters()
    {
        if (!_preview && _monitor != null) ReadCounters();
    }

    public void PollLevels(double elapsed)
    {
        float[]? peaks = null;
        if (_preview)
        {
            _t += elapsed;
            if (IsRunning && _inputApps.Count > 0)
                peaks = Meters.Select((_, i) => (float)Math.Max(0, 0.16 + 0.12 * Math.Sin(_t * 2.6 + i * 0.9) * Math.Sin(_t * 0.7))).ToArray();
        }
        else peaks = _monitor?.ReadLevels()?.Peaks;

        bool signal = false;
        for (int i = 0; i < Meters.Count; i++)
        {
            float p = peaks != null && i < peaks.Length ? peaks[i] : 0f;
            signal |= p > 0.0001f;                 // above -80 dBFS
            Meters[i].Update(p, elapsed);
        }
        _sinceSignal = signal ? 0 : _sinceSignal + elapsed;
        UpdateStatus();
    }

    /// <summary>Made-up apps and counters for the layout preview.</summary>
    public void PreviewExtras(string[] input, string[] output, ulong underrun, DateTime? started)
    {
        _counters = IsRunning ? new CableCounters(underrun, 0, 0, 0) : null;
        _info = _info with { StartedUtc = started };
        SetApps(input.Select((n, i) => new AudioApp(n, 1000 + i, true)).ToList(), output.Select((n, i) => new AudioApp(n, 2000 + i, true)).ToList());
        foreach (var p in new[] { nameof(Dropouts), nameof(HasDropouts), nameof(DropoutsText), nameof(DropoutsDetail), nameof(UptimeDetail) }) Raise(p);
        UpdateUptime();
    }

    public void Dispose() => _monitor?.Dispose();

    private void UpdateStatus() => Status = _info.State switch
    {
        CableState.Disabled => CableStatus.Disabled,
        CableState.Problem => CableStatus.Problem,
        CableState.NotStarted => CableStatus.Stopped,
        _ => _sinceSignal < 1.0 ? CableStatus.Streaming
           : _inputApps.Count + _outputApps.Count > 0 ? CableStatus.Connected
           : CableStatus.Idle,
    };

    private void BuildMeters()
    {
        Meters.Clear();
        int ch = _info.Config.Channels;
        var names = ch < ChannelNames.Length && ChannelNames[ch].Length == ch ? ChannelNames[ch] : Enumerable.Range(1, ch).Select(i => $"{i}").ToArray();
        foreach (var n in names) Meters.Add(new MeterChannel(n));
    }

    private void OpenMonitor()
    {
        _monitor?.Dispose();
        _monitor = _info.State == CableState.Running ? CableMonitor.Open(_info.InstanceId) : null;
        ReadCounters();
    }

    private void ReadCounters()
    {
        _counters = _monitor?.ReadCounters();
        foreach (var p in new[] { nameof(Dropouts), nameof(HasDropouts), nameof(DropoutsText), nameof(DropoutsDetail) }) Raise(p);
    }
}
