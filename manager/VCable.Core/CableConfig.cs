namespace VCable.Core;

/// <summary>
/// Per-cable settings, stored in the cable devnode's "Device Parameters" registry key.
/// The driver reads them when the device starts (driver/Source/Inc/cable.h has the same rules).
/// </summary>
public sealed record CableConfig(string Name, int SampleRate, int BitsPerSample, int Channels, int SafetyFrames)
{
    public const string DefaultName = "CABLE";
    public const int MaxNameLength = 63;

    // v1 locked format (CLAUDE.md "Audio format contract"). More formats arrive in M6.
    public const int DefaultSampleRate = 48000;
    public const int DefaultBitsPerSample = 16;
    public const int DefaultChannels = 2;

    /// <summary>1 ms + 1 frame at 48 kHz: the driver never goes lower.</summary>
    public const int MinSafetyFrames = DefaultSampleRate / 1000 + 1;
    /// <summary>500 ms: the driver clamps anything larger.</summary>
    public const int MaxSafetyFrames = DefaultSampleRate / 2;

    public static CableConfig Default(string name) =>
        new(name, DefaultSampleRate, DefaultBitsPerSample, DefaultChannels, MinSafetyFrames);

    /// <summary>Returns null if valid, otherwise a message for the user.</summary>
    public static string? ValidateName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return "The cable name is empty.";
        if (name.Length > MaxNameLength) return $"The cable name is longer than {MaxNameLength} characters.";
        if (name != name.Trim()) return "The cable name starts or ends with a space.";
        if (name.Any(char.IsControl)) return "The cable name contains a control character.";
        return null;
    }

    /// <summary>Returns null if this format is supported, otherwise a message for the user.</summary>
    public static string? ValidateFormat(int sampleRate, int bitsPerSample, int channels)
    {
        if (sampleRate != DefaultSampleRate || bitsPerSample != DefaultBitsPerSample || channels != DefaultChannels)
            return $"Only {DefaultSampleRate} Hz, {DefaultBitsPerSample}-bit, {DefaultChannels} channels is supported for now " +
                   "(more formats come in a later version).";
        return null;
    }

    public static string? ValidateSafetyFrames(int frames)
    {
        if (frames < MinSafetyFrames || frames > MaxSafetyFrames)
            return $"Safety margin must be {MinSafetyFrames} to {MaxSafetyFrames} frames " +
                   $"({MinSafetyFrames * 1000.0 / DefaultSampleRate:0.00} to {MaxSafetyFrames * 1000 / DefaultSampleRate} ms).";
        return null;
    }
}
