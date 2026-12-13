using System.Diagnostics;
using Echoline.Core;
using Echoline.Core.Service;

namespace Echoline.Tests;

public class ServiceUpdaterTests
{
    private static ReleaseInfo Release(string v) =>
        Updates.ParseRelease($$"""
        {"tag_name":"v{{v}}","html_url":"https://github.com/x/y/releases/tag/v{{v}}","draft":false,"prerelease":false,
         "assets":[{"name":"Echoline-{{v}}.zip","browser_download_url":"https://github.com/x/y/releases/download/v{{v}}/Echoline-{{v}}.zip","size":100}]}
        """)!;

    [Fact]
    public void Installs_only_the_latest_release_and_only_when_newer()
    {
        var current = new Version(1, 1, 0);
        Assert.Null(ServiceUpdater.Check(new Version(1, 2, 0), Release("1.2.0"), current));
        Assert.Contains("not the latest", ServiceUpdater.Check(new Version(1, 2, 0), Release("1.3.0"), current));
        Assert.Contains("not newer", ServiceUpdater.Check(new Version(1, 1, 0), Release("1.1.0"), current));
        Assert.Contains("not newer", ServiceUpdater.Check(new Version(1, 0, 0), Release("1.0.0"), current));
        Assert.Contains("no Echoline release", ServiceUpdater.Check(new Version(1, 2, 0), null, current));
    }

    [Fact]
    public void Update_without_an_updater_is_refused() =>
        Assert.Throws<CableException>(() => new CableManagerOps().Update(new Version(1, 2, 0)));

    [Fact]
    public void Unsigned_service_refuses_and_points_to_the_release_page()
    {
        // The test host's own exe is not signed by our certificate (or at all).
        var e = Assert.Throws<CableException>(() => new ServiceUpdater(new Version(1, 1, 0), null).Install(new Version(9, 0, 0)));
        Assert.Contains("not signed", e.Message);
    }

    [Theory]
    [InlineData("exit 0", "ok")]
    [InlineData("exit 3", "reboot")]
    [InlineData("exit 1", "failed: the installer stopped with exit code 1")]
    [InlineData("throw 'Test mode is off'", "failed: Test mode is off")]
    [InlineData("& cmd /c exit 0", "ok")]                    // falls off the end after a native command
    [InlineData("if (-not $Unattended) { exit 7 }; exit 0", "ok")]   // it really passes -Unattended
    public void Run_script_records_the_installers_result(string body, string expected)
    {
        string root = Path.Combine(Path.GetTempPath(), "echoline-upd-" + Guid.NewGuid().ToString("N"));
        string dir = Path.Combine(root, "9.9.9 o'clock");     // a quote and a space in the path
        Directory.CreateDirectory(dir);
        try
        {
            File.WriteAllText(Path.Combine(dir, "Install.ps1"), "param([switch]$Unattended)\r\n$ErrorActionPreference = 'Stop'\r\n" + body);
            string script = Path.Combine(dir, "run-update.ps1");
            File.WriteAllText(script, ServiceUpdater.RunScript(root, dir));
            var psi = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
            { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
            foreach (var a in new[] { "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script }) psi.ArgumentList.Add(a);
            using (var p = Process.Start(psi)!)
            {
                p.StandardOutput.ReadToEnd();
                Assert.True(p.WaitForExit(60_000));
            }
            string done = File.ReadAllText(Path.Combine(root, ServiceUpdater.DoneFile)).Trim();
            Assert.StartsWith(expected, done);
            Assert.True(File.Exists(Path.Combine(root, ServiceUpdater.LogFile)));
        }
        finally { Directory.Delete(root, recursive: true); }
    }
}
