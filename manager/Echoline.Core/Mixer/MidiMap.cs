using System.Text.Json;

namespace Echoline.Core.Mixer;

public enum MidiMode { Absolute, Pickup, Relative, Switch, Hold, Talk }
public enum Feedback { None, F, FF }

public sealed record MidiBinding(int Input, int Channel, bool Note, int Number, string Target, MidiMode Mode, Feedback Feedback)
{
    public string Source => $"In {Input + 1} · Ch {Channel + 1} · {(Note ? "Note" : "CC")} {Number}";
    public bool Continuous => Mode is MidiMode.Absolute or MidiMode.Pickup or MidiMode.Relative;
    public int Message(int value) => (Note ? 0x90 : 0xb0) | Channel | (Number << 8) | (value << 16);
}

/// Maps MIDI messages to existing mixer controls. A mapping never runs a script.
public sealed class MidiMap(MixerModel model)
{
    private readonly Dictionary<string, Param> _targets = model.Channels.SelectMany(c => new[] { c.Gain, c.Mute })
        .ToDictionary(p => p.Name);
    public IEnumerable<string> Targets => _targets.Keys;
    private readonly List<MidiBinding> _rows = [];
    public IReadOnlyList<MidiBinding> Rows => _rows;
    private readonly HashSet<MidiBinding> _held = [];
    private readonly Dictionary<MidiBinding, int> _previous = [];
    private readonly Dictionary<MidiBinding, int> _last = [];
    public event Action<int>? Send;

    public static MidiBinding? Learn(int input, int message, string target, MidiMode mode, Feedback feedback)
    {
        int status = message & 0xf0;
        if (input is < 0 or > 1 || status is not (0x80 or 0x90 or 0xb0) || (message & 0x808000) != 0) return null;
        return new(input, message & 15, status != 0xb0, (message >> 8) & 127, target, mode, feedback);
    }

    private void Validate(MidiBinding row)
    {
        if (row.Input is < 0 or > 1 || row.Channel is < 0 or > 15 || row.Number is < 0 or > 127 ||
            !Enum.IsDefined(row.Mode) || !Enum.IsDefined(row.Feedback) || row.Target == null || !_targets.ContainsKey(row.Target))
            throw new EngineException("Invalid mapping or channel.");
        bool gain = row.Target.EndsWith(".Gain", StringComparison.Ordinal);
        if (gain != row.Continuous || (row.Note && gain))
            throw new EngineException("Use a CC with Absolute, Pickup or Relative for gain. Use Switch, Hold or Talk for mute.");
    }

    public void Assign(MidiBinding row)
    {
        Validate(row);
        var other = _rows.Find(x => x.Source == row.Source);
        if (other != null) Remove(other);
        _rows.Add(row);
    }

    public void Remove(MidiBinding row)
    {
        if (!_rows.Remove(row)) return;
        if (_held.Remove(row) && row.Mode is MidiMode.Talk or MidiMode.Hold)
            _targets[row.Target].On = row.Mode == MidiMode.Talk;
        _previous.Remove(row);
        _last.Remove(row);
    }

    public void Disconnect()
    {
        foreach (var row in _held)
            if (row.Mode is MidiMode.Talk or MidiMode.Hold) _targets[row.Target].On = row.Mode == MidiMode.Talk;
        _held.Clear();
        _previous.Clear();
        _last.Clear();
    }

    private static int Scale(double db) => (int)Math.Clamp(Math.Round((db + 60) * 127 / 60), 0, 127);

    public void Receive(int input, int message)
    {
        var key = Learn(input, message, "", MidiMode.Switch, Feedback.None);
        if (key == null) return;
        var row = _rows.Find(x => x.Input == input && x.Channel == key.Channel && x.Note == key.Note && x.Number == key.Number);
        if (row == null) return;
        var p = _targets[row.Target];
        int value = (message & 0xf0) == 0x80 ? 0 : (message >> 16) & 127;
        if (row.Continuous)
        {
            if (row.Mode == MidiMode.Relative)
            {
                if (value is 0 or 64) return;
                p.Value = Math.Clamp(p.Value + (value > 64 ? value - 128 : value) * 0.5, -60, 0);
                return;
            }
            int now = Scale(p.Value);
            int old = _previous.GetValueOrDefault(row, value);
            _previous[row] = value;
            if (row.Mode == MidiMode.Pickup && Math.Abs(value - now) > 1 && (value - now) * (old - now) > 0) return;
            p.Value = Math.Round(-60 + value * 60.0 / 127, 1);
            return;
        }
        bool on = value != 0;
        if (!(on ? _held.Add(row) : _held.Remove(row))) return;
        if (row.Mode == MidiMode.Switch)
        {
            if (on) p.On = !p.On;
        }
        else p.On = row.Mode == MidiMode.Talk ? !on : on;
    }

    public void UpdateLights(bool refresh = false)
    {
        foreach (var row in _rows)
        {
            if (row.Feedback == Feedback.None) continue;
            var p = _targets[row.Target];
            int v = row.Continuous ? Scale(p.Value) : p.On == (row.Mode != MidiMode.Talk) ? 127 : 0;
            if (_last.TryGetValue(row, out var previous) && v == previous && !(refresh && row.Feedback == Feedback.FF)) continue;
            Send?.Invoke(row.Message(v));
            _last[row] = v;
        }
    }

    public void Save(string path)
    {
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllBytes(temp, JsonSerializer.SerializeToUtf8Bytes(_rows));
            File.Move(temp, path, true);
        }
        finally { File.Delete(temp); }
    }

    public void Load(string path)
    {
        using var input = File.OpenRead(path);
        if (input.Length > 1024 * 1024) throw new EngineException("Map exceeds 1 MiB.");
        var rows = JsonSerializer.Deserialize<List<MidiBinding>>(input) ?? throw new EngineException("Empty map.");
        var seen = new HashSet<string>();
        foreach (var row in rows)
        {
            if (row == null) throw new EngineException("Invalid MIDI row.");
            Validate(row);
            if (!seen.Add(row.Source)) throw new EngineException($"Duplicate binding for {row.Source}.");
        }
        Disconnect();
        _rows.Clear();
        _rows.AddRange(rows);
    }
}
