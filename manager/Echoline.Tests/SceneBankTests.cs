using System.Text.Json.Nodes;
using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class SceneBankTests
{
    private static JsonObject Mix(params (string Name, double Value)[] values)
    {
        var parameters = new JsonObject();
        foreach (var (name, value) in values) parameters[name] = value;
        return new JsonObject { ["params"] = parameters, ["other"] = new JsonObject(), ["labels"] = new JsonObject() };
    }

    private static string TempDirectory() => Path.Combine(Path.GetTempPath(), "echoline-scenes-" + Guid.NewGuid().ToString("N"));

    [Fact]
    public void Scripts_parse_before_writing_and_fade_to_the_exact_target()
    {
        var e = new FakeEngine();
        Assert.Throws<EngineException>(() => MixerScript.Run(e, "Strip[0].Gain=-10; Wait(-1);"));
        Assert.Empty(e.Values);
        MixerScript.Run(e, "Strip[0].Gain=-10; Strip[0].Gain+=2; Wait(1); Strip[0].FadeBy(-5,25); Bus[1].FadeTo(-4,0);");
        Assert.Equal(-13, e.Values["Strip[0].Gain"]);
        Assert.Equal(-4, e.Values["Bus[1].Gain"]);
        Assert.Throws<EngineException>(() => MixerScript.Run(e, "Bus[1].FadeTo(14,0);"));
        Assert.Equal(-4, e.Values["Bus[1].Gain"]);
    }

    [Fact]
    public async Task Preserves_names_keys_and_comments_across_restart_and_rejects_duplicate_keys()
    {
        string path = TempDirectory();
        try
        {
            var bank = new SceneBank(path);
            var scene = new Scene("Mic", "Dialogue", 24, new JsonObject
            {
                ["params"] = new JsonObject { ["Strip[2].Gain"] = -6 },
                ["other"] = new JsonObject(), ["labels"] = new JsonObject()
            });
            await bank.SaveAsync(63, scene);
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(0, scene));
            await bank.SaveAsync(0, scene with { Key = 0 });
            var reopened = new SceneBank(path);
            Assert.Empty(await reopened.ReadBankAsync());
            Assert.Equal(63, reopened.FindKey(24));
            Assert.Equal(-1, reopened.FindKey(0));
            Assert.Equal("Dialogue", reopened[63]!.Comment);
            Assert.True(JsonNode.DeepEquals(scene.Mix, reopened[0]!.Mix));
            await Assert.ThrowsAsync<EngineException>(() => reopened.SaveAsync(64, scene));
            await Assert.ThrowsAsync<EngineException>(() => reopened.SaveAsync(63, scene with { Name = "" }));
            Assert.Equal("Mic", reopened[63]!.Name);
        }
        finally { if (Directory.Exists(path)) Directory.Delete(path, true); }
    }

    [Fact]
    public async Task Exported_scenes_import_and_slots_stay_bounded()
    {
        string dir = TempDirectory(), other = TempDirectory();
        try
        {
            var bank = new SceneBank(dir);
            var scene = new Scene("Mic", "Dialogue", 24, Mix(("Strip[0].Gain", -6), ("Bus[1].Gain", -3)));
            await bank.SaveAsync(63, scene);
            Assert.True(bank.Occupied(63));
            Assert.Equal(63, bank.FindKey(24));

            string file = Path.Combine(dir, "exported.json");
            await SceneBank.ExportAsync(file, scene);
            var imported = await SceneBank.ReadAsync(file);
            Assert.Equal(("Mic", "Dialogue", 24), (imported.Name, imported.Comment, imported.Key));
            Assert.True(JsonNode.DeepEquals(scene.Mix, imported.Mix));

            // Keys are per bank: F24 taken by another slot refuses the import until it is cleared.
            var target = new SceneBank(other);
            await target.SaveAsync(63, new Scene("Other", "", 24, Mix()));
            await Assert.ThrowsAsync<EngineException>(() => target.SaveAsync(0, imported));
            await target.SaveAsync(0, imported with { Key = 0 });
            Assert.Equal(63, target.FindKey(24));
            Assert.True(target.Occupied(0));
            Assert.True(JsonNode.DeepEquals(scene.Mix, target[0]!.Mix));
            target.Clear(0);
            Assert.False(target.Occupied(0));
            Assert.Null(target[0]);
            Assert.Throws<EngineException>(() => target.Clear(64));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(64, scene));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(-1, scene));

            // Broken or too large scenes are refused on import.
            await Assert.ThrowsAsync<EngineException>(() => SceneBank.ExportAsync(file, scene with { Name = "" }));
            await Assert.ThrowsAsync<EngineException>(() => SceneBank.ExportAsync(file, scene with { Key = 25 }));
            var huge = Mix();
            huge["labels"]!["Strip[0]"] = new string('x', 70000);
            await Assert.ThrowsAsync<EngineException>(() => SceneBank.ExportAsync(file, scene with { Mix = huge }));
            File.WriteAllText(file, "{}");
            await Assert.ThrowsAsync<EngineException>(() => SceneBank.ReadAsync(file));
        }
        finally
        {
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
            if (Directory.Exists(other)) Directory.Delete(other, true);
        }
    }

    [Fact]
    public async Task Startup_load_keeps_good_slots_and_reports_every_bad_file()
    {
        string dir = TempDirectory();
        try
        {
            Directory.CreateDirectory(dir);
            await SceneBank.ExportAsync(Path.Combine(dir, "scene-01.json"),
                new Scene("One", "", 0, Mix(("Strip[0].Gain", -1))));
            await File.WriteAllTextAsync(Path.Combine(dir, "scene-02.json"), "{");
            await SceneBank.ExportAsync(Path.Combine(dir, "scene-03.json"),
                new Scene("Two", "", 1, Mix(("Strip[0].Gain", -2))));
            await SceneBank.ExportAsync(Path.Combine(dir, "scene-04.json"),
                new Scene("Duplicate", "", 1, Mix()));
            await File.WriteAllTextAsync(Path.Combine(dir, "scene-05.json"),
                """{"Name":"Bad key","Comment":"","Key":25,"Mix":{"params":{},"other":{},"labels":{}}}""");
            await File.WriteAllTextAsync(Path.Combine(dir, "scene-06.json"), new string('x', 70000));
            await File.WriteAllTextAsync(Path.Combine(dir, "notes.txt"), "ignored");

            var bank = new SceneBank(dir);
            var errors = await bank.ReadBankAsync();
            Assert.Equal(4, errors.Count);
            Assert.Contains(errors, e => e.StartsWith("Slot 2"));
            Assert.Contains(errors, e => e.StartsWith("Slot 4"));
            Assert.Contains(errors, e => e.StartsWith("Slot 5"));
            Assert.Contains(errors, e => e.StartsWith("Slot 6"));
            Assert.Equal("One", bank[0]!.Name);
            Assert.Null(bank[1]);
            Assert.Equal("Two", bank[2]!.Name);
            Assert.Null(bank[3]);
            Assert.Null(bank[4]);
            Assert.Null(bank[5]);
            Assert.Equal(2, bank.FindKey(1));
        }
        finally { if (Directory.Exists(dir)) Directory.Delete(dir, true); }
    }

    [Fact]
    public async Task Stored_scene_recalls_through_the_model_and_refreshes_the_page()
    {
        var e = new FakeEngine();
        e.Values["Strip[0].Gain"] = -12;
        e.Values["Bus[1].Gain"] = -3;
        e.Values["Strip[2].Mute"] = 1;
        e.Labels["Strip[0]"] = "Mic";
        using var model = new MixerModel(e, new NoLevels(), () => { }, work => work());
        await model.StartAsync();
        Assert.Equal(-12, model.Strips[0].Gain.Value);

        string dir = TempDirectory();
        try
        {
            var bank = new SceneBank(dir);
            var mix = await model.CaptureSceneAsync();
            Assert.Equal(-12, (double)mix["params"]!["Strip[0].Gain"]!);
            var scene = new Scene("Dialogue", "Podcast", 1, mix);
            await bank.SaveAsync(5, scene);
            Assert.Equal(5, bank.FindKey(1));

            e.Values["Strip[0].Gain"] = 0;
            e.Values["Bus[1].Gain"] = 0;
            e.Values["Strip[2].Mute"] = 0;
            e.Changes++;
            await model.RefreshAsync();
            Assert.Equal((0, 0, false), (model.Strips[0].Gain.Value, model.Buses[1].Gain.Value, model.Strips[2].Mute.On));

            await model.RecallSceneAsync(bank[5]!);
            Assert.Equal((MixerState.Running, -12, -3, true),
                (model.State, model.Strips[0].Gain.Value, model.Buses[1].Gain.Value, model.Strips[2].Mute.On));
            Assert.Equal("Mic", model.Strips[0].Label);
            Assert.Equal(0, model.RemoteGainLimit.Value);
        }
        finally { if (Directory.Exists(dir)) Directory.Delete(dir, true); }
    }
}
