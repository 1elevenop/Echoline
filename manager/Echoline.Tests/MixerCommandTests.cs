using Echoline.Cli;
using Echoline.Core.Mixer;

namespace Echoline.Tests;

public class MixerCommandTests
{
    private static (int Code, string Out, string Err) Run(FakeEngine e, params string[] args)
    {
        var output = new StringWriter();
        var error = new StringWriter();
        int code = MixerCommand.Run(e, args, output, error);
        return (code, output.ToString().Trim(), error.ToString().Trim());
    }

    [Fact]
    public void Get_set_and_run_use_the_parameter_table()
    {
        var e = new FakeEngine();
        e.Values["Strip[0].Gain"] = -12.5;
        Assert.Equal((0, "-12.5", ""), Run(e, "get", "Strip[0].Gain"));
        Assert.Equal((0, "", ""), Run(e, "set", "Bus[1].Gain", "-7"));
        Assert.Equal(-7, e.Values["Bus[1].Gain"]);
        Assert.Equal((0, "", ""), Run(e, "run", "Strip[0].Gain=-10; Strip[0].Gain+=2;"));
        Assert.Equal(-8, e.Values["Strip[0].Gain"]);
        Assert.Equal((0, "", ""), Run(e, "run", "Restart();"));
        Assert.Contains("restart audio", e.Log);

        string path = Path.Combine(Path.GetTempPath(), "echoline-cli-" + Guid.NewGuid().ToString("N") + ".txt");
        try
        {
            File.WriteAllText(path, "Strip[0].Gain=-11;");
            Assert.Equal((0, "", ""), Run(e, "run", "--file", path));
            Assert.Equal(-11, e.Values["Strip[0].Gain"]);
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public void Bad_commands_and_engine_errors_report_cleanly()
    {
        var e = new FakeEngine();
        var usage = Run(e, "play");
        Assert.Equal(2, usage.Code);
        Assert.Contains("Usage: echoline mixer get NAME", usage.Err);
        Assert.Equal(2, Run(e, "set", "Strip[0].Gain", "loud").Code);

        var script = Run(e, "run", "Strip[0].Gain=-10; Wait(-1);");
        Assert.Equal(1, script.Code);
        Assert.StartsWith("echoline mixer:", script.Err);
        Assert.Empty(e.Values);

        string missing = Path.Combine(Path.GetTempPath(), "echoline-missing-" + Guid.NewGuid().ToString("N") + ".txt");
        Assert.Equal(1, Run(e, "run", "--file", missing).Code);
        string path = Path.Combine(Path.GetTempPath(), "echoline-cli-" + Guid.NewGuid().ToString("N") + ".txt");
        try
        {
            File.WriteAllText(path, new string('x', 70000));
            var large = Run(e, "run", "--file", path);
            Assert.Equal(1, large.Code);
            Assert.Contains("64 KiB", large.Err);
        }
        finally { File.Delete(path); }

        e.Gone = true;
        var gone = Run(e, "set", "Strip[0].Gain", "-3");
        Assert.Equal(1, gone.Code);
        Assert.Contains("gone", gone.Err);
    }

    [Fact]
    public void The_remote_gain_limit_is_an_app_option()
    {
        var e = new FakeEngine();
        using var model = new MixerModel(e, new NoLevels(), () => { }, work => work());
        Assert.Equal("Option.RemoteGainLimit", model.RemoteGainLimit.Name);
        Assert.False(model.RemoteGainLimit.On);
        model.RemoteGainLimit.On = true;
        var end = DateTime.UtcNow + TimeSpan.FromSeconds(5);
        while (!e.Values.TryGetValue("Option.RemoteGainLimit", out double v) || v != 1)
        {
            Assert.True(DateTime.UtcNow < end, "timed out");
            Thread.Sleep(5);
        }
    }
}
