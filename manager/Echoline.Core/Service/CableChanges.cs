using System.Security.Principal;

namespace Echoline.Core.Service;

/// <summary>
/// The cable changes an app makes, wherever it runs: directly with <see cref="CableManager"/> when
/// elevated, through the Echoline service otherwise (M9). Failures are <see cref="CableException"/>s
/// with a message for the user in both cases.
/// </summary>
public interface ICableChanges
{
    bool ViaService { get; }
    OpResult Add(CableConfig config);
    OpResult Change(CableInfo cable, CableConfig newConfig);
    OpResult Restart(string instanceId);
    OpResult SetEnabled(string instanceId, bool enabled);
    OpResult Remove(string instanceId);
}

public static class CableChanges
{
    /// <summary>Through the service unless this process is elevated; <paramref name="forceService"/> forces it (tests).</summary>
    public static ICableChanges For(bool forceService = false) =>
        forceService || !IsElevated() ? new ViaServiceChanges(r => ServiceClient.Send(r)) : new DirectChanges();

    public static bool IsElevated()
    {
        using var id = WindowsIdentity.GetCurrent();
        return new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator);
    }
}

/// <summary>Elevated: the changes are made in this process.</summary>
public sealed class DirectChanges : ICableChanges
{
    private readonly CableManagerOps _ops = new();
    private static readonly object Gate = new();   // CableManager.LastWarning is static

    public bool ViaService => false;
    public OpResult Add(CableConfig config) { lock (Gate) return _ops.Add(config).Result; }
    public OpResult Change(CableInfo cable, CableConfig newConfig) { lock (Gate) return _ops.Change(cable, newConfig); }
    public OpResult Restart(string instanceId) { lock (Gate) return _ops.Restart(instanceId); }
    public OpResult SetEnabled(string instanceId, bool enabled) { lock (Gate) return _ops.SetEnabled(instanceId, enabled); }
    public OpResult Remove(string instanceId) { lock (Gate) return _ops.Remove(instanceId); }
}

/// <summary>Not elevated: each change is a request to the Echoline service.</summary>
public sealed class ViaServiceChanges(Func<ServiceRequest, ServiceResponse> send) : ICableChanges
{
    public bool ViaService => true;

    public OpResult Add(CableConfig c) => Send(new ServiceRequest(ServiceProtocol.Verbs.Add)
    {
        Name = c.Name, SampleRate = c.SampleRate, BitsPerSample = c.BitsPerSample, Channels = c.Channels, SafetyFrames = c.SafetyFrames,
    });

    /// <summary>One request, so a new name and a new format restart the cable once.</summary>
    public OpResult Change(CableInfo cable, CableConfig c) => Send(new ServiceRequest(ServiceProtocol.Verbs.Set)
    {
        Cable = cable.InstanceId, Name = c.Name, SampleRate = c.SampleRate, BitsPerSample = c.BitsPerSample, Channels = c.Channels, SafetyFrames = c.SafetyFrames,
    });

    public OpResult Restart(string id) => Send(new ServiceRequest(ServiceProtocol.Verbs.Restart) { Cable = id });
    public OpResult SetEnabled(string id, bool on) => Send(new ServiceRequest(on ? ServiceProtocol.Verbs.Enable : ServiceProtocol.Verbs.Disable) { Cable = id });
    public OpResult Remove(string id) => Send(new ServiceRequest(ServiceProtocol.Verbs.Remove) { Cable = id });

    private OpResult Send(ServiceRequest request)
    {
        ServiceResponse r;
        try { r = send(request); }
        catch (ServiceClient.UnavailableException e)
        {
            throw new CableException($"{e.Message} Start it in Services (Echoline Service) or reinstall Echoline to repair it.");
        }
        if (!r.Ok) throw new CableException(r.Error ?? "The Echoline service refused the change.");
        return new OpResult(r.NeedsReboot, r.Warning);
    }
}
