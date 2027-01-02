using System.Diagnostics;
using System.Runtime.InteropServices;

namespace Echoline.Core;

/// <summary>One app with an audio session on an endpoint. Active = it is playing or recording now.</summary>
public sealed record AudioApp(string Name, int ProcessId, bool Active);

/// <summary>
/// Which apps use a cable: the Windows audio sessions on its Input (render) and Output (capture)
/// endpoints (WASAPI IAudioSessionManager2). Shared-mode apps only: an exclusive-mode stream has no
/// session. No administrator rights needed. Call from a worker thread; each call is independent.
/// </summary>
public static class AudioSessions
{
    /// <summary>The MMDevice IDs of a cable's "Input (name)" and "Output (name)" endpoints (null when not present).</summary>
    public static (string? Input, string? Output) FindEndpoints(string cableName)
    {
        string input = $"Input ({cableName})", output = $"Output ({cableName})";
        var ids = EndpointFormat.FindEndpoints([input, output]);
        return (ids.GetValueOrDefault(input), ids.GetValueOrDefault(output));
    }

    /// <summary>Apps with a live (not expired) session on the endpoint, active ones first. Empty if it cannot tell.</summary>
    public static IReadOnlyList<AudioApp> AppsOn(string endpointId)
    {
        var apps = new Dictionary<int, AudioApp>();
        ForEachSession(endpointId, (_, pid, active) =>
        {
            if (apps.TryGetValue(pid, out var seen)) active |= seen.Active;
            apps[pid] = new AudioApp(ProcessName(pid), pid, active);
        });
        return apps.Values.OrderByDescending(a => a.Active).ThenBy(a => a.Name, StringComparer.OrdinalIgnoreCase).ToList();
    }

    /// <summary>The Windows volume of every session on the endpoint; an app can have several.</summary>
    public static IReadOnlyList<Mixer.AppVolume> VolumesOn(string endpointId)
    {
        var list = new List<Mixer.AppVolume>();
        ForEachSession(endpointId, (s, pid, active) =>
        {
            if (s is ISimpleAudioVolume v && v.GetMasterVolume(out float level) >= 0 && v.GetMute(out int muted) >= 0)
                list.Add(new(ProcessName(pid), level, muted != 0, active));
        });
        return list;
    }

    /// <summary>Sets the volume (0..1) and/or mute of all sessions of the app with this name.</summary>
    public static void SetApp(string endpointId, string app, float? volume, bool? muted) =>
        ForEachSession(endpointId, (s, pid, _) =>
        {
            if (s is not ISimpleAudioVolume v || !ProcessName(pid).Equals(app, StringComparison.OrdinalIgnoreCase)) return;
            if (volume is float f) v.SetMasterVolume(f, IntPtr.Zero);
            if (muted is bool m) v.SetMute(m ? 1 : 0, IntPtr.Zero);
        });

    /// <summary>Calls <paramref name="each"/> with every live app session (session, process ID, active). Nothing if it cannot tell.</summary>
    private static void ForEachSession(string endpointId, Action<IAudioSessionControl2, int, bool> each)
    {
        IMMDeviceEnumerator? en = null;
        IMMDevice? dev = null;
        IAudioSessionManager2? mgr = null;
        IAudioSessionEnumerator? sessions = null;
        try
        {
            en = (IMMDeviceEnumerator)new MMDeviceEnumerator();
            if (en.GetDevice(endpointId, out dev) < 0 || dev == null) return;
            var iid = typeof(IAudioSessionManager2).GUID;
            if (dev.Activate(ref iid, ClsCtxAll, IntPtr.Zero, out object o) < 0) return;
            mgr = (IAudioSessionManager2)o;
            if (mgr.GetSessionEnumerator(out sessions) < 0 || sessions == null) return;
            sessions.GetCount(out int count);
            for (int i = 0; i < count; i++)
            {
                if (sessions.GetSession(i, out object so) < 0 || so is not IAudioSessionControl2 s) continue;
                try
                {
                    if (s.IsSystemSoundsSession() == 0) continue;            // S_OK: the Windows system sounds
                    s.GetState(out int state);
                    if (state == StateExpired) continue;
                    s.GetProcessId(out uint pid);
                    if (pid == 0) continue;
                    each(s, (int)pid, state == StateActive);
                }
                finally { Marshal.ReleaseComObject(s); }
            }
        }
        catch (COMException) { }
        catch (InvalidCastException) { }
        finally
        {
            if (sessions != null) Marshal.ReleaseComObject(sessions);
            if (mgr != null) Marshal.ReleaseComObject(mgr);
            if (dev != null) Marshal.ReleaseComObject(dev);
            if (en != null) Marshal.ReleaseComObject(en);
        }
    }

