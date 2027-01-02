using System.IO;
using System.Text.Json;

namespace Echoline.Gui;

/// <summary>The manager's own preferences, in %APPDATA%\Echoline\settings.json. Cable settings live with each cable.</summary>
public sealed class AppSettings
{
    /// <summary>"System", "Light" or "Midnight".</summary>
    public string Theme { get; set; } = "System";
    /// <summary>Closing the window keeps Echoline in the tray (the meters stop while hidden).</summary>
    public bool CloseToTray { get; set; } = true;
    /// <summary>Stops the moving signal pulses even when Windows animation effects are on.</summary>
    public bool ReduceMotion { get; set; }
    /// <summary>The audio engine starts with the app.</summary>
    public bool MixerOn { get; set; }
    /// <summary>The Mixer page was opened before, so <see cref="MixerOn"/> is the user's own choice.</summary>
    public bool MixerWasOpened { get; set; }
    public bool PinMixer { get; set; }
    public bool LockWindow { get; set; }
    public int VolumeBus { get; set; } = -1;
    /// <summary>A click on a fader moves it to the mouse at once.</summary>
    public bool FadersJump { get; set; }
    /// <summary>Asks GitHub once a day whether a newer Echoline is out (Updater).</summary>
    public bool CheckForUpdates { get; set; } = true;
    /// <summary>When the last update check finished (UTC).</summary>
    public DateTime? LastUpdateCheck { get; set; }
    /// <summary>The newest version the tray already announced, so each version is announced once.</summary>
    public string? NotifiedVersion { get; set; }

    private static string FilePath =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Echoline", "settings.json");

    public static AppSettings Load()
    {
        try
        {
            if (File.Exists(FilePath))
                return JsonSerializer.Deserialize<AppSettings>(File.ReadAllText(FilePath)) ?? new AppSettings();
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
        catch (JsonException) { }          // a damaged file: start from the defaults
        return new AppSettings();
    }

    /// <summary>Saves; returns an error message, or null.</summary>
    public string? Save()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
            File.WriteAllText(FilePath, JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true }));
            return null;
        }
        catch (IOException e) { return $"Could not save the settings: {e.Message}"; }
        catch (UnauthorizedAccessException e) { return $"Could not save the settings: {e.Message}"; }
    }
}
