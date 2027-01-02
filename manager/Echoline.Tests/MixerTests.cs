using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.IO.Pipes;
using System.Text;
using System.Text.Json.Nodes;
using Echoline.Cli;
using Echoline.Core;
using Echoline.Core.Mixer;
using Echoline.Core.Service;

namespace Echoline.Tests;

/// <summary>An engine in memory that remembers what it was told.</summary>
internal sealed class FakeEngine : IEngine
{
    public double[] EqCurve(string slot, int channel) => [channel];
    public ConcurrentDictionary<string, double> Values { get; } = new();
    public ConcurrentQueue<string> Log { get; } = new();
    public ConcurrentQueue<(string Name, double Value)> Writes { get; } = new();
    public Dictionary<string, string> Labels { get; } = [];
    public Dictionary<string, SlotState> Slots { get; } = [];
    public List<EngineDevice> List { get; } = [new("mic", "Mic", true, true), new("spk", "Speakers", false, true)];
    public RecorderState Recorder { get; set; } = RecorderState.Empty;
    public PlayerState Player { get; set; } = PlayerState.Empty;
    public long Changes = 1;
    public bool Gone, Slow;
    public Dictionary<string, float> Preset { get; set; } = [];
    public List<string> PresetLog { get; } = [];

    private void Check() { if (Gone) throw new EngineUnavailableException("gone"); }
    public Dictionary<string, float> GetPreset(string slot, string scope) { Check(); PresetLog.Add($"get {slot} {scope}"); return Preset; }
    public void ApplyPreset(string slot, string scope, Dictionary<string, float>? settings)
    {
        Check();
        PresetLog.Add($"apply {slot} {scope} {(settings == null ? "-" : settings.Count.ToString())}");
        if (settings != null) Preset = settings;
    }
    public EngineStatus Status() { Check(); return new(Changes, 48000, false, null, new Dictionary<string, string>(Labels), [.. Slots.Values], Recorder, Player); }
    public IReadOnlyList<EngineDevice> Devices() { Check(); return List; }
    public double[] Get(IReadOnlyList<string> names) { Check(); Log.Enqueue("get"); return names.Select(n => Values.GetValueOrDefault(n)).ToArray(); }
    public void Set(string name, double value) { Check(); Log.Enqueue($"set {name} {value}"); if (Slow) return; Writes.Enqueue((name, value)); Values[name] = value; Changes++; }
    public System.Text.Json.Nodes.JsonObject CaptureScene()
    {
        Check();
        var parameters = new System.Text.Json.Nodes.JsonObject();
        foreach (var (name, value) in Values) parameters[name] = value;
        var labels = new System.Text.Json.Nodes.JsonObject();
        foreach (var (slot, text) in Labels) labels[slot] = text;
        return new System.Text.Json.Nodes.JsonObject
        {
            ["params"] = parameters, ["other"] = new System.Text.Json.Nodes.JsonObject(), ["labels"] = labels,
        };
    }
    public void RecallScene(System.Text.Json.Nodes.JsonObject mix)
    {
        Check();
        Values.Clear();
        foreach (var (name, value) in mix["params"]!.AsObject()) Values[name] = (double)value!;
        Labels.Clear();
        if (mix["labels"] is System.Text.Json.Nodes.JsonObject labels)
            foreach (var (slot, text) in labels) Labels[slot] = (string)text!;
        Changes++;
    }
    public void RestartAudio() { Check(); Log.Enqueue("restart audio"); }
    public void Label(string slot, string text) { Check(); Labels[slot] = text; Changes++; Log.Enqueue($"label {slot} {text}"); }
    public void Open(string slot, string? id, bool exclusive, double? periodMs = null, bool asio = false, int? rate = null, int? frames = null)
    {
        Check();
        if (asio)
        {
            Log.Enqueue($"open {slot} {id ?? "-"} asio rate={rate?.ToString() ?? "-"} frames={frames?.ToString() ?? "-"}");
            if (id == null) Slots.Remove(slot); else Slots[slot] = new(slot, id, false, "running", 2, 0, null, true, rate, frames);
        }
        else
        {
            Log.Enqueue($"open {slot} {id ?? "-"} {exclusive}" + (periodMs is double ms ? $" {ms} ms" : ""));
            if (id == null) Slots.Remove(slot); else Slots[slot] = new(slot, id, exclusive, "running", 5, 0, periodMs);
        }
        Changes++;
    }
    public void Record(string action)
    {
        Check();
        Log.Enqueue($"record {action}");
        Recorder = Recorder with { State = action is "start" or "resume" ? "recording" : action == "pause" ? "paused" : "stopped" };
    }
    public void SetRecordingFolder(string? folder) { Check(); Log.Enqueue($"recorder folder {folder ?? "-"}"); Recorder = Recorder with { Folder = folder }; }
    public void SetRecordingPrefix(string? prefix) { Check(); Log.Enqueue($"recorder prefix {prefix ?? "-"}"); Recorder = Recorder with { Prefix = prefix }; }
    public void LoadPlayer(string? file)
    {
        Check();
        Log.Enqueue($"player file {file ?? "-"}");
        Player = Player with { File = file, State = file == null ? "empty" : "stopped", Position = 0, Duration = file == null ? 0 : 120 };
    }
    public void PlayerAction(string action)
    {
        Check();
        Log.Enqueue($"player action {action}");
        Player = Player with { State = action is "play" or "resume" or "replay" ? "playing" : action == "pause" ? "paused" : "stopped" };
    }
    public void PlayerSeek(string time) { Check(); Log.Enqueue($"player goto {time}"); }
    public void OpenAsioPanel() { Check(); Log.Enqueue("asio panel"); }
    public void Stop() { Log.Enqueue("stop"); }
}

internal sealed class NoLevels : IEngineLevels { public bool Read(LevelsSnapshot to) => false; }

public class MixerModelTests
{
    private static readonly TimeSpan Soon = TimeSpan.FromSeconds(5);
    private static MixerModel Make(FakeEngine e, Action? start = null) => new(e, new NoLevels(), start ?? (() => { }), a => a());

    private static void WaitFor(Func<bool> done)
    {
        var end = DateTime.UtcNow + Soon;
        while (!done()) { Assert.True(DateTime.UtcNow < end, "timed out"); Thread.Sleep(5); }
    }

