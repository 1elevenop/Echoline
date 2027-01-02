using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MidiMapTests
{
    [Fact]
    public void Talk_is_released_on_disconnect_and_cc_is_scoped_to_input_and_channel()
    {
        var fake = new PreviewEngine();
        using var model = new MixerModel(fake, fake, () => {}, work => work());
        var mic = model.Strips[0];
        var map = new MidiMap(model);
        var talk = MidiMap.Learn(0, 0x7f4091, mic.Mute.Name, MidiMode.Talk, Feedback.F)!;
        map.Assign(talk);
        mic.Mute.On = true;
        map.Receive(1, talk.Message(90));
        Assert.True(mic.Mute.On);
        map.Receive(0, talk.Message(90));
        Assert.False(mic.Mute.On);
        map.Receive(0, 0x404081);
        Assert.True(mic.Mute.On);
        map.Receive(0, talk.Message(90));
        map.Disconnect();
        Assert.True(mic.Mute.On);
        Assert.Throws<EngineException>(() => map.Assign(talk with { Target = "Option.RemoteGainLimit" }));
        Assert.Null(MidiMap.Learn(0, 0x1234f0, "invalid", MidiMode.Hold, Feedback.None));
    }

    [Fact]
    public void Maps_round_trip_and_feedback_only_follows_changes()
    {
        var fake = new PreviewEngine();
        using var model = new MixerModel(fake, fake, () => {}, work => work());
        var m = new MidiMap(model);
        var gain = model.Buses[7].Gain;
        var knob = MidiMap.Learn(1, 0x4009bf, gain.Name, MidiMode.Pickup, Feedback.FF)!;
        m.Assign(knob);
        string path = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString() + ".json");
        try
        {
            m.Save(path);
            m.Remove(knob);
            m.Load(path);
            Assert.Equal(knob, Assert.Single(m.Rows));
            var sent = new List<int>();
            m.Send += sent.Add;
            m.UpdateLights();
            m.UpdateLights();
            Assert.Equal(knob.Message(127), Assert.Single(sent));
            m.Receive(1, knob.Message(0));
            Assert.Equal(0, gain.Value);
            m.Receive(1, knob.Message(127));
            m.Receive(1, knob.Message(0));
            Assert.Equal(-60, gain.Value);
            m.UpdateLights();
            Assert.Equal(knob.Message(0), sent.Last());
            File.WriteAllText(path, "[null]");
            Assert.Throws<EngineException>(() => m.Load(path));
            Assert.Equal(knob, Assert.Single(m.Rows));
        }
        finally { File.Delete(path); }
    }
}
