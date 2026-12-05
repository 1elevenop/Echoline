using System.Windows;
using Forms = System.Windows.Forms;

namespace VCable.Gui;

/// <summary>
/// Starts the main window and a tray icon. Closing the window keeps the app in the tray;
/// the tray menu's Exit quits. "VCableManager.exe --tray" starts hidden in the tray.
/// </summary>
public partial class App : Application
{
    private Forms.NotifyIcon? _tray;
    private MainWindow? _window;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        ShutdownMode = ShutdownMode.OnExplicitShutdown;
        _window = new MainWindow { Preview = e.Args.Contains("--preview", StringComparer.OrdinalIgnoreCase) };

        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open", null, (_, _) => ShowWindow());
        menu.Items.Add("Exit", null, (_, _) => ExitApp());
        _tray = new Forms.NotifyIcon
        {
            Icon = System.Drawing.SystemIcons.Application,
            Text = "Virtual Audio Cable",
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

    private void ExitApp()
    {
        if (_window != null)
        {
            _window.ReallyClose = true;
            _window.Close();
        }
        if (_tray != null)
        {
            _tray.Visible = false;
            _tray.Dispose();
        }
        Shutdown();
    }
}
