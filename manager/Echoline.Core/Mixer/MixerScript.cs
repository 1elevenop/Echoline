using System.Diagnostics;
using System.Globalization;
using System.Text.RegularExpressions;

namespace Echoline.Core.Mixer;

/// Small, bounded control scripts. Only parameter changes and numbered local scenes are accepted.
public static partial class MixerScript
{
    private sealed record Step(string Verb, string Name, double Value, int Duration = 0);

    [GeneratedRegex(@"^([A-Za-z][a-zA-Z0-9_.\[\]]*)\s*(\+=|-=|=)\s*(\S+)$", RegexOptions.NonBacktracking)]
    private static partial Regex Assignment();
    [GeneratedRegex(@"^((?:Strip|Bus)\[[0-7]\])(?:\.Gain)?\.(FadeTo|FadeBy)\s*\(\s*([^,]+),\s*([0-9]+)\s*\)$",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant | RegexOptions.NonBacktracking)]
    private static partial Regex Fade();
    [GeneratedRegex(@"^(Wait|Save|Load)\s*\(\s*(\d+)\s*\)$", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex Function();

    private static double Number(string text) =>
        double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double n) && double.IsFinite(n)
            ? n : throw new EngineException($"Invalid number '{text}'.");

    private static int Duration(string text) =>
        int.TryParse(text.Trim(), out int n) && n is >= 0 and <= 3600000
            ? n : throw new EngineException("Use a duration from 0 to 3600000 ms.");

    private static Step Parse(string text)
    {
        var m = Assignment().Match(text);
        if (m.Success) return new(m.Groups[2].Value, m.Groups[1].Value, Number(m.Groups[3].Value));
        m = Fade().Match(text);
        if (m.Success) return new(m.Groups[2].Value.ToLowerInvariant(), m.Groups[1].Value + ".Gain",
            Number(m.Groups[3].Value), Duration(m.Groups[4].Value));
        m = Function().Match(text);
        if (m.Success)
        {
            string verb = m.Groups[1].Value.ToLowerInvariant();
            if (verb == "wait") return new(verb, "", 0, Duration(m.Groups[2].Value));
            if (!int.TryParse(m.Groups[2].Value, out int slot) || slot is < 1 or > SceneBank.Count)
                throw new EngineException("Use a scene number from 1 to 64.");
            return new(verb, "", slot - 1);
        }
        if (text.Equals("Restart()", StringComparison.OrdinalIgnoreCase)) return new("restart", "", 0);
        throw new EngineException($"Unknown mixer statement '{text}'.");
    }

    private static List<Step> Compile(string script)
    {
        if (script.Length > 65536) throw new EngineException("Script exceeds 64 KiB.");
        var steps = script.Split(';', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries)
                          .Select(Parse).ToList();
        if (steps.Count == 0) throw new EngineException("Empty script.");
        if (steps.Sum(s => (long)s.Duration) > 3600000)
            throw new EngineException("A script cannot wait more than one hour in total.");
        return steps;
    }

    public static void Validate(string script) => Compile(script);

    public static void Run(IEngine engine, string script, SceneBank? bank = null, CancellationToken stop = default)
    {
        foreach (var step in Compile(script))
        {
            stop.ThrowIfCancellationRequested();
            switch (step.Verb)
            {
                case "wait":
                    if (stop.WaitHandle.WaitOne(step.Duration)) stop.ThrowIfCancellationRequested();
                    break;
                case "restart":
                    if (engine is not EngineClient client) throw new EngineException("Restart requires a running engine.");
                    client.RestartAudio();
                    break;
                case "save":
                case "load":
                    if (bank == null)
                    {
                        bank = new SceneBank(SceneBank.DefaultDirectory);
                        var errors = bank.ReadBankAsync().GetAwaiter().GetResult();
                        if (errors.Count != 0) throw new EngineException(string.Join(Environment.NewLine, errors));
                    }
                    int i = (int)step.Value;
                    if (step.Verb == "load")
                        engine.RecallScene(bank[i]?.Mix ?? throw new EngineException($"Scene {i + 1} is empty."));
                    else
                    {
                        var mix = engine.CaptureScene();
                        var scene = bank[i] is { } current ? current with { Mix = mix } : new Scene($"Mix {i + 1}", "", 0, mix);
                        bank.SaveAsync(i, scene).GetAwaiter().GetResult();
                    }
                    break;
                case "=": engine.Set(step.Name, step.Value); break;
                case "+=": engine.Set(step.Name, engine.Get([step.Name])[0] + step.Value); break;
                case "-=": engine.Set(step.Name, engine.Get([step.Name])[0] - step.Value); break;
                default:
                    double from = engine.Get([step.Name])[0];
                    double target = step.Verb == "fadeby" ? from + step.Value : step.Value;
                    if (target is < -60 or > 12) throw new EngineException("Gain must be between -60 and +12 dB.");
                    var timer = Stopwatch.StartNew();
                    while (timer.ElapsedMilliseconds < step.Duration)
                    {
                        if (stop.WaitHandle.WaitOne((int)Math.Clamp(step.Duration - timer.ElapsedMilliseconds, 1, 15)))
                            stop.ThrowIfCancellationRequested();
                        double t = Math.Min(1, timer.Elapsed.TotalMilliseconds / step.Duration);
                        engine.Set(step.Name, from + (target - from) * t);
                    }
                    engine.Set(step.Name, target);
                    break;
            }
        }
    }
}
