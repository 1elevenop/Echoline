using System.IO;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Echoline.Gui.Controls;
using Forms = System.Windows.Forms;

namespace Echoline.Gui;

/// <summary>
/// Starts the main window and a tray icon. Closing the window keeps the app in the tray (a setting);
/// the tray menu's Exit quits. "EcholineManager.exe --tray" starts hidden in the tray.
/// "--preview" shows made-up cables; "--shot DIR" saves screenshots (read-only) and exits.
/// "--via-service" makes cable changes through the Echoline service even when elevated (tests).
/// </summary>
public partial class App : Application
{
    private Forms.NotifyIcon? _tray;
    private MainWindow? _window;
    private Updater? _updater;

    // One copy per user session. A second launch signals the first one to show its window, then exits.
    private const string InstanceName = @"Local\Echoline.Manager";
    private Mutex? _instance;
    private EventWaitHandle? _showSignal;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        ShutdownMode = ShutdownMode.OnExplicitShutdown;

        bool screenshots = e.Args.Contains("--shot", StringComparer.OrdinalIgnoreCase);
        if (!screenshots && !ClaimSingleInstance())
        {
            Shutdown();
            return;
        }
        var settings = AppSettings.Load();
        ThemeManager.Apply(settings.Theme);
        ThemeManager.WatchSystem();
        Motion.Set(settings.ReduceMotion);
        Controls.RangeControl.Jump = settings.FadersJump;

        bool preview = e.Args.Contains("--preview", StringComparer.OrdinalIgnoreCase);
        // --via-service: make changes through the Echoline service even when elevated (tests).
        bool viaService = e.Args.Contains("--via-service", StringComparer.OrdinalIgnoreCase);
        _window = new MainWindow(settings) { Preview = preview, Changes = Echoline.Core.Service.CableChanges.For(viaService) };