    [Fact]
    public async Task Dynamics_and_composite_patch_follow_the_engine()
    {
        var e = new FakeEngine();
        e.Values["Strip[4].Comp.Ratio"] = 4;
        e.Values["Patch.composite[7]"] = 34;
        using var m = Make(e);
        await m.StartAsync();
        Assert.Equal(4, m.Strips[4].Compressor.Single(x => x.Caption == "Ratio").Param.Value);
        Assert.Empty(m.Strips[5].NoiseGate);
        Assert.Equal(35, m.Patch.Sources.Count);
        Assert.Equal(34, m.Patch.Outputs[7].Source.Index);
        Assert.Same(m.Buses[0].Patch, m.Buses[7].Patch);
        m.Strips[4].NoiseGate.Single(x => x.Caption == "Hold").Param.Value = 250;
        m.Buses[6].LookAhead.On = true;
        m.Strips[7].LookAhead.On = true;
        m.Patch.Outputs[7].Source.Index = 11;
        WaitFor(() => e.Values.GetValueOrDefault("Patch.composite[7]") == 11);
        Assert.Equal(250, e.Values["Strip[4].Gate.Hold"]);
        Assert.Equal(1, e.Values["Option.LimTypeOut[6]"]);
        Assert.Equal(1, e.Values["Option.LimTypeIn[7]"]);
    }

    [Fact]
    public async Task Start_reads_values_labels_and_devices()
    {
        var e = new FakeEngine();
        e.Values["Strip[0].Gain"] = -6;
        e.Values["Bus[2].mode"] = 3;
        e.Labels["Strip[0]"] = "Voice";
        e.Slots["Strip[0]"] = new("Strip[0]", "mic", true, "running", 5.26, 2);
        using var m = Make(e);
        await m.StartAsync();
        Assert.Equal(MixerState.Running, m.State);
        Assert.Equal(-6, m.Strips[0].Gain.Value);
        Assert.Equal("Stereo repeat", m.Buses[2].ModeNames[m.Buses[2].Mode!.Index]);
        Assert.Equal(("Voice", "Input 2", "B3"), (m.Strips[0].Label, m.Strips[1].Label, m.Buses[7].Label));
        Assert.Equal(("Mic", true), (m.Strips[0].Device.Name, m.Strips[0].Exclusive));
        Assert.Contains("2 dropouts", m.Strips[0].DeviceDetail);
        // Inputs list recording devices, buses list playback devices; the first entry is "no device".
        Assert.Equal([null, "mic"], m.Strips[0].DeviceItems.Select(d => d.Id));
        Assert.Equal([null, "spk"], m.Buses[0].DeviceItems.Select(d => d.Id));
        Assert.Equal(2, m.Dropouts);
    }

