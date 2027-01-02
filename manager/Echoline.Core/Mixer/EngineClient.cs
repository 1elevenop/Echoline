using System.Diagnostics;
using System.IO.Pipes;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Echoline.Core.Service;

namespace Echoline.Core.Mixer;

/// <summary>The engine refused a command. The message is for the user.</summary>
public class EngineException(string message, Exception? inner = null) : Exception(message, inner);

/// <summary>The engine does not run or does not answer.</summary>
public sealed class EngineUnavailableException(string message, Exception? inner = null) : EngineException(message, inner);

public sealed record EngineDevice(string Id, string Name, bool IsInput, bool IsDefault, bool IsAsio = false);

/// <summary>What the engine says about the device of one strip or bus.</summary>
public sealed record SlotState(string Slot, string DeviceId, bool Exclusive, string State, double LatencyMs, long Dropouts,
                               double? PeriodMs = null, bool IsAsio = false, int? AsioRate = null, int? AsioFrames = null)
{
    public bool IsRunning => State == "running";
}

public sealed record RecorderState(string State, double Seconds, long Lost, IReadOnlyList<string> Files,
                                   string? Folder, string? Prefix, string? Problem)
{
    public static readonly RecorderState Empty = new("stopped", 0, 0, [], null, null, null);
    public bool IsRecording => State is "recording" or "paused";
    public bool IsPaused => State == "paused";
}

public sealed record PlayerState(string State, string? File, double Position, double Duration, string? Problem)
{
    public static readonly PlayerState Empty = new("empty", null, 0, 0, null);
    public bool IsPlaying => State == "playing";
    public bool IsPaused => State == "paused";
    public bool HasFile => State != "empty" && !string.IsNullOrEmpty(File);
}

public sealed record EngineStatus(long Changes, int Rate, bool InternalClock, string? Problem,
                                  IReadOnlyDictionary<string, string> Labels, IReadOnlyList<SlotState> Devices,
                                RecorderState? Recorder = null, PlayerState? Player = null, NetworkStatus? Network = null,
                                  IReadOnlyList<VirtualClient>? VirtualAsio = null);
public sealed record VirtualClient(int Device, uint Pid, int Frames, int Delay, long Late);

/// <summary>The commands of echoline-engine.exe that the app uses (docs/ROADMAP-MIXER.md, "Engine commands").</summary>
public interface IEngine
{
    EngineStatus Status();
    IReadOnlyList<EngineDevice> Devices();
    double[] Get(IReadOnlyList<string> names);
    double[] EqCurve(string slot, int channel);
    void Set(string name, double value);
    void MoveControl(string name, double value) => Set(name, value);
    JsonObject CaptureScene() => throw new EngineException("Scenes require the mixer engine.");
    void RecallScene(JsonObject mix) => throw new EngineException("Scenes require the mixer engine.");
    void Endpoint(bool output, int index, string name, string address) => throw new EngineException("Network audio requires the engine.");
    Dictionary<string, float> GetPreset(string slot, string scope) => throw new EngineException("Presets require the mixer engine.");
    void ApplyPreset(string slot, string scope, Dictionary<string, float>? settings) => throw new EngineException("Presets require the mixer engine.");
    void Label(string slot, string text);
    /// <summary>No device ID = no device; no period = the shortest buffer that the device allows.</summary>
    void Open(string slot, string? deviceId, bool exclusive, double? periodMs = null, bool asio = false, int? rate = null, int? frames = null);
    void OpenAsioPanel();
    void Record(string action);
    void RestartAudio() => throw new EngineException("Restart requires the mixer engine.");
    void SetRecordingFolder(string? folder);
    void SetRecordingPrefix(string? prefix);
    void LoadPlayer(string? file);
    void PlayerAction(string action);
    void PlayerSeek(string time);
    void Stop();
}

/// <summary>
/// Talks to the engine over its pipe: one JSON object per line. One connection is kept and opened
/// again when the engine was restarted. Thread-safe; every call blocks, so never use it on the UI thread.
/// </summary>
public sealed class EngineClient(string? pipeName = null, TimeSpan? timeout = null) : IEngine, IDisposable
{
    private readonly string _pipeName = pipeName ?? DefaultPipeName();
    private readonly TimeSpan _timeout = timeout ?? TimeSpan.FromSeconds(5);
    private readonly object _gate = new();
    private NamedPipeClientStream? _pipe;

