namespace Echoline.Core.Mixer;

/// <summary>The scale of a volume fader: wide around 0 dB, where levels are set, and narrow at the bottom.</summary>
public static class FaderScale
{
    private static readonly (double Db, double At)[] Points = [(-60, 0), (-40, 0.12), (-20, 0.36), (-10, 0.56), (0, 0.79), (12, 1)];

    /// <summary>0 = bottom, 1 = top.</summary>
    public static double ToPosition(double db)
    {
        for (int i = 1; i < Points.Length; i++)
            if (db <= Points[i].Db)
                return Math.Max(0, Points[i - 1].At + (db - Points[i - 1].Db) / (Points[i].Db - Points[i - 1].Db) * (Points[i].At - Points[i - 1].At));
        return 1;
    }

    public static double ToDb(double position)
    {
        position = Math.Clamp(position, 0, 1);
        for (int i = 1; i < Points.Length; i++)
            if (position <= Points[i].At)
                return Points[i - 1].Db + (position - Points[i - 1].At) / (Points[i].At - Points[i - 1].At) * (Points[i].Db - Points[i - 1].Db);
        return Points[^1].Db;
    }

    /// <summary>Where a drag starts: at the value it has now, or with "jump" at the mouse.</summary>
    public static double DragStart(double now, double atMouse, bool jump) => jump ? Math.Clamp(atMouse, 0, 1) : now;
}