    [Fact]
    public async Task Switching_eq_memory_replaces_just_edited_values_on_the_first_read()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        m.Selected = m.Buses[0];
        await m.RefreshAsync();
        var eq = m.Selected.Eq!;
        eq.Delay!.Value = 21;
        var gain = eq.Bands[0].Gain;
        gain.Value = 6;
        eq.Memory.Index = 1;
        Assert.False(eq.Ready);
        WaitFor(() => e.Values.GetValueOrDefault(eq.Memory.Name) == 1);
        e.Values[gain.Name] = -3;
        e.Values[eq.Delay.Name] = 9;
        await m.RefreshAsync();
        Assert.True(eq.Ready);
        Assert.Equal(-3, gain.Value);
        Assert.Equal(9, eq.Delay.Value);
    }

    [Fact]
    public async Task Eq_reads_only_the_selected_channel_and_reuses_the_bus_delay()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        Assert.Null(m.Strips[5].Eq);
        m.Selected = m.Strips[4];
        var eq = m.Selected.Eq!;
        Assert.Equal(2, eq.Channels.Count);
        Assert.Null(eq.Trim);
        eq.ChannelIndex = 1;
        await m.RefreshAsync();
        Assert.Equal("Strip[4].EQ.channel[1].cell[5].gain", eq.Bands[5].Gain.Name);
        Assert.Equal(1, eq.Curve[0]);
        m.Selected = m.Buses[7];
        eq = m.Selected.Eq!;
        eq.ChannelIndex = 7;
        await m.RefreshAsync();
        Assert.Equal(7, eq.Curve[0]);
        Assert.Equal("Bus[7].EQ.channel[7].Trim", eq.Trim!.Name);
        eq.Delay!.Value = 42;
        Assert.True(m.Selected.DelayDiffers);
        m.Selected.OutputDelay!.Value = 12;
        Assert.Equal(12, eq.Delay.Value);
        Assert.False(m.Selected.DelayDiffers);
    }

    [Fact]
    public async Task Every_name_exists_once_and_a_quiet_engine_is_not_read_again()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        var names = m.AllParams.Select(p => p.Name).ToList();
        Assert.Equal(names.Count, names.Distinct().Count());
        Assert.True(names.Count > 270);
        await m.StartAsync();
        await m.RefreshAsync();
        await m.RefreshAsync();
        Assert.Single(e.Log, "get");
        e.Changes++;
        await m.RefreshAsync();
        Assert.Equal(2, e.Log.Count(l => l == "get"));
    }

    [Fact]
    public async Task A_moving_fader_is_not_pulled_back_by_old_values()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        e.Slow = true;                      // it still answers with something old
        e.Values["Strip[0].Gain"] = -3;
        m.Strips[0].Gain.Value = -20;
        e.Changes++;
        await m.RefreshAsync();
        Assert.Equal(-20, m.Strips[0].Gain.Value);
        // Later the engine's value counts again, also when nothing else changes.
        await Task.Delay(900);
        await m.RefreshAsync();
        Assert.Equal(-3, m.Strips[0].Gain.Value);
    }

    [Fact]
    public async Task Names_and_devices_go_to_the_engine()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        m.Strips[1].Label = "  Guitar ";
        m.Strips[1].Device = m.Strips[1].DeviceItems[1];
        WaitFor(() => e.Log.Contains("open Strip[1] mic False"));
        Assert.Contains("label Strip[1] Guitar", e.Log);
        await m.RefreshAsync();
        Assert.Equal(("Guitar", "Mic"), (m.Strips[1].Label, m.Strips[1].Device.Name));
        m.Strips[1].Label = "";
        Assert.Equal("Input 2", m.Strips[1].Label);
        m.Strips[1].Device = MixerModel.NoDevice;
        WaitFor(() => e.Log.Contains("open Strip[1] - False"));
    }

    [Fact]
    public async Task An_unplugged_device_stays_visible()
    {
        var e = new FakeEngine();
        e.Slots["Strip[0]"] = new("Strip[0]", "usb", false, "waiting for the device: not found", 0, 0);
        using var m = Make(e);
        await m.StartAsync();
        Assert.Equal("usb", m.Strips[0].Device.Id);
        Assert.Equal("Device not connected", m.Strips[0].DeviceText);
        Assert.True(m.Strips[0].HasDeviceProblem);
        Assert.Contains(m.Strips[0].Device, m.Strips[0].DeviceItems);
    }

    [Fact]
    public async Task A_dead_engine_is_reported_and_not_started_again_by_itself()
    {
        var e = new FakeEngine();
        int starts = 0;
        using var m = Make(e, () => starts++);
        await m.StartAsync();
        e.Gone = true;
        await m.RefreshAsync();
        Assert.Equal((MixerState.Stopped, "gone"), (m.State, m.Message));
        await m.RefreshAsync();
        Assert.Equal(1, starts);
        e.Gone = false;
        await m.StartAsync();
        Assert.Equal((MixerState.Running, 2, ""), (m.State, starts, m.Message));
    }

    [Fact]
    public async Task An_engine_that_cannot_start_is_reported()
    {
        using var m = Make(new FakeEngine(), () => throw new EngineException("missing"));
        await m.StartAsync();
        Assert.Equal((MixerState.Stopped, "missing"), (m.State, m.Message));
    }

    [Fact]
    public async Task Stopping_sends_the_last_change_first()
    {
        var e = new FakeEngine();
        using var m = Make(e);
        await m.StartAsync();
        m.Buses[0].Gain.Value = -9;
        m.StopEngine(Soon);
        Assert.Equal(["set Bus[0].Gain -9", "stop"], e.Log.Where(l => l != "get"));
        Assert.Equal(MixerState.Off, m.State);
    }

    [Fact]
    public async Task The_preview_shows_a_mixer_without_devices()
    {
        var p = new PreviewEngine();
        using var m = new MixerModel(p, p, () => { }, a => a());
        await m.StartAsync();
        m.PollLevels(0.03);
        Assert.Equal(("Mic", -3.0), (m.Strips[0].Label, m.Strips[0].Gain.Value));
        Assert.True(m.Strips[0].Level.Left.Bar > 0);
        Assert.True(m.Buses[1].HasDeviceProblem);
    }

    [Fact]
    public void Dynamics_and_limiter_controls_match_the_engine_table()
    {
        using var m = Make(new FakeEngine());
        (string Caption, string Key, double Min, double Max, double Default, double Step)[] compressor =
        [
            ("Input", "Comp.GainIn", -24, 24, 0, 0.5), ("Output", "Comp.GainOut", -24, 24, 0, 0.5),
            ("Ratio", "Comp.Ratio", 1, 8, 1, 0.1), ("Threshold", "Comp.Threshold", -40, -3, -20, 0.5),
            ("Attack", "Comp.Attack", 0, 200, 10, 1), ("Release", "Comp.Release", 0, 5000, 100, 1),
            ("Knee", "Comp.Knee", 0, 1, 0.5, 0.01),
        ];
        (string Caption, string Key, double Min, double Max, double Default, double Step)[] gate =
        [
            ("Threshold", "Gate.Threshold", -60, -10, -60, 0.5), ("Damping", "Gate.Damping", -60, -10, -60, 0.5),
            ("BP (Hz)", "Gate.BPSidechain", 0, 4000, 0, 1), ("Attack", "Gate.Attack", 0, 1000, 1, 1),
            ("Hold", "Gate.Hold", 0, 5000, 100, 1), ("Release", "Gate.Release", 0, 5000, 200, 1),
        ];
        for (int i = 0; i < 5; i++)
        {
            var c = m.Strips[i];
            Assert.Equal(($"Strip[{i}].Comp", 0), (c.Comp!.Name, c.Comp.Value));
            Assert.Equal(($"Strip[{i}].Gate", 0), (c.Gate!.Name, c.Gate.Value));
            Assert.Equal(($"Strip[{i}].Limit", 12), (c.Limit.Name, c.Limit.Value));
            Assert.Equal(($"Option.LimTypeIn[{i}]", 0), (c.LookAhead.Name, c.LookAhead.Value));
            Assert.Equal(($"Strip[{i}].Comp.MakeUp", 1), (c.MakeUp!.Name, c.MakeUp.Value));
            foreach (var row in compressor)
            {
                var setting = c.Compressor.Single(x => x.Caption == row.Caption);
                Assert.Equal(($"Strip[{i}].{row.Key}", row.Min, row.Max, row.Default, row.Step),
                             (setting.Param.Name, setting.Minimum, setting.Maximum, setting.DefaultValue, setting.Step));
                Assert.Contains(setting.Param, c.AllParams);
            }
            foreach (var row in gate)
            {
                var setting = c.NoiseGate.Single(x => x.Caption == row.Caption);
                Assert.Equal(($"Strip[{i}].{row.Key}", row.Min, row.Max, row.Default, row.Step),
                             (setting.Param.Name, setting.Minimum, setting.Maximum, setting.DefaultValue, setting.Step));
                Assert.Contains(setting.Param, c.AllParams);
            }
        }
        for (int i = 5; i < 8; i++)
        {
            var c = m.Strips[i];
            Assert.Empty(c.Compressor);
            Assert.Empty(c.NoiseGate);
            Assert.Null(c.Comp);
            Assert.Null(c.Gate);
            Assert.Null(c.MakeUp);
            Assert.Equal(($"Strip[{i}].Limit", 12), (c.Limit.Name, c.Limit.Value));
            Assert.Equal($"Option.LimTypeIn[{i}]", c.LookAhead.Name);
        }
        for (int i = 0; i < 8; i++)
        {
            var b = m.Buses[i];
            Assert.Empty(b.Compressor);
            Assert.Empty(b.NoiseGate);
            Assert.Equal(($"Bus[{i}].Limit", 0), (b.Limit.Name, b.Limit.Value));
            Assert.Equal(($"Option.LimTypeOut[{i}]", 0), (b.LookAhead.Name, b.LookAhead.Value));
        }
    }

    [Fact]
    public async Task Dynamics_read_and_write_with_strip_and_bus_indices()
    {
        var e = new FakeEngine();
        e.Values["Strip[3].Comp"] = 6.5;
        e.Values["Strip[3].Comp.Threshold"] = -12;
        e.Values["Strip[3].Comp.MakeUp"] = 0;
        e.Values["Strip[3].Gate"] = 4;
        e.Values["Strip[3].Gate.Damping"] = -30;
        e.Values["Strip[3].Limit"] = -8;
        e.Values["Option.LimTypeIn[3]"] = 1;
        e.Values["Bus[6].Limit"] = -12;
        e.Values["Option.LimTypeOut[6]"] = 1;
        using var m = Make(e);
        await m.StartAsync();
        var s = m.Strips[3];
        Assert.Equal(6.5, s.Comp!.Value);
        Assert.Equal(-12, s.Compressor.Single(x => x.Caption == "Threshold").Param.Value);
        Assert.False(s.MakeUp!.On);
        Assert.Equal(4, s.Gate!.Value);
        Assert.Equal(-30, s.NoiseGate.Single(x => x.Caption == "Damping").Param.Value);
        Assert.Equal(-8, s.Limit.Value);
        Assert.True(s.LookAhead.On);
        Assert.Equal((-12, true), (m.Buses[6].Limit.Value, m.Buses[6].LookAhead.On));

        s.Compressor.Single(x => x.Caption == "Attack").Param.Value = 25;
        s.NoiseGate.Single(x => x.Caption == "BP (Hz)").Param.Value = 1500;
        s.MakeUp.On = true;
        s.Limit.Value = -3;
        m.Buses[6].Limit.Value = -6;
        m.Buses[6].LookAhead.On = false;
        WaitFor(() => e.Values.GetValueOrDefault("Strip[3].Comp.Attack") == 25
                   && e.Values.GetValueOrDefault("Strip[3].Gate.BPSidechain") == 1500
                   && e.Values.GetValueOrDefault("Strip[3].Comp.MakeUp") == 1
                   && e.Values.GetValueOrDefault("Strip[3].Limit") == -3
                   && e.Values.GetValueOrDefault("Bus[6].Limit") == -6
                   && e.Values.GetValueOrDefault("Option.LimTypeOut[6]") == 0);
    }

    [Fact]
    public async Task Sends_returns_and_effect_controls_follow_readback_and_writes()
    {
        var e = new FakeEngine();
        e.Values["Strip[2].Reverb"] = 4;
        e.Values["Strip[2].PostReverb"] = 0;
        e.Values["Strip[2].Delay"] = 3;
        e.Values["Strip[2].Fx1"] = 2;
        e.Values["Strip[2].Fx2"] = 1;
        e.Values["Bus[1].ReturnDelay"] = 7;
        e.Values["Bus[1].ReturnReverb"] = 5;
        e.Values["Fx.Reverb.Wet"] = -12;
        e.Values["Fx.Delay.Feedback"] = 35;
        e.Values["Fx.C5.Band[4].Threshold"] = -18;
        e.Values["Option.InternalFx"] = 1;
        using var m = Make(e);
        await m.StartAsync();
        Assert.Equal(4, m.Strips[2].Reverb!.Value);
        Assert.False(m.Strips[2].PostReverb!.On);
        Assert.Equal(3, m.Strips[2].Delay!.Value);
        Assert.Equal(2, m.Strips[2].Fx1!.Value);
        Assert.Equal(1, m.Strips[2].Fx2!.Value);
        Assert.Null(m.Strips[5].Reverb);
        Assert.Null(m.Strips[5].PostReverb);
        Assert.Null(m.Strips[5].Fx1);
        Assert.Equal(($"Bus[1].ReturnDelay", 7), (m.Buses[1].Delay!.Name, m.Buses[1].Delay!.Value));
        Assert.Equal(($"Bus[1].ReturnReverb", 5), (m.Buses[1].Reverb!.Name, m.Buses[1].Reverb!.Value));
        Assert.Null(m.Buses[1].PostReverb);
        Assert.Equal(-12, m.Effects.Groups.Single(g => g.Title == "Reverb").Controls.Single(c => c.Caption == "Wet dB").Param.Value);
        Assert.Equal(35, m.Effects.Groups.Single(g => g.Title == "Delay").Controls.Single(c => c.Caption == "Feed %").Param.Value);
        Assert.Equal(-18, m.Effects.Groups.Single(g => g.Title == "Compressor band 5").Controls.Single(c => c.Caption == "Thresh").Param.Value);
        Assert.Equal(1, m.Effects.Processor.Value);
        Assert.Same(m.Effects.Tempo, m.Effects.Groups.Single(g => g.Title == "Delay").Controls.Single(c => c.Caption == "BPM").Param);

        m.Strips[2].Reverb!.Value = 6;
        m.Buses[1].Delay!.Value = 9;
        m.Effects.Groups.Single(g => g.Title == "Reverb").Controls.Single(c => c.Caption == "Wet dB").Param.Value = -3;
        m.Effects.Groups.Single(g => g.Title == "Delay tap 8").Controls.Single(c => c.Caption == "Time ms").Param.Value = 1234;
        m.Effects.Groups.Single(g => g.Title == "Compressor band 5").Controls.Single(c => c.Caption == "Thresh").Param.Value = -9;
        WaitFor(() => e.Values.GetValueOrDefault("Strip[2].Reverb") == 6
                   && e.Values.GetValueOrDefault("Bus[1].ReturnDelay") == 9
                   && e.Values.GetValueOrDefault("Fx.Reverb.Wet") == -3
                   && e.Values.GetValueOrDefault("Fx.Delay.Tap[7].Time") == 1234
                   && e.Values.GetValueOrDefault("Fx.C5.Band[4].Threshold") == -9);
    }

    [Fact]
    public void Effect_controls_and_tap_tempo_use_the_engine_names_and_limits()
    {
        using var m = Make(new FakeEngine());
        var all = m.Effects.Groups.SelectMany(g => g.Controls).ToList();
        Assert.Equal(1 + 3 + 1 + 8 + 1 + 5 + 2 + 1, m.Effects.Groups.Count);
        Assert.Equal(all.Count, all.Select(c => c.Param.Name).Distinct().Count());
        foreach (var c in all)
        {
            Assert.Contains(c.Param, m.AllParams);
            Assert.InRange(c.DefaultValue, c.Minimum, c.Maximum);
            Assert.InRange(c.Param.Value, c.Minimum, c.Maximum);
            Assert.True(c.Step > 0);
        }
        var wet = m.Effects.Groups.Single(g => g.Title == "Reverb").Controls.Single(c => c.Caption == "Wet dB");
        Assert.Equal(("Fx.Reverb.Wet", -60.0, 0.0, 0.0), (wet.Param.Name, wet.Minimum, wet.Maximum, wet.DefaultValue));
        var tap = m.Effects.Groups.Single(g => g.Title == "Delay tap 3").Controls;
        Assert.Equal("Fx.Delay.Tap[2].Time", tap.Single(c => c.Caption == "Time ms").Param.Name);
        Assert.Equal((0.0, 2000.0, 750.0), (tap.Single(c => c.Caption == "Time ms").Minimum, tap.Single(c => c.Caption == "Time ms").Maximum, tap.Single(c => c.Caption == "Time ms").DefaultValue));
        var cross = m.Effects.Groups.Single(g => g.Title.StartsWith("5-band compressor")).Controls.Where(c => c.Caption.StartsWith("Hz ")).Select(c => c.Param.Name);
        Assert.Equal(["Fx.C5.Cross[0]", "Fx.C5.Cross[1]", "Fx.C5.Cross[2]", "Fx.C5.Cross[3]"], cross);
        var send = m.Effects.Groups.Single(g => g.Title.StartsWith("External FX 1")).Controls;
        Assert.Equal(["Patch.FxSend[0]", "Patch.FxSend[1]", "Patch.FxReturn[0]", "Patch.FxReturn[1]"], send.Select(c => c.Param.Name));
        var insert = m.Effects.Groups.Single(g => g.Title.StartsWith("Insert")).Controls;
        Assert.Equal(35, insert.Count);
        Assert.Equal("Patch.PostFxInsert", insert[0].Param.Name);
        Assert.Equal("Patch.insert[0]", insert[1].Param.Name);
        Assert.Equal("Patch.insert[33]", insert[^1].Param.Name);

        // Tap tempo averages the last intervals into BPM, ignoring single taps and pauses.
        m.Effects.TapAt(10.0);
        m.Effects.TapAt(10.5);
        m.Effects.TapAt(11.0);
        Assert.Equal(120, m.Effects.Tempo.Value, 3);
        m.Effects.TapAt(13.5);
        Assert.Equal(120, m.Effects.Tempo.Value, 3);
        m.Effects.TapAt(13.9);
        m.Effects.TapAt(14.3);
        Assert.Equal(150, m.Effects.Tempo.Value, 3);
    }

    [Fact]
    public async Task Channel_presets_keep_scope_and_do_not_touch_device_selection()
    {
        var e = new FakeEngine { Preset = new() { ["Gain"] = -6f, ["EQ.on"] = 1f } };
        using var m = Make(e);
        await m.StartAsync();
        var channel = m.Strips[1];
        var full = await channel.CaptureAsync(false);
        Assert.Equal((ChannelKind.Hardware, false, "get Strip[1] channel"), (full.Kind, full.EqOnly, e.PresetLog.Single()));
        var eqOnly = await channel.CaptureAsync(true);
        Assert.Equal((ChannelKind.Hardware, true, "get Strip[1] eq"), (eqOnly.Kind, eqOnly.EqOnly, e.PresetLog.Last()));

        int calls = e.PresetLog.Count;
        await Assert.ThrowsAsync<EngineException>(() => m.Buses[0].RestoreAsync(false, full));
        await Assert.ThrowsAsync<EngineException>(() => channel.RestoreAsync(true, full));
        Assert.Equal(calls, e.PresetLog.Count);

        await channel.RestoreAsync(true, eqOnly);
        Assert.Contains("apply Strip[1] eq 2", e.PresetLog);
        await channel.RestoreAsync(false, full);
        Assert.Contains("apply Strip[1] channel 2", e.PresetLog);
        Assert.DoesNotContain(e.Log, l => l.StartsWith("open"));
        Assert.Equal(MixerModel.NoDevice, channel.Device);
    }
}

