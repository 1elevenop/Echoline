using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Reflection;
using System.Windows;
using System.Windows.Threading;
using Echoline.Core;
using Echoline.Core.Service;
using Forms = System.Windows.Forms;

namespace Echoline.Gui;

/// <summary>
/// Checks GitHub once a day for a newer Echoline (a setting), says so in the tray, and on the user's OK
/// downloads the installer zip, checks its SHA-256 and that every file that runs as admin is signed with
/// the same certificate as this EcholineManager.exe, then runs its Install.ps1 and quits.
/// The installer replaces the app and opens it again.
/// Not elevated (M9): the Echoline service downloads, checks and installs instead; the app only asks
/// for the version, then quits and a small waiter opens the new app when the installer is done.
/// </summary>
public sealed class Updater
{
    private static readonly TimeSpan CheckEvery = TimeSpan.FromHours(20);   // "once a day", whatever time the PC starts

    private readonly App _app;
    private readonly AppSettings _settings;
    private readonly Forms.NotifyIcon _tray;
    private readonly bool _viaService;
    private readonly HttpClient _http;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(30) };
    private bool _busy;
    private bool _offerShown;      // the last balloon offered the update; clicking it starts the install

    public Version Current { get; } = Updates.Normalize(Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0));
    /// <summary>The newer release found by the last check, or null.</summary>
    public ReleaseInfo? Available { get; private set; }
    /// <summary>One line for the Settings page.</summary>
    public string StatusText { get; private set; } = "";
    public bool Busy => _busy;
    public event Action? Changed;

    /// <summary>Program Files\Echoline\update: only administrators can write there, so nothing can swap the files after the check.</summary>
    private static string UpdateRoot =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Echoline", "update");

    public Updater(App app, AppSettings settings, Forms.NotifyIcon tray, bool viaService)
    {
        _app = app;
        _settings = settings;
        _tray = tray;
        _viaService = viaService;
        _http = Updates.CreateClient(Current);
        _tray.BalloonTipClicked += (_, _) => { if (_offerShown && Available != null) _ = InstallAsync(); };
        _tray.BalloonTipClosed += (_, _) => _offerShown = false;
        _timer.Tick += async (_, _) =>
        {
            _timer.Interval = TimeSpan.FromHours(1);
            CleanUp();
            if (_settings.CheckForUpdates &&
                (_settings.LastUpdateCheck is not DateTime last || DateTime.UtcNow - last > CheckEvery || last > DateTime.UtcNow))
                await CheckAsync(manual: false);
        };
        if (_settings.LastUpdateCheck != null) SetStatus($"Last checked {_settings.LastUpdateCheck.Value.ToLocalTime():g}.");
        if (ServiceUpdater.LastResult() is string last && last.StartsWith("failed", StringComparison.Ordinal))
            SetStatus("The last update did not install: " + last["failed:".Length..].Trim());
    }

    public void Start() => _timer.Start();

    /// <summary>Asks GitHub for the latest release. A manual check always reports its result in the tray.</summary>
    public async Task CheckAsync(bool manual)
    {
        if (_busy) return;
        _busy = true;
        SetStatus("Checking for updates...");
        try
        {
            var latest = await Updates.GetLatestAsync(_http, CancellationToken.None);
            _settings.LastUpdateCheck = DateTime.UtcNow;
            if (latest != null && Updates.IsNewer(latest.Version, Current))
            {
                Available = latest;
                string v = latest.Version.ToString(3);
                SetStatus($"Echoline {v} is available (you have {Current.ToString(3)}).");
                if (manual || _settings.NotifiedVersion != v)
                {
                    _settings.NotifiedVersion = v;
                    Balloon($"Echoline {v} is available", "Click here to download and install it.", Forms.ToolTipIcon.Info);
                    _offerShown = true;
                }
            }
            else
            {
                Available = null;
                SetStatus($"Echoline {Current.ToString(3)} is the latest version. Checked {DateTime.Now:g}.");
                if (manual) Balloon("Echoline is up to date", $"Version {Current.ToString(3)} is the latest.", Forms.ToolTipIcon.None);
            }
            _settings.Save();
        }
        catch (Exception e)      // a failed check must never take the app (and its tray icon) down
        {
            string why = e is OperationCanceledException ? "GitHub did not answer." : e.Message;
            SetStatus($"Could not check for updates: {why}");
            if (manual) Balloon("Could not check for updates", why, Forms.ToolTipIcon.Warning);
        }
        finally
        {
            _busy = false;
            Changed?.Invoke();
        }
    }

    /// <summary>Asks, then downloads, checks and runs the installer of <see cref="Available"/>.</summary>
    public async Task InstallAsync()
    {
        if (_busy || Available is not ReleaseInfo r) return;
        _busy = true;              // the dialog pumps messages: a second click must not open a second one
        Changed?.Invoke();
        string v = r.Version.ToString(3);
        string size = r.ZipSize > 0 ? $" ({Updates.Size(r.ZipSize)})" : "";
        var ask = new ConfirmDialog($"Update to Echoline {v}?",
            $"Echoline downloads the installer{size} from GitHub, checks it, and installs it. " +
            "Audio through the cables stops for a moment while the driver updates, and Windows may ask for a restart. " +
            "Echoline closes and opens again when it is done.",
            "Download and install");
        if (Application.Current.MainWindow is { IsVisible: true } w) ask.Owner = w;
        else ask.WindowStartupLocation = WindowStartupLocation.CenterScreen;
        try
        {
            if (ask.ShowDialog() != true) return;
            if (_viaService)
            {
                await InstallViaServiceAsync(r);
                return;
            }

            // Pin: the update must be signed by the certificate that signed this app.
            string? pin = Environment.ProcessPath is string exe ? Authenticode.SignerThumbprint(exe) : null;
            if (pin == null)
            {
                Fail("This copy of Echoline is not signed, so it cannot install updates by itself. The release page is open: download the zip and run Install.cmd.", r);
                return;
            }

            string root = UpdateRoot;
            Directory.CreateDirectory(root);
            string zip = Path.Combine(root, r.ZipName);
            string dir = Path.Combine(root, v);

            SetStatus("Getting the checksum...");
            string? sha = await Updates.GetExpectedHashAsync(_http, r, CancellationToken.None);
            if (sha == null)
            {
                Fail($"Release {v} has no checksum, so Echoline will not install it by itself. The release page is open.", r);
                return;
            }

            int lastPct = -1;
            var progress = new Progress<double>(p =>
            {
                int pct = (int)(p * 100);
                if (pct == lastPct) return;
                lastPct = pct;
                SetStatus($"Downloading Echoline {v}: {pct}%");
                _tray.Text = $"Echoline: downloading update {pct}%";
            });
            await Updates.DownloadAsync(_http, r, sha, zip, progress, CancellationToken.None);

            SetStatus("Checking the signatures...");
            string? bad = await Task.Run(() => Updates.ExtractAndVerify(zip, dir, r.Version, pin));
            TryDelete(zip);
            if (bad != null)
            {
                TryDeleteDir(dir);
                Fail($"The update failed its check, so nothing was installed. {bad}", r);
                return;
            }

            SetStatus("Starting the installer...");
            string script = Path.Combine(dir, "Install.ps1");
            // -StartApp opens Echoline again at the end. The window stays open so any error can be read:
            // without the try/catch a throw in Install.ps1 ends the whole -Command and closes the window.
            var psi = new ProcessStartInfo("powershell.exe")
            {
                UseShellExecute = true,
                WorkingDirectory = Path.GetDirectoryName(root)!,     // not dir: the next start deletes it
                Arguments = "-NoProfile -ExecutionPolicy Bypass -Command \"" +
                    $"try {{ & '{script.Replace("'", "''")}' -StartApp }} " +
                    "catch { Write-Host ('The update failed: ' + ($_ | Out-String)) -ForegroundColor Red }; " +
                    "Read-Host 'Press Enter to close'\"",
            };
            Process.Start(psi);
            _app.ExitApp();            // the installer replaces EcholineManager.exe, so get out of its way
        }
        catch (Exception e)
        {
            Fail($"The update did not install: {(e is OperationCanceledException ? "the download timed out." : e.Message)}", r);
        }
        finally
        {
            _busy = false;
            _tray.Text = "Echoline";
            Changed?.Invoke();
        }
    }

    /// <summary>
    /// Not elevated: the service downloads, checks and starts the installer. Then a hidden waiter (this
    /// user, not elevated) opens the new app once the installer has written its result, and this app quits.
    /// </summary>
    private async Task InstallViaServiceAsync(ReleaseInfo r)
    {
        string v = r.Version.ToString(3);
        SetStatus($"The Echoline service is downloading and checking Echoline {v}...");
        _tray.Text = "Echoline: installing update";
        ServiceResponse resp;
        try
        {
            resp = await Task.Run(() => ServiceClient.Send(new ServiceRequest(ServiceProtocol.Verbs.Update) { Version = v }, TimeSpan.FromMinutes(15)));
        }
        catch (ServiceClient.UnavailableException e)
        {
            Fail($"{e.Message} Start it in Services (Echoline Service), or download the release and run Install.cmd. The release page is open.", r);
            return;
        }
        if (!resp.Ok)
        {
            Fail($"The update did not install: {resp.Error} The release page is open.", r);
            return;
        }
        SetStatus("Installing the update. Echoline opens again when it is done.");
        string root = ServiceUpdater.UpdateRoot;
        string done = Path.Combine(root, ServiceUpdater.DoneFile);
        string app = Path.Combine(Path.GetDirectoryName(root)!, "EcholineManager.exe");
        // Waits up to 15 minutes for the installer's result, then opens the (new) app.
        var waiter = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        foreach (var a in new[] { "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command",
                     $"for ($i = 0; $i -lt 900 -and -not (Test-Path -LiteralPath '{done.Replace("'", "''")}'); $i++) {{ Start-Sleep 1 }}; " +
                     $"Start-Process -FilePath '{app.Replace("'", "''")}'" })
            waiter.ArgumentList.Add(a);
        Process.Start(waiter)?.Dispose();
        _app.ExitApp();            // the installer replaces EcholineManager.exe, so get out of its way
    }

    /// <summary>Opens a release page (or the releases list) in the browser.</summary>
    public static void OpenPage(string? url = null)
    {
        try { Process.Start(new ProcessStartInfo(url ?? Updates.ReleasesPage) { UseShellExecute = true }); }
        catch (System.ComponentModel.Win32Exception) { }
    }

    private void Fail(string message, ReleaseInfo r)
    {
        SetStatus(message);
        Balloon("Echoline update", message, Forms.ToolTipIcon.Warning);
        OpenPage(r.PageUrl);
    }

    /// <summary>Removes what an earlier update left behind (the installer has copied it into place by now).</summary>
    private void CleanUp()
    {
        if (_busy || _viaService) return;      // not elevated: the folder is admin-only; the service cleans it
        try
        {
            if (Directory.Exists(UpdateRoot)) Directory.Delete(UpdateRoot, recursive: true);
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    private void SetStatus(string text)
    {
        StatusText = text;
        Changed?.Invoke();
    }

    private void Balloon(string title, string text, Forms.ToolTipIcon icon)
    {
        _offerShown = false;
        _tray.ShowBalloonTip(10_000, title, text, icon);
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
