using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32;
using static Echoline.Core.Native;

namespace Echoline.Core;

/// <summary>One installed cable: a root devnode with hardware ID ROOT\VirtualAudioCable.</summary>
public sealed record CableInfo(string InstanceId, CableConfig Config, CableState State, int ProblemCode)
{
    /// <summary>When Windows last started the cable's device (DEVPKEY_Device_LastArrivalDate), if Windows reports it.</summary>
    public DateTime? StartedUtc { get; init; }
}

public enum CableState { Running, Disabled, Problem, NotStarted }

public sealed class CableException(string message) : Exception(message);

/// <summary>
/// Creates, lists, changes and removes cables. Every change except <see cref="List"/> needs
/// administrator rights. Design: docs/ROADMAP.md section 5.
/// </summary>
public static class CableManager
{
    public const string HardwareId = @"ROOT\VirtualAudioCable";

    /// <summary>A non-fatal problem from the last Add or Change (e.g. Windows' format setting not updated).</summary>
    public static string? LastWarning { get; internal set; }

    // Registry value names in "Device Parameters" (driver/Source/Inc/cable.h).
    private const string ValName = "CableName", ValRate = "SampleRate", ValBits = "BitsPerSample",
                         ValChannels = "Channels", ValSafety = "SafetyFrames";

    // ---------------------------------------------------------------- read
    public static IReadOnlyList<CableInfo> List()
    {
        var result = new List<CableInfo>();
        ForEachCable((set, data, id) => { result.Add(Read(set, ref data, id)); return true; });
        return result.OrderBy(c => c.Config.Name, StringComparer.OrdinalIgnoreCase).ThenBy(c => c.InstanceId).ToList();
    }

    /// <summary>Finds a cable by its name (case-insensitive) or its device instance ID.</summary>
    public static CableInfo Find(string nameOrId)
    {
        var all = List();
        var byId = all.FirstOrDefault(c => c.InstanceId.Equals(nameOrId, StringComparison.OrdinalIgnoreCase));
        if (byId != null) return byId;
        var byName = all.Where(c => c.Config.Name.Equals(nameOrId, StringComparison.OrdinalIgnoreCase)).ToList();
        if (byName.Count == 1) return byName[0];
        if (byName.Count > 1)
            throw new CableException($"Several cables are named '{nameOrId}'. Use the device ID instead: " +
                                     string.Join(", ", byName.Select(c => c.InstanceId)));
        throw new CableException($"No cable named '{nameOrId}'. Run 'echoline list' to see the cables.");
    }

    // ---------------------------------------------------------------- change
    /// <summary>
    /// Creates a cable: a new root devnode, its config, then the driver from the driver store
    /// (stage it once with <see cref="InstallDriverPackage"/>). Returns true if Windows asks for a reboot.
    /// </summary>
    public static (CableInfo Cable, bool NeedsReboot) Add(CableConfig config)
    {
        LastWarning = null;
        CheckConfig(config);
        EnsureNameIsFree(config.Name, exceptInstanceId: null);

        var cls = MediaClassGuid;
        using var set = SetupDiCreateDeviceInfoList(ref cls, IntPtr.Zero);
        if (set.IsInvalid) throw Win32("SetupDiCreateDeviceInfoList");
        var data = SP_DEVINFO_DATA.Create();
        if (!SetupDiCreateDeviceInfoW(set, "MEDIA", ref cls, null, IntPtr.Zero, DICD_GENERATE_ID, ref data))
            throw Win32("SetupDiCreateDeviceInfo");
        byte[] hwid = Encoding.Unicode.GetBytes(HardwareId + "\0\0");
        if (!SetupDiSetDeviceRegistryPropertyW(set, ref data, SPDRP_HARDWAREID, hwid, hwid.Length))
            throw Win32("SetupDiSetDeviceRegistryProperty(HardwareID)");
        if (!SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, ref data))
            throw Win32("DIF_REGISTERDEVICE");