public class OutputTests
{
    private static async Task<(FakeEngine, MixerModel)> Start(Action<FakeEngine>? prepare = null)
    {
        var e = new FakeEngine();
        prepare?.Invoke(e);
        var m = new MixerModel(e, new NoLevels(), () => { }, a => a());
        await m.StartAsync();
        return (e, m);
    }

    private static void WaitFor(Func<bool> done) => Assert.True(SpinWait.SpinUntil(done, 5000), "timed out");

    [Fact]
    public async Task Listens_to_one_bus_at_a_time()
    {
        var (e, m) = await Start();
        using var _ = m;
        Assert.Null(m.Buses[0].Monitor);        // A1 is where you listen
        Assert.Null(m.Listening);
        m.Buses[5].Monitor!.On = true;
        Assert.Same(m.Buses[5], m.Listening);
        m.Buses[1].Monitor!.On = true;
        Assert.False(m.Buses[5].Monitor!.On);
        Assert.Same(m.Buses[1], m.Listening);
        m.Buses[1].Monitor!.On = false;
        Assert.Null(m.Listening);
        WaitFor(() => e.Log.Contains("set Bus[1].Monitor 0"));
    }

    [Fact]
    public async Task Sees_that_another_program_listens()
    {
        var (_, m) = await Start(e => e.Values["Bus[3].Monitor"] = 1);
        using var _ = m;
        Assert.Same(m.Buses[3], m.Listening);
    }

