using System.Globalization;

namespace Echoline.Core.Mixer;

/// <summary>Recorder and player settings plus live status, owned by <see cref="MixerModel"/>.</summary>
public sealed class RecorderModel : Observable
{
    private static readonly int[] BitValues = [16, 24, 32];
    public static readonly string[] BitChoices = ["16-bit", "24-bit", "32-bit float"];
    private static readonly int[] ChannelValues = [1, 2, 4, 6, 8];
    public static readonly string[] ChannelChoices = ["Mono (1)", "Stereo (2)", "Quad (4)", "5.1 (6)", "7.1 (8)"];
    private static readonly int[] RateValues = [0, 44100, 48000, 88200, 96000, 176400, 192000];
    public static readonly string[] RateChoices = ["Mix rate", "44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz", "176.4 kHz", "192 kHz"];
    private static readonly int[] KbpsValues = [48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    public static readonly string[] KbpsChoices = [.. KbpsValues.Select(k => $"{k} kbps")];
    public static readonly string[] FileTypeChoices = ["WAV", "BWF", "AIFF", "MP3"];

    private readonly MixerModel _model;
    private readonly List<Param> _all = [];
    private RecorderState _rec = RecorderState.Empty;
    private PlayerState _play = PlayerState.Empty;

    internal RecorderModel(MixerModel model)
    {
        _model = model;
        Param P(string name, double start = 0)
        {
            var p = new Param(name, start, model.Send);
            _all.Add(p);
            return p;
        }
        FileType = P("Recorder.FileType");
        Bits = P("Recorder.bitResolution", 24);
        Channels = P("Recorder.Channel", 2);
        MultiTrack = P("Recorder.mode.MultiTrack", 1);
        SampleRate = P("Recorder.samplerate");
        Kbps = P("Recorder.kbps", 192);
        PreRecord = P("Recorder.PreRecord");
        StopAfter = P("Recorder.StopAfter");

        PlayerGain = P("Recorder.gain");
        PlayerBuses = Channel.BusNames.Select((b, i) => new BusParam(b, P($"Recorder.{b}", i == 0 ? 1 : 0))).ToList();
        Loop = P("Recorder.mode.Loop");
        PlayOnLoad = P("Recorder.mode.PlayOnLoad");

        FileType.PropertyChanged += (_, _) => RaiseFormat();
        Bits.PropertyChanged += (_, _) => Raise(nameof(BitsIndex));
        Channels.PropertyChanged += (_, _) => Raise(nameof(ChannelsIndex));
        SampleRate.PropertyChanged += (_, _) => Raise(nameof(SampleRateIndex));
        Kbps.PropertyChanged += (_, _) => Raise(nameof(KbpsIndex));
    }

    public IReadOnlyList<Param> AllParams => _all;
    public IReadOnlyList<string> FileTypes => FileTypeChoices;
    public IReadOnlyList<string> BitNames => BitChoices;
    public IReadOnlyList<string> ChannelNames => ChannelChoices;
    public IReadOnlyList<string> RateNames => RateChoices;
    public IReadOnlyList<string> KbpsNames => KbpsChoices;

    public Param FileType { get; }
    public Param Bits { get; }
    public Param Channels { get; }
    public Param MultiTrack { get; }
    public Param SampleRate { get; }
    public Param Kbps { get; }
    public Param PreRecord { get; }
    public Param StopAfter { get; }

    public Param PlayerGain { get; }
    public IReadOnlyList<BusParam> PlayerBuses { get; }
    public Param Loop { get; }
    public Param PlayOnLoad { get; }

    public bool IsMp3 => FileType.Index == 3;
    public bool IsPcm => !IsMp3;

    public int BitsIndex
    {
        get => Array.IndexOf(BitValues, (int)Bits.Value);
        set { if (value >= 0 && value < BitValues.Length) Bits.Value = BitValues[value]; }
    }

    public int ChannelsIndex
    {
        get => Array.IndexOf(ChannelValues, (int)Channels.Value);
        set { if (value >= 0 && value < ChannelValues.Length) Channels.Value = ChannelValues[value]; }
    }

    public int SampleRateIndex
    {
        get => Array.IndexOf(RateValues, (int)SampleRate.Value);
        set { if (value >= 0 && value < RateValues.Length) SampleRate.Value = RateValues[value]; }
    }

    public int KbpsIndex
    {
        get => Array.IndexOf(KbpsValues, (int)Kbps.Value);
        set { if (value >= 0 && value < KbpsValues.Length) Kbps.Value = KbpsValues[value]; }
    }

    // ---------------------------------------------------------------- live recorder state
    public bool IsRecording => _rec.IsRecording;
    public bool IsPaused => _rec.IsPaused;
    public double Seconds => _rec.Seconds;
    public long Lost => _rec.Lost;
    public string Folder => _rec.Folder ?? "";
    public string Prefix => _rec.Prefix ?? "";
    public string? Problem => _rec.Problem;
    public IReadOnlyList<string> Files => _rec.Files;
    public string RecordButtonText => !IsRecording ? "Record" : IsPaused ? "Resume" : "Pause";
    public string TimeText => FormatClock(_rec.Seconds);
    public string LostText => _rec.Lost == 0 ? "" : $"{_rec.Lost} frames lost";
    public string SummaryText => IsRecording
        ? (IsPaused ? $"Paused · {TimeText}" : $"Recording · {TimeText}")
        : (_rec.Files.Count > 0 ? $"Saved {_rec.Files.Count} file{(_rec.Files.Count == 1 ? "" : "s")} · {TimeText}" : "Ready");

    // ---------------------------------------------------------------- live player state
    public bool IsPlaying => _play.IsPlaying;
    public bool IsPlayerPaused => _play.IsPaused;
    public bool HasFile => _play.HasFile;
    public string FilePath => _play.File ?? "";
    public string FileName => string.IsNullOrEmpty(_play.File) ? "No file loaded" : Path.GetFileName(_play.File);
    public double Position => _play.Position;
    public double Duration => Math.Max(0.1, _play.Duration);
    public string? PlayerProblem => _play.Problem;
    public string PlayButtonText => IsPlaying ? "Pause" : "Play";
    public string PlayerTimeText => $"{FormatShort(_play.Position)} / {FormatShort(_play.Duration)}";

    internal void ValuesRead() => RaiseFormat();

    private void RaiseFormat()
    {
        foreach (var n in new[] { nameof(IsMp3), nameof(IsPcm), nameof(BitsIndex), nameof(ChannelsIndex), nameof(SampleRateIndex), nameof(KbpsIndex) })
            Raise(n);
    }

    internal void Take(EngineStatus status)
    {
        if (status.Recorder is { } rec && !Equals(rec, _rec))
        {
            _rec = rec;
            foreach (var n in new[]
            {
                nameof(IsRecording), nameof(IsPaused), nameof(Seconds), nameof(Lost),
                nameof(Folder), nameof(Prefix), nameof(Problem), nameof(Files),
                nameof(RecordButtonText), nameof(TimeText), nameof(LostText), nameof(SummaryText),
            }) Raise(n);
        }
        if (status.Player is { } play && !Equals(play, _play))
        {
            _play = play;
            foreach (var n in new[]
            {
                nameof(IsPlaying), nameof(IsPlayerPaused), nameof(HasFile), nameof(FilePath),
                nameof(FileName), nameof(Position), nameof(Duration), nameof(PlayerProblem),
                nameof(PlayButtonText), nameof(PlayerTimeText),
            }) Raise(n);
        }
    }

    // ---------------------------------------------------------------- commands
    public void RecordOrPause() => _model.Do(e => e.Record(!IsRecording ? "start" : IsPaused ? "resume" : "pause"));
    public void StopRecording() => _model.Do(e => e.Record("stop"));
    public void SetFolder(string? folder) => _model.Do(e => e.SetRecordingFolder(string.IsNullOrWhiteSpace(folder) ? null : folder.Trim()));
    public void SetPrefix(string? prefix) => _model.Do(e => e.SetRecordingPrefix(string.IsNullOrWhiteSpace(prefix) ? null : prefix.Trim()));

    public void LoadFile(string? path) => _model.Do(e => e.LoadPlayer(string.IsNullOrWhiteSpace(path) ? null : path.Trim()));
    public void PlayOrPause() => _model.Do(e => e.PlayerAction(IsPlaying ? "pause" : IsPlayerPaused ? "resume" : "play"));
    public void StopPlayer() => _model.Do(e => e.PlayerAction("stop"));
    public void Replay() => _model.Do(e => e.PlayerAction("replay"));
    public void Rewind() => _model.Do(e => e.PlayerAction("rew"));
    public void FastForward() => _model.Do(e => e.PlayerAction("ff"));
    public void Seek(double seconds) => _model.Do(e => e.PlayerSeek(seconds.ToString("0.###", CultureInfo.InvariantCulture)));

    private static string FormatClock(double seconds)
    {
        var t = TimeSpan.FromSeconds(Math.Max(0, seconds));
        return $"{(int)t.TotalHours:00}:{t.Minutes:00}:{t.Seconds:00}";
    }

    private static string FormatShort(double seconds)
    {
        var t = TimeSpan.FromSeconds(Math.Max(0, seconds));
        return t.TotalHours >= 1 ? $"{(int)t.TotalHours}:{t.Minutes:00}:{t.Seconds:00}" : $"{t.Minutes:00}:{t.Seconds:00}";
    }
}
