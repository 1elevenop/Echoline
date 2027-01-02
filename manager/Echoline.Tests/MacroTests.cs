using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MacroTests
{
    [Fact]
    public async Task Button_modes_persist_and_release_on_loss_of_focus()
    {
        string path = Path.Combine(Path.GetTempPath(), $"echoline-macro-{Guid.NewGuid():N}.json");
        try
        {
            var bank = new MacroBank(path);
            var mic = new MacroButton("Talk", 1, false, 3, "Strip[1].Mute=0;", "Strip[1].Mute=1;");
            await bank.SaveAsync(79, mic);
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(0, mic));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(79, mic with { Press = "Wait(-2)" }));
            await bank.SaveAsync(0, mic with { Toggle = true, Shortcut = 1 });
            var loaded = new MacroBank(path);
            await loaded.LoadAsync();
            Assert.Equal(79, loaded.KeySlot(3));
            Assert.Equal(mic, loaded[79]);
            var log = new List<string>();
            var pad = new MacroPad(loaded, (script, _) => { log.Add(script); return Task.CompletedTask; });
            pad.Press(79);
            pad.Press(79);
            pad.Release(79);
            pad.Press(0);
            pad.Release(0);
            Assert.True(pad.IsOn(0));
            pad.Press(0);
            pad.Press(79);
            pad.ReleaseAll();
            Assert.False(pad.IsOn(0));
            Assert.False(pad.IsOn(79));
            Assert.Equal(Enumerable.Repeat(new[] { mic.Press, mic.Release }, 3).SelectMany(x => x), log);
        }
        finally { File.Delete(path); }
    }
}
