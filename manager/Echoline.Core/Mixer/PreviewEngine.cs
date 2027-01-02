namespace Echoline.Core.Mixer;

/// <summary>A made-up engine for --preview and the screenshots: no devices and no sound.</summary>
public sealed class PreviewEngine : IEngine, IEngineLevels, IAppVolumes
{
    private readonly Dictionary<string, AppVolume> _apps = new[]
    {
        new AppVolume("Spotify", 0.8, false, true), new("Firefox", 1, false, true), new("Discord", 0.65, false, false),
        new("VLC media player", 1, true, false), new("Steam", 0.5, false, false),
    }.ToDictionary(a => a.Name);
    private readonly Dictionary<string, double> _values = new()
    {
        ["Strip[0].Gain"] = -3.0, ["Strip[0].B1"] = 1, ["Strip[0].Gate"] = 2, ["Strip[0].Comp"] = 5, ["Strip[0].Reverb"] = 3.5,
        ["Strip[1].Gain"] = -8.5, ["Strip[1].A2"] = 1, ["Strip[2].Mute"] = 1, ["Strip[5].Gain"] = -12, ["Strip[5].B2"] = 1,
        ["Strip[6].Gain"] = -6, ["Strip[6].A1"] = 0, ["Strip[6].A2"] = 1, ["Strip[6].B2"] = 1, ["Strip[7].Solo"] = 0,
        ["Bus[0].Gain"] = -2, ["Bus[1].Gain"] = -10, ["Bus[1].mode"] = 1, ["Bus[5].Limit"] = -1, ["Bus[0].ReturnReverb"] = 5, ["Bus[5].Monitor"] = 1,
        ["Recorder.ArmStrip[0]"] = 1, ["Recorder.ArmBus[0]"] = 1, ["Recorder.gain"] = -4,
    };
    private readonly Dictionary<string, string> _labels = new()
    {
        ["Strip[0]"] = "Mic", ["Strip[1]"] = "Guitar", ["Strip[2]"] = "Talkback", ["Strip[5]"] = "Music", ["Strip[6]"] = "Game",
        ["Bus[0]"] = "Headphones", ["Bus[1]"] = "Speakers", ["Bus[5]"] = "Discord", ["Bus[6]"] = "OBS",
    };
    private readonly Dictionary<string, SlotState> _open = new();
    private readonly EngineDevice[] _devices =
    [
        new("mic", "Microphone (USB Audio)", true, true), new("line", "Line in (USB Audio)", true, false), new("in1", "Output (Mix In 1)", true, false),
        new("in2", "Output (Mix In 2)", true, false), new("phones", "Headphones (USB Audio)", false, true), new("spk", "Speakers (Realtek)", false, false),
        new("out1", "Input (Mix Out 1)", false, false), new("out2", "Input (Mix Out 2)", false, false),
        new("asio-demo", "Audio Interface (ASIO)", false, false, IsAsio: true),
    ];
    private readonly object _gate = new();
    private long _changes = 1;
    private double _t;
    private string _recState = "stopped", _playState = "playing";
    private string? _recFolder = @"C:\Users\Demo\Music\Echoline", _recPrefix = "Rehearsal";
    private string? _playFile = @"C:\Users\Demo\Music\Backing Track.wav";
    private double _recSeconds, _playPos = 42.3;
    private const double PlayDuration = 195.0;

    public PreviewEngine()
    {
        foreach (var (slot, id) in new[] { ("Strip[0]", "mic"), ("Strip[1]", "line"), ("Strip[5]", "in1"), ("Strip[6]", "in2"),
                                           ("Bus[0]", "phones"), ("Bus[1]", "spk"), ("Bus[5]", "out1"), ("Bus[6]", "out2") })
            Open(slot, id, false);
        _open["Bus[1]"] = _open["Bus[1]"] with { State = "waiting for the device: it is not connected" };
    }

    public EngineStatus Status()
    {
        lock (_gate)
        {
            var rec = new RecorderState(_recState, _recSeconds, 0, [], _recFolder, _recPrefix, null);
            var play = new PlayerState(_playState, _playFile, _playPos, _playFile == null ? 0 : PlayDuration, null);
            return new(_changes, 48000, false, null, new Dictionary<string, string>(_labels), [.. _open.Values], rec, play);
        }
    }
    public IReadOnlyList<EngineDevice> Devices() => _devices;

