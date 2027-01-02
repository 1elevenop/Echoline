using System.Diagnostics;
using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MixerScriptTests
{
    [Fact]
    public void Wait_and_fades_take_their_time_and_end_exactly()
    {
        var e = new FakeEngine();
        var watch = Stopwatch.StartNew();
        MixerScript.Run(e, "Strip[0].Gain=-30; Wait(120); Strip[0].FadeTo(-6,220);");
        watch.Stop();
        Assert.Equal(-6, e.Values["Strip[0].Gain"]);
        Assert.InRange(watch.ElapsedMilliseconds, 320, 4000);
        var fade = e.Writes.Where(w => w.Name == "Strip[0].Gain").Select(w => w.Value).ToList();
        Assert.Equal(-30, fade[0]);
        Assert.Equal(-6, fade[^1]);
        Assert.True(fade.Count >= 4, $"{fade.Count} writes");
        Assert.True(fade.Zip(fade.Skip(1)).All(p => p.Second >= p.First), "fade must not go backwards");
        Assert.All(fade, v => Assert.InRange(v, -30, -6));
    }

    [Fact]
    public void FadeBy_is_relative_and_zero_length_fades_are_immediate()
    {
        var e = new FakeEngine();
        var watch = Stopwatch.StartNew();
        MixerScript.Run(e, "Strip[1].Gain=-20; Strip[1].FadeBy(5,60); Bus[0].Gain=-15; Bus[0].FadeTo(-4,0);");
        watch.Stop();
        Assert.Equal(-15, e.Values["Strip[1].Gain"]);
        Assert.Equal(-4, e.Values["Bus[0].Gain"]);
        Assert.InRange(watch.ElapsedMilliseconds, 50, 3000);
        // A fade past the range is refused before anything is written.
        var thrown = Assert.Throws<EngineException>(() => MixerScript.Run(e, "Strip[1].FadeBy(30,0);"));
        Assert.Contains("between -60 and +12", thrown.Message);
        Assert.Equal(-15, e.Values["Strip[1].Gain"]);
    }

    [Fact]
    public void Scripts_are_checked_before_they_touch_the_engine()
    {
        var e = new FakeEngine();
        foreach (string script in new[]
                 {
                     "", "Strip[0].Gain", "Strip[0].Mute++", "Strip[0].Gain=NaN;", "Wait(-1);", "Wait(3600001);",
                     "Wait(3600000); Wait(1);", "Load(65);",
                 })
        {
            Assert.Throws<EngineException>(() => MixerScript.Run(e, script));
        }
        Assert.Empty(e.Values);
        Assert.Throws<EngineException>(() => MixerScript.Run(e, "Strip[0].Gain=1; Load(0);"));
        Assert.Empty(e.Values);
        MixerScript.Validate("Strip[0].Gain=-10; Wait(3600000); Strip[0].Gain+=2; Strip[0].Gain-=1; Restart();");
    }

    [Fact]
    public void Script_scene_steps_use_the_bank_and_restart_goes_to_the_engine()
    {
        var e = new FakeEngine();
        e.Values["Strip[0].Gain"] = -9;
        string dir = Path.Combine(Path.GetTempPath(), "echoline-script-" + Guid.NewGuid().ToString("N"));
        try
        {
            var bank = new SceneBank(dir);
            MixerScript.Run(e, "Save(3); Strip[0].Gain=2; Restart(); Load(3);", bank);
            Assert.Equal(-9, e.Values["Strip[0].Gain"]);
            Assert.Equal("Mix 3", bank[2]!.Name);
            Assert.Equal(-9, (double)bank[2]!.Mix["params"]!["Strip[0].Gain"]!);
            Assert.Contains("restart audio", e.Log);
            Assert.Throws<EngineException>(() => MixerScript.Run(e, "Load(64);", bank));
            Assert.Equal(-9, e.Values["Strip[0].Gain"]);
        }
        finally { if (Directory.Exists(dir)) Directory.Delete(dir, true); }
    }

    [Fact]
    public async Task Cancelling_stops_a_wait_or_fade_quickly()
    {
        var e = new FakeEngine();
        using var wait = new CancellationTokenSource(TimeSpan.FromMilliseconds(60));
        var watch = Stopwatch.StartNew();
        Assert.ThrowsAny<OperationCanceledException>(() => MixerScript.Run(e, "Strip[0].Gain=-5; Wait(5000);", stop: wait.Token));
        Assert.InRange(watch.ElapsedMilliseconds, 40, 2000);
        Assert.Equal(-5, e.Values["Strip[0].Gain"]);

        var fade = new FakeEngine();
        using var cancel = new CancellationTokenSource();
        var canceller = Task.Run(async () => { await Task.Delay(80); cancel.Cancel(); });
        watch.Restart();
        Assert.ThrowsAny<OperationCanceledException>(() =>
            MixerScript.Run(fade, "Strip[0].Gain=0; Strip[0].FadeTo(-40,60000);", stop: cancel.Token));
        watch.Stop();
        await canceller;
        Assert.InRange(watch.ElapsedMilliseconds, 50, 2000);
        Assert.InRange(fade.Values["Strip[0].Gain"], -39.0, 0.0);
    }
}
