using System.Windows;
using System.Windows.Media;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Controls;

/// <summary>Two vertical level bars (left and right) with peak-hold lines. Same scale and colours as <see cref="SegmentMeter"/>.</summary>
public sealed class LevelBar : FrameworkElement
{
    private static FrameworkPropertyMetadata Look(object def) => new(def, FrameworkPropertyMetadataOptions.AffectsRender);
    public static readonly DependencyProperty SourceProperty = DependencyProperty.Register(nameof(Source), typeof(StereoLevel), typeof(LevelBar),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender, (d, e) => ((LevelBar)d).Attach((StereoLevel?)e.OldValue, (StereoLevel?)e.NewValue)));
    public static readonly DependencyProperty OffBrushProperty = DependencyProperty.Register(nameof(OffBrush), typeof(Brush), typeof(LevelBar), Look(Brushes.LightGray));
    public static readonly DependencyProperty OnBrushProperty = DependencyProperty.Register(nameof(OnBrush), typeof(Brush), typeof(LevelBar), Look(Brushes.Black));
    public static readonly DependencyProperty WarmBrushProperty = DependencyProperty.Register(nameof(WarmBrush), typeof(Brush), typeof(LevelBar), Look(Brushes.Orange));
    public static readonly DependencyProperty HotBrushProperty = DependencyProperty.Register(nameof(HotBrush), typeof(Brush), typeof(LevelBar), Look(Brushes.Red));
    public static readonly DependencyProperty HoldBrushProperty = DependencyProperty.Register(nameof(HoldBrush), typeof(Brush), typeof(LevelBar), Look(Brushes.Purple));

    public StereoLevel? Source { get => (StereoLevel?)GetValue(SourceProperty); set => SetValue(SourceProperty, value); }
    public Brush OffBrush { get => (Brush)GetValue(OffBrushProperty); set => SetValue(OffBrushProperty, value); }
    public Brush OnBrush { get => (Brush)GetValue(OnBrushProperty); set => SetValue(OnBrushProperty, value); }
    public Brush WarmBrush { get => (Brush)GetValue(WarmBrushProperty); set => SetValue(WarmBrushProperty, value); }
    public Brush HotBrush { get => (Brush)GetValue(HotBrushProperty); set => SetValue(HotBrushProperty, value); }
    public Brush HoldBrush { get => (Brush)GetValue(HoldBrushProperty); set => SetValue(HoldBrushProperty, value); }

    private const double WarmFrom = 54.0 / 60, HotFrom = 59.0 / 60;     // -6 dB and -1 dB
    private const double Bar = 5, Gap = 2;

    private void Attach(StereoLevel? old, StereoLevel? now)
    {
        if (old != null) old.Changed -= InvalidateVisual;
        if (now != null) now.Changed += InvalidateVisual;
    }

    protected override Size MeasureOverride(Size available) => new(2 * Bar + Gap, 40);

    protected override void OnRender(DrawingContext dc)
    {
        double h = ActualHeight;
        if (h < 4) return;
        for (int side = 0; side < 2; side++)
        {
            var (bar, hold) = Source == null ? (0, 0) : side == 0 ? Source.Left : Source.Right;
            double x = side * (Bar + Gap);
            dc.DrawRoundedRectangle(OffBrush, null, new Rect(x, 0, Bar, h), 2, 2);
            void Part(double from, double to, Brush b)
            {
                double end = Math.Min(bar, to);
                if (end > from) dc.DrawRectangle(b, null, new Rect(x, h - end * h, Bar, (end - from) * h));
            }
            Part(0, WarmFrom, OnBrush);
            Part(WarmFrom, HotFrom, WarmBrush);
            Part(HotFrom, 1, HotBrush);
            if (hold > 0.01) dc.DrawRectangle(HoldBrush, null, new Rect(x, Math.Max(0, h - hold * h - 1), Bar, 2));
        }
    }
}