    public double[] Get(IReadOnlyList<string> names)
    {
        static int IndexOf(string n) => int.TryParse(n.AsSpan(n.LastIndexOf('[') + 1).TrimEnd(']'), out int k) ? k : 0;
        double Default(string n) => n switch
        {
            _ when n.EndsWith(".A1") || n.EndsWith(".PostReverb") || n.EndsWith(".PostDelay") || n == "Recorder.mode.MultiTrack" => 1,
            _ when n.StartsWith("Strip") && n.EndsWith(".Limit") => 12,
            _ when n.EndsWith(".q") => 1,
            _ when n.EndsWith(".f") => 1000,
            "Recorder.bitResolution" => 24,
            "Recorder.Channel" => 2,
            "Recorder.kbps" => 192,
            _ when n.StartsWith("Patch.asio[") || n.StartsWith("Patch.OutA1[") => IndexOf(n) + 1,
            _ => 0,
        };
        lock (_gate) return names.Select(n => _values.TryGetValue(n, out double v) ? v : Default(n)).ToArray();
    }

    public double[] EqCurve(string slot, int channel) => [];
    public void Set(string name, double value) { lock (_gate) { _values[name] = value; _changes++; } }
    public void Label(string slot, string text) { lock (_gate) { _labels[slot] = text; _changes++; } }
    public void Open(string slot, string? deviceId, bool exclusive, double? periodMs = null, bool asio = false, int? rate = null, int? frames = null)
    {
        lock (_gate)
        {
            if (deviceId == null) _open.Remove(slot);
            else _open[slot] = new(slot, deviceId, exclusive, "running",
                asio ? (frames ?? 128) * 1000.0 / (rate ?? 48000) : (periodMs is double ms ? ms + 2.3 : 5.3),
                0, periodMs, asio, rate, frames);
            _changes++;
        }
    }
    public void Record(string action)
    {
        lock (_gate)
        {
            _recState = action switch { "start" or "resume" => "recording", "pause" => "paused", _ => "stopped" };
            if (action == "start") _recSeconds = 0;
        }
    }
    public void SetRecordingFolder(string? folder) { lock (_gate) _recFolder = folder ?? @"C:\Users\Demo\Music\Echoline"; }
    public void SetRecordingPrefix(string? prefix) { lock (_gate) _recPrefix = prefix; }
    public void LoadPlayer(string? file) { lock (_gate) { _playFile = file; _playPos = 0; _playState = file == null ? "empty" : "stopped"; } }
    public void PlayerAction(string action)
    {
        lock (_gate)
        {
            switch (action)
            {
                case "play" or "resume" or "replay":
                    _playState = _playFile == null ? "empty" : "playing";
                    break;
                case "pause":
                    _playState = "paused";
                    break;
                case "stop":
                    _playState = _playFile == null ? "empty" : "stopped";
                    _playPos = 0;
                    break;
                case "rew":
                    _playPos = Math.Max(0, _playPos - 5);
                    break;
                case "ff":
                    _playPos = Math.Min(PlayDuration, _playPos + 5);
                    break;
            }
        }
    }
    public void PlayerSeek(string time) { lock (_gate) if (double.TryParse(time, out double s)) _playPos = Math.Clamp(s, 0, PlayDuration); }
    public void OpenAsioPanel() { }
    public void Stop() { }

    public IReadOnlyList<AppVolume> Read(string cable) { lock (_gate) return cable == "Mix In 1" ? [.. _apps.Values] : []; }
    public void SetVolume(string cable, string app, double volume) { lock (_gate) _apps[app] = _apps[app] with { Volume = volume }; }
    public void SetMuted(string cable, string app, bool muted) { lock (_gate) _apps[app] = _apps[app] with { Muted = muted }; }

    public bool Read(LevelsSnapshot to)
    {
        _t += 0.033;
        lock (_gate)
        {
            if (_recState == "recording") _recSeconds += 0.033;
            if (_playState == "playing") _playPos = (_playPos + 0.033) % PlayDuration;
        }
        float Move(int i, double loud) => (float)(loud * (0.55 + 0.45 * Math.Sin(_t * (2.1 + i * 0.37) + i) * Math.Sin(_t * 0.6 + i * 2)));
        Array.Clear(to.StripOut);
        Array.Clear(to.Bus);
        foreach (var (i, loud) in new[] { (0, 0.4), (1, 0.2), (5, 0.3), (6, 0.6) })
            for (int c = 0; c < 2; c++) to.StripOut[i * 8 + c] = Move(i * 2 + c, loud);
        foreach (var (i, loud) in new[] { (0, 0.95), (1, 0.12), (5, 0.35), (6, 0.5) })
            for (int c = 0; c < 2; c++) to.Bus[i * 8 + c] = Move(i * 3 + c, loud);
        return true;
    }
}
