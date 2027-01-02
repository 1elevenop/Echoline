using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using Echoline.Cli;
using Echoline.Core.Service;

namespace Echoline.Tests;

public class PipeServerTests
{
    private static string UniqueName() => "EcholineTest-" + Guid.NewGuid().ToString("N");

    /// <summary>
    /// The service's ACL plus the running user. Creating more than one instance of a pipe name needs
    /// FILE_CREATE_PIPE_INSTANCE on the existing pipe; the real service runs as SYSTEM and has it,
    /// but a non-elevated test process has only the Interactive read/write rights.
    /// </summary>
    internal static PipeSecurity TestSecurity()
    {
        var security = PipeServer.BuildSecurity();
        using var me = WindowsIdentity.GetCurrent();
        security.AddAccessRule(new PipeAccessRule(me.User!, PipeAccessRights.FullControl, AccessControlType.Allow));
        return security;
    }

    private static (Task Run, CancellationTokenSource Stop) Serve(string name, Func<string, string> handle, TimeSpan? readTimeout = null, List<string>? log = null)
    {
        var stop = new CancellationTokenSource();
        var server = new PipeServer(name, handle, readTimeout, msg => { lock (log ?? []) log?.Add(msg); }, TestSecurity());
        return (server.RunAsync(stop.Token), stop);
    }

    private static string Echo(string line) =>
        ServiceProtocol.Serialize(new ServiceResponse(true) { Warning = "got " + ServiceProtocol.ParseRequest(line).Verb });

