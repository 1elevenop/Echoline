using Echoline.Core;
using Echoline.Core.Service;

namespace Echoline.Tests;

public class ServiceDispatcherTests
{
    /// <summary>In-memory cables; records what the dispatcher asked for.</summary>
    private sealed class FakeOps : ICableOps
    {
        public readonly List<CableInfo> Cables = [];
        public readonly List<string> Calls = [];
        public string? Warning;
        public bool Reboot;

        public IReadOnlyList<CableInfo> List() => Cables.ToList();

        public CableInfo Find(string nameOrId) =>
            Cables.FirstOrDefault(c => c.InstanceId.Equals(nameOrId, StringComparison.OrdinalIgnoreCase)
                                       || c.Config.Name.Equals(nameOrId, StringComparison.OrdinalIgnoreCase))
            ?? throw new CableException($"No cable named '{nameOrId}'.");

        public (CableInfo Cable, OpResult Result) Add(CableConfig config)
        {
            var c = new CableInfo($@"ROOT\MEDIA\{Cables.Count:D4}", config, CableState.Running, 0);
            Cables.Add(c);
            Calls.Add($"add {config}");
            return (c, new OpResult(Reboot, Warning));
        }

        public OpResult Remove(string id) { Calls.Add($"remove {id}"); Cables.RemoveAll(c => c.InstanceId == id); return new(Reboot); }

        public OpResult Change(CableInfo cable, CableConfig cfg)
        {
            Calls.Add($"change {cable.InstanceId} {cfg}");
            Cables[Cables.FindIndex(c => c.InstanceId == cable.InstanceId)] = cable with { Config = cfg };
            return new(Reboot, Warning);
        }

        public OpResult Restart(string id) { Calls.Add($"restart {id}"); return new(Reboot); }
        public OpResult SetEnabled(string id, bool on) { Calls.Add($"enable {id} {on}"); return new(Reboot); }
        public OpResult Update(Version v) { Calls.Add($"update {v}"); return new(false); }
    }

    private static (ServiceDispatcher D, FakeOps Ops) Make(int max = 32)
    {
        var ops = new FakeOps();
        ops.Cables.Add(new CableInfo(@"ROOT\MEDIA\0000", CableConfig.Default("CABLE"), CableState.Running, 0));
        return (new ServiceDispatcher(ops, max, "1.2.3"), ops);
    }

    private static ServiceResponse Send(ServiceDispatcher d, string json) => ServiceProtocol.ParseResponse(d.Handle(json));

    [Fact]
    public void Version_reports_protocol_and_service_version()
    {
        var r = Send(Make().D, """{"verb":"version"}""");
        Assert.True(r.Ok);
        Assert.Equal(ServiceProtocol.Version, r.ProtocolVersion);
        Assert.Equal("1.2.3", r.ServiceVersion);
    }

    [Fact]
    public void List_returns_every_cable()
    {
        var r = Send(Make().D, """{"verb":"list"}""");
        Assert.True(r.Ok);
        Assert.Equal("CABLE", Assert.Single(r.Cables!).Name);
    }

    [Fact]
    public void Add_uses_defaults_and_given_format()
    {
        var (d, ops) = Make();
        var r = Send(d, """{"verb":"add","name":"Game","sampleRate":96000,"bitsPerSample":24}""");
        Assert.True(r.Ok, r.Error);
        var c = Assert.Single(r.Cables!);
        Assert.Equal(("Game", 96000, 24, 2, 2), (c.Name, c.SampleRate, c.BitsPerSample, c.Channels, c.SafetyFrames));
        Assert.Equal(2, ops.Cables.Count);
    }

    [Fact]
    public void Add_passes_reboot_and_warning_back()
    {
        var (d, ops) = Make();
        ops.Reboot = true;
        ops.Warning = "format not synced";
        var r = Send(d, """{"verb":"add","name":"Game"}""");
        Assert.True(r.Ok);
        Assert.True(r.NeedsReboot);
        Assert.Equal("format not synced", r.Warning);
    }

    [Theory]
    [InlineData("""{"verb":"add"}""")]                                  // no name
    [InlineData("""{"verb":"add","name":"  "}""")]
    [InlineData("""{"verb":"add","name":" lead"}""")]
    [InlineData("""{"verb":"add","name":"x","sampleRate":22050}""")]
    [InlineData("""{"verb":"add","name":"x","bitsPerSample":8}""")]
    [InlineData("""{"verb":"add","name":"x","channels":3}""")]
    [InlineData("""{"verb":"add","name":"x","safetyFrames":1}""")]
    [InlineData("""{"verb":"add","name":"x","safetyFrames":999999}""")]
    public void Add_rejects_invalid_values_without_touching_devices(string json)
    {
        var (d, ops) = Make();
        var r = Send(d, json);
        Assert.False(r.Ok);
        Assert.False(string.IsNullOrEmpty(r.Error));
        Assert.Empty(ops.Calls);
    }

    [Fact]
    public void Add_refuses_past_the_cable_cap()
    {
        var (d, ops) = Make(max: 2);
        Assert.True(Send(d, """{"verb":"add","name":"Two"}""").Ok);
        var r = Send(d, """{"verb":"add","name":"Three"}""");
        Assert.False(r.Ok);
        Assert.Contains("2 cables", r.Error);
        Assert.Equal(2, ops.Cables.Count);
    }

    [Fact]
    public void Set_merges_with_the_cables_current_config_looked_up_by_the_service()
    {
        var (d, ops) = Make();
        var r = Send(d, """{"verb":"set","cable":"cable","sampleRate":44100}""");
        Assert.True(r.Ok, r.Error);
        Assert.Equal(new CableConfig("CABLE", 44100, 16, 2, 2), ops.Cables[0].Config);
    }

