using VCable.Cli;
using VCable.Core;

namespace VCable.Tests;

public class CommandLineTests
{
    private static Command P(params string[] a) => CommandLine.Parse(a);

    [Fact] public void NoArgsIsHelp() => Assert.Equal(Verb.Help, P().Verb);
    [Fact] public void List() => Assert.Equal(new Command(Verb.List), P("list"));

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

    [Fact] public void OnlyTheV1FormatForNow()
    {
        Assert.Null(CableConfig.ValidateFormat(48000, 16, 2));
        Assert.NotNull(CableConfig.ValidateFormat(44100, 16, 2));
        Assert.NotNull(CableConfig.ValidateFormat(48000, 24, 2));
        Assert.NotNull(CableConfig.ValidateFormat(48000, 16, 8));
    }

    [Fact] public void SafetyRangeMatchesTheDriver()
    {
        // driver/Source/Inc/cable.h: VCABLE_DEFAULT_SAFETY_FRAMES = 48000/1000+1, VCABLE_MAX_SAFETY_FRAMES = 48000/2
        Assert.Equal(49, CableConfig.MinSafetyFrames);
        Assert.Equal(24000, CableConfig.MaxSafetyFrames);
        Assert.NotNull(CableConfig.ValidateSafetyFrames(48));
        Assert.Null(CableConfig.ValidateSafetyFrames(49));
        Assert.Null(CableConfig.ValidateSafetyFrames(24000));
        Assert.NotNull(CableConfig.ValidateSafetyFrames(24001));
    }
}