    [Fact]
    public async Task One_delay_for_all_channels_of_a_bus()
    {
        var (e, m) = await Start(e => { for (int c = 0; c < 8; c++) e.Values[$"Bus[1].EQ.channel[{c}].Delay"] = 20; });
        using var _ = m;
        Assert.Equal((20, false), (m.Buses[1].OutputDelay!.Value, m.Buses[1].DelayDiffers));
        m.Buses[1].OutputDelay!.Value = 35;
        WaitFor(() => Enumerable.Range(0, 8).All(c => e.Values.GetValueOrDefault($"Bus[1].EQ.channel[{c}].Delay") == 35));
    }

    [Fact]
    public async Task Different_delays_stay_until_the_user_moves_the_control()
    {
        var (e, m) = await Start(e => e.Values["Bus[1].EQ.channel[4].Delay"] = 7);
        using var _ = m;
        Assert.True(m.Buses[1].DelayDiffers);
        Assert.DoesNotContain(e.Log, l => l.StartsWith("set"));
        m.Buses[1].OutputDelay!.Value = 3;
        Assert.False(m.Buses[1].DelayDiffers);
        WaitFor(() => e.Values.GetValueOrDefault("Bus[1].EQ.channel[4].Delay") == 3);
    }

    [Fact]
    public async Task Rapid_buffer_changes_reach_the_device_in_order()
    {
        var (e, m) = await Start();
        using var model = m;
        var strip = m.Strips[3];
        strip.Device = new DeviceItem("mic", "Mic");
        for (int i = 0; i < 20; i++)
        {
            strip.BufferIndex = 1;
            strip.BufferIndex = 3;
        }
        List<string> Calls() => e.Log.Where(line => line.StartsWith("open Strip[3]")).ToList();
        WaitFor(() => Calls().Count == 41);
        Assert.Equal("open Strip[3] mic False", Calls()[0]);
        Assert.Equal(Enumerable.Repeat(new[] { "open Strip[3] mic False 3 ms", "open Strip[3] mic False 10 ms" }, 20)
                               .SelectMany(pair => pair), Calls().Skip(1));
    }

    [Fact]
    public async Task The_buffer_size_goes_to_the_engine()
    {
        var (e, m) = await Start(e => e.Slots["Bus[0]"] = new("Bus[0]", "spk", false, "running", 5, 0, 5));
        using var _ = m;
        Assert.Equal("5 ms", Channel.BufferNames[m.Buses[0].BufferIndex]);
        m.Buses[0].BufferIndex = 3;
        WaitFor(() => e.Log.Contains("open Bus[0] spk False 10 ms"));
        m.Buses[0].BufferIndex = 0;
        WaitFor(() => e.Log.Contains("open Bus[0] spk False"));
        m.Buses[0].BufferIndex = -1;            // a list that loads
        Assert.Equal(0, m.Buses[0].BufferIndex);
    }

