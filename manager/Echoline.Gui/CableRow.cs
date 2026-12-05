using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using Echoline.Core;

namespace Echoline.Gui;

public abstract class Notifier : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;
    protected void Set<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return;
        field = value;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
    }
    protected void Raise(string name) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}

/// <summary>One channel's meter on screen.</summary>
public sealed class MeterChannel(string label) : Notifier
{
    private readonly MeterBallistics _ballistics = new();
    private double _bar, _hold;
    private string _db = "";

    public string Label { get; } = label;
    public double Bar { get => _bar; private set => Set(ref _bar, value); }
    public double Hold { get => _hold; private set => Set(ref _hold, value); }
    public string Db { get => _db; private set => Set(ref _db, value); }

    public void Update(float peak, double elapsed)
    {
        _ballistics.Update(peak, elapsed);
        Bar = _ballistics.Bar;
        Hold = _ballistics.Hold;
        Db = double.IsNegativeInfinity(_ballistics.LevelDb) ? "" : $"{_ballistics.LevelDb:0}";
    }
}

/// <summary>One cable in the list: its settings, state, counters and live meters.</summary>
public sealed class CableRow : Notifier, IDisposable
{
    private static readonly string[][] ChannelNames =
    [
        [], ["M"], ["L", "R"], [], ["FL", "FR", "BL", "BR"], [], ["FL", "FR", "C", "LFE", "BL", "BR"], [],
        ["FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"],
    ];

    private CableInfo _info;
    private CableMonitor? _monitor;
    private string _counters = "";
    private bool _glitching;

    private readonly bool _preview;
    private double _t;

    /// <param name="preview">Layout preview (EcholineManager.exe --preview): no device, made-up levels.</param>
    public CableRow(CableInfo info, bool preview = false)
    {
        _info = info;
        _preview = preview;
        BuildMeters();
        if (preview) Counters = "no glitches"; else OpenMonitor();
    }

    public CableInfo Info => _info;
    public string Name => _info.Config.Name;
    public string Endpoints => $"Input ({Name})  →  Output ({Name})";
    public string Format => _info.Config.FormatText;
    public string Safety => $"{_info.Config.SafetyFrames * 1000.0 / _info.Config.SampleRate:0.0} ms gap";
    public string State => _info.State == CableState.Problem ? $"Problem {_info.ProblemCode}" : _info.State.ToString();
    public ObservableCollection<MeterChannel> Meters { get; } = [];
    public string Counters { get => _counters; private set => Set(ref _counters, value); }
    /// <summary>True when a glitch counter is non-zero (shown in red).</summary>
    public bool Glitching { get => _glitching; private set => Set(ref _glitching, value); }

    /// <summary>Takes new settings/state from a fresh list; reopens the monitor if the format changed.</summary>
    public void Refresh(CableInfo info)
    {
        bool formatChanged = info.Config.Channels != _info.Config.Channels || info.Config.SampleRate != _info.Config.SampleRate ||
                             info.Config.BitsPerSample != _info.Config.BitsPerSample;
        bool stateChanged = info.State != _info.State;
        _info = info;
        foreach (var p in new[] { nameof(Name), nameof(Endpoints), nameof(Format), nameof(Safety), nameof(State) }) OnChanged(p);
        if (formatChanged) BuildMeters();
        if (formatChanged || stateChanged || _monitor == null) OpenMonitor();
        ReadCounters();
    }

    public void PollLevels(double elapsed)
    {
        if (_preview)
        {
            _t += elapsed;
            for (int i = 0; i < Meters.Count; i++)
                Meters[i].Update((float)(0.25 + 0.2 * Math.Sin(_t * 3 + i)), elapsed);
            return;
        }
        var lv = _monitor?.ReadLevels();
        for (int i = 0; i < Meters.Count; i++)
            Meters[i].Update(lv != null && i < lv.Peaks.Length ? lv.Peaks[i] : 0f, elapsed);
    }

    public void Dispose() => _monitor?.Dispose();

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
        var c = _monitor?.ReadCounters();
        if (c == null)
        {
            Counters = _info.State == CableState.Running ? "counters: not available" : "";
            Glitching = false;
            return;
        }
        Glitching = c.UnderrunFrames + c.RenderSkippedFrames + c.BusyRejects + c.DetachedStreams > 0;
        Counters = Glitching
            ? $"glitches: underrun {c.UnderrunFrames} · skipped {c.RenderSkippedFrames} · refused {c.BusyRejects} · detached {c.DetachedStreams}"
            : "no glitches";
    }

    private void OnChanged(string p) => Raise(p);
}
