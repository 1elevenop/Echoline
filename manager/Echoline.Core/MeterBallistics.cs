namespace Echoline.Core;

/// <summary>
/// Display logic for one level-meter channel: instant attack, smooth fall, and a peak-hold line.
/// Input is the driver's peak (0..1) per poll; output is a bar fraction (0..1) on a dB scale.
/// Pure logic, unit-tested; the GUI calls <see cref="Update"/> on every poll.
/// </summary>
public sealed class MeterBallistics(double floorDb = -60, double fallDbPerSecond = 24, double holdSeconds = 1.5)
{
    private double _levelDb = double.NegativeInfinity;
    private double _holdDb = double.NegativeInfinity;
    private double _holdAge;

    /// <summary>The bar: 0 at <c>floorDb</c> or below, 1 at 0 dBFS.</summary>
    public double Bar => ToFraction(_levelDb);
    /// <summary>The peak-hold mark, same scale.</summary>
    public double Hold => ToFraction(_holdDb);
    /// <summary>Current level in dBFS (-inf when silent).</summary>
    public double LevelDb => _levelDb;

    public void Update(float peak, double elapsedSeconds)
    {
        double db = peak > 0 ? 20 * Math.Log10(peak) : double.NegativeInfinity;
        double fallen = _levelDb - fallDbPerSecond * elapsedSeconds;
        _levelDb = Math.Max(db, fallen < floorDb ? double.NegativeInfinity : fallen);

        _holdAge += elapsedSeconds;
        if (db >= _holdDb || _holdAge > holdSeconds)
        {
            _holdDb = db;
            _holdAge = 0;
        }
    }

    public double ToFraction(double db) =>
        double.IsNegativeInfinity(db) || db <= floorDb ? 0 : Math.Min(1, (db - floorDb) / -floorDb);
}
