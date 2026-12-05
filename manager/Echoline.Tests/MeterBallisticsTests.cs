using Echoline.Core;

namespace Echoline.Tests;

public class MeterBallisticsTests
{
    [Fact]
    public void SilenceIsEmpty()
    {
        var m = new MeterBallistics();
        m.Update(0f, 0.05);
        Assert.Equal(0, m.Bar);
        Assert.True(double.IsNegativeInfinity(m.LevelDb));
    }

    [Fact]
    public void AttackIsInstantOnTheDbScale()
    {
        var m = new MeterBallistics(floorDb: -60);
        m.Update(1f, 0.05);
        Assert.Equal(1, m.Bar, 6);                      // 0 dBFS = full bar
        m = new MeterBallistics(floorDb: -60);
        m.Update(0.001f, 0.05);                         // -60 dBFS = empty
        Assert.Equal(0, m.Bar, 6);
        m = new MeterBallistics(floorDb: -60);
        m.Update((float)Math.Pow(10, -12 / 20.0), 0.05);   // -12 dBFS (the VM test signal)
        Assert.Equal(0.8, m.Bar, 3);
    }

    [Fact]
    public void FallsSmoothlyThenHitsTheFloor()
    {
        var m = new MeterBallistics(floorDb: -60, fallDbPerSecond: 24);
        m.Update(1f, 0.05);
        m.Update(0f, 0.5);                              // 0.5 s of silence: falls 12 dB
        Assert.Equal(-12, m.LevelDb, 6);
        m.Update(0f, 5);                                // long silence: below the floor = silent
        Assert.True(double.IsNegativeInfinity(m.LevelDb));
        Assert.Equal(0, m.Bar);
    }

    [Fact]
    public void HoldKeepsThePeakThenLetsGo()
    {
        var m = new MeterBallistics(floorDb: -60, holdSeconds: 1.5);
        m.Update(1f, 0.05);
        m.Update(0.1f, 1.0);
        Assert.Equal(1, m.Hold, 6);                     // still held
        m.Update(0.1f, 1.0);                            // 2 s later: released to the current peak
        Assert.Equal(m.ToFraction(-20), m.Hold, 6);
    }
}
