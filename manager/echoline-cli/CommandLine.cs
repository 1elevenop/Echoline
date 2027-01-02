namespace Echoline.Cli;

public enum Verb { List, Add, Remove, Rename, Set, Restart, InstallDriver, UninstallDriver, Status, Service, Help }

/// <summary>A parsed command line. Options that were not given are null.</summary>
public sealed record Command(Verb Verb, string? Target = null, string? NewName = null,
                             int? Rate = null, int? Bits = null, int? Channels = null, int? Safety = null, int? Seconds = null,
                             bool Console = false, bool ViaService = false);

public static class CommandLine
{
    public const string Usage =
@"echoline - manage Echoline virtual cables

  echoline list
  echoline mixer get Strip[0].Gain
  echoline mixer set Strip[0].Gain -6
  echoline mixer run ""Strip[0].Gain=-12; Wait(250); Strip[0].FadeTo(-6,500);""
  echoline mixer run --file <script.txt>
  echoline add <name> [--rate <Hz>] [--bits <16|24|32>] [--ch <n>] [--safety <frames>]
  echoline remove <name or device ID>
  echoline rename <name or device ID> <new name>
  echoline set <name or device ID> [--rate <Hz>] [--bits <16|24|32>] [--ch <n>] [--safety <frames>]
  echoline restart <name or device ID>
  echoline status <name or device ID> [--seconds N]    live peak levels and glitch counters
  echoline install-driver <path to echoline.inf>
  echoline uninstall-driver                            removes every cable and the driver
  echoline service [--console]                         the Echoline Windows service (--console: run it in this window)

Each cable shows in Windows as ""Input (<name>)"" (play into it) and ""Output (<name>)"" (record from it).
Formats (both endpoints of a cable always share one): --rate 44100, 48000 (default), 96000, 192000;
--bits 16 (default), 24 (24-bit in a 32-bit container) or 32 (32-bit float); --ch 1, 2 (default), 4, 6 (5.1), 8 (7.1).
--safety is the gap kept between Input and Output: 2 frames (the default, ~0.04 ms) to 500 ms.
From a normal (not elevated) prompt, changes go through the Echoline service; install-driver and
uninstall-driver need an Administrator command prompt.

Exit codes: 0 done, 1 failed, 2 bad command line, 3 done but Windows needs a reboot.";

    /// <summary>Parses args; throws ArgumentException with a user-facing message on bad input.</summary>
    public static Command Parse(IReadOnlyList<string> args)
    {
        // Hidden test switch: send changes through the Echoline service even from an elevated prompt.
        bool viaService = args.Any(a => a.Equals("--via-service", StringComparison.OrdinalIgnoreCase));
        if (viaService) args = args.Where(a => !a.Equals("--via-service", StringComparison.OrdinalIgnoreCase)).ToList();
        if (args.Count == 0) return new Command(Verb.Help);
        string verbText = args[0].ToLowerInvariant();
        Verb verb = verbText switch
        {
            "list" or "ls" => Verb.List,
            "add" or "create" => Verb.Add,
            "remove" or "rm" or "delete" => Verb.Remove,
            "rename" => Verb.Rename,
            "set" => Verb.Set,
            "restart" => Verb.Restart,
            "install-driver" => Verb.InstallDriver,
            "uninstall-driver" => Verb.UninstallDriver,
            "status" or "meter" => Verb.Status,
            "service" => Verb.Service,
            "help" or "-h" or "--help" or "/?" => Verb.Help,
            _ => throw new ArgumentException($"Unknown command '{args[0]}'."),
        };

        if (verb == Verb.Service)
        {
            bool console = args.Count == 2 && args[1].Equals("--console", StringComparison.OrdinalIgnoreCase);
            if (viaService || args.Count > 2 || (args.Count == 2 && !console)) throw new ArgumentException("'service' takes only --console.");
            return new Command(Verb.Service, Console: console);
        }

        var positional = new List<string>();
        int? rate = null, bits = null, ch = null, safety = null, seconds = null;
        for (int i = 1; i < args.Count; i++)
        {
            string a = args[i];
            if (!a.StartsWith("--", StringComparison.Ordinal)) { positional.Add(a); continue; }
            if (i + 1 >= args.Count) throw new ArgumentException($"{a} needs a value.");
            string v = args[++i];
            int n = int.TryParse(v, out int parsed) ? parsed : throw new ArgumentException($"{a} needs a number, not '{v}'.");
            switch (a.ToLowerInvariant())
            {
                case "--rate": rate = n; break;
                case "--bits": bits = n; break;
                case "--ch": case "--channels": ch = n; break;
                case "--safety": safety = n; break;
                case "--seconds": seconds = n; break;
                default: throw new ArgumentException($"Unknown option '{a}'.");
            }
        }
        bool hasOptions = rate != null || bits != null || ch != null || safety != null;

        int want = verb switch
        {
            Verb.List or Verb.Help or Verb.UninstallDriver => 0,
            Verb.Rename => 2,
            _ => 1,
        };
        if (positional.Count != want)
            throw new ArgumentException(want == 0 ? $"'{verbText}' takes no names." : $"'{verbText}' needs {want} name(s), got {positional.Count}.");
        if (seconds != null && verb != Verb.Status)
            throw new ArgumentException("--seconds is only for 'status'.");
        if (viaService && verb is not (Verb.List or Verb.Add or Verb.Remove or Verb.Rename or Verb.Set or Verb.Restart))
            throw new ArgumentException($"'{verbText}' does not go through the service.");
        if (hasOptions && verb is not (Verb.Add or Verb.Set))
            throw new ArgumentException($"'{verbText}' takes no options.");
        if (verb == Verb.Set && !hasOptions)
            throw new ArgumentException("'set' needs at least one option, e.g. --safety 96.");

        return new Command(verb,
            Target: positional.Count > 0 ? positional[0] : null,
            NewName: positional.Count > 1 ? positional[1] : null,
            Rate: rate, Bits: bits, Channels: ch, Safety: safety, Seconds: seconds, ViaService: viaService);
    }
}