    [Fact]
    public async Task Asio_appears_on_a1_only_with_rate_buffer_and_panel()
    {
        var (e, m) = await Start(e =>
        {
            e.List.Add(new("asio-1", "Focusrite USB ASIO", false, false, IsAsio: true));
            e.Slots["Bus[0]"] = new("Bus[0]", "asio-1", false, "running", 2.7, 0, null, true, 96000, 128);
        });
        using var _ = m;
        Assert.Contains(m.Buses[0].DeviceItems, d => d.Id == "asio-1" && d.IsAsio);
        Assert.DoesNotContain(m.Buses[1].DeviceItems, d => d.IsAsio);
        Assert.DoesNotContain(m.Strips[0].DeviceItems, d => d.IsAsio);

        Assert.True(m.Buses[0].IsAsioDevice);
        Assert.False(m.Buses[0].IsWasapiDevice);
        Assert.Equal("96 kHz", Channel.AsioRateNames[m.Buses[0].AsioRateIndex]);
        Assert.Equal("128 frames", Channel.AsioBufferNames[m.Buses[0].AsioBufferIndex]);

        m.Buses[0].AsioBufferIndex = Array.IndexOf(Channel.AsioBufferNames, "192 frames");
        WaitFor(() => e.Log.Contains("open Bus[0] asio-1 asio rate=96000 frames=192"));
        m.Buses[0].AsioRateIndex = 2; // 48000
        WaitFor(() => e.Log.Contains("open Bus[0] asio-1 asio rate=48000 frames=192"));
        m.Buses[0].OpenAsioPanel();
        WaitFor(() => e.Log.Contains("asio panel"));
    }

    [Fact]
    public async Task Asio_patch_params_appear_for_hardware_strips_and_a_buses_only()
    {
        var (e, m) = await Start(e =>
        {
            e.List.Add(new("asio-1", "Focusrite USB ASIO", false, false, IsAsio: true));
            e.Slots["Bus[0]"] = new("Bus[0]", "asio-1", false, "running", 2.7, 0, null, true, 48000, 128);
        });
        using var _ = m;
        Assert.True(m.IsAsioActive);
        Assert.True(m.Strips[0].ShowAsioInPatch);
        Assert.False(m.Strips[5].ShowAsioInPatch);
        Assert.True(m.Buses[1].ShowAsioOutPatch);
        Assert.False(m.Buses[5].ShowAsioOutPatch);

        m.Strips[0].AsioInLeft!.Index = 64;
        m.Buses[1].AsioOutRows[0].Param.Index = 32;
        WaitFor(() => e.Log.Contains("set Patch.asio[0] 64") && e.Log.Contains("set Patch.OutA2[0] 32"));
    }

    [Fact]
    public void Fader_scale_and_drag_modes()
    {
        foreach (double db in new[] { -60.0, -33, -20, -3.5, 0, 6, 12 })
            Assert.Equal(db, FaderScale.ToDb(FaderScale.ToPosition(db)), 6);
        Assert.Equal((-60, 12), (FaderScale.ToDb(-1), FaderScale.ToDb(2)));
        Assert.Equal(0.79, FaderScale.DragStart(0.79, 0.2, jump: false));
        Assert.Equal(0.2, FaderScale.DragStart(0.79, 0.2, jump: true));
        Assert.Equal(1, FaderScale.DragStart(0.79, 1.4, jump: true));
    }
}

public class AppListTests
{
    private sealed class FakeVolumes : IAppVolumes
    {
        public List<AppVolume> Apps = [];
        public ConcurrentQueue<string> Log { get; } = new();
        public IReadOnlyList<AppVolume> Read(string cable) => [.. Apps];
        public void SetVolume(string cable, string app, double volume) => Log.Enqueue($"{cable}/{app} {volume}");
        public void SetMuted(string cable, string app, bool muted) => Log.Enqueue($"{cable}/{app} muted {muted}");
    }

    [Fact]
    public void One_entry_per_app()
    {
        var g = WindowsAppVolumes.Group([new("Zed", 1, false, false), new("Browser", 0.2, true, false), new("browser", 0.7, false, true)]);
        Assert.Equal([new("Browser", 0.7, false, true), new("Zed", 1, false, false)], g);
    }

    [Fact]
    public void Finds_the_cable_behind_a_device()
    {
        Assert.Equal("Mix In 1", AppList.CableOf("Output (Mix In 1)"));
        Assert.Equal("My (old) cable", AppList.CableOf("Output (My (old) cable)"));
        Assert.Null(AppList.CableOf("Microphone (USB Audio)"));
        Assert.Null(AppList.CableOf("No device"));
    }

    [Fact]
    public async Task Shows_four_then_up_to_32_and_rows_keep_their_place()
    {
        var v = new FakeVolumes { Apps = [.. Enumerable.Range(0, 40).Select(i => new AppVolume($"App {i:00}", 0.5, false, false))] };
        using var l = new AppList(v, a => a());
        await l.RefreshAsync("Mix In 1");
        Assert.Equal((4, true, "Show all 32"), (l.Rows.Count, l.HasMore, l.MoreText));
        l.ShowAll = true;
        Assert.Equal((32, "Show less"), (l.Rows.Count, l.MoreText));
        var first = l.Rows[0];
        v.Apps.Reverse(0, 32);
        await l.RefreshAsync("Mix In 1");
        Assert.Same(first, l.Rows[0]);
        v.Apps.RemoveAll(a => a.Name == "App 01");      // the app was closed
        await l.RefreshAsync("Mix In 1");
        Assert.DoesNotContain(l.Rows, r => r.Name == "App 01");
        await l.RefreshAsync("Mix In 2");
        Assert.Equal(4, l.Rows.Count);
        Assert.NotSame(first, l.Rows[0]);
    }

    [Fact]
    public async Task Volume_and_mute_go_to_the_app()
    {
        var v = new FakeVolumes { Apps = [new("Player", 0.8, false, true)] };
        var l = new AppList(v, a => a());
        await l.RefreshAsync("Mix In 1");
        Assert.Equal((80, false), (l.Rows[0].Volume.Value, l.Rows[0].Mute.On));
        Assert.False(l.HasHint);
        l.Rows[0].Volume.Value = 25;
        l.Rows[0].Mute.On = true;
        await l.RefreshAsync("Mix In 1");               // Windows still has the old values
        Assert.Equal((25, true), (l.Rows[0].Volume.Value, l.Rows[0].Mute.On));
        l.Dispose();                                    // sends what still waits
        Assert.Equal(["Mix In 1/Player 0.25", "Mix In 1/Player muted True"], v.Log.Order());
    }

    [Fact]
    public async Task Says_what_to_do_when_nothing_plays()
    {
        using var l = new AppList(new FakeVolumes(), a => a());
        await l.RefreshAsync(null);
        Assert.Contains("Set up app inputs", l.Hint);
        await l.RefreshAsync("Mix In 3");
        Assert.Contains("Input (Mix In 3)", l.Hint);
    }
}

public class ValueSenderTests
{
    [Fact]
    public void Only_the_newest_value_of_a_fast_fader_is_sent()
    {
        var sent = new ConcurrentQueue<(string, double)>();
        using var s = new ValueSender((n, v) => { Thread.Sleep(5); sent.Enqueue((n, v)); }, _ => { }, TimeSpan.FromMilliseconds(20));
        for (int i = 0; i <= 1000; i++) s.Queue("a", i);
        s.Queue("b", 1);
        Assert.True(s.Flush(TimeSpan.FromSeconds(5)));
        Assert.True(sent.Count < 20, $"{sent.Count} messages");
        Assert.Equal(1000, sent.Last(x => x.Item1 == "a").Item2);
        Assert.Contains(("b", 1.0), sent);
    }

