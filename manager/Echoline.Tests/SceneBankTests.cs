using System.Text.Json.Nodes;
using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class SceneBankTests
{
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
        string path = Path.Combine(Path.GetTempPath(), "echoline-scenes-" + Guid.NewGuid().ToString("N"));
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
}
