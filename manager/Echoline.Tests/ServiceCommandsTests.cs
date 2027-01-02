using Echoline.Cli;
using Echoline.Core;
using Echoline.Core.Service;

namespace Echoline.Tests;

public class ServiceCommandsTests
{
    private static Command P(params string[] a) => CommandLine.Parse(a);

    [Fact]
    public void Via_service_is_a_flag_anywhere_on_the_line()
    {
        Assert.Equal(new Command(Verb.Add, "Game", Rate: 96000, ViaService: true), P("--via-service", "add", "Game", "--rate", "96000"));
        Assert.Equal(new Command(Verb.Remove, "Game", ViaService: true), P("remove", "Game", "--VIA-SERVICE"));
        Assert.False(P("list").ViaService);
    }

    [Theory]
    [InlineData("install-driver", "x.inf", "--via-service")]
    [InlineData("uninstall-driver", "--via-service")]
    [InlineData("status", "A", "--via-service")]
    [InlineData("service", "--via-service")]
    public void Driver_and_local_commands_do_not_go_through_the_service(params string[] a) =>
        Assert.Throws<ArgumentException>(() => CommandLine.Parse(a));

    [Fact]
    public void Requests_carry_only_what_the_user_gave()
    {
        Assert.Equal(new ServiceRequest("add") { Name = "Game", SampleRate = 96000, SafetyFrames = 96 },
                     ServiceCommands.ToRequest(P("add", "Game", "--rate", "96000", "--safety", "96")));
        Assert.Equal(new ServiceRequest("set") { Cable = "Game", Channels = 6 }, ServiceCommands.ToRequest(P("set", "Game", "--ch", "6")));
        Assert.Equal(new ServiceRequest("rename") { Cable = "A", Name = "B" }, ServiceCommands.ToRequest(P("rename", "A", "B")));
        Assert.Equal(new ServiceRequest("remove") { Cable = "A" }, ServiceCommands.ToRequest(P("rm", "A")));
        Assert.Equal(new ServiceRequest("restart") { Cable = "A" }, ServiceCommands.ToRequest(P("restart", "A")));
        Assert.Equal(new ServiceRequest("list"), ServiceCommands.ToRequest(P("list")));
    }

    [Theory]
    [InlineData(Verb.Add, true)]
    [InlineData(Verb.Remove, true)]
    [InlineData(Verb.Rename, true)]
    [InlineData(Verb.Set, true)]
    [InlineData(Verb.Restart, true)]
    [InlineData(Verb.List, false)]
    [InlineData(Verb.Status, false)]
    [InlineData(Verb.InstallDriver, false)]
    [InlineData(Verb.UninstallDriver, false)]
    [InlineData(Verb.Service, false)]
    public void Only_cable_changes_go_to_the_service(Verb v, bool changes) => Assert.Equal(changes, ServiceCommands.Changes(v));

    private static (int Rc, string Out, string Err) Run(Command cmd, Func<ServiceRequest, ServiceResponse> send)
    {
        var o = new StringWriter();
        var e = new StringWriter();
        int rc = ServiceCommands.Run(cmd, send, o, e, list => o.WriteLine("LIST " + string.Join(",", list.Select(c => c.Config.Name))));
        return (rc, o.ToString(), e.ToString());
    }

    [Fact]
    public void Add_prints_the_new_cable()
    {
        var (rc, output, _) = Run(P("add", "Game"), _ => new ServiceResponse(true)
        {
            Cables = [new CableDto(@"ROOT\MEDIA\0001", "Game", 48000, 16, 2, 2, CableState.Running, 0)],
        });
        Assert.Equal(0, rc);
        Assert.Contains(@"Added 'Game' (ROOT\MEDIA\0001), Running.", output);
        Assert.Contains("\"Input (Game)\"", output);
    }

    [Fact]
    public void Warning_and_reboot_come_through_with_exit_code_3()
    {
        var (rc, output, _) = Run(P("set", "Game", "--rate", "44100"), _ => new ServiceResponse(true) { NeedsReboot = true, Warning = "w" });
        Assert.Equal(3, rc);
        Assert.Contains("warning: w", output);
        Assert.Contains("reboot", output);
    }

    [Fact]
    public void A_refusal_is_exit_code_1_with_the_services_message()
    {
        var (rc, output, err) = Run(P("remove", "Nope"), _ => ServiceResponse.Fail("No cable named 'Nope'."));
        Assert.Equal(1, rc);
        Assert.Equal("", output);
        Assert.Contains("No cable named 'Nope'.", err);
    }

    [Fact]
    public void Service_not_running_explains_what_to_do()
    {
        var (rc, _, err) = Run(P("restart", "A"), _ => throw new ServiceClient.UnavailableException("The Echoline service is not running."));
        Assert.Equal(1, rc);
        Assert.Contains("not running", err);
        Assert.Contains("Administrator", err);
    }

    [Fact]
    public void List_through_the_service_uses_the_normal_table()
    {
        var (rc, output, _) = Run(P("list", "--via-service"), _ => new ServiceResponse(true)
        {
            Cables = [new CableDto("a", "A", 48000, 16, 2, 2, CableState.Running, 0), new CableDto("b", "B", 48000, 16, 2, 2, CableState.Disabled, 0)],
        });
        Assert.Equal(0, rc);
        Assert.Contains("LIST A,B", output);
    }

    [Fact]
    public async Task Real_round_trip_over_a_pipe_to_a_dispatcher()
    {
        // The CLI path end to end, minus Windows devices: parse -> request -> pipe -> dispatcher -> response -> output.
        string name = "EcholineTest-" + Guid.NewGuid().ToString("N");
        var ops = new FakeOps();
        var dispatcher = new ServiceDispatcher(ops);
        using var stop = new CancellationTokenSource();
        var server = new PipeServer(name, dispatcher.Handle, security: PipeServerTests.TestSecurity()).RunAsync(stop.Token);
        try
        {
            var (rc, output, err) = Run(P("add", "Game", "--rate", "96000"), r => ServiceClient.Send(r, TimeSpan.FromSeconds(10), name));
            Assert.True(rc == 0, err);
            Assert.Contains("Added 'Game'", output);
            Assert.Equal(96000, ops.Added!.SampleRate);
        }
        finally { stop.Cancel(); await server.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    private sealed class FakeOps : ICableOps
    {
        public CableConfig? Added;
        public IReadOnlyList<CableInfo> List() => [];
        public CableInfo Find(string n) => throw new CableException("none");
        public (CableInfo, OpResult) Add(CableConfig c) { Added = c; return (new CableInfo(@"ROOT\MEDIA\0009", c, CableState.Running, 0), new OpResult(false)); }
        public OpResult Remove(string id) => throw new NotImplementedException();
        public OpResult Change(CableInfo c, CableConfig n) => throw new NotImplementedException();
        public OpResult Restart(string id) => throw new NotImplementedException();
        public OpResult SetEnabled(string id, bool on) => throw new NotImplementedException();
        public OpResult Update(Version v) => throw new NotImplementedException();
    }
}
