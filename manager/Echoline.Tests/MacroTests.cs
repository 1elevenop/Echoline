using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MacroTests
{
    private static string TempFile() => Path.Combine(Path.GetTempPath(), $"echoline-macro-{Guid.NewGuid():N}.json");

    [Fact]
    public async Task Button_modes_persist_and_release_on_loss_of_focus()
    {
        string path = TempFile();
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

    [Fact]
    public async Task All_eighty_buttons_load_save_and_validate_their_settings()
    {
        string path = TempFile();
        try
        {
            var bank = new MacroBank(path);
            var last = new MacroButton("Clap", 5, true, 24, "Strip[0].Mute=1;", "Strip[0].Mute=0;", @"C:\pics\clap.png");
            await bank.SaveAsync(79, last);
            Assert.Equal(24, last.Shortcut);
            Assert.Equal(79, bank.KeySlot(24));
            Assert.Equal(-1, bank.KeySlot(25));
            Assert.Equal(-1, bank.KeySlot(-1));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(80, last));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(-1, last));
            await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(0, last with { Shortcut = 24 }));
            Assert.Null(bank[0]);
            foreach (var bad in new[]
                     {
                         last with { Label = " " }, last with { Label = new string('x', 41) },
                         last with { Color = 6 }, last with { Color = -1 }, last with { Shortcut = 25 },
                         last with { Press = "Wait(-1);" }, last with { Release = "No such thing();" },
                         last with { Image = new string('x', 1025) },
                     })
            {
                await Assert.ThrowsAsync<EngineException>(() => bank.SaveAsync(10, bad));
            }
            Assert.Null(bank[10]);

            var reopened = new MacroBank(path);
            await reopened.LoadAsync();
            Assert.Equal(last, reopened[79]);
            await reopened.SaveAsync(79, null);
            Assert.Null(reopened[79]);
            Assert.Equal(-1, reopened.KeySlot(24));

            var good = new MacroButton("Talk", 2, false, 1, "Strip[1].Mute=0;", "Strip[1].Mute=1;");
            await reopened.SaveAsync(0, good);
            var again = new MacroBank(path);
            await again.LoadAsync();
            Assert.Equal(good, again[0]);
            Assert.Equal(-1, again.KeySlot(24));
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public async Task Broken_macro_files_are_refused_without_changing_the_bank()
    {
        string path = TempFile();
        try
        {
            var bank = new MacroBank(path);
            var good = new MacroButton("Talk", 1, false, 1, "Strip[1].Mute=0;", "Strip[1].Mute=1;");
            await bank.SaveAsync(0, good);
            string saved = await File.ReadAllTextAsync(path);
            var loaded = new MacroBank(path);
            await loaded.LoadAsync();
            string twoSameKey = "[" + string.Join(",", Enumerable.Range(0, MacroBank.Count).Select(i =>
                i is 0 or 1 ? System.Text.Json.JsonSerializer.Serialize(good) : "null")) + "]";

            foreach (string broken in new[]
                     {
                         "[]",
                         "[null]",
                         saved.Replace("Strip[1].Mute=0;", "Wait(-1);"),
                         saved.Replace("\"Shortcut\":1", "\"Shortcut\":25"),
                         twoSameKey,
                     })
            {
                await File.WriteAllTextAsync(path, broken);
                await Assert.ThrowsAsync<EngineException>(() => loaded.LoadAsync());
                Assert.Equal(good, loaded[0]);
            }
            File.WriteAllText(path, new string('x', 4 * 1024 * 1024 + 1));
            await Assert.ThrowsAsync<EngineException>(() => loaded.LoadAsync());
            Assert.Equal(good, loaded[0]);
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public async Task Press_and_release_run_the_scripts_and_errors_reset_the_button()
    {
        string path = TempFile();
        try
        {
            var bank = new MacroBank(path);
            var push = new MacroButton("Talk", 1, false, 0, "Strip[0].Mute=0;", "Strip[0].Mute=1;");
            var toggle = new MacroButton("Mute", 2, true, 0, "Bus[0].Mute=0;", "Bus[0].Mute=1;");
            var broken = new MacroButton("Broken", 3, false, 0, "Strip[1].Gain=1;", "Strip[1].Gain=0;");
            await bank.SaveAsync(0, push);
            await bank.SaveAsync(1, toggle);
            await bank.SaveAsync(2, broken);
            var log = new List<string>();
            var errors = new List<string>();
            var changed = new List<int>();
            var pad = new MacroPad(bank, (script, _) =>
            {
                if (script == broken.Press) throw new EngineException("engine refused");
                log.Add(script);
                return Task.CompletedTask;
            });
            pad.Error += errors.Add;
            pad.Changed += changed.Add;

            pad.Press(0);
            pad.Press(0);
            pad.Release(0);
            pad.Release(0);
            Assert.Equal([push.Press, push.Release], log);
            pad.Press(1);
            Assert.True(pad.IsOn(1));
            pad.Release(1);
            Assert.True(pad.IsOn(1));
            pad.Press(1);
            Assert.False(pad.IsOn(1));
            Assert.Equal([push.Press, push.Release, toggle.Press, toggle.Release], log);
            Assert.Equal([0, 0, 1, 1], changed);

            pad.Press(2);
            Assert.False(pad.IsOn(2));
            Assert.Equal("Macro 3 · engine refused", Assert.Single(errors));
            Assert.Equal(broken.Release, log[^1]);
        }
        finally { File.Delete(path); }
    }
}
