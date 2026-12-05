using Echoline.Cli;
using Echoline.Core;

namespace Echoline.Tests;

public class CommandLineTests
{
    private static Command P(params string[] a) => CommandLine.Parse(a);

    [Fact] public void NoArgsIsHelp() => Assert.Equal(Verb.Help, P().Verb);
    [Fact] public void List() => Assert.Equal(new Command(Verb.List), P("list"));
    [Fact] public void UninstallDriver() => Assert.Equal(new Command(Verb.UninstallDriver), P("uninstall-driver"));

    [Fact]
    public void AddWithOptions()
    {
        var c = P("add", "Game", "--safety", "96", "--rate", "48000");
        Assert.Equal(new Command(Verb.Add, "Game", Rate: 48000, Safety: 96), c);
    }

    [Fact] public void RenameTakesTwoNames() => Assert.Equal(new Command(Verb.Rename, "A", "B"), P("rename", "A", "B"));
    [Fact] public void VerbIsCaseInsensitive() => Assert.Equal(Verb.Remove, P("REMOVE", "x").Verb);

    [Theory]
    [InlineData("frobnicate")]                    // unknown verb
    [InlineData("add")]                           // missing name
    [InlineData("add", "a", "b")]                 // too many names
    [InlineData("rename", "a")]                   // missing new name
    [InlineData("list", "x")]                     // list takes no names
    [InlineData("uninstall-driver", "x")]         // takes no names
    [InlineData("set", "a")]                      // set needs an option
    [InlineData("remove", "a", "--safety", "96")] // option not allowed
    [InlineData("add", "a", "--safety")]          // option without value
    [InlineData("add", "a", "--safety", "lots")]  // not a number
    [InlineData("add", "a", "--volume", "3")]     // unknown option
    public void BadCommandLines(params string[] a) => Assert.Throws<ArgumentException>(() => CommandLine.Parse(a));
}

public class CableConfigTests
{
    [Theory]
    [InlineData("CABLE")]
    [InlineData("Game Audio")]
    [InlineData("Ünïcødé 🎧")]
    public void GoodNames(string n) => Assert.Null(CableConfig.ValidateName(n));

    [Theory]
    [InlineData("")]
    [InlineData("   ")]
    [InlineData(" lead")]
    [InlineData("trail ")]
    [InlineData("tab\there")]
    public void BadNames(string n) => Assert.NotNull(CableConfig.ValidateName(n));

    [Fact] public void NameLengthLimit()
    {
        Assert.Null(CableConfig.ValidateName(new string('a', CableConfig.MaxNameLength)));
        Assert.NotNull(CableConfig.ValidateName(new string('a', CableConfig.MaxNameLength + 1)));
    }

    [Theory]
    [InlineData(48000, 16, 2)]
    [InlineData(44100, 16, 1)]
    [InlineData(96000, 24, 6)]
    [InlineData(192000, 24, 8)]
    [InlineData(48000, 16, 4)]
    [InlineData(48000, 32, 2)]   // 32-bit float
    [InlineData(192000, 32, 8)]
    public void SupportedFormats(int rate, int bits, int ch) => Assert.Null(CableConfig.ValidateFormat(rate, bits, ch));

    [Theory]
    [InlineData(22050, 16, 2)]
    [InlineData(88200, 16, 2)]
    [InlineData(48000, 8, 2)]
    [InlineData(48000, 16, 3)]
    [InlineData(48000, 16, 0)]
    [InlineData(48000, 16, 16)]
    public void UnsupportedFormats(int rate, int bits, int ch) => Assert.NotNull(CableConfig.ValidateFormat(rate, bits, ch));

    [Fact] public void SafetyRangeMatchesTheDriver()
    {
        // driver/Source/Inc/CableFormat.h: EcholineFormat_MinSafetyFrames = 2 (M7), Max = rate/2
        Assert.Equal(2, CableConfig.MinSafetyFrames(48000));
        Assert.Equal(2, CableConfig.MinSafetyFrames(44100));
        Assert.Equal(2, CableConfig.MinSafetyFrames(192000));
        Assert.Equal(24000, CableConfig.MaxSafetyFrames(48000));
        Assert.NotNull(CableConfig.ValidateSafetyFrames(1, 48000));
        Assert.Null(CableConfig.ValidateSafetyFrames(2, 48000));
        Assert.Null(CableConfig.ValidateSafetyFrames(24000, 48000));
        Assert.NotNull(CableConfig.ValidateSafetyFrames(24001, 48000));
        Assert.NotNull(CableConfig.ValidateSafetyFrames(96001, 192000));
    }

    [Fact] public void BlockAlignUsesA32BitContainerFor24Bit()
    {
        Assert.Equal(4, CableConfig.Default("x").BlockAlign);
        Assert.Equal(32, (CableConfig.Default("x") with { BitsPerSample = 24, Channels = 8 }).BlockAlign);
    }
}
