namespace Echoline.Core.Mixer;

public sealed record EqBand(int Number, Param Enabled, Param Filter, Param Frequency, Param Gain, Param Q);

/// <summary>The engine owns both memories. Only fetch the channel being edited.</summary>
public sealed class Equalizer : Observable
{
    private readonly List<Param> _settings = [];
    private readonly IReadOnlyList<Param> _delays;
    private readonly Action<Param> _send;
    private int _channelIndex;
    private int _bandIndex;

    internal Equalizer(string slot, Action<Param> send, IReadOnlyList<Param> delays)
    {
        Slot = slot;
        _send = send;
        _delays = delays;
        Channels = slot.StartsWith("Bus[", StringComparison.Ordinal)
            ? ["Left", "Right", "Center", "LFE", "Back left", "Back right", "Side left", "Side right"]
            : ["Left", "Right"];
        Enabled = new($"{slot}.EQ.on", 0, send);
        Memory = new($"{slot}.EQ.AB", 0, p =>
        {
            // A/B swaps the whole slot. Discard any read that started before this write.
            Revision++;
            Switching = true;
            Ready = false;
            Raise(nameof(Ready));
            send(p);
        });
        MakeBands();
    }

    public string Slot { get; }
    public Param Enabled { get; }
    public Param Memory { get; }
    public IReadOnlyList<string> Memories { get; } = ["A", "B"];
    public IReadOnlyList<string> Filters { get; } =
        ["Peak", "Low pass", "High pass", "Low shelf", "High shelf", "Notch", "Band pass"];
    public IReadOnlyList<string> Channels { get; }
    public IReadOnlyList<EqBand> Bands { get; private set; } = [];
    public EqBand Band => Bands[BandIndex];
    public Param? Trim { get; private set; }
    public bool HasTrim => Trim != null;
    public Param? Delay => _delays.Count == 0 ? null : _delays[ChannelIndex];
    public double[] Curve { get; private set; } = [];
    internal int Revision { get; private set; }
    internal bool Switching { get; private set; }
    public bool Ready { get; private set; }

    public int ChannelIndex
    {
        get => _channelIndex;
        set
        {
            if (value < 0 || value >= Channels.Count || value == _channelIndex) return;
            Revision++;
            _channelIndex = value;
            MakeBands();
            Raise();
            Raise(nameof(Bands));
            Raise(nameof(Band));
            Raise(nameof(Trim));
            Raise(nameof(Delay));
            Raise(nameof(Ready));
            Raise(nameof(Curve));
        }
    }

    public int BandIndex
    {
        get => _bandIndex;
        set { if (value >= 0 && value < Bands.Count && Change(ref _bandIndex, value)) Raise(nameof(Band)); }
    }

    private void MakeBands()
    {
        Ready = false;
        Curve = [];
        _settings.Clear();
        _settings.AddRange([Enabled, Memory]);
        string prefix = $"{Slot}.EQ.channel[{ChannelIndex}]";
        Param Add(string name, double start = 0)
        {
            var p = new Param($"{prefix}.{name}", start, _send);
            _settings.Add(p);
            return p;
        }
        if (Channels.Count == 8) Trim = Add("Trim");
        int[] centers = [60, 200, 600, 2000, 6000, 12000];
        Bands = centers.Select((hz, i) =>
        {
            string cell = $"cell[{i}]";
            return new EqBand(i + 1, Add($"{cell}.on"), Add($"{cell}.type"), Add($"{cell}.f", hz),
                              Add($"{cell}.gain"), Add($"{cell}.q", 1));
        }).ToArray();
    }

    internal IReadOnlyList<Param> Parameters => _settings;

    internal bool OwnsDelay(Param param) => _delays.Contains(param);

    internal bool Apply(ReadOnlySpan<double> values, double[] curve)
    {
        bool all = Enabled.FromEngine(values[0]);
        // A recently touched control belongs to the previous memory. Its quiet
        // interval must not suppress the first values from the new memory.
        if (Switching || Memory.Value != values[1])
        {
            for (int i = 1; i < _settings.Count; i++) _settings[i].Show(values[i]);
            Switching = false;
        }
        else
        {
            for (int i = 1; i < _settings.Count; i++) all &= _settings[i].FromEngine(values[i]);
        }
        Curve = curve;
        Raise(nameof(Curve));
        if (!Ready) { Ready = true; Raise(nameof(Ready)); }
        return all;
    }
}
