using System.Diagnostics;

namespace Echoline.Core.Mixer;

public sealed record EffectGroup(string Title, IReadOnlyList<MixerSetting> Controls);

public sealed class StudioEffects
{
    public IReadOnlyList<EffectGroup> Groups { get; }
    public Param Processor { get; }
    public Param Room { get; }
    public Param Tempo { get; }
    public IReadOnlyList<string> Processors { get; } = ["Delay", "5-band compressor"];
    public IReadOnlyList<string> Rooms { get; }
    public IEnumerable<Param> Parameters => [Processor, Room, .. Groups.SelectMany(g => g.Controls.Select(c => c.Param))];

    internal StudioEffects(Action<Param> send)
    {
        string[] types = ["Booth", "Room", "Studio", "Chamber", "Plate", "Club", "Stage", "Hall", "Arena", "Cathedral"];
        Rooms = types.SelectMany(t => new[] { "Small", "Medium", "Large" }.Select(size => $"{t} · {size}")).ToArray();
        Processor = new("Option.InternalFx", 0, send);
        Room = new("Fx.Reverb.Preset", 22, send);
        Tempo = new("Fx.Delay.Tempo", 120, send);
        var groups = new List<EffectGroup>();
        string prefix = "Fx.Reverb";
        MixerSetting Row(string label, string key, double min, double max, double start = 0, double step = 0.5) =>
            new(label, new Param($"{prefix}.{key}", start, send), min, max, start, step);
        MixerSetting Switch(string label, string key, int start = 0) => Row(label, key, 0, 1, start, 1);
        groups.Add(new("Reverb", [
            Switch("On", "On", 1), Switch("Use B", "AB"), Row("Dry dB", "Dry", -60, 0, -60),
            Row("Wet dB", "Wet", -60, 0), Row("Pre ms", "PreDelay", 0, 1000, 0, 1),
            Row("Early", "EarlyRef", 0, 10, 5), Row("Decay", "Decay", 0.5, 2, 1, 0.01)
        ]));
        int[] centers = [150, 1000, 6000];
        for (int i = 0; i < 3; i++)
        {
            prefix = $"Fx.Reverb.EQ[{i}]";
            groups.Add(new($"Reverb EQ · {i + 1}", [
                Row("Freq Hz", "f", 20, 20000, centers[i], 1), Row("Gain dB", "gain", -36, 18),
                Row("Q", "q", 0.1, 100, i == 1 ? 1 : 0.707, 0.01)
            ]));
        }
        prefix = "Fx.Delay";
        groups.Add(new("Delay", [
            Switch("On", "On", 1), Switch("Use B", "AB"), Row("Dry dB", "Dry", -60, 0, -60),
            Row("Wet dB", "Wet", -60, 0), Row("Pre ms", "PreDelay", 0, 1000, 0, 1),
            Row("Feed %", "Feedback", 0, 95), new("BPM", Tempo, 30, 300, 120, 1),
            Row("Ratio", "TimeRatio", 0.5, 2, 1, 0.01), Switch("Auto fit", "AutoFit", 1)
        ]));
        for (int i = 0; i < 8; i++)
        {
            prefix = $"Fx.Delay.Tap[{i}]";
            groups.Add(new($"Delay tap {i + 1}", [
                Switch("On", "On", i < 2 ? 1 : 0), Row("Time ms", "Time", 0, 2000, 250 * (i + 1), 1),
                Row("Gain dB", "Gain", -60, 0, -3 * (i + 1)), Row("Pan", "Pan", -1, 1, 0, 0.01),
                Row("LPF Hz", "LPF", 20, 20000, 20000, 1), Row("HPF Hz", "HPF", 20, 20000, 20, 1)
            ]));
        }
        prefix = "Fx.C5";
        int[] cross = [100, 500, 2000, 7000];
        groups.Add(new("5-band compressor · link 0 off, 1 equal, 2 relative", [
            Switch("On", "On", 1), Row("Link", "Link", 0, 2, 0, 1), Switch("Make-up", "MakeUp"),
            Row("Gain dB", "Gain", -24, 24),
            .. cross.Select((hz, i) => Row($"Hz {i + 1}", $"Cross[{i}]", 20, 20000, hz, 1))
        ]));
        for (int i = 0; i < 5; i++)
        {
            prefix = $"Fx.C5.Band[{i}]";
            groups.Add(new($"Compressor band {i + 1}", [
                Switch("On", "On", 1), Switch("Solo", "Solo"), Switch("Mute", "Mute"),
                Row("In dB", "GainIn", -24, 24), Row("Out dB", "GainOut", -24, 24),
                Row("Ratio", "Ratio", 1, 8, 2, 0.1), Row("Thresh", "Threshold", -40, -3, -24),
                Row("Atk ms", "Attack", 0, 200, 10, 1), Row("Rel ms", "Release", 0, 5000, 100, 1),
                Row("Knee", "Knee", 0, 1, 0.5, 0.01), Row("Limit", "Limit", -40, 0),
                Row("Speed", "Speed", 0, 10, 5, 0.1)
            ]));
        }
        for (int i = 0; i < 2; i++)
        {
            prefix = "Patch";
            groups.Add(new($"External FX {i + 1} · ASIO channels (0 off)", [
                Row("Send L", $"FxSend[{i * 2}]", 0, 64, 0, 1),
                Row("Send R", $"FxSend[{i * 2 + 1}]", 0, 64, 0, 1),
                Row("Return L", $"FxReturn[{i * 2}]", 0, 64, 0, 1),
                Row("Return R", $"FxReturn[{i * 2 + 1}]", 0, 64, 0, 1)
            ]));
        }
        // The 34 insert channels are the same channels as the composite patch inputs.
        string[] insertSpeakers = ["L", "R", "C", "LFE", "Rear L", "Rear R", "Side L", "Side R"];
        var insertNames = new List<string>();
        for (int i = 0; i < 5; i++)
            insertNames.AddRange([$"Input {i + 1} · L", $"Input {i + 1} · R"]);
        for (int i = 0; i < 3; i++)
            foreach (var speaker in insertSpeakers)
                insertNames.Add($"Apps {i + 1} · {speaker}");
        groups.Add(new("Insert · ASIO 34 channels", [
            Switch("After FX", "PostFxInsert"),
            .. insertNames.Select((name, i) => new MixerSetting(name,
                new Param($"Patch.insert[{i}]", 0, send), 0, 1, 0, 1))
        ]));
        Groups = groups;
    }

    private double? _lastTap;
    private readonly Queue<double> _intervals = new();

    public void Tap() => TapAt(Stopwatch.GetTimestamp() / (double)Stopwatch.Frequency);

    internal void TapAt(double seconds)
    {
        double interval = seconds - (_lastTap ?? seconds);
        _lastTap = seconds;
        if (interval is < 0.2 or > 2)
        {
            _intervals.Clear();
            return;
        }
        _intervals.Enqueue(interval);
        if (_intervals.Count > 4) _intervals.Dequeue();
        Tempo.Value = Math.Clamp(Math.Round(60 / _intervals.Average(), 1), 30, 300);
    }
}
