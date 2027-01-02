using System.Text.Json;
using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MidiMapTests
{
    private static MixerModel MakeModel(out PreviewEngine fake)
    {
        fake = new PreviewEngine();
        return new MixerModel(fake, fake, () => { }, work => work());
    }

    private static int Cc(int channel, int number) => 0xb0 | channel | (number << 8);
    private static int Note(int channel, int number) => 0x90 | channel | (number << 8);

    [Fact]
    public void Talk_is_released_on_disconnect_and_cc_is_scoped_to_input_and_channel()
    {
        var fake = new PreviewEngine();
        using var model = new MixerModel(fake, fake, () => { }, work => work());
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
        using var model = new MixerModel(fake, fake, () => { }, work => work());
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

    [Fact]
    public void Continuous_modes_scale_pick_up_and_step_the_gain()
    {
        using var model = MakeModel(out _);
        var map = new MidiMap(model);
        var gain = model.Strips[0].Gain;

        var absolute = MidiMap.Learn(0, Cc(3, 10), gain.Name, MidiMode.Absolute, Feedback.F)!;
        map.Assign(absolute);
        map.Receive(0, absolute.Message(0));
        Assert.Equal(-60, gain.Value);
        map.Receive(0, absolute.Message(64));
        Assert.Equal(-29.8, gain.Value, 3);
        map.Receive(0, absolute.Message(127));
        Assert.Equal(0, gain.Value);

        var relative = MidiMap.Learn(0, Cc(3, 11), gain.Name, MidiMode.Relative, Feedback.None)!;
        map.Assign(relative);
        gain.Value = -30;
        map.Receive(0, relative.Message(1)); // +1 step of 0.5 dB
        Assert.Equal(-29.5, gain.Value, 3);
        map.Receive(0, relative.Message(127)); // -1 step
        Assert.Equal(-30.0, gain.Value, 3);
        map.Receive(0, relative.Message(64)); // centre: ignored
        Assert.Equal(-30.0, gain.Value, 3);
        gain.Value = -59.8;
        map.Receive(0, relative.Message(127));
        Assert.Equal(-60, gain.Value);
        gain.Value = 0;
        map.Receive(0, relative.Message(1));
        Assert.Equal(0, gain.Value);

        var pickup = MidiMap.Learn(0, Cc(3, 12), gain.Name, MidiMode.Pickup, Feedback.None)!;
        map.Assign(pickup);
        gain.Value = -30; // 64 on the 0..127 scale
        map.Receive(0, pickup.Message(20)); // far below: ignored
        Assert.Equal(-30, gain.Value);
        map.Receive(0, pickup.Message(60)); // still on the same side: ignored
        Assert.Equal(-30, gain.Value);
        map.Receive(0, pickup.Message(70)); // crossed the value: it follows now
        Assert.Equal(-26.9, gain.Value, 3);
    }

    [Fact]
    public void Switch_hold_and_talk_follow_note_on_and_off()
    {
        using var model = MakeModel(out _);
        var map = new MidiMap(model);
        var toggle = model.Strips[1].Mute;
        var holdMute = model.Buses[0].Mute;
        var talk = model.Strips[2].Mute;

        var sw = MidiMap.Learn(1, Note(0, 60), toggle.Name, MidiMode.Switch, Feedback.None)!;
        var ho = MidiMap.Learn(1, Note(0, 61), holdMute.Name, MidiMode.Hold, Feedback.None)!;
        var tk = MidiMap.Learn(1, Note(0, 62), talk.Name, MidiMode.Talk, Feedback.None)!;
        map.Assign(sw);
        map.Assign(ho);
        map.Assign(tk);

        toggle.On = false;
        map.Receive(1, sw.Message(127));
        Assert.True(toggle.On);
        map.Receive(1, sw.Message(127)); // still held: ignored
        Assert.True(toggle.On);
        map.Receive(1, 0x80 | 0 | (60 << 8));
        Assert.True(toggle.On);
        map.Receive(1, sw.Message(127));
        Assert.False(toggle.On);
        map.Receive(1, sw.Message(0));
        // Another channel or input never touches it.
        map.Receive(0, sw.Message(127));
        map.Receive(1, (0x90 | 1 | (60 << 8) | (127 << 16)));
        Assert.False(toggle.On);

        holdMute.On = false;
        map.Receive(1, ho.Message(127));
        Assert.True(holdMute.On);
        map.Receive(1, ho.Message(127));
        map.Receive(1, ho.Message(0));
        Assert.False(holdMute.On);

        talk.On = false;
        map.Receive(1, tk.Message(127));
        Assert.False(talk.On);
        map.Receive(1, tk.Message(0));
        Assert.True(talk.On);
        map.Receive(1, tk.Message(127));
        Assert.False(talk.On);

        // Removing a held talk button releases it.
        map.Remove(tk);
        Assert.True(talk.On);
    }

    [Fact]
    public void Two_inputs_and_rebinding_keep_rows_and_lights_apart()
    {
        using var model = MakeModel(out _);
        var map = new MidiMap(model);
        var first = model.Strips[0].Gain;
        var second = model.Strips[1].Gain;
        var a = MidiMap.Learn(0, Cc(0, 20), first.Name, MidiMode.Absolute, Feedback.F)!;
        var b = MidiMap.Learn(1, Cc(15, 20), second.Name, MidiMode.Absolute, Feedback.FF)!;
        map.Assign(a);
        map.Assign(b);
        map.Receive(0, a.Message(127));
        Assert.Equal(0, first.Value);
        Assert.Equal(0, second.Value);
        map.Receive(1, b.Message(0));
        Assert.Equal(0, first.Value);
        Assert.Equal(-60, second.Value);
        map.Receive(0, (0xb0 | 1 | (20 << 8) | (127 << 16))); // right input, other channel
        Assert.Equal(0, first.Value);

        var sent = new List<int>();
        map.Send += sent.Add;
        map.UpdateLights();
        Assert.Equal(2, sent.Count);
        int before = sent.Count;
        map.UpdateLights(refresh: true); // only FF is repeated
        Assert.Equal(before + 1, sent.Count);
        Assert.Equal(b.Message(0), sent[^1]);
        first.Value = -6;
        second.Value = -30;
        map.UpdateLights();
        Assert.Equal(a.Message(114), sent[^2]);

        // A second binding on the same control takes its place.
        var rebind = MidiMap.Learn(0, Cc(0, 20), model.Strips[0].Mute.Name, MidiMode.Switch, Feedback.None)!;
        map.Assign(rebind);
        Assert.Equal(2, map.Rows.Count);
        Assert.DoesNotContain(a, map.Rows);
        model.Strips[0].Mute.On = false;
        map.Receive(0, rebind.Message(127));
        Assert.True(model.Strips[0].Mute.On);
        Assert.Equal(-6, first.Value);
    }

    [Fact]
    public void Map_files_check_every_row_before_replacing_the_map()
    {
        using var model = MakeModel(out _);
        var map = new MidiMap(model);
        var gain = model.Strips[0].Gain;
        var knob = MidiMap.Learn(0, Cc(0, 10), gain.Name, MidiMode.Absolute, Feedback.F)!;
        map.Assign(knob);
        string path = Path.Combine(Path.GetTempPath(), "echoline-midi-" + Guid.NewGuid().ToString("N") + ".json");
        try
        {
            foreach (var bad in new[]
                     {
                         knob with { Input = 2 }, knob with { Channel = 16 }, knob with { Number = 128 },
                         knob with { Target = "Strip[0].Mute" }, knob with { Target = "Option.RemoteGainLimit" },
                         knob with { Mode = MidiMode.Talk }, knob with { Mode = (MidiMode)99 },
                         knob with { Feedback = (Feedback)9 },
                         MidiMap.Learn(0, Note(0, 60), gain.Name, MidiMode.Absolute, Feedback.F)!,
                         MidiMap.Learn(0, Cc(1, 11), model.Strips[0].Mute.Name, MidiMode.Absolute, Feedback.F)!,
                     })
            {
                File.WriteAllText(path, JsonSerializer.Serialize(new[] { bad }));
                Assert.Throws<EngineException>(() => map.Load(path));
                Assert.Equal(knob, Assert.Single(map.Rows));
            }
            File.WriteAllText(path, JsonSerializer.Serialize(new[] { knob, knob }));
            Assert.Throws<EngineException>(() => map.Load(path));
            Assert.Equal(knob, Assert.Single(map.Rows));
            File.WriteAllText(path, "not json");
            Assert.Throws<JsonException>(() => map.Load(path));
            File.WriteAllText(path, new string('x', 1024 * 1024 + 1));
            Assert.Throws<EngineException>(() => map.Load(path));
            Assert.Equal(knob, Assert.Single(map.Rows));
        }
        finally { File.Delete(path); }
    }
}