        // From here on the devnode exists: remove it again if anything fails.
        try
        {
            WriteConfig(set, ref data, config);   // before the driver starts, so it starts with this name
            if (!DiInstallDevice(IntPtr.Zero, set, ref data, IntPtr.Zero, 0, out bool reboot))
            {
                int err = Marshal.GetLastWin32Error();
                if (err == ERROR_NO_DRIVER_SELECTED || err == ERROR_NO_COMPAT_DRIVERS)
                    throw new CableException("The cable driver is not in the driver store. Run 'echoline install-driver <path to the .inf>' first.");
                throw Win32("DiInstallDevice", err);
            }
            string id = InstanceId(set, ref data);
            EndpointFormat.Sync(config);   // best effort: Windows' cached device format = the cable's
            return (Read(set, ref data, id), reboot);
        }
        catch
        {
            DiUninstallDevice(IntPtr.Zero, set, ref data, 0, out _);
            throw;
        }
    }

    /// <summary>Removes a cable. Returns true if Windows asks for a reboot (the cable was in use).</summary>
    public static bool Remove(string nameOrId)
    {
        var cable = Find(nameOrId);
        bool reboot = false;
        WithDevice(cable.InstanceId, (set, data) =>
        {
            if (!DiUninstallDevice(IntPtr.Zero, set, ref data, 0, out reboot)) throw Win32("DiUninstallDevice");
        });
        return reboot;
    }

    /// <summary>Renames a cable and restarts it so Windows shows the new name. Returns true if a reboot is needed.</summary>
    public static bool Rename(string nameOrId, string newName)
    {
        var cable = Find(nameOrId);
        return Change(cable, cable.Config with { Name = newName });
    }

    /// <summary>Changes a cable's settings and restarts it. Returns true if a reboot is needed.</summary>
    public static bool Change(CableInfo cable, CableConfig newConfig)
    {
        LastWarning = null;
        CheckConfig(newConfig);
        if (!newConfig.Name.Equals(cable.Config.Name, StringComparison.OrdinalIgnoreCase))
            EnsureNameIsFree(newConfig.Name, exceptInstanceId: cable.InstanceId);
        bool reboot = false;
        WithDevice(cable.InstanceId, (set, data) =>
        {
            WriteConfig(set, ref data, newConfig);
            reboot = RestartDevice(set, ref data);
        });
        // Windows keeps each endpoint's old device format after a format change, and shared-mode
        // apps then cannot open the cable. Set it to the new format.
        if (!reboot) EndpointFormat.Sync(newConfig);
        return reboot;
    }

    /// <summary>Restarts a cable (stops and starts its driver). Returns true if a reboot is needed.</summary>
    public static bool Restart(string nameOrId)
    {
        var cable = Find(nameOrId);
        bool reboot = false;
        WithDevice(cable.InstanceId, (set, data) => reboot = RestartDevice(set, ref data));
        return reboot;
    }

    /// <summary>
    /// Enables or disables a cable, like Device Manager does. A disabled cable keeps its settings,
    /// but Windows removes its Input and Output devices until it is enabled again.
    /// Returns true if Windows needs a reboot to finish (the cable was in use).
    /// </summary>
    public static bool SetEnabled(string nameOrId, bool enabled)
    {
        var cable = Find(nameOrId);
        bool reboot = false;
        WithDevice(cable.InstanceId, (set, data) =>
        {
            reboot = ChangeState(set, ref data, enabled ? DICS_ENABLE : DICS_DISABLE, DICS_FLAG_GLOBAL, throwOnError: true);
            // devcon also enables the current hardware profile; a failure there is not an error.
            if (enabled) reboot |= ChangeState(set, ref data, DICS_ENABLE, DICS_FLAG_CONFIGSPECIFIC, throwOnError: false);
        });
        return reboot;
    }

    /// <summary>Adds the driver package to the driver store and updates any existing cables to it.</summary>
    public static bool InstallDriverPackage(string infPath)
    {
        string full = Path.GetFullPath(infPath);
        if (!File.Exists(full)) throw new CableException($"File not found: {full}");
        // FORCE_INF: existing cables move to this package even when Windows would not rank it
        // higher (same version, e.g. a reinstall). ERROR_NO_MORE_ITEMS only says no cable needed
        // an update; the package is in the driver store either way.
        if (!DiInstallDriverW(IntPtr.Zero, full, DIIRFLAG_FORCE_INF, out bool reboot))
        {
            if (Marshal.GetLastWin32Error() == ERROR_NO_MORE_ITEMS) return false;
            throw Win32("DiInstallDriver");
        }
        return reboot;
    }

    /// <summary>
    /// Removes every cable, then deletes every driver package for <see cref="HardwareId"/> from the
    /// driver store (any version or file name, so older builds go too).
    /// Returns the counts and whether Windows needs a reboot to finish.
    /// </summary>
    public static (int Cables, int Packages, bool NeedsReboot) UninstallDriver()
    {
        bool reboot = false;
        var cables = List();
        foreach (var c in cables) reboot |= Remove(c.InstanceId);

        int packages = 0;
        string infDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "INF");
        foreach (string inf in Directory.EnumerateFiles(infDir, "oem*.inf"))
        {
            string text;
            try { text = File.ReadAllText(inf); }       // detects the UTF-16 BOM of our INF
            catch (IOException) { continue; }
            catch (UnauthorizedAccessException) { continue; }
            if (text.IndexOf(HardwareId, StringComparison.OrdinalIgnoreCase) < 0) continue;
            if (!SetupUninstallOEMInfW(Path.GetFileName(inf), SUOI_FORCEDELETE, IntPtr.Zero))
                throw Win32($"SetupUninstallOEMInf({Path.GetFileName(inf)})");
            packages++;
        }
        return (cables.Count, packages, reboot);
    }

    // ---------------------------------------------------------------- helpers
    private static void CheckConfig(CableConfig c)
    {
        string? err = CableConfig.ValidateName(c.Name)
                      ?? CableConfig.ValidateFormat(c.SampleRate, c.BitsPerSample, c.Channels)
                      ?? CableConfig.ValidateSafetyFrames(c.SafetyFrames, c.SampleRate);
        if (err != null) throw new CableException(err);
    }

    private static void EnsureNameIsFree(string name, string? exceptInstanceId)
    {
        var clash = List().FirstOrDefault(c => c.Config.Name.Equals(name, StringComparison.OrdinalIgnoreCase) &&
                                               !c.InstanceId.Equals(exceptInstanceId, StringComparison.OrdinalIgnoreCase));
        if (clash != null) throw new CableException($"A cable named '{clash.Config.Name}' already exists ({clash.InstanceId}).");
    }

    private delegate bool CableVisitor(Native.DevInfoSet set, SP_DEVINFO_DATA data, string instanceId);
    private delegate void DeviceAction(Native.DevInfoSet set, SP_DEVINFO_DATA data);

    private static void ForEachCable(CableVisitor visit)
    {
        using var set = SetupDiGetClassDevsW(IntPtr.Zero, "ROOT", IntPtr.Zero, DIGCF_ALLCLASSES | DIGCF_PRESENT);
        if (set.IsInvalid) throw Win32("SetupDiGetClassDevs");
        for (int i = 0; ; i++)
        {
            var data = SP_DEVINFO_DATA.Create();
            if (!SetupDiEnumDeviceInfo(set, i, ref data))
            {
                if (Marshal.GetLastWin32Error() == ERROR_NO_MORE_ITEMS) return;
                throw Win32("SetupDiEnumDeviceInfo");
            }
            if (!IsCable(set, ref data)) continue;
            if (!visit(set, data, InstanceId(set, ref data))) return;
        }
    }

    private static void WithDevice(string instanceId, DeviceAction action)
    {
        bool found = false;
        ForEachCable((set, data, id) =>
        {
            if (!id.Equals(instanceId, StringComparison.OrdinalIgnoreCase)) return true;
            action(set, data);
            found = true;
            return false;
        });
        if (!found) throw new CableException($"The cable {instanceId} is gone.");
    }

    private static bool IsCable(Native.DevInfoSet set, ref SP_DEVINFO_DATA data)
    {
        SetupDiGetDeviceRegistryPropertyW(set, ref data, SPDRP_HARDWAREID, out _, null, 0, out int size);
        if (size <= 0) return false;
        var buf = new byte[size];
        if (!SetupDiGetDeviceRegistryPropertyW(set, ref data, SPDRP_HARDWAREID, out _, buf, size, out _)) return false;
        return Encoding.Unicode.GetString(buf).Split('\0', StringSplitOptions.RemoveEmptyEntries)
                       .Any(h => h.Equals(HardwareId, StringComparison.OrdinalIgnoreCase));
    }

    private static string InstanceId(Native.DevInfoSet set, ref SP_DEVINFO_DATA data)
    {
        var buf = new char[512];
        if (!SetupDiGetDeviceInstanceIdW(set, ref data, buf, buf.Length, out int n)) throw Win32("SetupDiGetDeviceInstanceId");
        return new string(buf, 0, Math.Max(0, n - 1));
    }

    private static CableInfo Read(Native.DevInfoSet set, ref SP_DEVINFO_DATA data, string id)
    {
        var cfg = CableConfig.Default(CableConfig.DefaultName);
        using (var h = SetupDiOpenDevRegKey(set, ref data, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ))
        {
            if (!h.IsInvalid)
            {
                using var key = RegistryKey.FromHandle(h);
                string name = key.GetValue(ValName) as string ?? "";
                int rate = key.GetValue(ValRate) as int? ?? CableConfig.DefaultSampleRate;
                int bits = key.GetValue(ValBits) as int? ?? CableConfig.DefaultBitsPerSample;
                int ch = key.GetValue(ValChannels) as int? ?? CableConfig.DefaultChannels;
                if (CableConfig.ValidateFormat(rate, bits, ch) != null)   // the driver then uses the default format
                    (rate, bits, ch) = (CableConfig.DefaultSampleRate, CableConfig.DefaultBitsPerSample, CableConfig.DefaultChannels);
                int min = CableConfig.MinSafetyFrames(rate), max = CableConfig.MaxSafetyFrames(rate);
                int safety = Math.Clamp(key.GetValue(ValSafety) as int? ?? min, min, max);   // as the driver clamps it
                cfg = new CableConfig(CableConfig.ValidateName(name) == null ? name : CableConfig.DefaultName, rate, bits, ch, safety);
            }
        }
        int cr = CM_Get_DevNode_Status(out int status, out int problem, data.DevInst, 0);
        var state = cr != CR_SUCCESS ? CableState.NotStarted
                  : (status & DN_HAS_PROBLEM) != 0 ? (problem == 22 /*CM_PROB_DISABLED*/ ? CableState.Disabled : CableState.Problem)
                  : (status & DN_STARTED) != 0 ? CableState.Running : CableState.NotStarted;
        return new CableInfo(id, cfg, state, state == CableState.Problem ? problem : 0)
        {
            StartedUtc = state == CableState.Running ? LastArrival(data.DevInst) : null,
        };
    }

    private static void WriteConfig(Native.DevInfoSet set, ref SP_DEVINFO_DATA data, CableConfig c)
    {
        using var h = SetupDiCreateDevRegKeyW(set, ref data, DICS_FLAG_GLOBAL, 0, DIREG_DEV, IntPtr.Zero, IntPtr.Zero);
        if (h.IsInvalid) throw Win32("SetupDiCreateDevRegKey");
        using var key = RegistryKey.FromHandle(h);
        key.SetValue(ValName, c.Name, RegistryValueKind.String);
        key.SetValue(ValRate, c.SampleRate, RegistryValueKind.DWord);
        key.SetValue(ValBits, c.BitsPerSample, RegistryValueKind.DWord);
        key.SetValue(ValChannels, c.Channels, RegistryValueKind.DWord);
        key.SetValue(ValSafety, c.SafetyFrames, RegistryValueKind.DWord);
    }

    /// <summary>DICS_PROPCHANGE: what Device Manager and devcon restart do. True if a reboot is needed.</summary>
    private static bool RestartDevice(Native.DevInfoSet set, ref SP_DEVINFO_DATA data) =>
        ChangeState(set, ref data, DICS_PROPCHANGE, DICS_FLAG_GLOBAL, throwOnError: true);

    /// <summary>DIF_PROPERTYCHANGE with one state change (restart, enable or disable). True if a reboot is needed.</summary>
    private static bool ChangeState(Native.DevInfoSet set, ref SP_DEVINFO_DATA data, int stateChange, int scope, bool throwOnError)
    {
        var p = new SP_PROPCHANGE_PARAMS
        {
            ClassInstallHeader = new SP_CLASSINSTALL_HEADER
            {
                cbSize = Marshal.SizeOf<SP_CLASSINSTALL_HEADER>(),
                InstallFunction = DIF_PROPERTYCHANGE,
            },
            StateChange = stateChange,
            Scope = scope,
            HwProfile = 0,
        };
        if (!SetupDiSetClassInstallParamsW(set, ref data, ref p, Marshal.SizeOf<SP_PROPCHANGE_PARAMS>()))
        {
            if (throwOnError) throw Win32("SetupDiSetClassInstallParams");
            return false;
        }
        if (!SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, set, ref data))
        {
            if (throwOnError) throw Win32("DIF_PROPERTYCHANGE");
            return false;
        }
        var ip = new SP_DEVINSTALL_PARAMS { cbSize = Marshal.SizeOf<SP_DEVINSTALL_PARAMS>(), DriverPath = "" };
        return SetupDiGetDeviceInstallParamsW(set, ref data, ref ip) && (ip.Flags & (DI_NEEDREBOOT | DI_NEEDRESTART)) != 0;
    }

    /// <summary>When Windows last started the device, or null if it does not say.</summary>
    private static DateTime? LastArrival(int devInst)
    {
        var key = DEVPKEY_Device_LastArrivalDate;
        var buf = new byte[8];
        int size = buf.Length;
        if (CM_Get_DevNode_PropertyW(devInst, ref key, out int type, buf, ref size, 0) != CR_SUCCESS ||
            type != DEVPROP_TYPE_FILETIME || size != 8) return null;
        long ft = BitConverter.ToInt64(buf, 0);
        return ft > 0 ? DateTime.FromFileTimeUtc(ft) : null;
    }

    private static CableException Win32(string what, int? error = null)
    {
        int err = error ?? Marshal.GetLastWin32Error();
        string msg = new Win32Exception(err).Message;
        if (err == 5) msg += " Run echoline from an Administrator command prompt.";
        return new CableException($"{what} failed: {msg} (0x{err:X8})");
    }
}