    /// <summary>The app's own description ("Discord"), else its process name ("discord").</summary>
    private static string ProcessName(int pid)
    {
        try
        {
            using var p = Process.GetProcessById(pid);
            try
            {
                string? desc = p.MainModule?.FileVersionInfo.FileDescription;
                if (!string.IsNullOrWhiteSpace(desc)) return desc.Trim();
            }
            catch (System.ComponentModel.Win32Exception) { }       // protected process: no module access
            catch (InvalidOperationException) { }
            return p.ProcessName;
        }
        catch (ArgumentException) { return $"Process {pid}"; }      // it just exited
        catch (InvalidOperationException) { return $"Process {pid}"; }
    }

    // ---------------------------------------------------------------- WASAPI COM (mmdeviceapi.h, audiopolicy.h)
    private const int ClsCtxAll = 0x17;
    private const int StateActive = 1, StateExpired = 2;

    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class MMDeviceEnumerator { }

    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceEnumerator
    {
        [PreserveSig] int EnumAudioEndpoints(int dataFlow, int stateMask, out IntPtr devices);
        [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice endpoint);
        [PreserveSig] int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string id, out IMMDevice device);
    }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDevice
    {
        [PreserveSig] int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
    }

    [ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionManager2
    {
        [PreserveSig] int GetAudioSessionControl(IntPtr sessionGuid, int flags, out IntPtr control);   // IAudioSessionManager
        [PreserveSig] int GetSimpleAudioVolume(IntPtr sessionGuid, int flags, out IntPtr volume);      // IAudioSessionManager
        [PreserveSig] int GetSessionEnumerator(out IAudioSessionEnumerator sessions);
    }

    [ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionEnumerator
    {
        [PreserveSig] int GetCount(out int count);
        [PreserveSig] int GetSession(int index, [MarshalAs(UnmanagedType.IUnknown)] out object session);
    }

    [ComImport, Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISimpleAudioVolume
    {
        [PreserveSig] int SetMasterVolume(float level, IntPtr context);
        [PreserveSig] int GetMasterVolume(out float level);
        [PreserveSig] int SetMute(int mute, IntPtr context);
        [PreserveSig] int GetMute(out int mute);
    }

    [ComImport, Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionControl2
    {
        // IAudioSessionControl
        [PreserveSig] int GetState(out int state);
        [PreserveSig] int GetDisplayName(out IntPtr name);
        [PreserveSig] int SetDisplayName(IntPtr name, IntPtr context);
        [PreserveSig] int GetIconPath(out IntPtr path);
        [PreserveSig] int SetIconPath(IntPtr path, IntPtr context);
        [PreserveSig] int GetGroupingParam(out Guid param);
        [PreserveSig] int SetGroupingParam(IntPtr param, IntPtr context);
        [PreserveSig] int RegisterAudioSessionNotification(IntPtr client);
        [PreserveSig] int UnregisterAudioSessionNotification(IntPtr client);
        // IAudioSessionControl2
        [PreserveSig] int GetSessionIdentifier(out IntPtr id);
        [PreserveSig] int GetSessionInstanceIdentifier(out IntPtr id);
        [PreserveSig] int GetProcessId(out uint pid);
        [PreserveSig] int IsSystemSoundsSession();
        [PreserveSig] int SetDuckingPreference(bool optOut);
    }
}
