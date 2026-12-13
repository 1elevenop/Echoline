using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Echoline.Core.Service;

/// <summary>
/// The Echoline service protocol (M9): the CLI and GUI, running as a standard user, ask the
/// LocalSystem service to change cables. One request and one response, each a single line of
/// UTF-8 JSON, per pipe connection. The protocol has no file paths and no driver verbs on purpose:
/// installing or removing the driver stays admin-only (docs/ROADMAP.md, M9).
/// </summary>
public static class ServiceProtocol
{
    public const string PipeName = "Echoline";

    /// <summary>Longest request or response line accepted, in bytes. A list of the cable cap fits easily.</summary>
    public const int MaxLineBytes = 64 * 1024;

    /// <summary>Bumped when a request or response changes incompatibly; the client checks it with "version".</summary>
    public const int Version = 1;

    public static class Verbs
    {
        public const string Version = "version", List = "list", Add = "add", Remove = "remove", Rename = "rename",
                            Set = "set", Restart = "restart", Enable = "enable", Disable = "disable", Update = "update";
        public static readonly string[] All = [Version, List, Add, Remove, Rename, Set, Restart, Enable, Disable, Update];
    }

    private static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,   // a field we don't know is an error, not ignored
        Converters = { new JsonStringEnumConverter() },
        MaxDepth = 8,
    };

    public static string Serialize(ServiceRequest r) => JsonSerializer.Serialize(r, Options);
    public static string Serialize(ServiceResponse r) => JsonSerializer.Serialize(r, Options);

    /// <summary>Parses one request line. Throws <see cref="ProtocolException"/> if it is not a valid request.</summary>
    public static ServiceRequest ParseRequest(string line) => Parse<ServiceRequest>(line, "request");

    public static ServiceResponse ParseResponse(string line) => Parse<ServiceResponse>(line, "response");

    private static T Parse<T>(string line, string what) where T : class
    {
        if (Encoding.UTF8.GetByteCount(line) > MaxLineBytes) throw new ProtocolException($"The {what} is too long.");
        try
        {
            return JsonSerializer.Deserialize<T>(line, Options) ?? throw new ProtocolException($"The {what} is empty.");
        }
        catch (JsonException e)
        {
            throw new ProtocolException($"The {what} is not valid: {e.Message}");
        }
    }
}

public sealed class ProtocolException(string message) : Exception(message);

/// <summary>
/// One request. <see cref="Cable"/> picks an existing cable by name or device instance ID; the
/// service looks it up itself. Format fields left null keep the current value (set) or the default (add).
/// </summary>
public sealed record ServiceRequest(string Verb)
{
    public string? Cable { get; init; }
    /// <summary>The new cable's name (add), the new name (rename), or optionally a new name with the format (set).</summary>
    public string? Name { get; init; }
    public int? SampleRate { get; init; }
    public int? BitsPerSample { get; init; }
    public int? Channels { get; init; }
    public int? SafetyFrames { get; init; }
    /// <summary>update: the release to install, e.g. "1.2.0". The service downloads and checks it itself.</summary>
    public string? Version { get; init; }
}

public sealed record ServiceResponse(bool Ok)
{
    public string? Error { get; init; }
    /// <summary>Windows needs a reboot to finish (the cable was in use).</summary>
    public bool NeedsReboot { get; init; }
    /// <summary>A non-fatal problem, e.g. Windows' device format not updated.</summary>
    public string? Warning { get; init; }
    /// <summary>add: the new cable. list: every cable.</summary>
    public IReadOnlyList<CableDto>? Cables { get; init; }
    /// <summary>version: the service's <see cref="ServiceProtocol.Version"/> and its file version.</summary>
    public int? ProtocolVersion { get; init; }
    public string? ServiceVersion { get; init; }

    public static ServiceResponse Fail(string error) => new(false) { Error = error };
}

/// <summary>A cable as the protocol carries it.</summary>
public sealed record CableDto(string InstanceId, string Name, int SampleRate, int BitsPerSample, int Channels,
                              int SafetyFrames, CableState State, int ProblemCode)
{
    public static CableDto From(CableInfo c) =>
        new(c.InstanceId, c.Config.Name, c.Config.SampleRate, c.Config.BitsPerSample, c.Config.Channels,
            c.Config.SafetyFrames, c.State, c.ProblemCode);

    public CableInfo ToInfo() =>
        new(InstanceId, new CableConfig(Name, SampleRate, BitsPerSample, Channels, SafetyFrames), State, ProblemCode);
}