    [Fact]
    public void Set_keeps_a_nondefault_margin_in_range_when_the_rate_changes()
    {
        var c = CableConfig.Default("A").WithFormat(192000, null, null, 90000);
        Assert.Equal(90000, c.SafetyFrames);
        Assert.Equal(22050, c.WithFormat(44100, null, null, null).SafetyFrames);   // clamped to 500 ms
    }

    [Theory]
    [InlineData("""{"verb":"set","cable":"CABLE"}""", "Nothing to change")]
    [InlineData("""{"verb":"set","cable":"CABLE","channels":5}""", "Channels")]
    [InlineData("""{"verb":"set","sampleRate":44100}""", "names no cable")]
    [InlineData("""{"verb":"set","cable":"Nope","sampleRate":44100}""", "No cable named")]
    public void Set_rejects_bad_requests(string json, string expected)
    {
        var (d, ops) = Make();
        var r = Send(d, json);
        Assert.False(r.Ok);
        Assert.Contains(expected, r.Error);
        Assert.Empty(ops.Calls);
    }

    [Fact]
    public void Rename_validates_the_new_name()
    {
        var (d, ops) = Make();
        Assert.False(Send(d, """{"verb":"rename","cable":"CABLE","name":""}""").Ok);
        Assert.True(Send(d, """{"verb":"rename","cable":"CABLE","name":"Music"}""").Ok);
        Assert.Equal("Music", ops.Cables[0].Config.Name);
    }

    [Fact]
    public void Device_verbs_act_on_the_instance_id_found_by_the_service()
    {
        var (d, ops) = Make();
        foreach (var verb in new[] { "restart", "disable", "enable", "remove" })
            Assert.True(Send(d, $$"""{"verb":"{{verb}}","cable":"cable"}""").Ok);
        Assert.Equal([@"restart ROOT\MEDIA\0000", @"enable ROOT\MEDIA\0000 False", @"enable ROOT\MEDIA\0000 True", @"remove ROOT\MEDIA\0000"], ops.Calls);
    }

    [Fact]
    public void Update_needs_a_version_and_passes_only_the_version()
    {
        var (d, ops) = Make();
        Assert.False(Send(d, """{"verb":"update"}""").Ok);
        Assert.False(Send(d, """{"verb":"update","version":"C:\\evil\\Install.ps1"}""").Ok);
        Assert.True(Send(d, """{"verb":"update","version":"v1.2.0"}""").Ok);
        Assert.Equal(["update 1.2.0.0"], ops.Calls);   // Updates.ParseVersion normalizes to 4 parts
    }

    [Theory]
    [InlineData("""{"verb":"install-driver","cable":"C:\\x.inf"}""")]   // driver verbs do not exist on the pipe
    [InlineData("""{"verb":"uninstall-driver"}""")]
    [InlineData("""{"verb":"LIST"}""")]                                 // verbs are exact
    [InlineData("""{"verb":"list","path":"C:\\x.inf"}""")]              // unknown fields are errors
    [InlineData("""{"verb":"add","name":"x","infPath":"C:\\x.inf"}""")]
    [InlineData("not json")]
    [InlineData("")]
    [InlineData("null")]
    [InlineData("""{"verb":"add","name":"x","sampleRate":"48000"}""")]  // wrong type
    public void Rejects_unknown_verbs_fields_and_garbage(string line)
    {
        var (d, ops) = Make();
        var r = Send(d, line);
        Assert.False(r.Ok);
        Assert.False(string.IsNullOrEmpty(r.Error));
        Assert.Empty(ops.Calls);
    }

    [Fact]
    public void Rejects_an_oversized_line()
    {
        var (d, ops) = Make();
        var r = Send(d, $$"""{"verb":"add","name":"{{new string('a', ServiceProtocol.MaxLineBytes)}}"}""");
        Assert.False(r.Ok);
        Assert.Contains("too long", r.Error);
        Assert.Empty(ops.Calls);
    }

    [Fact]
    public void An_unexpected_exception_becomes_an_error_response()
    {
        var d = new ServiceDispatcher(new ThrowingOps());
        var r = Send(d, """{"verb":"list"}""");
        Assert.False(r.Ok);
        Assert.Contains("boom", r.Error);
    }

    [Fact]
    public void Requests_and_responses_round_trip()
    {
        var req = new ServiceRequest("set") { Cable = "A", SampleRate = 96000 };
        Assert.Equal(req, ServiceProtocol.ParseRequest(ServiceProtocol.Serialize(req)));
        Assert.DoesNotContain("\n", ServiceProtocol.Serialize(req));
        var resp = new ServiceResponse(true) { Cables = [new CableDto("id", "A", 48000, 16, 2, 2, CableState.Disabled, 0)] };
        var back = ServiceProtocol.ParseResponse(ServiceProtocol.Serialize(resp));
        Assert.Equal(CableState.Disabled, back.Cables![0].State);
    }

    private sealed class ThrowingOps : ICableOps
    {
        public IReadOnlyList<CableInfo> List() => throw new InvalidOperationException("boom");
        public CableInfo Find(string n) => throw new NotImplementedException();
        public (CableInfo, OpResult) Add(CableConfig c) => throw new NotImplementedException();
        public OpResult Remove(string id) => throw new NotImplementedException();
        public OpResult Change(CableInfo c, CableConfig n) => throw new NotImplementedException();
        public OpResult Restart(string id) => throw new NotImplementedException();
        public OpResult SetEnabled(string id, bool on) => throw new NotImplementedException();
        public OpResult Update(Version v) => throw new NotImplementedException();
    }
}
