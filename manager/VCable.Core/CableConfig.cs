namespace VCable.Core;

/// <summary>
/// Per-cable settings, stored in the cable devnode's "Device Parameters" registry key.
/// The driver reads them when the device starts. Same rules as driver/Source/Inc/CableFormat.h.
/// </summary>
public sealed record CableConfig(string Name, int SampleRate, int BitsPerSample, int Channels, int SafetyFrames)
{
    public const string DefaultName = "CABLE";
    public const int MaxNameLength = 63;

    public const int DefaultSampleRate = 48000;
    public const int DefaultBitsPerSample = 16;
    public const int DefaultChannels = 2;

    public static readonly int[] SampleRates = [44100, 48000, 96000, 192000];
    /// <summary>16 = 16-bit PCM; 24 = 24-bit PCM in a 32-bit container. 32-bit float is not supported yet.</summary>
    public static readonly int[] BitDepths = [16, 24];
    public static readonly int[] ChannelCounts = [1, 2, 4, 6, 8];

    /// <summary>1 ms (rounded up) + 1 frame at this rate: the driver never goes lower (49 at 48 kHz).</summary>
    public static int MinSafetyFrames(int sampleRate) => (sampleRate + 999) / 1000 + 1;
    /// <summary>500 ms: the driver clamps anything larger.</summary>
    public static int MaxSafetyFrames(int sampleRate) => sampleRate / 2;

    public static CableConfig Default(string name) =>
        new(name, DefaultSampleRate, DefaultBitsPerSample, DefaultChannels, MinSafetyFrames(DefaultSampleRate));

    /// <summary>Bytes per frame, as the driver lays it out (24-bit uses a 32-bit container).</summary>
    public int BlockAlign => Channels * (BitsPerSample == 16 ? 2 : 4);

    public string FormatText => $"{SampleRate} Hz {BitsPerSample}-bit {Channels}ch";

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
        if (!SampleRates.Contains(sampleRate))
            return $"Sample rate must be one of {string.Join(", ", SampleRates)} Hz.";
        if (!BitDepths.Contains(bitsPerSample))
            return bitsPerSample == 32 ? "32-bit float is not supported yet. Use 16 or 24 bits."
                                       : $"Bits per sample must be {string.Join(" or ", BitDepths)}.";
        if (!ChannelCounts.Contains(channels))
            return $"Channels must be one of {string.Join(", ", ChannelCounts)} (mono, stereo, quad, 5.1, 7.1).";
        return null;
    }

    public static string? ValidateSafetyFrames(int frames, int sampleRate)
    {
        int min = MinSafetyFrames(sampleRate), max = MaxSafetyFrames(sampleRate);
        if (frames < min || frames > max)
            return $"At {sampleRate} Hz the safety margin must be {min} to {max} frames " +
                   $"({min * 1000.0 / sampleRate:0.00} to {max * 1000 / sampleRate} ms).";
        return null;
    }
}
