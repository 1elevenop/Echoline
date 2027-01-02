using System.Text.Json;

namespace Echoline.Core.Mixer;

public sealed record NetworkStream(string Name, string Ip, string State, long Packets, long Errors, string? LastError);
public sealed record HeardStream(string Name, string Ip, int Port, int Rate, int Channels);
public sealed class NetworkAudio
{
    public Param Enabled { get; }
    public IReadOnlyList<StreamControls> Streams { get; }
    public IEnumerable<Param> Parameters => [Enabled, .. Streams.SelectMany(s => s.Parameters)];

    internal NetworkAudio(Action<Param> send)
    {
        Enabled = new("vban.Enable", 0, send);
        Streams = Enumerable.Range(0, 16).Select(i => new StreamControls(i >= 8, i % 8, send)).ToArray();
    }
}

public sealed class StreamControls
{
    public string Label => $"{(Output ? "Send" : "Receive")} {Index + 1}";
    public int Index { get; }
    public bool Output { get; }
    public Param Active { get; }
    public Param Port { get; }
    public Param Quality { get; }
    public Param Route { get; }
    public IReadOnlyList<string> Routes { get; }
    public IReadOnlyList<string> Qualities { get; } = ["Fast", "Low", "Normal", "High", "Very slow"];
    public IReadOnlyList<MixerSetting> Format { get; }
    public IEnumerable<Param> Parameters => [Active, Port, Quality, Route, .. Format.Select(s => s.Param)];

    internal StreamControls(bool output, int index, Action<Param> send)
    {
        Output = output;
        Index = index;
        Param P(string key, int initial) => new($"vban.{(output ? "out" : "in")}stream[{index}].{key}", initial, send);
        Active = P("on", 0);
        Port = P("port", 6980);
        Quality = P("quality", 1);
        Route = P("route", index);
        Routes = output ? Channel.BusNames : Enumerable.Range(1, 8).Select(i => i <= 5 ? $"Input {i}" : $"Apps {i - 5}").ToArray();
        Format = output ? [
            new("Hz", P("sr", 48000), 11025, 96000, 48000, 1),
            new("Channels", P("channel", 2), 1, 8, 2, 1),
            new("Bits", P("bit", 16), 16, 24, 16, 8)
        ] : [];
    }
}
public sealed record NetworkStatus(NetworkStream[] Instreams, NetworkStream[] Outstreams, HeardStream[] Discovered)
{
    internal static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
}
