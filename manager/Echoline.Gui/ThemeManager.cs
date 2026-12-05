using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using Microsoft.Win32;

namespace Echoline.Gui;

/// <summary>
/// Swaps the Light / Midnight brush dictionary (all brushes are DynamicResource) and colours the
/// native Windows title bar to match (DWM: dark mode on Windows 10 and 11, caption colour on 11).
/// </summary>
public static class ThemeManager
{
    public static string Choice { get; private set; } = "System";
    public static bool IsDark { get; private set; }

    public static void Apply(string choice)
    {
        Choice = choice;
        IsDark = choice switch { "Light" => false, "Midnight" => true, _ => !SystemUsesLightApps() };
        var dicts = Application.Current.Resources.MergedDictionaries;
        var theme = new ResourceDictionary { Source = new Uri($"pack://application:,,,/Themes/{(IsDark ? "Midnight" : "Light")}.xaml") };
        if (dicts.Count > 0) dicts[0] = theme; else dicts.Add(theme);
        foreach (Window w in Application.Current.Windows) ApplyTitleBar(w);
    }

    /// <summary>Call from each window's SourceInitialized (and again on a theme change).</summary>
    public static void ApplyTitleBar(Window w)
    {
        var hwnd = new WindowInteropHelper(w).Handle;
        if (hwnd == IntPtr.Zero) return;
        int dark = IsDark ? 1 : 0;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ref dark, sizeof(int));
        if (Application.Current.TryFindResource("Bg.Sidebar") is SolidColorBrush bg &&
            Application.Current.TryFindResource("Text.Primary") is SolidColorBrush fg)
        {
            int caption = ColorRef(bg.Color), text = ColorRef(fg.Color);
            DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, ref caption, sizeof(int));   // Windows 11; ignored before
            DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, ref text, sizeof(int));
        }
    }

    private static bool SystemUsesLightApps()
    {
        using var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        return key?.GetValue("AppsUseLightTheme") is not int v || v != 0;
    }

    /// <summary>Follows Windows' app mode while the choice is "System".</summary>
    public static void WatchSystem() =>
        SystemEvents.UserPreferenceChanged += (_, e) =>
        {
            if (e.Category == UserPreferenceCategory.General && Choice == "System")
                Application.Current.Dispatcher.BeginInvoke(() => Apply("System"));
        };

    private static int ColorRef(Color c) => c.R | c.G << 8 | c.B << 16;

    private const int DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36;

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);
}
