namespace Echoline.Core.Service;

/// <summary>The result of one change: whether Windows needs a reboot, and a non-fatal warning.</summary>
public readonly record struct OpResult(bool NeedsReboot, string? Warning = null);

/// <summary>The cable operations the service performs. <see cref="CableManagerOps"/> is the real one; tests use a fake.</summary>
public interface ICableOps
{
    IReadOnlyList<CableInfo> List();
    CableInfo Find(string nameOrId);
    (CableInfo Cable, OpResult Result) Add(CableConfig config);
    OpResult Remove(string instanceId);
    OpResult Change(CableInfo cable, CableConfig newConfig);
    OpResult Restart(string instanceId);
    OpResult SetEnabled(string instanceId, bool enabled);
    OpResult Update(Version version);
}

/// <summary>
/// Turns one request line into one response line. Trusts nothing in the request: every value is
/// validated, cables are looked up again here, and requests run one at a time
/// (<see cref="CableManager.LastWarning"/> is static).
/// </summary>
public sealed class ServiceDispatcher(ICableOps ops, int maxCables = ServiceDispatcher.DefaultMaxCables, string? serviceVersion = null)
{
    /// <summary>Most cables a non-admin user can have the service create.</summary>
    public const int DefaultMaxCables = 32;

    private readonly object _gate = new();

    public string Handle(string requestLine)
    {
        ServiceResponse response;
        try { response = Handle(ServiceProtocol.ParseRequest(requestLine)); }
        catch (ProtocolException e) { response = ServiceResponse.Fail(e.Message); }
        return ServiceProtocol.Serialize(response);
    }

    public ServiceResponse Handle(ServiceRequest r)
    {
        lock (_gate)
        {
            try { return Dispatch(r); }
            catch (CableException e) { return ServiceResponse.Fail(e.Message); }
            catch (Exception e) { return ServiceResponse.Fail($"The Echoline service failed: {e.Message}"); }
        }
    }

    private ServiceResponse Dispatch(ServiceRequest r)
    {
        switch (r.Verb)
        {
            case ServiceProtocol.Verbs.Version:
                return new ServiceResponse(true) { ProtocolVersion = ServiceProtocol.Version, ServiceVersion = serviceVersion };

            case ServiceProtocol.Verbs.List:
                return new ServiceResponse(true) { Cables = ops.List().Select(CableDto.From).ToList() };

            case ServiceProtocol.Verbs.Add:
            {
                if (CableConfig.ValidateName(r.Name) is string nameErr) return ServiceResponse.Fail(nameErr);
                if (ops.List().Count >= maxCables)
                    return ServiceResponse.Fail($"There are already {maxCables} cables, the most the Echoline service creates. Remove one first.");
                var config = CableConfig.Default(r.Name!).WithFormat(r.SampleRate, r.BitsPerSample, r.Channels, r.SafetyFrames);
                if (config.Validate() is string err) return ServiceResponse.Fail(err);
                var (cable, result) = ops.Add(config);
                return Done(result) with { Cables = [CableDto.From(cable)] };
            }

            case ServiceProtocol.Verbs.Remove:
                return Done(ops.Remove(Lookup(r).InstanceId));

            case ServiceProtocol.Verbs.Rename:
            {
                if (CableConfig.ValidateName(r.Name) is string nameErr) return ServiceResponse.Fail(nameErr);
                var cable = Lookup(r);
                return Done(ops.Change(cable, cable.Config with { Name = r.Name! }));
            }

            case ServiceProtocol.Verbs.Set:
            {
                if (r.Name is null && r.SampleRate is null && r.BitsPerSample is null && r.Channels is null && r.SafetyFrames is null)
                    return ServiceResponse.Fail("Nothing to change.");
                if (r.Name != null && CableConfig.ValidateName(r.Name) is string nameErr) return ServiceResponse.Fail(nameErr);
                var cable = Lookup(r);
                // A new name and a new format in one change (the GUI's settings dialog): one restart.
                var config = cable.Config.WithFormat(r.SampleRate, r.BitsPerSample, r.Channels, r.SafetyFrames) with { Name = r.Name ?? cable.Config.Name };
                if (config.Validate() is string err) return ServiceResponse.Fail(err);
                return Done(ops.Change(cable, config));
            }

            case ServiceProtocol.Verbs.Restart:
                return Done(ops.Restart(Lookup(r).InstanceId));

            case ServiceProtocol.Verbs.Enable:
            case ServiceProtocol.Verbs.Disable:
                return Done(ops.SetEnabled(Lookup(r).InstanceId, r.Verb == ServiceProtocol.Verbs.Enable));

            case ServiceProtocol.Verbs.Update:
                if (Updates.ParseVersion(r.Version) is not Version v) return ServiceResponse.Fail("The update needs a version such as 1.2.0.");
                return Done(ops.Update(v));

            default:
                return ServiceResponse.Fail($"Unknown request '{r.Verb}'.");
        }
    }

    private CableInfo Lookup(ServiceRequest r)
    {
        if (string.IsNullOrWhiteSpace(r.Cable)) throw new CableException("The request names no cable.");
        return ops.Find(r.Cable);
    }

    private static ServiceResponse Done(OpResult result) =>
        new(true) { NeedsReboot = result.NeedsReboot, Warning = result.Warning };
}

/// <summary>The real operations: <see cref="CableManager"/>, read under the dispatcher's lock so its warning belongs to this request.</summary>
public sealed class CableManagerOps(ServiceUpdater? updater = null) : ICableOps
{
    public IReadOnlyList<CableInfo> List() => CableManager.List();
    public CableInfo Find(string nameOrId) => CableManager.Find(nameOrId);

    public (CableInfo Cable, OpResult Result) Add(CableConfig config)
    {
        var (cable, reboot) = CableManager.Add(config);
        return (cable, new OpResult(reboot, CableManager.LastWarning));
    }

    public OpResult Remove(string instanceId) => Plain(CableManager.Remove(instanceId));
    public OpResult Change(CableInfo cable, CableConfig newConfig) => new(CableManager.Change(cable, newConfig), CableManager.LastWarning);
    public OpResult Restart(string instanceId) => Plain(CableManager.Restart(instanceId));
    public OpResult SetEnabled(string instanceId, bool enabled) => Plain(CableManager.SetEnabled(instanceId, enabled));

    public OpResult Update(Version version) =>
        updater?.Install(version) ?? throw new CableException("Updates are installed by the Echoline service only.");

    private static OpResult Plain(bool reboot) => new(reboot);
}
