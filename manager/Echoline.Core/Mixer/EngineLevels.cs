using System.Buffers.Binary;
using System.IO.MemoryMappedFiles;

namespace Echoline.Core.Mixer;

/// <summary>Peaks (0..1 and above) by channel; index = strip or bus * 8 + channel.</summary>
public sealed class LevelsSnapshot
{
    public const int Channels = 8;
    public float[] StripIn { get; } = new float[64];
    public float[] StripOut { get; } = new float[64];
    public float[] Bus { get; } = new float[64];
    /// <summary>How much each hardware strip's compressor turns down, in dB.</summary>
    public float[] CompReductionDb { get; } = new float[5];
    /// <summary>1 = open.</summary>
    public float[] GateGain { get; } = new float[5];
}

public interface IEngineLevels
{
    /// <summary>Fills <paramref name="to"/>; false when there is nothing to read.</summary>
    bool Read(LevelsSnapshot to);
}

/// <summary>
/// Reads the engine's levels page (shared memory). Its layout is described in
/// engine/crates/engine/src/levels.rs; the engine writes it 50 times a second.
/// </summary>
public sealed class EngineLevels(string? name = null) : IEngineLevels, IDisposable
{
    public const int Size = 840;
    private const uint Magic = 0x4C564C45;      // "ELVL"
    private const int Version = 1;

    private readonly string _name = name ?? DefaultName();
    private readonly byte[] _copy = new byte[Size];
    private MemoryMappedFile? _file;
    private MemoryMappedViewAccessor? _view;

    public static string DefaultName(string suffix = "") => $@"Local\EcholineEngineLevels{suffix}";

    public bool Read(LevelsSnapshot to)
    {
        try
        {
            if (_view == null)
            {
                _file = MemoryMappedFile.OpenExisting(_name, MemoryMappedFileRights.Read);
                _view = _file.CreateViewAccessor(0, Size, MemoryMappedFileAccess.Read);
            }
            // The counter is odd while the engine writes: then, or when it moved, copy again.
            for (int i = 0; i < 5; i++)
            {
                uint before = _view.ReadUInt32(12);
                Thread.MemoryBarrier();
                _view.ReadArray(0, _copy, 0, Size);
                Thread.MemoryBarrier();
                if (before % 2 == 0 && _view.ReadUInt32(12) == before) return Decode(_copy, to);
            }
            return false;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Dispose();
            return false;
        }
    }

    public static bool Decode(ReadOnlySpan<byte> page, LevelsSnapshot to)
    {
        if (page.Length < Size || BinaryPrimitives.ReadUInt32LittleEndian(page) != Magic ||
            BinaryPrimitives.ReadInt32LittleEndian(page[4..]) != Version) return false;
        int at = 32;
        foreach (var part in new[] { to.StripIn, to.StripOut, to.Bus, to.CompReductionDb, to.GateGain })
            for (int i = 0; i < part.Length; i++, at += 4)
                part[i] = BinaryPrimitives.ReadSingleLittleEndian(page[at..]);
        return true;
    }

    /// <summary>The next Read opens the page again. Call it when the engine was restarted.</summary>
    public void Dispose()
    {
        _view?.Dispose();
        _file?.Dispose();
        _view = null;
        _file = null;
    }
}