    /// <summary>
    /// How long to wait for a connection. A busy PC can need more than a second; giving up early
    /// would show a running engine as stopped. A mere question "does it run?" must be quick.
    /// </summary>
    private const int ConnectMs = 3000, ProbeMs = 300;

    /// <summary>Each signed-in user has an own session and an own engine.</summary>
    public static string DefaultPipeName(string suffix = "")
    {
        using var me = Process.GetCurrentProcess();
        return $"EcholineEngine-{me.SessionId}{suffix}";
    }

    /// <summary>True if an engine answers now.</summary>
    public bool IsRunning()
    {
        try { Ask("version", ProbeMs); return true; }
        catch (EngineException) { return false; }
    }

    public EngineStatus Status()
    {
        var r = Ask("status");
        return Read(() =>
        {
            var rec = r["recorder"]?.AsObject() is { } ro
                ? new RecorderState(
                    (string)ro["state"]!, (double)ro["seconds"]!, (long)ro["lost"]!,
                    ro["files"]!.AsArray().Select(f => (string)f!).ToList(),
                    (string?)ro["folder"], (string?)ro["prefix"], (string?)ro["problem"])
                : null;
            var play = r["player"]?.AsObject() is { } po
                ? new PlayerState(
                    (string)po["state"]!, (string?)po["file"], (double)po["position"]!,
                    (double)po["duration"]!, (string?)po["problem"])
                : null;
            return new EngineStatus(
                (long)r["changes"]!, (int)r["rate"]!, (string?)r["clock"] == "internal", (string?)r["problem"],
                r["labels"]!.AsObject().ToDictionary(l => l.Key, l => (string)l.Value!),
                r["devices"]!.AsArray().Select(d => new SlotState((string)d!["slot"]!, (string)d["id"]!, (bool)d["exclusive"]!,
                (string)d["state"]!, (double)d["latencyMs"]!, (long)d["dropouts"]!, (double?)d["periodMs"],
                (bool?)d["asio"] ?? false, (int?)d["asioRate"], (int?)d["asioFrames"])).ToList(),
                rec, play, r["vban"]?.Deserialize<NetworkStatus>(NetworkStatus.Options),
                r["virtualAsio"]?.AsArray().Select(c => new VirtualClient((int)c!["device"]!, (uint)c["pid"]!,
                (int)c["frames"]!, (int)c["delay"]!, (long)c["late"]!)).ToList());
        });
    }

    public IReadOnlyList<EngineDevice> Devices()
    {
        var r = Ask("devices");
        return Read(() =>
        {
            var list = r["devices"]!.AsArray().Select(d => new EngineDevice(
                (string)d!["id"]!, (string)d["name"]!, (bool)d["input"]!, (bool)d["default"]!)).ToList();
            if (r["asio"] is JsonArray asio)
                list.AddRange(asio.Select(d => new EngineDevice(
                    (string)d!["id"]!, $"{(string)d["name"]!} (ASIO)", false, false, IsAsio: true)));
            return list;
        });
    }

    public double[] Get(IReadOnlyList<string> names)
    {
        var r = Ask("get", ("names", new JsonArray(names.Select(n => (JsonNode?)n).ToArray())));
        var values = Read(() => r["values"]!.AsArray().Select(v => (double)v!).ToArray());
        return values.Length == names.Count ? values : throw new EngineException("The audio engine sent an incomplete answer.");
    }

    public double[] EqCurve(string slot, int channel)
    {
        var r = Ask("eq", ("slot", slot), ("channel", channel));
        return Read(() => r["db"]!.AsArray().Select(v => (double)v!).ToArray());
    }

