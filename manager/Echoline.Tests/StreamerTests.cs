using Echoline.Core.Mixer;

namespace Echoline.Tests;

/// <summary>The streamer window and the macro/MIDI windows bind to the same MixerModel as the page.</summary>
public class StreamerTests
{
    private static MixerModel Make(FakeEngine e) => new(e, new NoLevels(), () => { }, work => work());

    [Fact]
    public async Task The_compact_view_gets_labels_faders_mutes_and_gain_changes()
    {
        var e = new FakeEngine();
        e.Values["Strip[0].Gain"] = -12;
        e.Values["Strip[0].Mute"] = 1;
        e.Labels["Strip[0]"] = "Mic";
        e.Labels["Bus[5]"] = "Stream";
        using var m = Make(e);
        await m.StartAsync();
        Assert.True(m.IsRunning);
        Assert.Equal(8, m.Strips.Count);
        Assert.Equal(8, m.Buses.Count);
        Assert.Equal(("Mic", true, -12), (m.Strips[0].Label, m.Strips[0].Mute!.On, m.Strips[0].Gain.Value));
        Assert.Equal(("Stream", 0), (m.Buses[5].Label, m.Buses[5].Gain.Value));
        Assert.NotNull(m.Strips[0].Level);
        Assert.NotNull(m.Buses[5].Level);

        m.Strips[1].Gain.Value = -6;
        m.Buses[5].Mute!.On = true;
        var end = DateTime.UtcNow + TimeSpan.FromSeconds(5);
        while (e.Values.GetValueOrDefault("Strip[1].Gain") != -6 || e.Values.GetValueOrDefault("Bus[5].Mute") != 1)
        {
            Assert.True(DateTime.UtcNow < end, "timed out");
            Thread.Sleep(5);
        }

        // Another program changes the strip and bus labels; the next refresh updates the view.
        e.Labels["Strip[0]"] = "Booth";
        e.Labels["Bus[5]"] = "Live";
        await m.RefreshAsync();
        Assert.Equal(("Booth", "Live"), (m.Strips[0].Label, m.Buses[5].Label));
    }

    [Fact]
    public async Task Macro_scripts_run_through_the_model_and_stop_when_released()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        await m.RunMacroAsync("Strip[0].Gain=-9; Wait(20); Strip[0].Gain+=3;", CancellationToken.None);
        Assert.Equal(-6, e.Values["Strip[0].Gain"]);
        Assert.Equal(-6, m.Strips[0].Gain.Value);

        using var cancel = new CancellationTokenSource(40);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            m.RunMacroAsync("Wait(2000); Strip[0].Gain=5;", cancel.Token));
        Assert.Equal(-6, m.Strips[0].Gain.Value);
        Assert.NotEqual(5, e.Values["Strip[0].Gain"]);
    }

    [Fact]
    public void Midi_targets_cover_every_strip_and_bus_gain_and_mute()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        var map = new MidiMap(m);
        var targets = map.Targets.ToHashSet();
        Assert.Equal(32, targets.Count);
        foreach (var channel in m.Channels)
        {
            Assert.Contains(channel.Gain.Name, targets);
            Assert.Contains(channel.Mute!.Name, targets);
        }
    }
}