    [Fact]
    public async Task Client_and_server_round_trip()
    {
        string name = UniqueName();
        var log = new List<string>();
        var (run, stop) = Serve(name, Echo, log: log);
        try
        {
            for (int i = 0; i < 3; i++)   // the instance is recreated after each connection
            {
                var r = ServiceClient.Send(new ServiceRequest("list"), TimeSpan.FromSeconds(10), name);
                Assert.True(r.Ok);
                Assert.Equal("got list", r.Warning);
            }
            lock (log) Assert.Contains(log, l => l.Contains(Environment.UserName + " (pid ", StringComparison.OrdinalIgnoreCase));   // who asked
        }
        finally { stop.Cancel(); await run.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    [Fact]
    public async Task Several_clients_at_once_are_all_answered()
    {
        string name = UniqueName();
        var (run, stop) = Serve(name, line => { Thread.Sleep(50); return Echo(line); });
        try
        {
            var replies = Enumerable.Range(0, 10)
                .Select(_ => Task.Run(() => ServiceClient.Send(new ServiceRequest("list"), TimeSpan.FromSeconds(20), name)))
                .ToArray();
            Assert.All(await Task.WhenAll(replies), r => Assert.True(r.Ok));
        }
        finally { stop.Cancel(); await run.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    [Fact]
    public async Task A_second_server_cannot_take_the_name()
    {
        string name = UniqueName();
        var (run, stop) = Serve(name, Echo);
        try
        {
            var squatter = new PipeServer(name, Echo, security: TestSecurity()).RunAsync(CancellationToken.None);
            Assert.True(squatter.IsFaulted);
        }
        finally { stop.Cancel(); await run.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    [Fact]
    public async Task A_silent_client_is_dropped_and_others_still_served()
    {
        string name = UniqueName();
        var log = new List<string>();
        var (run, stop) = Serve(name, Echo, TimeSpan.FromMilliseconds(300), log);
        try
        {
            using var silent = new NamedPipeClientStream(".", name, PipeDirection.InOut);
            silent.Connect(5000);
            Assert.True(ServiceClient.Send(new ServiceRequest("list"), TimeSpan.FromSeconds(10), name).Ok);
            // The silent client gets end-of-stream once the server drops it.
            var buf = new byte[16];
            Assert.Equal(0, await silent.ReadAsync(buf).AsTask().WaitAsync(TimeSpan.FromSeconds(5)));
            lock (log) Assert.Contains(log, l => l.Contains("no request"));
        }
        finally { stop.Cancel(); await run.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    [Fact]
    public async Task An_oversized_request_gets_an_error_not_the_handler()
    {
        string name = UniqueName();
        bool called = false;
        var (run, stop) = Serve(name, l => { called = true; return Echo(l); });
        try
        {
            using var c = new NamedPipeClientStream(".", name, PipeDirection.InOut);
            c.Connect(5000);
            byte[] big = Encoding.UTF8.GetBytes(new string('x', ServiceProtocol.MaxLineBytes + 10) + "\n");
            try { await c.WriteAsync(big); } catch (IOException) { }   // the server may stop reading early
            string? line = await PipeServer.ReadLineAsync(c, ServiceProtocol.MaxLineBytes, new CancellationTokenSource(5000).Token);
            Assert.NotNull(line);
            Assert.False(ServiceProtocol.ParseResponse(line!).Ok);
            Assert.False(called);
        }
        finally { stop.Cancel(); await run.WaitAsync(TimeSpan.FromSeconds(5)); }
    }

    [Fact]
    public void No_server_means_unavailable()
    {
        var e = Assert.Throws<ServiceClient.UnavailableException>(() =>
            ServiceClient.Send(new ServiceRequest("list"), TimeSpan.FromSeconds(2), UniqueName()));
        Assert.Contains("not running", e.Message);
    }

    [Fact]
    public async Task Stopping_ends_the_server()
    {
        var (run, stop) = Serve(UniqueName(), Echo);
        stop.Cancel();
        await run.WaitAsync(TimeSpan.FromSeconds(5));
    }

    [Fact]
    public void Pipe_acl_allows_system_admins_and_interactive_and_denies_network()
    {
        var rules = PipeServer.BuildSecurity().GetAccessRules(true, false, typeof(SecurityIdentifier)).Cast<PipeAccessRule>()
            .ToDictionary(r => ((SecurityIdentifier)r.IdentityReference).IsWellKnown(WellKnownSidType.LocalSystemSid) ? "system"
                             : ((SecurityIdentifier)r.IdentityReference).IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) ? "admins"
                             : ((SecurityIdentifier)r.IdentityReference).IsWellKnown(WellKnownSidType.InteractiveSid) ? "interactive"
                             : ((SecurityIdentifier)r.IdentityReference).IsWellKnown(WellKnownSidType.NetworkSid) ? "network" : r.IdentityReference.Value);
        Assert.Equal(["admins", "interactive", "network", "system"], rules.Keys.Order());
        Assert.Equal(AccessControlType.Allow, rules["system"].AccessControlType);
        Assert.Equal(PipeAccessRights.FullControl, rules["admins"].PipeAccessRights);
        Assert.Equal(AccessControlType.Allow, rules["interactive"].AccessControlType);
        Assert.False(rules["interactive"].PipeAccessRights.HasFlag(PipeAccessRights.ChangePermissions));
        Assert.False(rules["interactive"].PipeAccessRights.HasFlag(PipeAccessRights.TakeOwnership));
        Assert.Equal(AccessControlType.Deny, rules["network"].AccessControlType);
    }

    [Theory]
    [InlineData(new[] { "service" }, false)]
    [InlineData(new[] { "service", "--console" }, true)]
    [InlineData(new[] { "SERVICE", "--CONSOLE" }, true)]
    public void Service_verb_parses(string[] args, bool console)
    {
        var c = CommandLine.Parse(args);
        Assert.Equal(Verb.Service, c.Verb);
        Assert.Equal(console, c.Console);
    }

    [Theory]
    [InlineData("service", "x")]
    [InlineData("service", "--console", "x")]
    public void Service_verb_rejects_extra_args(params string[] args) =>
        Assert.Throws<ArgumentException>(() => CommandLine.Parse(args));
}
