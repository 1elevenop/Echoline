using System.Diagnostics;

namespace Echoline.Core.Mixer;

/// <summary>Starts echoline-engine.exe, which lies next to the app.</summary>
public static class EngineProcess
{
    public static string ExePath => Path.Combine(AppContext.BaseDirectory, "echoline-engine.exe");

    public static bool Exists => File.Exists(ExePath);

    /// <summary>Starts the engine if none runs, and waits until it answers.</summary>
    public static void Start(EngineClient client, string? exe = null, string arguments = "", TimeSpan? wait = null)
    {
        if (client.IsRunning()) return;
        exe ??= ExePath;
        if (!File.Exists(exe)) throw new EngineException($"The audio engine is missing: {exe}. Reinstall Echoline to repair it.");
        Process p;
        try
        {
            p = Process.Start(new ProcessStartInfo(exe, arguments) { UseShellExecute = false, CreateNoWindow = true })
                ?? throw new EngineException("Windows did not start the audio engine.");
        }
        catch (System.ComponentModel.Win32Exception e) { throw new EngineException($"The audio engine does not start: {e.Message}", e); }
        using (p)
        {
            var clock = Stopwatch.StartNew();
            var limit = wait ?? TimeSpan.FromSeconds(10);
            while (!client.IsRunning())
            {
                // Code 2: another copy was faster. It answers soon.
                if (p.HasExited && p.ExitCode != 2) throw new EngineException($"The audio engine closed at once (code {p.ExitCode}).");
                if (clock.Elapsed > limit) throw new EngineException("The audio engine started but does not answer.");
                Thread.Sleep(50);
            }
        }
    }
}
