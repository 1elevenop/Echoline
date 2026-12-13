using Echoline.Core;
using Echoline.Core.Service;

namespace Echoline.Tests;

public class CableChangesTests
{
    private static readonly CableInfo Cable = new(@"ROOT\MEDIA\0001", new CableConfig("Game", 48000, 16, 2, 2), CableState.Running, 0);

    private static (ViaServiceChanges C, List<ServiceRequest> Sent) Make(ServiceResponse? reply = null)
    {
        var sent = new List<ServiceRequest>();
        return (new ViaServiceChanges(r => { sent.Add(r); return reply ?? new ServiceResponse(true); }), sent);
    }

    [Fact]
    public void Add_sends_the_whole_config()
    {
        var (c, sent) = Make();
        c.Add(new CableConfig("New", 96000, 24, 6, 97));
        Assert.Equal(new ServiceRequest("add") { Name = "New", SampleRate = 96000, BitsPerSample = 24, Channels = 6, SafetyFrames = 97 }, Assert.Single(sent));
    }

    [Fact]
    public void Change_is_one_set_by_instance_id_with_name_and_format()
    {
        var (c, sent) = Make();
        c.Change(Cable, new CableConfig("Music", 44100, 32, 2, 50));
        Assert.Equal(new ServiceRequest("set") { Cable = @"ROOT\MEDIA\0001", Name = "Music", SampleRate = 44100, BitsPerSample = 32, Channels = 2, SafetyFrames = 50 },
                     Assert.Single(sent));
    }

    [Fact]
    public void Device_actions_use_the_instance_id()
    {
        var (c, sent) = Make();
        c.Restart("id1");
        c.SetEnabled("id1", false);
        c.SetEnabled("id1", true);
        c.Remove("id1");
        Assert.Equal(["restart", "disable", "enable", "remove"], sent.Select(r => r.Verb));
        Assert.All(sent, r => Assert.Equal("id1", r.Cable));
    }

    [Fact]
    public void Reboot_and_warning_come_back()
    {
        var (c, _) = Make(new ServiceResponse(true) { NeedsReboot = true, Warning = "w" });
        Assert.Equal(new OpResult(true, "w"), c.Restart("id1"));
    }

    [Fact]
    public void A_refusal_is_a_CableException_with_the_services_message()
    {
        var (c, _) = Make(ServiceResponse.Fail("A cable named 'Game' already exists."));
        Assert.Equal("A cable named 'Game' already exists.", Assert.Throws<CableException>(() => c.Add(Cable.Config)).Message);
    }

    [Fact]
    public void Service_not_running_is_a_CableException_that_says_what_to_do()
    {
        var c = new ViaServiceChanges(_ => throw new ServiceClient.UnavailableException("The Echoline service is not running."));
        var e = Assert.Throws<CableException>(() => c.Remove("id1"));
        Assert.Contains("not running", e.Message);
        Assert.Contains("Services", e.Message);
    }

    [Fact]
    public void For_with_force_always_uses_the_service() => Assert.True(CableChanges.For(forceService: true).ViaService);

    // --- the service side of a combined rename + format change
    private sealed class OneCable : ICableOps
    {
        public CableInfo Info = Cable;
        public int Changes;
        public IReadOnlyList<CableInfo> List() => [Info];
        public CableInfo Find(string n) => n == Info.InstanceId ? Info : throw new CableException("No cable named '" + n + "'.");
        public (CableInfo, OpResult) Add(CableConfig c) => throw new NotImplementedException();
        public OpResult Remove(string id) => throw new NotImplementedException();
        public OpResult Change(CableInfo c, CableConfig n) { Changes++; Info = c with { Config = n }; return new(false); }
        public OpResult Restart(string id) => throw new NotImplementedException();
        public OpResult SetEnabled(string id, bool on) => throw new NotImplementedException();
        public OpResult Update(Version v) => throw new NotImplementedException();
    }

    [Fact]
    public void Gui_change_through_a_real_dispatcher_renames_and_reformats_in_one_change()
    {
        var ops = new OneCable();
        var d = new ServiceDispatcher(ops);
        var c = new ViaServiceChanges(r => ServiceProtocol.ParseResponse(d.Handle(ServiceProtocol.Serialize(r))));
        c.Change(ops.Info, new CableConfig("Music", 96000, 24, 2, 4));
        Assert.Equal(1, ops.Changes);
        Assert.Equal(new CableConfig("Music", 96000, 24, 2, 4), ops.Info.Config);
    }

    [Fact]
    public void Set_with_only_a_name_renames()
    {
        var ops = new OneCable();
        var r = new ServiceDispatcher(ops).Handle(new ServiceRequest("set") { Cable = Cable.InstanceId, Name = "Music" });
        Assert.True(r.Ok, r.Error);
        Assert.Equal(Cable.Config with { Name = "Music" }, ops.Info.Config);
    }

    [Fact]
    public void Set_with_a_bad_name_is_refused_before_any_change()
    {
        var ops = new OneCable();
        var r = new ServiceDispatcher(ops).Handle(new ServiceRequest("set") { Cable = Cable.InstanceId, Name = " x", SampleRate = 96000 });
        Assert.False(r.Ok);
        Assert.Equal(0, ops.Changes);
    }
}
