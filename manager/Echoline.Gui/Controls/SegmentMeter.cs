using System.Windows;
using System.Windows.Media;

namespace Echoline.Gui.Controls;

/// <summary>
/// A segmented level meter. <see cref="Value"/> and <see cref="Hold"/> are fractions of the
/// -60..0 dBFS scale (MeterBallistics). Segments above -6 dB use the warm colour, above -1 dB the hot one.
/// </summary>
public sealed class SegmentMeter : FrameworkElement
{
    private static FrameworkPropertyMetadata Render(object def) => new(def, FrameworkPropertyMetadataOptions.AffectsRender);

    public static readonly DependencyProperty ValueProperty = DependencyProperty.Register(nameof(Value), typeof(double), typeof(SegmentMeter), Render(0.0));
    public static readonly DependencyProperty HoldProperty = DependencyProperty.Register(nameof(Hold), typeof(double), typeof(SegmentMeter), Render(0.0));
    public static readonly DependencyProperty SegmentsProperty = DependencyProperty.Register(nameof(Segments), typeof(int), typeof(SegmentMeter), Render(40));
    public static readonly DependencyProperty OffBrushProperty = DependencyProperty.Register(nameof(OffBrush), typeof(Brush), typeof(SegmentMeter), Render(Brushes.LightGray));
    public static readonly DependencyProperty OnBrushProperty = DependencyProperty.Register(nameof(OnBrush), typeof(Brush), typeof(SegmentMeter), Render(Brushes.Black));
    public static readonly DependencyProperty WarmBrushProperty = DependencyProperty.Register(nameof(WarmBrush), typeof(Brush), typeof(SegmentMeter), Render(Brushes.Orange));
    public static readonly DependencyProperty HotBrushProperty = DependencyProperty.Register(nameof(HotBrush), typeof(Brush), typeof(SegmentMeter), Render(Brushes.Red));
    public static readonly DependencyProperty HoldBrushProperty = DependencyProperty.Register(nameof(HoldBrush), typeof(Brush), typeof(SegmentMeter), Render(Brushes.Purple));

    public double Value { get => (double)GetValue(ValueProperty); set => SetValue(ValueProperty, value); }
    public double Hold { get => (double)GetValue(HoldProperty); set => SetValue(HoldProperty, value); }
    public int Segments { get => (int)GetValue(SegmentsProperty); set => SetValue(SegmentsProperty, value); }
    public Brush OffBrush { get => (Brush)GetValue(OffBrushProperty); set => SetValue(OffBrushProperty, value); }
    public Brush OnBrush { get => (Brush)GetValue(OnBrushProperty); set => SetValue(OnBrushProperty, value); }
    public Brush WarmBrush { get => (Brush)GetValue(WarmBrushProperty); set => SetValue(WarmBrushProperty, value); }
    public Brush HotBrush { get => (Brush)GetValue(HotBrushProperty); set => SetValue(HotBrushProperty, value); }
    public Brush HoldBrush { get => (Brush)GetValue(HoldBrushProperty); set => SetValue(HoldBrushProperty, value); }

    private const double WarmFrom = 54.0 / 60, HotFrom = 59.0 / 60;   // -6 dB and -1 dB on the -60 dB scale

    protected override Size MeasureOverride(Size available) => new(0, 8);

    protected override void OnRender(DrawingContext dc)
    {
        int n = Math.Max(1, Segments);
        double w = ActualWidth, h = ActualHeight, gap = 2;
        double seg = (w - gap * (n - 1)) / n;
        if (seg <= 0.5) return;
        int lit = (int)Math.Round(Math.Clamp(Value, 0, 1) * n);
        int hold = Hold > 0 ? Math.Clamp((int)Math.Ceiling(Hold * n) - 1, 0, n - 1) : -1;
        for (int i = 0; i < n; i++)
        {
            double pos = (i + 0.5) / n;
            Brush b = i < lit ? (pos >= HotFrom ? HotBrush : pos >= WarmFrom ? WarmBrush : OnBrush)
                    : i == hold ? HoldBrush : OffBrush;
            dc.DrawRoundedRectangle(b, null, new Rect(i * (seg + gap), 0, seg, h), 1.5, 1.5);
        }
    }
}
