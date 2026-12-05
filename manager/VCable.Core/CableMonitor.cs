using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using static VCable.Core.Native;

namespace VCable.Core;

/// <summary>The driver's diagnostic counters for one cable (they only grow while it exists).</summary>
public sealed record CableCounters(ulong UnderrunFrames, ulong RenderSkippedFrames, ulong BusyRejects, uint DetachedStreams);

/// <summary>Peak level per channel since the previous read, 0 (silence) to 1 (full scale).</summary>
public sealed record CableLevels(float[] Peaks)
{
    /// <summary>dBFS of a peak (-inf for silence).</summary>
    public static double ToDb(float peak) => peak <= 0 ? double.NegativeInfinity : 20 * Math.Log10(peak);
}

/// <summary>
/// Reads a cable's level meters and glitch counters through the driver's custom KS property set
/// (driver/Source/Inc/vcableprops.h) on one of the cable's wave filters. Keep one open and poll it;
/// reading the levels resets the driver's peaks, so only one reader should poll a cable.
/// No administrator rights needed.
/// </summary>
public sealed class CableMonitor : IDisposable
{
    // KSPROPSETID_VCable {9C3C8DBC-DE97-4999-942E-2BFC60CF5A66}
    private static readonly Guid PropSet = new("9C3C8DBC-DE97-4999-942E-2BFC60CF5A66");
    private const int PropCounters = 1, PropLevels = 2;
    private const int KsPropertyTypeGet = 1;
    private static readonly uint IoctlKsProperty = (0x2Fu << 16) | (0u << 14) | (0u << 2) | 3u; // CTL_CODE(FILE_DEVICE_KS, 0, METHOD_NEITHER, FILE_ANY_ACCESS)
    // KSCATEGORY_AUDIO {6994AD04-93EF-11D0-A3CC-00A0C9223196}
    private static readonly Guid KsCategoryAudio = new("6994AD04-93EF-11D0-A3CC-00A0C9223196");

    private readonly SafeFileHandle _filter;

    private CableMonitor(SafeFileHandle filter) => _filter = filter;

    /// <summary>Opens the first wave filter of the cable that answers; null if none does (old driver, cable stopped).</summary>
    public static CableMonitor? Open(string instanceId)
    {
        foreach (string path in AudioInterfaces(instanceId))
        {
            var h = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
            if (h.IsInvalid) { h.Dispose(); continue; }
            var m = new CableMonitor(h);
            if (m.ReadCounters() != null) return m;
            m.Dispose();
        }
        return null;
    }

    public CableCounters? ReadCounters()
    {
        // VCABLE_COUNTERS: Size, Version (ULONG), Underrun, Skipped, Busy (ULONGLONG), Detached, Reserved (ULONG) = 40 bytes
        var b = Get(PropCounters, 40);
        if (b == null || BitConverter.ToUInt32(b, 4) < 1) return null;
        return new CableCounters(BitConverter.ToUInt64(b, 8), BitConverter.ToUInt64(b, 16), BitConverter.ToUInt64(b, 24), BitConverter.ToUInt32(b, 32));
    }

    public CableLevels? ReadLevels()
    {
        // VCABLE_LEVELS: Size, Version, Channels, Peak[8] (ULONG) = 44 bytes
        var b = Get(PropLevels, 44);
        if (b == null || BitConverter.ToUInt32(b, 4) < 1) return null;
        int ch = (int)Math.Min(8u, BitConverter.ToUInt32(b, 8));
        var peaks = new float[ch];
        for (int i = 0; i < ch; i++) peaks[i] = Math.Min(1f, BitConverter.ToUInt32(b, 12 + 4 * i) / 32768f);
        return new CableLevels(peaks);
    }

    public void Dispose() => _filter.Dispose();

    private byte[]? Get(int id, int size)
    {
        var prop = new byte[24];                       // KSPROPERTY: GUID Set, ULONG Id, ULONG Flags
        PropSet.ToByteArray().CopyTo(prop, 0);
        BitConverter.GetBytes(id).CopyTo(prop, 16);
        BitConverter.GetBytes(KsPropertyTypeGet).CopyTo(prop, 20);
        var outBuf = new byte[size];
        if (!DeviceIoControl(_filter, IoctlKsProperty, prop, prop.Length, outBuf, outBuf.Length, out int got, IntPtr.Zero) || got < size)
            return null;
        return outBuf;
    }

    private static IEnumerable<string> AudioInterfaces(string instanceId)
    {
        var cat = KsCategoryAudio;
        IntPtr pg = Marshal.AllocHGlobal(16);
        var paths = new List<string>();
        try
        {
            Marshal.StructureToPtr(cat, pg, false);
            using var set = SetupDiGetClassDevsW(pg, instanceId, IntPtr.Zero, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
            if (set.IsInvalid) return paths;
            for (int i = 0; ; i++)
            {
                var ifd = new SP_DEVICE_INTERFACE_DATA { cbSize = Marshal.SizeOf<SP_DEVICE_INTERFACE_DATA>() };
                if (!SetupDiEnumDeviceInterfaces(set, IntPtr.Zero, ref cat, i, ref ifd)) break;
                SetupDiGetDeviceInterfaceDetailW(set, ref ifd, IntPtr.Zero, 0, out int need, IntPtr.Zero);
                if (need <= 0) continue;
                IntPtr det = Marshal.AllocHGlobal(need);
                try
                {
                    Marshal.WriteInt32(det, 8);        // cbSize of SP_DEVICE_INTERFACE_DETAIL_DATA_W on x64
                    if (SetupDiGetDeviceInterfaceDetailW(set, ref ifd, det, need, out _, IntPtr.Zero))
                        paths.Add(Marshal.PtrToStringUni(det + 4)!);
                }
                finally { Marshal.FreeHGlobal(det); }
            }
        }
        finally { Marshal.FreeHGlobal(pg); }
        return paths;
    }
}
