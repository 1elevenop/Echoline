using System.IO;
using System.Windows;
using Echoline.Core.Mixer;
using Microsoft.Win32;

namespace Echoline.Gui.Mixer;

public partial class MixerOptionsWindow : Window
{
    private const string RunAtLogin = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string Entry = "EcholineManager";
    private readonly AppSettings _settings;
    private readonly MixerModel _model;
    private readonly bool _atLogin;

    public MixerOptionsWindow(AppSettings settings, MixerModel model, bool preview)
    {
        InitializeComponent();
        _settings = settings;
        _model = model;
        Pin.IsChecked = settings.PinMixer;
        LockPosition.IsChecked = settings.LockWindow;
        GainCap.IsChecked = model.RemoteGainLimit.On;
        Volume.ItemsSource = new[] { "Windows volume" }.Concat(model.Buses.Select(b => b.Label)).ToList();
        Volume.SelectedIndex = settings.VolumeBus is >= 0 and < 8 ? settings.VolumeBus + 1 : 0;
        Startup.IsEnabled = !preview && Environment.ProcessPath != null;
        if (Startup.IsEnabled)
        {
            try
            {
                using var key = Registry.CurrentUser.OpenSubKey(RunAtLogin);
                _atLogin = key?.GetValue(Entry) != null;
                Startup.IsChecked = _atLogin;
            }
            catch (Exception ex) when (ex is UnauthorizedAccessException or IOException or System.Security.SecurityException)
            {
                Startup.IsEnabled = false;
                Problem.Text = ex.Message;
            }
        }
    }

    private void Apply_Click(object sender, RoutedEventArgs e)
    {
        if (Startup.IsEnabled && _atLogin != (Startup.IsChecked == true))
        {
            try
            {
                using var key = Registry.CurrentUser.CreateSubKey(RunAtLogin);
                if (Startup.IsChecked == true) key.SetValue(Entry, $"\"{Environment.ProcessPath}\" --tray");
                else key.DeleteValue(Entry, false);
            }
            catch (Exception ex) when (ex is UnauthorizedAccessException or IOException or System.Security.SecurityException)
            {
                Problem.Text = ex.Message;
                return;
            }
        }
        _settings.PinMixer = Pin.IsChecked == true;
        _settings.LockWindow = LockPosition.IsChecked == true;
        _settings.VolumeBus = Volume.SelectedIndex - 1;
        _model.RemoteGainLimit.On = GainCap.IsChecked == true;
        DialogResult = true;
    }
}
