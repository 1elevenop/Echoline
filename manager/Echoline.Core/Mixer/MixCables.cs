using Echoline.Core.Service;

namespace Echoline.Core.Mixer;

/// <summary>
/// "Set up app inputs": three cables that apps play into (strips 6-8) and three that other apps
/// record from (buses B1-B3). Cables that exist are used as they are; nothing is ever removed.
/// </summary>
public sealed class MixCables(ICableChanges changes, Func<IReadOnlyList<CableInfo>> list,
                              Func<string, (string? Input, string? Output)> findEndpoints, IEngine engine)
{
    /// <summary>Where a cable goes. The engine records from an app cable and plays into the others.</summary>
    public sealed record Plan(string Cable, string Slot, bool IsAppInput);

    public static readonly IReadOnlyList<Plan> All =
    [
        new("Mix In 1", "Strip[5]", true), new("Mix In 2", "Strip[6]", true), new("Mix In 3", "Strip[7]", true),
        new("Mix Out 1", "Bus[5]", false), new("Mix Out 2", "Bus[6]", false), new("Mix Out 3", "Bus[7]", false),
    ];

    /// <summary>The mixer's own format: 32-bit float, 7.1.</summary>
    public static CableConfig ConfigFor(string name) => new(name, 48000, 32, 8, CableConfig.MinSafetyFrames(48000));

    public IReadOnlyList<string> Missing()
    {
        var have = new HashSet<string>(list().Select(c => c.Config.Name), StringComparer.OrdinalIgnoreCase);
        return All.Where(p => !have.Contains(p.Cable)).Select(p => p.Cable).ToList();
    }

    /// <summary>Creates what is missing and connects all six. Returns problems that did not stop it.</summary>
    public IReadOnlyList<string> SetUp(Action<string> progress, TimeSpan? endpointWait = null)
    {
        var notes = new List<string>();
        foreach (string name in Missing())
        {
            progress($"Adding the cable '{name}'…");
            var r = changes.Add(ConfigFor(name));
            if (r.Warning != null) notes.Add($"{name}: {r.Warning}");
            if (r.NeedsReboot) notes.Add($"{name}: Windows needs a restart to finish.");
        }
        foreach (var p in All)
        {
            progress($"Connecting '{p.Cable}'…");
            // Windows needs a few seconds to show the devices of a new cable.
            var end = DateTime.UtcNow + (endpointWait ?? TimeSpan.FromSeconds(15));
            string? id;
            while ((id = Endpoint(p)) == null && DateTime.UtcNow < end) Thread.Sleep(250);
            if (id == null) notes.Add($"Windows does not show the devices of '{p.Cable}'. Choose them on the channel later.");
            else engine.Open(p.Slot, id, exclusive: false);
        }
        return notes;
    }

    private string? Endpoint(Plan p)
    {
        var (input, output) = findEndpoints(p.Cable);
        return p.IsAppInput ? output : input;
    }
}
