using Echoline.Core;
using Echoline.Core.Service;

namespace Echoline.Cli;

/// <summary>
/// Runs a CLI command through the Echoline service (M9): what a standard user's
/// "echoline add/remove/rename/set/restart" does. Same messages and exit codes as the direct path.
/// </summary>
public static class ServiceCommands
{
    /// <summary>Commands that change cables, which a standard user can only make through the service.</summary>
    public static bool Changes(Verb v) => v is Verb.Add or Verb.Remove or Verb.Rename or Verb.Set or Verb.Restart;

    /// <summary>The request for a command. The service fills in the rest (defaults, current values) itself.</summary>
    public static ServiceRequest ToRequest(Command cmd) => cmd.Verb switch
    {
        Verb.List => new ServiceRequest(ServiceProtocol.Verbs.List),
        Verb.Add => new ServiceRequest(ServiceProtocol.Verbs.Add)
        {
            Name = cmd.Target, SampleRate = cmd.Rate, BitsPerSample = cmd.Bits, Channels = cmd.Channels, SafetyFrames = cmd.Safety,
        },
        Verb.Remove => new ServiceRequest(ServiceProtocol.Verbs.Remove) { Cable = cmd.Target },
        Verb.Rename => new ServiceRequest(ServiceProtocol.Verbs.Rename) { Cable = cmd.Target, Name = cmd.NewName },
        Verb.Set => new ServiceRequest(ServiceProtocol.Verbs.Set)
        {
            Cable = cmd.Target, SampleRate = cmd.Rate, BitsPerSample = cmd.Bits, Channels = cmd.Channels, SafetyFrames = cmd.Safety,
        },
        Verb.Restart => new ServiceRequest(ServiceProtocol.Verbs.Restart) { Cable = cmd.Target },
        _ => throw new ArgumentException($"'{cmd.Verb}' does not go through the service."),
    };

    /// <summary>Sends the command and prints the result. Returns the exit code (0 done, 1 failed, 3 reboot needed).</summary>
    public static int Run(Command cmd, Func<ServiceRequest, ServiceResponse> send, TextWriter output, TextWriter error,
                          Action<IReadOnlyList<CableInfo>> printList)
    {
        ServiceResponse r;
        try { r = send(ToRequest(cmd)); }
        catch (ServiceClient.UnavailableException e)
        {
            error.WriteLine($"echoline: {e.Message}");
            error.WriteLine("  Start it in Services (Echoline Service), reinstall Echoline to repair it, or run this command from an Administrator prompt.");
            return 1;
        }
        if (!r.Ok)
        {
            error.WriteLine($"echoline: {r.Error}");
            return 1;
        }

        switch (cmd.Verb)
        {
            case Verb.List:
                printList((r.Cables ?? []).Select(c => c.ToInfo()).ToList());
                break;
            case Verb.Add:
                var c = r.Cables?.FirstOrDefault();
                string name = c?.Name ?? cmd.Target!;
                output.WriteLine(c == null ? $"Added '{name}'." : $"Added '{name}' ({c.InstanceId}), {c.State}.");
                output.WriteLine($"  Play into \"Input ({name})\", record from \"Output ({name})\".");
                break;
            case Verb.Remove: output.WriteLine($"Removed '{cmd.Target}'."); break;
            case Verb.Rename: output.WriteLine($"Renamed '{cmd.Target}' to '{cmd.NewName}'."); break;
            case Verb.Set: output.WriteLine($"Updated '{cmd.Target}' and restarted it."); break;
            case Verb.Restart: output.WriteLine($"Restarted '{cmd.Target}'."); break;
        }
        if (r.Warning is string w) output.WriteLine($"warning: {w}");
        if (r.NeedsReboot)
        {
            output.WriteLine("Windows needs a reboot to finish (the cable was in use).");
            return 3;
        }
        return 0;
    }
}