    [Fact]
    public void A_refused_value_does_not_stop_the_others()
    {
        var sent = new ConcurrentQueue<string>();
        int failed = 0;
        using (var s = new ValueSender((n, _) => { if (n == "bad") throw new EngineException("no"); sent.Enqueue(n); }, _ => failed++, TimeSpan.Zero))
        {
            s.Queue("bad", 1);
            s.Queue("good", 1);
        }
        Assert.Equal((1, 1), (failed, sent.Count));
    }
}

public class EngineLevelsTests
{
    [Fact]
    public void Decodes_the_documented_layout()
    {
        var page = new byte[EngineLevels.Size];
        "ELVL"u8.CopyTo(page);
        BinaryPrimitives.WriteInt32LittleEndian(page.AsSpan(4), 1);
        void Put(int at, float v) => BinaryPrimitives.WriteSingleLittleEndian(page.AsSpan(at), v);
        Put(32 + (5 * 8 + 7) * 4, 0.1f);
        Put(288 + 4, 0.2f);
        Put(544 + 7 * 8 * 4, 0.3f);
        Put(800, 6);
        Put(820 + 4 * 4, 1);
        var s = new LevelsSnapshot();
        Assert.True(EngineLevels.Decode(page, s));
        Assert.Equal((0.1f, 0.2f, 0.3f, 6f, 1f), (s.StripIn[47], s.StripOut[1], s.Bus[56], s.CompReductionDb[0], s.GateGain[4]));
        page[4] = 2;
        Assert.False(EngineLevels.Decode(page, s));
        Assert.False(EngineLevels.Decode(new byte[10], s));
    }
}

public class MixCablesTests
{
    private sealed class FakeChanges(List<CableInfo> cables) : ICableChanges
    {
        public bool ViaService => true;
        public OpResult Add(CableConfig c)
        {
            Assert.Null(c.Validate());
            cables.Add(new CableInfo($"id{cables.Count}", c, CableState.Running, 0));
            return new OpResult(false, c.Name == "Mix In 3" ? "careful" : null);
        }
        public OpResult Change(CableInfo cable, CableConfig n) => throw new InvalidOperationException();
        public OpResult Restart(string id) => throw new InvalidOperationException();
        public OpResult SetEnabled(string id, bool on) => throw new InvalidOperationException();
        public OpResult Remove(string id) => throw new InvalidOperationException();
    }

    [Fact]
    public void Creates_only_what_is_missing_and_connects_the_right_ends()
    {
        var cables = new List<CableInfo> { new("x", CableConfig.Default("mix in 1"), CableState.Running, 0), new("y", CableConfig.Default("CABLE"), CableState.Running, 0) };
        var e = new FakeEngine();
        var m = new MixCables(new FakeChanges(cables), () => cables, n => n == "Mix Out 3" ? (null, null) : ($"{n}/in", $"{n}/out"), e);
        Assert.Equal(5, m.Missing().Count);
        var notes = m.SetUp(_ => { }, TimeSpan.Zero);
        Assert.Equal(7, cables.Count);
        Assert.Empty(m.Missing());
        // The engine records from "Output (Mix In)" and plays into "Input (Mix Out)".
        Assert.Equal(["open Strip[5] Mix In 1/out False", "open Strip[6] Mix In 2/out False", "open Strip[7] Mix In 3/out False",
                      "open Bus[5] Mix Out 1/in False", "open Bus[6] Mix Out 2/in False"], e.Log);
        Assert.Equal(2, notes.Count);
        Assert.Contains(notes, n => n.Contains("careful"));
        Assert.Contains(notes, n => n.Contains("Mix Out 3"));
    }

}

