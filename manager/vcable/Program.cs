using System.Security.Principal;
using VCable.Cli;
using VCable.Core;

return Run(args);

static int Run(string[] args)
{
    Command cmd;
    try { cmd = CommandLine.Parse(args); }
    catch (ArgumentException e)
    {
        Console.Error.WriteLine($"vcable: {e.Message}\n");
        Console.Error.WriteLine(CommandLine.Usage);
        return 2;
    }

    if (cmd.Verb is not (Verb.List or Verb.Help) && !IsAdmin())
    {
        Console.Error.WriteLine("vcable: this command changes devices; run it from an Administrator command prompt.");
        return 1;
    }

    try
    {
        bool reboot = false;
        switch (cmd.Verb)
        {
            case Verb.Help:
                Console.WriteLine(CommandLine.Usage);
                break;

            case Verb.List:
                PrintList(CableManager.List());
                break;

            case Verb.Add:
            {
                var defaults = CableConfig.Default(cmd.Target!);
                var (cable, r) = CableManager.Add(Apply(defaults, cmd));
                reboot = r;
                Console.WriteLine($"Added '{cable.Config.Name}' ({cable.InstanceId}), {cable.State}.");
                Console.WriteLine($"  Play into \"Input ({cable.Config.Name})\", record from \"Output ({cable.Config.Name})\".");
                break;
            }

            case Verb.Remove:
                reboot = CableManager.Remove(cmd.Target!);
                Console.WriteLine($"Removed '{cmd.Target}'.");
                break;

            case Verb.Rename:
                reboot = CableManager.Rename(cmd.Target!, cmd.NewName!);
                Console.WriteLine($"Renamed '{cmd.Target}' to '{cmd.NewName}'.");
                break;

            case Verb.Set:
            {
                var cable = CableManager.Find(cmd.Target!);
                reboot = CableManager.Change(cable, Apply(cable.Config, cmd));
                Console.WriteLine($"Updated '{cable.Config.Name}' and restarted it.");
                break;
            }

            case Verb.Restart:
                reboot = CableManager.Restart(cmd.Target!);
                Console.WriteLine($"Restarted '{cmd.Target}'.");
                break;

            case Verb.InstallDriver:
                reboot = CableManager.InstallDriverPackage(cmd.Target!);
                Console.WriteLine("Driver package installed.");
                break;
        }
        if (CableManager.LastWarning is string w) Console.WriteLine($"warning: {w}");
        if (reboot)
        {
            Console.WriteLine("Windows needs a reboot to finish (the cable was in use).");
            return 3;
        }
        return 0;
    }
    catch (CableException e)
    {
        Console.Error.WriteLine($"vcable: {e.Message}");
        return 1;
    }
}

// A new rate without --safety moves the margin to that rate's minimum (1 ms + 1 frame) if it was
// at the old minimum, and keeps it in range otherwise.
static CableConfig Apply(CableConfig c, Command cmd)
{
    int rate = cmd.Rate ?? c.SampleRate;
    int safety = cmd.Safety ?? (c.SafetyFrames <= CableConfig.MinSafetyFrames(c.SampleRate)
        ? CableConfig.MinSafetyFrames(rate)
        : Math.Clamp(c.SafetyFrames, CableConfig.MinSafetyFrames(rate), CableConfig.MaxSafetyFrames(rate)));
    return c with { SampleRate = rate, BitsPerSample = cmd.Bits ?? c.BitsPerSample, Channels = cmd.Channels ?? c.Channels, SafetyFrames = safety };
}

static void PrintList(IReadOnlyList<CableInfo> cables)
{
    if (cables.Count == 0)
    {
        Console.WriteLine("No cables. Add one with: vcable add <name>");
        return;
    }
    int w = Math.Max(4, cables.Max(c => c.Config.Name.Length));
    Console.WriteLine($"{"Name".PadRight(w)}  {"State",-10} {"Format",-21} {"Safety",-14} Device ID");
    foreach (var c in cables)
    {
        var f = c.Config;
        string state = c.State == CableState.Problem ? $"Problem {c.ProblemCode}" : c.State.ToString();
        string safety = $"{f.SafetyFrames} ({f.SafetyFrames * 1000.0 / f.SampleRate:0.0} ms)";
        Console.WriteLine($"{f.Name.PadRight(w)}  {state,-10} {f.FormatText,-21} {safety,-14} {c.InstanceId}");
    }
}

static bool IsAdmin()
{
    using var id = WindowsIdentity.GetCurrent();
    return new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator);
}
