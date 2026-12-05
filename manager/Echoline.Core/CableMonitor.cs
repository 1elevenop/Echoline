using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using static Echoline.Core.Native;

namespace Echoline.Core;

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
/// (driver/Source/Inc/echolineprops.h) on one of the cable's wave filters. Keep one open and poll it;
/// reading the levels resets the driver's peaks, so only one reader should poll a cable. The handle
/// never blocks a restart or removal of the cable (see TryOpenFilter).
/// No administrator rights needed.
/// </summary>
public sealed class CableMonitor : IDisposable
{
    // KSPROPSETID_Echoline {9C3C8DBC-DE97-4999-942E-2BFC60CF5A66}
    private static readonly Guid PropSet = new("9C3C8DBC-DE97-4999-942E-2BFC60CF5A66");
    private const int PropCounters = 1, PropLevels = 2;
    private const int KsPropertyTypeGet = 1;
    private static readonly uint IoctlKsProperty = (0x2Fu << 16) | (0u << 14) | (0u << 2) | 3u; // CTL_CODE(FILE_DEVICE_KS, 0, METHOD_NEITHER, FILE_ANY_ACCESS)
    // KSCATEGORY_AUDIO {6994AD04-93EF-11D0-A3CC-00A0C9223196}
    private static readonly Guid KsCategoryAudio = new("6994AD04-93EF-11D0-A3CC-00A0C9223196");

    private readonly string _instanceId;
    private readonly object _lock = new();
    private SafeFileHandle? _filter;
    private IntPtr _notify;                 // CM_Register_Notification on _filter
    private readonly CmNotifyCallback _callback;   // kept alive while registered
    private long _reopenAfterTicks;
    private bool _disposed;

    /// <summary>CONFIGRET of the last device-event registration (0 = the handle is released on restart/remove).</summary>
    public int RegisterResult { get; private set; } = -1;

    private CableMonitor(string instanceId)
    {
        _instanceId = instanceId;
        _callback = OnDeviceEvent;
    }

    /// <summary>Opens the first wave filter of the cable that answers; null if none does (old driver, cable stopped).</summary>
    public static CableMonitor? Open(string instanceId)
    {
        var m = new CableMonitor(instanceId);
        lock (m._lock)
        {
            if (m.TryOpenFilter()) return m;
        }
        m.Dispose();
        return null;
    }

    // An open handle blocks the device from being disabled, restarted or removed (Windows then
    // asks for a reboot) unless its owner closes it when asked. So the handle is registered for
    // device events: on a query-remove it is closed at once, and reopened on a later read.
    private bool TryOpenFilter()
    {
        foreach (string path in AudioInterfaces(_instanceId))
        {
            var h = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
            if (h.IsInvalid) { h.Dispose(); continue; }
            _filter = h;
            if (Get(PropCounters, 40) == null) { CloseFilter(); continue; }
            var filter = new CM_NOTIFY_FILTER_HANDLE
            {
                cbSize = Marshal.SizeOf<CM_NOTIFY_FILTER_HANDLE>(),
                FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
                hTarget = h.DangerousGetHandle(),
            };
            RegisterResult = CM_Register_Notification(ref filter, IntPtr.Zero, _callback, out _notify);
            if (RegisterResult != CR_SUCCESS) _notify = IntPtr.Zero;
            return true;
        }
        _reopenAfterTicks = Environment.TickCount64 + 1000;
        return false;
    }

    private int OnDeviceEvent(IntPtr notify, IntPtr context, int action, IntPtr eventData, int eventDataSize)
    {
        if (action == CM_NOTIFY_ACTION_DEVICEQUERYREMOVE || action == CM_NOTIFY_ACTION_DEVICEREMOVEPENDING ||
            action == CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE)
        {
            lock (_lock)
            {
                CloseFilter();
                _reopenAfterTicks = Environment.TickCount64 + 1000;
            }
            // Unregistering inside the callback would deadlock: do it on another thread.
            ThreadPool.QueueUserWorkItem(_ => CM_Unregister_Notification(notify));
        }
        return 0;   // ERROR_SUCCESS: agree to the removal
    }

    private void CloseFilter()
    {
        _filter?.Dispose();
        _filter = null;
        _notify = IntPtr.Zero;      // unregistered by the caller (callback or Dispose)
    }

    public void Dispose()
    {
        IntPtr notify;
        lock (_lock)
        {
            _disposed = true;
            notify = _notify;
            CloseFilter();
        }
        if (notify != IntPtr.Zero) CM_Unregister_Notification(notify);
    }

    /// <summary>Makes sure a filter handle is open (reopens at most once a second). Call under _lock.</summary>
    private bool EnsureOpen()
    {
        if (_disposed) return false;
        if (_filter != null) return true;
        if (Environment.TickCount64 < _reopenAfterTicks) return false;
        return TryOpenFilter();
    }
    public CableCounters? ReadCounters()
    {
        byte[]? b;
        lock (_lock) { b = EnsureOpen() ? Get(PropCounters, 40) : null; }
        // ECHOLINE_COUNTERS: Size, Version (ULONG), Underrun, Skipped, Busy (ULONGLONG), Detached, Reserved (ULONG) = 40 bytes
        if (b == null || BitConverter.ToUInt32(b, 4) < 1) return null;
        return new CableCounters(BitConverter.ToUInt64(b, 8), BitConverter.ToUInt64(b, 16), BitConverter.ToUInt64(b, 24), BitConverter.ToUInt32(b, 32));
    }

    public CableLevels? ReadLevels()
    {
        // ECHOLINE_LEVELS: Size, Version, Channels, Peak[8] (ULONG) = 44 bytes
        byte[]? b;
        lock (_lock) { b = EnsureOpen() ? Get(PropLevels, 44) : null; }
        if (b == null || BitConverter.ToUInt32(b, 4) < 1) return null;
        int ch = (int)Math.Min(8u, BitConverter.ToUInt32(b, 8));
        var peaks = new float[ch];
        for (int i = 0; i < ch; i++) peaks[i] = Math.Min(1f, BitConverter.ToUInt32(b, 12 + 4 * i) / 32768f);
        return new CableLevels(peaks);
    }

    private byte[]? Get(int id, int size)
    {
        if (_filter == null) return null;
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
