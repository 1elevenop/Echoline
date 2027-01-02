using System.Security.Principal;
using Echoline.Cli;
using Echoline.Core;

return Run(args);

static int Run(string[] args)
{
    if (args.Length > 0 && args[0].Equals("mixer", StringComparison.OrdinalIgnoreCase))
    {
        using var client = new Echoline.Core.Mixer.EngineClient();
        return MixerCommand.Run(client, args[1..], Console.Out, Console.Error);
    }
    Command cmd;
    try { cmd = CommandLine.Parse(args); }
    catch (ArgumentException e)
    {
        Console.Error.WriteLine($"echoline: {e.Message}\n");
        Console.Error.WriteLine(CommandLine.Usage);
        return 2;
    }

    if (cmd.Verb == Verb.Service && !cmd.Console) return EcholineService.RunAsService();   // started by Windows as LocalSystem

    // M9: a standard user's changes go through the Echoline service (LocalSystem); an admin prompt
    // makes them directly. --via-service forces the service path (tests).
    if (cmd.ViaService || (ServiceCommands.Changes(cmd.Verb) && !IsAdmin()))
        return ServiceCommands.Run(cmd, r => Echoline.Core.Service.ServiceClient.Send(r), Console.Out, Console.Error, PrintList);

    if (cmd.Verb is not (Verb.List or Verb.Help or Verb.Status) && !IsAdmin())
    {
        Console.Error.WriteLine("echoline: this command changes the driver; run it from an Administrator command prompt.");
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

            case Verb.Service:
                return EcholineService.RunInConsole();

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

            case Verb.Status:
                if (!PrintStatus(CableManager.Find(cmd.Target!), cmd.Seconds ?? 3)) return 1;
                break;

            case Verb.InstallDriver:
                reboot = CableManager.InstallDriverPackage(cmd.Target!);
                Console.WriteLine("Driver package installed.");
                break;

            case Verb.UninstallDriver:
            {
                var (cables, packages, r) = CableManager.UninstallDriver();
                reboot = r;
                Console.WriteLine($"Removed {cables} cable(s) and {packages} driver package(s).");
                break;
            }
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
        Console.Error.WriteLine($"echoline: {e.Message}");
        return 1;
    }
}

static CableConfig Apply(CableConfig c, Command cmd) => c.WithFormat(cmd.Rate, cmd.Bits, cmd.Channels, cmd.Safety);

static void PrintList(IReadOnlyList<CableInfo> cables)
{
    if (cables.Count == 0)
    {
        Console.WriteLine("No cables. Add one with: echoline add <name>");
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

// Counters, then the peak level per channel every 250 ms for seconds.
static bool PrintStatus(CableInfo cable, int seconds)
{
    using var mon = CableMonitor.Open(cable.InstanceId);
    if (mon == null)
    {
        Console.Error.WriteLine($"echoline: cannot read '{cable.Config.Name}' (is it running? state: {cable.State}).");
        return false;
    }
    var c = mon.ReadCounters()!;
    Console.WriteLine($"{cable.Config.Name} ({cable.InstanceId}), {cable.Config.FormatText}, {cable.State}");
    Console.WriteLine($"  underrun frames {c.UnderrunFrames}, render frames skipped {c.RenderSkippedFrames}, streams refused {c.BusyRejects}, streams detached {c.DetachedStreams}");
    if (mon.RegisterResult != 0) Console.WriteLine($"  warning: device-event registration failed (CONFIGRET {mon.RegisterResult}); restarting the cable now needs a reboot");
    mon.ReadLevels();   // drop the peak that built up before now
    for (int i = 0; i < Math.Max(1, seconds) * 4; i++)
    {
        Thread.Sleep(250);
        var lv = mon.ReadLevels();
        if (lv == null) { Console.WriteLine("  levels: not available (cable restarting or stopped)"); continue; }
        Console.WriteLine("  peak dBFS: " + string.Join("  ", lv.Peaks.Select(p => p > 0 ? $"{CableLevels.ToDb(p),6:0.0}" : "  -inf")));
    }
    return true;
}

static bool IsAdmin()
{
    using var id = WindowsIdentity.GetCurrent();
    return new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator);
}