        int shot = Array.FindIndex(e.Args, a => a.Equals("--shot", StringComparison.OrdinalIgnoreCase));
        if (shot >= 0 && shot + 1 < e.Args.Length)
        {
            TakeScreenshots(e.Args[shot + 1]);
            return;
        }

        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open", null, (_, _) => ShowWindow());
        var updateItem = menu.Items.Add("Check for updates", null, (_, _) =>
        {
            if (_updater?.Available != null) _ = _updater.InstallAsync();
            else if (_updater != null) _ = _updater.CheckAsync(manual: true);
        });
        menu.Items.Add("Exit", null, (_, _) => ExitApp());
        _tray = new Forms.NotifyIcon
        {
            // The exe's own icon (ApplicationIcon in the .csproj); works for the single-file publish too.
            Icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!) ?? System.Drawing.SystemIcons.Application,
            Text = "Echoline",
            ContextMenuStrip = menu,
            Visible = true,
        };
        _tray.DoubleClick += (_, _) => ShowWindow();

        if (!preview)
        {
            _updater = new Updater(this, settings, _tray, viaService: _window.Changes.ViaService);
            _updater.Changed += () => updateItem.Text = _updater.Available is { } r
                ? $"Install Echoline {r.Version.ToString(3)}" : "Check for updates";
            _window.AttachUpdater(_updater);
            _updater.Start();
        }

        _window.StartMixerIfOn();
        if (!e.Args.Contains("--tray", StringComparer.OrdinalIgnoreCase)) ShowWindow();
    }

    /// <summary>
    /// True when this is the only copy. Otherwise wakes the running copy (it shows its window) and returns false.
    /// </summary>
    private bool ClaimSingleInstance()
    {
        bool first;
        try
        {
            _instance = new Mutex(true, InstanceName, out first);
            _showSignal = new EventWaitHandle(false, EventResetMode.AutoReset, InstanceName + ".Show");
        }
        catch (UnauthorizedAccessException)
        {
            // A copy started with "Run as administrator" owns these, and a normal copy may not open them.
            _instance?.Dispose();
            _instance = null;
            MessageBox.Show("Echoline is already running as administrator. Use that window (or its tray icon), or close it first.",
                            "Echoline", MessageBoxButton.OK, MessageBoxImage.Information);
            return false;
        }
        if (!first)
        {
            _showSignal.Set();
            _showSignal.Dispose();
            _instance.Dispose();
            _instance = null;
            return false;
        }

        var listener = new Thread(() =>
        {
            try
            {
                while (_showSignal.WaitOne())
                    Dispatcher.BeginInvoke(ShowWindow);
            }
            catch (ObjectDisposedException) { }
        })
        { IsBackground = true, Name = "Echoline single instance" };
        listener.Start();
        return true;
    }

    private void ShowWindow()
    {
        if (_window == null) return;
        _window.Show();
        if (_window.WindowState == WindowState.Minimized) _window.WindowState = WindowState.Normal;
        _window.Activate();
        // Activate alone can leave the window behind others when another app has focus.
        _window.Topmost = true;
        _window.Topmost = _window.Settings.PinMixer;
        _window.Focus();
    }

    public void ExitApp()
    {
        if (_window != null)
        {
            _window.ReallyClose = true;
            _window.Close();
        }
        Quit();
    }

    /// <summary>Removes the tray icon and ends the process (the window is already closed).</summary>
    public void Quit()
    {
        // Exit means exit: no hidden program keeps the sound running.
        _window?.StopMixer();
        if (_tray != null)
        {
            _tray.Visible = false;
            _tray.Dispose();
            _tray = null;
        }
        _instance?.ReleaseMutex();
        _instance?.Dispose();
        _instance = null;
        Shutdown();
    }

    /// <summary>
    /// Development aid: renders the preview window at the three target sizes, in both themes, on
    /// every page, to DIR\{theme}-{page}-{width}x{height}.png, then exits. The window sits off screen.
    /// </summary>
    private async void TakeScreenshots(string dir)
    {
        Directory.CreateDirectory(dir);
        var w = _window!;
        w.WindowStartupLocation = WindowStartupLocation.Manual;
        w.Left = -20000;
        w.Top = 0;
        w.ShowActivated = false;
        w.Show();
        // Windows makes no window larger than the screen, and a window clips its content. A canvas
        // does not, so the pictures have the wanted size on every machine.
        var content = (FrameworkElement)w.Content;
        var canvas = new System.Windows.Controls.Canvas();
        w.Content = canvas;
        canvas.Children.Add(content);
        await Task.Delay(2500);                    // meters and apps settle
        foreach (var theme in new[] { "Light", "Midnight" })
        {
            ThemeManager.Apply(theme);
            foreach (var (width, height) in new[] { (1920, 1080), (1366, 768), (960, 620) })
            {
                w.Width = width;
                w.Height = height;
                content.Width = width - 16;
                content.Height = height - 39;
                foreach (var page in new[] { "Cables", "Mixer", "Mixer-input", "Mixer-app", "Mixer-bus", "Mixer-recorder", "Settings", "About", "End" })
                {
                    w.ShowPage(page == "End" ? "Cables" : page.Split('-')[0]);
                    if (page == "End") w.ScrollCablesToEnd();
                    w.ShowMixerChannel(page switch { "Mixer-input" => 0, "Mixer-app" => 5, "Mixer-bus" => 9, _ => -1 });
                    w.ShowMixerRecorder(page == "Mixer-recorder");
                    await Task.Delay(500);
                    Save(w, content, Path.Combine(dir, $"{theme.ToLowerInvariant()}-{page.ToLowerInvariant()}-{width}x{height}.png"));
                }
                w.ShowPage("Cables");
                ((System.Windows.Controls.ScrollViewer)w.FindName("CablesPage")).ScrollToHome();
            }
            // The dialogs, shown without blocking.
            var dialogs = new Window[]
            {
                new CableDialog(Echoline.Core.CableConfig.Default("CABLE 2"), isNew: true),
                new ConfirmDialog("Remove CABLE?", "Input (CABLE) and Output (CABLE) disappear from Windows. Apps using them lose their audio device. You can add the cable again later.", "Remove cable"),
            };
            for (int i = 0; i < dialogs.Length; i++)
            {
                var d = dialogs[i];
                d.WindowStartupLocation = WindowStartupLocation.Manual;
                d.Left = -20000;
                d.ShowActivated = false;
                d.Show();
                await Task.Delay(400);
                Save(d, (FrameworkElement)d.Content, Path.Combine(dir, $"{theme.ToLowerInvariant()}-dialog{i + 1}.png"));
                d.Close();
            }
            var streamer = w.ShowStreamer();
            await Task.Delay(500);
            Save(streamer, (FrameworkElement)streamer.Content, Path.Combine(dir, $"{theme.ToLowerInvariant()}-streamer.png"));
            streamer.Close();
        }
        w.ReallyClose = true;
        w.Close();
        Shutdown();
    }

    private static void Save(Window w, FrameworkElement root, string file)
    {
        w.UpdateLayout();
        var bmp = new RenderTargetBitmap((int)root.ActualWidth, (int)root.ActualHeight, 96, 96, PixelFormats.Pbgra32);
        var back = new DrawingVisual();
        using (var dc = back.RenderOpen()) dc.DrawRectangle(w.Background, null, new Rect(0, 0, root.ActualWidth, root.ActualHeight));
        bmp.Render(back);
        bmp.Render(root);
        var png = new PngBitmapEncoder();
        png.Frames.Add(BitmapFrame.Create(bmp));
        using var f = File.Create(file);
        png.Save(f);
    }
}