public class EngineClientTests
{
    /// <summary>A pipe server that answers each line with the next text; null = hang up.</summary>
    private static Task Serve(string name, params string?[] answers) => Task.Run(async () =>
    {
        int i = 0;
        while (i < answers.Length)
        {
            using var pipe = new NamedPipeServerStream(name, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
            await pipe.WaitForConnectionAsync();
            while (i < answers.Length && await PipeServer.ReadLineAsync(pipe, 100000, default) != null)
            {
                string? a = answers[i++];
                if (a == null) break;
                await pipe.WriteAsync(Encoding.UTF8.GetBytes(a + "\n"));
            }
            if (i >= answers.Length) await Task.Delay(200);     // let the client read the last answer
        }
    });

    private static string Name() => "echoline-test-" + Guid.NewGuid().ToString("N");

    [Fact]
    public async Task Answers_errors_and_nonsense()
    {
        string name = Name();
        var server = Serve(name, """{"ok":true,"values":[1.5,2]}""", """{"ok":false,"error":"No way."}""", "what?", """{"ok":true,"values":[1]}""");
        using var c = new EngineClient(name);
        Assert.Equal([1.5, 2], c.Get(["a", "b"]));
        Assert.Equal("No way.", Assert.Throws<EngineException>(() => c.Set("x", 1)).Message);
        Assert.Contains("cannot read", Assert.Throws<EngineException>(() => c.Set("x", 1)).Message);
        Assert.Contains("incomplete", Assert.Throws<EngineException>(() => c.Get(["a", "b"])).Message);
        await server;
    }

    [Fact]
    public async Task Connects_again_after_the_engine_restarted()
    {
        string name = Name();
        var server = Serve(name, """{"ok":true}""", null, """{"ok":true}""");
        using var c = new EngineClient(name);
        c.Set("x", 1);
        c.Set("x", 2);      // the server hangs up without an answer; the second try works
        await server;
    }

    [Fact]
    public void No_engine_and_a_silent_engine_are_unavailable()
    {
        using var none = new EngineClient(Name());
        Assert.False(none.IsRunning());
        Assert.Throws<EngineUnavailableException>(() => none.Status());
        string name = Name();
        using var pipe = new NamedPipeServerStream(name, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
        using var silent = new EngineClient(name, TimeSpan.FromMilliseconds(300));
        Assert.Contains("does not answer", Assert.Throws<EngineUnavailableException>(() => silent.Set("x", 1)).Message);
    }

    /// <summary>Opt-in: ECHOLINE_ENGINE = path of echoline-engine.exe. Both sides of the protocol, for real.</summary>
    [Fact]
    public async Task Works_with_the_real_engine()
    {
        string? exe = Environment.GetEnvironmentVariable("ECHOLINE_ENGINE");
        if (string.IsNullOrEmpty(exe)) return;
        string folder = Path.Combine(Path.GetTempPath(), "echoline-client-" + Guid.NewGuid().ToString("N"));
        const string id = "clienttest";
        using var c = new EngineClient(EngineClient.DefaultPipeName("-" + id));
        using var levels = new EngineLevels(EngineLevels.DefaultName("-" + id));
        try
        {
            using var m = new MixerModel(c, levels, () => EngineProcess.Start(c, exe, $"--name {id} --data \"{folder}\""), a => a());
            await m.StartAsync();
            Assert.Equal((MixerState.Running, ""), (m.State, m.Message));
            Assert.True(m.InternalClock);
            // What the page shows before it knows better must be what a new engine has.
            var fresh = new MixerModel(new FakeEngine(), new NoLevels(), () => { }, a => a());
            Assert.Equal(fresh.AllParams.Select(p => (p.Name, p.Value)),
                         m.AllParams.Select(p => (p.Name, p.Value)));
            // Every parameter that the page can change is accepted by the engine.
            foreach (var p in m.AllParams) c.Set(p.Name, p.Value);
            var snapshot = await m.Strips[0].CaptureAsync(false);
            Assert.Equal(8, c.Status().Network!.Instreams.Length);
            Assert.Equal(8, c.Status().Network!.Outstreams.Length);
            await m.ConfigureEndpoint(true, 7, "Studio", "localhost");
            var scene = await m.CaptureSceneAsync();
            c.Set("Strip[2].Gain", -9);
            await m.RecallSceneAsync(new Scene("Default", "", 0, scene));
            Assert.Equal(0, c.Get(["Strip[2].Gain"])[0]);
            await m.Strips[1].RestoreAsync(false, snapshot);
            Assert.Equal(snapshot.Settings, (await m.Strips[1].CaptureAsync(false)).Settings);
            await m.Strips[1].RestoreAsync(false, null);
            await Assert.ThrowsAsync<EngineException>(() => m.Buses[0].RestoreAsync(false, snapshot));

            // Read the highest channel and band over the pipe and compare the plotted peak.
            m.Selected = m.Buses[7];
            var eq = m.Selected.Eq!;
            eq.ChannelIndex = 7;
            await m.RefreshAsync();
            Assert.True(eq.Ready, m.Message);
            var band = eq.Bands[5];
            c.Set(band.Frequency.Name, 200);
            c.Set(band.Gain.Name, 6);
            c.Set(band.Enabled.Name, 1);
            await m.RefreshAsync();
            Assert.Equal(301, eq.Curve.Length);
            Assert.Equal(6, eq.Curve[100], 2);
            c.Set(eq.Memory.Name, 1);
            await m.RefreshAsync();
            Assert.False(band.Enabled.On);
            Assert.Equal(0, eq.Curve[100]);
            m.Selected = m.Strips[0];
            await m.RefreshAsync();
            Assert.True(m.Selected.Eq!.Ready, m.Message);
            m.Selected = null;

            c.SetRecordingPrefix("Live");
            Assert.Equal("Live", c.Status().Recorder?.Prefix);
            c.SetRecordingPrefix(null);

            m.Strips[0].Gain.Value = -7.5;
            m.Buses[1].Mode!.Index = 1;
            m.Strips[0].Label = "Mic";
            m.Strips[3].Device = new DeviceItem("no such device", "x");
            m.Strips[3].BufferIndex = 3;
            m.Buses[2].OutputDelay!.Value = 12.5;
            m.Buses[5].Monitor!.On = true;
            await Task.Delay(1500);
            await m.RefreshAsync();
            Assert.Equal([-7.5, 1], c.Get(["Strip[0].Gain", "Bus[1].mode"]));
            Assert.Equal("Mic", c.Status().Labels["Strip[0]"]);
            Assert.Equal([12.5, 12.5, 1], c.Get(["Bus[2].EQ.channel[0].Delay", "Bus[2].EQ.channel[7].Delay", "Bus[5].Monitor"]));
            Assert.Equal((3, 10.0), (m.Strips[3].BufferIndex, c.Status().Devices.Single(d => d.Slot == "Strip[3]").PeriodMs));
            Assert.True(m.Strips[3].HasDeviceProblem, m.Strips[3].DeviceDetail);
            Assert.True(levels.Read(new LevelsSnapshot()));
            c.Set("Strip[1].Gain", -1);     // another program
            await m.RefreshAsync();
            Assert.Equal(-1, m.Strips[1].Gain.Value);
            m.StopEngine(TimeSpan.FromSeconds(3));
            var end = DateTime.UtcNow + TimeSpan.FromSeconds(5);
            while (c.IsRunning()) { Assert.True(DateTime.UtcNow < end); await Task.Delay(50); }
        }
        finally
        {
            try { c.Stop(); } catch (EngineException) { }
            try { Directory.Delete(folder, true); } catch (IOException) { }
        }
    }

    [Fact]
    public async Task Recorder_and_player_model_sync_and_send_commands()
    {
        var e = new FakeEngine();
        e.Values["Recorder.FileType"] = 3;
        e.Values["Recorder.kbps"] = 256;
        e.Values["Recorder.Channel"] = 1;
        e.Values["Recorder.samplerate"] = 44100;
        e.Values["Recorder.ArmStrip[0]"] = 1;
        e.Values["Recorder.B1"] = 1;
        e.Recorder = new("recording", 65.0, 2, ["take.mp3"], @"C:\Rec", "Gig", null);
        e.Player = new("playing", @"C:\Music\song.mp3", 12.5, 90.0, null);

        using var m = new MixerModel(e, new NoLevels(), () => { }, a => a());
        await m.StartAsync();

        Assert.True(m.Strips[0].Arm.On);
        Assert.True(m.Recorder.IsMp3);
        Assert.False(m.Recorder.IsPcm);
        Assert.Equal(1, m.Recorder.SampleRateIndex);
        Assert.Equal(0, m.Recorder.ChannelsIndex);
        Assert.Equal("00:01:05", m.Recorder.TimeText);
        Assert.Equal("2 frames lost", m.Recorder.LostText);
        Assert.Equal("Gig", m.Recorder.Prefix);
        Assert.Equal("song.mp3", m.Recorder.FileName);
        Assert.Equal("00:12 / 01:30", m.Recorder.PlayerTimeText);
        Assert.True(m.Recorder.PlayerBuses[5].Param.On);

        m.Recorder.RecordOrPause();
        m.Recorder.StopRecording();
        m.Recorder.SetPrefix("Set 2");
        m.Recorder.LoadFile(@"C:\Music\next.wav");
        Assert.True(SpinWait.SpinUntil(() => e.Log.Contains(@"player file C:\Music\next.wav"), 5000), "timed out");
        await m.RefreshAsync();
        m.Recorder.PlayOrPause();
        m.Recorder.Seek(30.5);
        Assert.True(SpinWait.SpinUntil(() => e.Log.Contains("player goto 30.5"), 5000), "timed out");
        Assert.Contains("record pause", e.Log);
        Assert.Contains("record stop", e.Log);
        Assert.Contains("recorder prefix Set 2", e.Log);
        Assert.Contains(@"player file C:\Music\next.wav", e.Log);
        Assert.Contains("player action play", e.Log);
    }
}