    public void Set(string name, double value) => Ask("set", ("name", name), ("value", value));
    public void MoveControl(string name, double value) => Ask("fader", ("name", name), ("value", value));
    public JsonObject CaptureScene()
    {
        var r = Ask("scene");
        return Read(() => r["mix"]!.DeepClone().AsObject());
    }
    public void RecallScene(JsonObject mix) => Ask("scene", ("mix", mix.DeepClone()));
    public void Endpoint(bool output, int index, string name, string address) =>
        Ask("vban", ("direction", output ? "out" : "in"), ("index", index), ("name", name), ("ip", address));
    public Dictionary<string, float> GetPreset(string slot, string scope)
    {
        var r = Ask("preset", ("slot", slot), ("scope", scope));
        return Read(() => r["settings"]!.Deserialize<Dictionary<string, float>>() ?? throw new EngineException("Empty preset."));
    }
    public void ApplyPreset(string slot, string scope, Dictionary<string, float>? settings) =>
        Ask("preset", ("slot", slot), ("scope", scope), ("settings", JsonSerializer.SerializeToNode(settings)));
    public void Label(string slot, string text) => Ask("label", ("slot", slot), ("text", text));
    public void Open(string slot, string? deviceId, bool exclusive, double? periodMs = null, bool asio = false, int? rate = null, int? frames = null)
    {
        if (asio)
            Ask("open", ("slot", slot), ("id", deviceId), ("asio", true), ("rate", rate), ("frames", frames));
        else
            Ask("open", ("slot", slot), ("id", deviceId), ("exclusive", exclusive), ("periodMs", periodMs));
    }
    public void OpenAsioPanel() => Ask("asio", ("action", "panel"));
    public void Record(string action) => Ask("record", ("action", action));
    public void SetRecordingFolder(string? folder) => Ask("recorder", ("folder", folder));
    public void SetRecordingPrefix(string? prefix) => Ask("recorder", ("prefix", prefix));
    public void LoadPlayer(string? file) => Ask("player", ("file", file));
    public void PlayerAction(string action) => Ask("player", ("action", action));
    public void PlayerSeek(string time) => Ask("player", ("goto", time));
    public void Stop() => Ask("stop");
    public void RestartAudio() => Ask("restart");

    private JsonObject Ask(string verb, params (string Key, JsonNode? Value)[] fields) => Ask(verb, ConnectMs, fields);

    private JsonObject Ask(string verb, int connectMs, params (string Key, JsonNode? Value)[] fields)
    {
        var request = new JsonObject { ["verb"] = verb };
        foreach (var (key, value) in fields) request[key] = value;
        string line = request.ToJsonString();
        string answer;
        lock (_gate)
        {
            bool wasOpen = _pipe != null;
            try { answer = Exchange(line, connectMs); }
            // The engine was restarted since the last call: the old connection is dead. Every
            // command may be repeated safely.
            catch (LostException) when (wasOpen)
            {
                try { answer = Exchange(line, connectMs); }
                catch (LostException e) { throw new EngineUnavailableException(e.Message, e); }
            }
            catch (LostException e) { throw new EngineUnavailableException(e.Message, e); }
        }
        var r = Read(() => JsonNode.Parse(answer)!.AsObject());
        if (Read(() => (bool)r["ok"]!)) return r;
        throw new EngineException(Read(() => (string)r["error"]!));
    }

    private string Exchange(string line, int connectMs)
    {
        using var cts = new CancellationTokenSource(_timeout);
        try
        {
            if (_pipe == null)
            {
                // Identification: a program that pretends to be the engine cannot act as the user.
                _pipe = new NamedPipeClientStream(".", _pipeName, PipeDirection.InOut, PipeOptions.Asynchronous, TokenImpersonationLevel.Identification);
                _pipe.Connect(connectMs);
            }
            _pipe.WriteAsync(Encoding.UTF8.GetBytes(line + "\n"), cts.Token).AsTask().GetAwaiter().GetResult();
            return PipeServer.ReadLineAsync(_pipe, 1024 * 1024, cts.Token).GetAwaiter().GetResult()
                   ?? throw new IOException("The audio engine closed the connection.");
        }
        catch (Exception e)
        {
            Close();
            throw e switch
            {
                TimeoutException => new EngineUnavailableException("The audio engine does not run.", e),
                OperationCanceledException => new EngineUnavailableException("The audio engine does not answer.", e),
                UnauthorizedAccessException => new EngineUnavailableException("The audio engine belongs to another user.", e),
                IOException => new LostException(e),
                _ => new EngineUnavailableException(e.Message, e),
            };
        }
    }

    /// <summary>The connection broke: Ask tries once more with a new one.</summary>
    private sealed class LostException(Exception inner) : Exception("Lost the connection to the audio engine.", inner);

    private static T Read<T>(Func<T> parse)
    {
        try { return parse(); }
        catch (Exception e) when (e is JsonException or InvalidOperationException or NullReferenceException or FormatException or KeyNotFoundException or ArgumentException)
        {
            throw new EngineException("The audio engine sent an answer this version cannot read.", e);
        }
    }

    private void Close()
    {
        _pipe?.Dispose();
        _pipe = null;
    }

    public void Dispose() { lock (_gate) Close(); }
}
