using System.Collections.ObjectModel;
using System.Text.RegularExpressions;

namespace Echoline.Core.Mixer;

/// <summary>One app that plays into a cable, with its Windows volume (0..1).</summary>
public sealed record AppVolume(string Name, double Volume, bool Muted, bool Active);

/// <summary>The volumes of the apps that play into a cable. Called on worker threads.</summary>
public interface IAppVolumes
{
    IReadOnlyList<AppVolume> Read(string cable);
    void SetVolume(string cable, string app, double volume);
    void SetMuted(string cable, string app, bool muted);
}

/// <summary>The real ones: Windows' audio sessions on the cable's Input.</summary>
public sealed class WindowsAppVolumes : IAppVolumes
{
    private readonly object _gate = new();
    private (string Cable, string Id)? _last;

    public IReadOnlyList<AppVolume> Read(string cable) => Endpoint(cable) is string id ? Group(AudioSessions.VolumesOn(id)) : [];

    public void SetVolume(string cable, string app, double volume)
    {
        if (Endpoint(cable) is string id) AudioSessions.SetApp(id, app, (float)Math.Clamp(volume, 0, 1), null);
    }

    public void SetMuted(string cable, string app, bool muted)
    {
        if (Endpoint(cable) is string id) AudioSessions.SetApp(id, app, null, muted);
    }

    private string? Endpoint(string cable)
    {
        lock (_gate)
        {
            if (_last is { } l && l.Cable == cable) return l.Id;
            string? id = AudioSessions.FindEndpoints(cable).Input;
            _last = id == null ? null : (cable, id);
            return id;
        }
    }

    /// <summary>One entry per app: a browser, for example, can have several sessions.</summary>
    public static IReadOnlyList<AppVolume> Group(IEnumerable<AppVolume> sessions) =>
        sessions.GroupBy(s => s.Name, StringComparer.OrdinalIgnoreCase)
            .Select(g => new AppVolume(g.First().Name, g.Max(s => s.Volume), g.All(s => s.Muted), g.Any(s => s.Active)))
            .OrderByDescending(a => a.Active).ThenBy(a => a.Name, StringComparer.OrdinalIgnoreCase).ToList();
}

/// <summary>An app in the list; the volume is in percent, as in Windows' own mixer.</summary>
public sealed class AppRow(string name, Action<AppRow, Param> changed)
{
    private Param? _volume, _mute;
    public string Name { get; } = name;
    public Param Volume => _volume ??= new Param("Volume", 100, p => changed(this, p));
    public Param Mute => _mute ??= new Param("Mute", 0, p => changed(this, p));
}

/// <summary>
/// The apps of the selected app input. Rows keep their place while an app starts and stops playing,
/// so that nothing moves away under the mouse. All members are for the UI thread.
/// </summary>
public sealed class AppList : Observable, IDisposable
{
    /// <summary>Rows shown at first, and with "Show all".</summary>
    public const int Few = 4, Most = 32;

    private readonly IAppVolumes _volumes;
    private readonly Action<Action> _post;
    private readonly List<AppRow> _all = [];
    private ValueSender? _sender;
    private string? _cable;
    private bool _reading, _showAll, _known;

    public AppList(IAppVolumes volumes, Action<Action> post) => (_volumes, _post) = (volumes, post);

    public ObservableCollection<AppRow> Rows { get; } = [];
    public bool ShowAll { get => _showAll; set { if (Change(ref _showAll, value)) Arrange(); } }
    public bool HasMore => _all.Count > Few;
    public string MoreText => ShowAll ? "Show less" : $"Show all {_all.Count}";
    public string Hint =>
        _cable == null ? "Choose the Output of a cable as the device, or press \"Set up app inputs\"." :
        _known && _all.Count == 0 ? $"No app plays here now. Choose Input ({_cable}) as the output of an app." : "";
    public bool HasHint => Hint.Length > 0;

    /// <summary>The cable behind a device name such as "Output (Mix In 1)", or null.</summary>
    public static string? CableOf(string deviceName) =>
        Regex.Match(deviceName, @"^Output \((.+)\)$") is { Success: true } m ? m.Groups[1].Value : null;

    /// <summary>Reads the apps of this cable. Call it about once a second while the list can be seen.</summary>
    public async Task RefreshAsync(string? cable)
    {
        if (cable != _cable)
        {
            (_cable, _known, _reading, _showAll) = (cable, false, false, false);
            _all.Clear();
            Arrange();
        }
        if (cable == null || _reading) return;
        _reading = true;
        var now = await Task.Run(() => _volumes.Read(cable)).ConfigureAwait(false);
        _post(() => Take(cable, now));
    }

    private void Take(string cable, IReadOnlyList<AppVolume> now)
    {
        if (cable != _cable) return;        // another input was chosen in the meantime
        _reading = false;
        _known = true;
        _all.RemoveAll(r => !now.Any(a => a.Name == r.Name));
        foreach (var a in now)
        {
            var row = _all.Find(r => r.Name == a.Name);
            if (row == null)
            {
                if (_all.Count == Most) continue;
                _all.Add(row = new AppRow(a.Name, (r, p) => Send(cable, r, p)));
            }
            row.Volume.FromEngine(Math.Round(a.Volume * 100));
            row.Mute.FromEngine(a.Muted ? 1 : 0);
        }
        Arrange();
    }

    private void Arrange()
    {
        var want = _all.Take(_showAll ? Most : Few).ToList();
        for (int i = Rows.Count - 1; i >= 0; i--) if (!want.Contains(Rows[i])) Rows.RemoveAt(i);
        foreach (var r in want) if (!Rows.Contains(r)) Rows.Add(r);
        foreach (var p in new[] { nameof(ShowAll), nameof(HasMore), nameof(MoreText), nameof(Hint), nameof(HasHint) }) Raise(p);
    }

    private void Send(string cable, AppRow row, Param p)
    {
        _sender ??= new ValueSender(Deliver, _ => { });
        _sender.Queue($"{p.Name}\n{cable}\n{row.Name}", p.Value);
    }

    private void Deliver(string key, double value)
    {
        string[] k = key.Split('\n', 3);
        if (k[0] == "Mute") _volumes.SetMuted(k[1], k[2], value != 0);
        else _volumes.SetVolume(k[1], k[2], value / 100);
    }

    public void Dispose() => _sender?.Dispose();
}
