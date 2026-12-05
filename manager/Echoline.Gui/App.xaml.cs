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
/// </summary>
public partial class App : Application
{
    private Forms.NotifyIcon? _tray;
    private MainWindow? _window;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        ShutdownMode = ShutdownMode.OnExplicitShutdown;
        var settings = AppSettings.Load();
        ThemeManager.Apply(settings.Theme);
        ThemeManager.WatchSystem();
        Motion.Set(settings.ReduceMotion);

        bool preview = e.Args.Contains("--preview", StringComparer.OrdinalIgnoreCase);
        _window = new MainWindow(settings) { Preview = preview };

        int shot = Array.FindIndex(e.Args, a => a.Equals("--shot", StringComparison.OrdinalIgnoreCase));
        if (shot >= 0 && shot + 1 < e.Args.Length)
        {
            TakeScreenshots(e.Args[shot + 1]);
            return;
        }

        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open", null, (_, _) => ShowWindow());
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

        if (!e.Args.Contains("--tray", StringComparer.OrdinalIgnoreCase)) ShowWindow();
    }

    private void ShowWindow()
    {
        if (_window == null) return;
        _window.Show();
        if (_window.WindowState == WindowState.Minimized) _window.WindowState = WindowState.Normal;
        _window.Activate();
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
        if (_tray != null)
        {
            _tray.Visible = false;
            _tray.Dispose();
            _tray = null;
        }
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
        await Task.Delay(2500);                    // meters and apps settle
        foreach (var theme in new[] { "Light", "Midnight" })
        {
            ThemeManager.Apply(theme);
            foreach (var (width, height) in new[] { (1920, 1080), (1600, 900), (1366, 768) })
            {
                w.Width = width;
                w.Height = height;
                foreach (var page in new[] { "Cables", "Settings", "About", "End" })
                {
                    w.ShowPage(page == "End" ? "Cables" : page);
                    if (page == "End") w.ScrollCablesToEnd();
                    await Task.Delay(500);
                    Save(w, Path.Combine(dir, $"{theme.ToLowerInvariant()}-{page.ToLowerInvariant()}-{width}x{height}.png"));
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
                Save(d, Path.Combine(dir, $"{theme.ToLowerInvariant()}-dialog{i + 1}.png"));
                d.Close();
            }
        }
        w.ReallyClose = true;
        w.Close();
        Shutdown();
    }

    private static void Save(Window w, string file)
    {
        var root = (FrameworkElement)VisualTreeHelper.GetChild(w, 0);    // the window's whole client area
        root.UpdateLayout();
        var bmp = new RenderTargetBitmap((int)root.ActualWidth, (int)root.ActualHeight, 96, 96, PixelFormats.Pbgra32);
        bmp.Render(root);
        var png = new PngBitmapEncoder();
        png.Frames.Add(BitmapFrame.Create(bmp));
        using var f = File.Create(file);
        png.Save(f);
    }
}
