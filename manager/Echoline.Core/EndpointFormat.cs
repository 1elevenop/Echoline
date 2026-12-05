using System.Runtime.InteropServices;
using System.Text;
using static Echoline.Core.Native;

namespace Echoline.Core;

/// <summary>
/// Windows caches each audio endpoint's "device format" (the format the audio engine opens it
/// with for shared-mode apps) and keeps it when the cable's format changes; shared-mode apps then
/// cannot open the cable. This sets both endpoints of a cable to the cable's format, the way the
/// Sound control panel's "Default Format" list does (the undocumented IPolicyConfig interface it
/// uses, stable since Windows 7).
/// </summary>
internal static class EndpointFormat
{
    /// <summary>AudioEndpoint device class (endpoints appear as SWD\MMDEVAPI\&lt;MMDevice ID&gt;).</summary>
    private static readonly Guid AudioEndpointClass = new("c166523c-fe0c-4a94-a586-f1a80cfbbf3e");

    [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPolicyConfig
    {
        [PreserveSig] int GetMixFormat([MarshalAs(UnmanagedType.LPWStr)] string id, out IntPtr format);
        [PreserveSig] int GetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, int defaultFormat, out IntPtr format);
        [PreserveSig] int ResetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id);
        [PreserveSig] int SetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr endpointFormat, IntPtr mixFormat);
    }

    [ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")]
    private class PolicyConfigClient { }

    /// <summary>
    /// Waits (up to 20 s) for "Input (name)" and "Output (name)", then sets their device format.
    /// Sets <see cref="CableManager.LastWarning"/> if it could not.
    /// </summary>
    public static void Sync(CableConfig cable)
    {
        var want = new[] { $"Input ({cable.Name})", $"Output ({cable.Name})" };
        Dictionary<string, string> ids = [];
        for (int i = 0; i < 40 && ids.Count < 2; i++)
        {
            ids = FindEndpoints(want);
            if (ids.Count < 2) Thread.Sleep(500);
        }
        if (ids.Count < 2)
        {
            CableManager.LastWarning = $"Could not find both endpoints of '{cable.Name}' to update Windows' format setting; " +
                                       "shared-mode apps may not open it until you pick the format in Sound settings.";
            return;
        }
        IntPtr dev = Wfx(cable.SampleRate, cable.BitsPerSample == 16 ? 16 : 32, cable.BitsPerSample, cable.Channels, isFloat: cable.BitsPerSample == 32);
        IntPtr mix = Wfx(cable.SampleRate, 32, 32, cable.Channels, isFloat: true);
        try
        {
            var pc = (IPolicyConfig)new PolicyConfigClient();
            foreach (var (name, id) in ids)
            {
                // Right after a cable appears Windows can refuse once (AUDCLNT_E_UNSUPPORTED_FORMAT) while
                // the endpoint finishes starting: retry for a few seconds.
                int hr = pc.SetDeviceFormat(id, dev, mix);
                for (int retry = 0; hr < 0 && retry < 6; retry++) { Thread.Sleep(500); hr = pc.SetDeviceFormat(id, dev, mix); }
                if (hr < 0) CableManager.LastWarning = $"Windows refused the new format for '{name}' (0x{hr:X8}).";
            }
            Marshal.ReleaseComObject(pc);
        }
        catch (COMException e)
        {
            CableManager.LastWarning = $"Could not update Windows' format setting: {e.Message}";
        }
        finally
        {
            Marshal.FreeCoTaskMem(dev);
            Marshal.FreeCoTaskMem(mix);
        }
    }

    /// <summary>Present endpoints whose friendly name is one of <paramref name="names"/>: name -> MMDevice ID.</summary>
    internal static Dictionary<string, string> FindEndpoints(string[] names)
    {
        var found = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var cls = AudioEndpointClass;
        IntPtr p = Marshal.AllocHGlobal(Marshal.SizeOf<Guid>());
        try
        {
            Marshal.StructureToPtr(cls, p, false);
            using var set = SetupDiGetClassDevsW(p, null, IntPtr.Zero, DIGCF_PRESENT);
            if (set.IsInvalid) return found;
            for (int i = 0; ; i++)
            {
                var data = SP_DEVINFO_DATA.Create();
                if (!SetupDiEnumDeviceInfo(set, i, ref data)) break;
                SetupDiGetDeviceRegistryPropertyW(set, ref data, SPDRP_FRIENDLYNAME, out _, null, 0, out int size);
                if (size <= 0) continue;
                var buf = new byte[size];
                if (!SetupDiGetDeviceRegistryPropertyW(set, ref data, SPDRP_FRIENDLYNAME, out _, buf, size, out _)) continue;
                string name = Encoding.Unicode.GetString(buf).TrimEnd('\0');
                if (!names.Contains(name, StringComparer.OrdinalIgnoreCase)) continue;
                var idBuf = new char[512];
                if (!SetupDiGetDeviceInstanceIdW(set, ref data, idBuf, idBuf.Length, out int n)) continue;
                string instance = new string(idBuf, 0, Math.Max(0, n - 1));       // SWD\MMDEVAPI\{0.0.0.00000000}.{guid}
                const string prefix = @"SWD\MMDEVAPI\";
                if (instance.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                    found[name] = instance[prefix.Length..];
            }
        }
        finally { Marshal.FreeHGlobal(p); }
        return found;
    }

    /// <summary>A WAVEFORMATEXTENSIBLE in CoTaskMem memory (40 bytes).</summary>
    private static IntPtr Wfx(int rate, int container, int valid, int channels, bool isFloat)
    {
        var b = new byte[40];
        int blockAlign = channels * container / 8;
        uint mask = channels switch { 1 => 0x4u, 2 => 0x3u, 4 => 0x33u, 6 => 0x3Fu, _ => 0x63Fu };
        BitConverter.GetBytes((ushort)0xFFFE).CopyTo(b, 0);             // WAVE_FORMAT_EXTENSIBLE
        BitConverter.GetBytes((ushort)channels).CopyTo(b, 2);
        BitConverter.GetBytes(rate).CopyTo(b, 4);
        BitConverter.GetBytes(rate * blockAlign).CopyTo(b, 8);
        BitConverter.GetBytes((ushort)blockAlign).CopyTo(b, 12);
        BitConverter.GetBytes((ushort)container).CopyTo(b, 14);
        BitConverter.GetBytes((ushort)22).CopyTo(b, 16);                  // cbSize
        BitConverter.GetBytes((ushort)valid).CopyTo(b, 18);
        BitConverter.GetBytes(mask).CopyTo(b, 20);
        new Guid(isFloat ? "00000003-0000-0010-8000-00aa00389b71" : "00000001-0000-0010-8000-00aa00389b71").ToByteArray().CopyTo(b, 24);
        IntPtr p = Marshal.AllocCoTaskMem(b.Length);
        Marshal.Copy(b, 0, p, b.Length);
        return p;
    }
}
