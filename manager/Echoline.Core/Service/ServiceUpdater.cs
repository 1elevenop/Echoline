using System.Diagnostics;

namespace Echoline.Core.Service;

/// <summary>
/// The service side of updates (M9 step 6). A standard user's app only says "update to version X";
/// the service checks that X is GitHub's latest release and newer than itself, downloads it into the
/// admin-only update folder, checks the SHA-256 and that every file that runs as admin is signed by
/// the certificate that signed the service's own echoline.exe, then starts Install.ps1 -Unattended
/// in a separate process (it stops and restarts this service while it works).
/// </summary>
public sealed class ServiceUpdater(Version current, string? exePath)
{
    /// <summary>Program Files\Echoline\update: only administrators can write there, so nothing can swap the files after the check.</summary>
    public static string UpdateRoot =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Echoline", "update");

    /// <summary>Written by the installer run when it ends: "ok", "reboot" or "failed: why". The app waits for it.</summary>
    public const string DoneFile = "done.txt";
    public const string LogFile = "install.log";

    public Version Current { get; } = Updates.Normalize(current);

    /// <summary>Null if the service may install <paramref name="latest"/> for a request for <paramref name="requested"/>, else why not.</summary>
    public static string? Check(Version requested, ReleaseInfo? latest, Version current)
    {
        if (latest == null) return "GitHub has no Echoline release to install.";
        if (Updates.Normalize(latest.Version) != Updates.Normalize(requested))
            return $"Echoline {requested.ToString(3)} is not the latest release (the latest is {latest.Version.ToString(3)}).";
        if (!Updates.IsNewer(latest.Version, current))
            return $"Echoline {current.ToString(3)} is already installed; {latest.Version.ToString(3)} is not newer.";
        return null;
    }

    /// <summary>Downloads, checks and starts the installer. Throws <see cref="CableException"/> with the reason when it will not.</summary>
    public OpResult Install(Version requested)
    {
        string? pin = exePath == null ? null : Authenticode.SignerThumbprint(exePath);
        if (pin == null)
            throw new CableException("This copy of Echoline is not signed, so it cannot install updates by itself. " +
                                     $"Download the release from {Updates.ReleasesPage} and run Install.cmd.");
        using var http = Updates.CreateClient(Current);
        using var cts = new CancellationTokenSource(TimeSpan.FromMinutes(10));
        try
        {
            var latest = Updates.GetLatestAsync(http, cts.Token).GetAwaiter().GetResult();
            if (Check(requested, latest, Current) is string why) throw new CableException(why);
            string v = latest!.Version.ToString(3);
            string? sha = Updates.GetExpectedHashAsync(http, latest, cts.Token).GetAwaiter().GetResult()
                ?? throw new CableException($"Release {v} has no checksum, so Echoline will not install it by itself.");

            string root = UpdateRoot;
            Directory.CreateDirectory(root);
            File.Delete(Path.Combine(root, DoneFile));       // the app waits for a fresh one
            string zip = Path.Combine(root, latest.ZipName);
            string dir = Path.Combine(root, v);
            Updates.DownloadAsync(http, latest, sha, zip, null, cts.Token).GetAwaiter().GetResult();
            string? bad;
            try { bad = Updates.ExtractAndVerify(zip, dir, latest.Version, pin); }
            finally { TryDelete(zip); }
            if (bad != null)
            {
                TryDeleteDir(dir);
                throw new CableException($"The update failed its check, so nothing was installed. {bad}");
            }
            StartInstaller(root, dir);
            return new OpResult(false);
        }
        catch (OperationCanceledException) { throw new CableException("The update download timed out."); }
        catch (HttpRequestException e) { throw new CableException($"Could not download the update: {e.Message}"); }
        catch (InvalidDataException e) { throw new CableException(e.Message); }
    }

    /// <summary>
    /// The script the service runs: Install.ps1 -Unattended with a transcript, then the result in
    /// <see cref="DoneFile"/>. It lives next to the checked package in the admin-only folder.
    /// </summary>
    public static string RunScript(string root, string dir)
    {
        static string Q(string s) => "'" + s.Replace("'", "''") + "'";
        string log = Path.Combine(root, LogFile), done = Path.Combine(root, DoneFile), install = Path.Combine(dir, "Install.ps1");
        return string.Join("\r\n",
            "# Written by the Echoline service: runs the checked installer unattended and records the result.",
            $"Start-Transcript -Path {Q(log)} -Force | Out-Null",
            "$global:LASTEXITCODE = 0",
            $"try {{ & {Q(install)} -Unattended; $r = switch ($LASTEXITCODE) {{ 0 {{ 'ok' }} 3 {{ 'reboot' }} default {{ \"failed: the installer stopped with exit code $LASTEXITCODE (see {LogFile})\" }} }} }}",
            "catch { $r = 'failed: ' + $_.Exception.Message }",
            $"Set-Content -Path {Q(done)} -Value $r -Encoding UTF8",
            "Stop-Transcript | Out-Null");
    }

    private static void StartInstaller(string root, string dir)
    {
        string script = Path.Combine(dir, "run-update.ps1");
        File.WriteAllText(script, RunScript(root, dir));
        // Full path: never a powershell.exe found on PATH. The child outlives this service, which the installer stops.
        string ps = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
        var psi = new ProcessStartInfo(ps)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WorkingDirectory = Path.GetDirectoryName(root)!,     // not dir: the next service start may delete it
        };
        foreach (var a in new[] { "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script }) psi.ArgumentList.Add(a);
        Process.Start(psi)?.Dispose();
    }

    /// <summary>At service start: removes packages and zips older than an hour; keeps the result and log for the app.</summary>
    public static void CleanUp()
    {
        try
        {
            var root = new DirectoryInfo(UpdateRoot);
            if (!root.Exists) return;
            var cutoff = DateTime.UtcNow.AddHours(-1);
            foreach (var d in root.EnumerateDirectories().Where(d => d.LastWriteTimeUtc < cutoff)) TryDeleteDir(d.FullName);
            foreach (var f in root.EnumerateFiles("*.zip").Where(f => f.LastWriteTimeUtc < cutoff)) TryDelete(f.FullName);
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    /// <summary>The last update's result ("ok", "reboot", "failed: ..."), or null. Anyone can read it.</summary>
    public static string? LastResult()
    {
        try
        {
            string f = Path.Combine(UpdateRoot, DoneFile);
            return File.Exists(f) ? File.ReadAllText(f).Trim() : null;
        }
        catch (IOException) { return null; }
        catch (UnauthorizedAccessException) { return null; }
    }

    private static void TryDelete(string file)
    {
        try { File.Delete(file); } catch (IOException) { } catch (UnauthorizedAccessException) { }
    }

    private static void TryDeleteDir(string dir)
    {
        try { Directory.Delete(dir, recursive: true); } catch (IOException) { } catch (UnauthorizedAccessException) { }
    }
}
