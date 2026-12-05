using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace Echoline.Gui.Controls;

/// <summary>
/// The Input → Output connection of a cable card. Idle: a quiet line between two ports.
/// Live: the line lights up with a soft lavender glow, and three pulses travel toward Output
/// (still when motion is reduced).
/// </summary>
public sealed class RouteLine : FrameworkElement
{
    private static FrameworkPropertyMetadata Render(object def) => new(def, FrameworkPropertyMetadataOptions.AffectsRender);

    public static readonly DependencyProperty LiveProperty = DependencyProperty.Register(nameof(Live), typeof(bool), typeof(RouteLine),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender, (d, _) => ((RouteLine)d).UpdateAnimation()));
    public static readonly DependencyProperty EnabledProperty = DependencyProperty.Register(nameof(Enabled), typeof(bool), typeof(RouteLine), Render(true));
    public static readonly DependencyProperty PhaseProperty = DependencyProperty.Register(nameof(Phase), typeof(double), typeof(RouteLine), Render(0.0));
    public static readonly DependencyProperty LineBrushProperty = DependencyProperty.Register(nameof(LineBrush), typeof(Brush), typeof(RouteLine), Render(Brushes.Gray));
    public static readonly DependencyProperty LiveBrushProperty = DependencyProperty.Register(nameof(LiveBrush), typeof(Brush), typeof(RouteLine), Render(Brushes.Black));
    public static readonly DependencyProperty PulseBrushProperty = DependencyProperty.Register(nameof(PulseBrush), typeof(Brush), typeof(RouteLine), Render(Brushes.Violet));
    public static readonly DependencyProperty PortBrushProperty = DependencyProperty.Register(nameof(PortBrush), typeof(Brush), typeof(RouteLine), Render(Brushes.White));
    public static readonly DependencyProperty GlowColorProperty = DependencyProperty.Register(nameof(GlowColor), typeof(Color), typeof(RouteLine), Render(Colors.Violet));

    public bool Live { get => (bool)GetValue(LiveProperty); set => SetValue(LiveProperty, value); }
    /// <summary>False for a disabled or failed cable: the line is drawn dashed.</summary>
    public bool Enabled { get => (bool)GetValue(EnabledProperty); set => SetValue(EnabledProperty, value); }
    public double Phase { get => (double)GetValue(PhaseProperty); set => SetValue(PhaseProperty, value); }
    public Brush LineBrush { get => (Brush)GetValue(LineBrushProperty); set => SetValue(LineBrushProperty, value); }
    public Brush LiveBrush { get => (Brush)GetValue(LiveBrushProperty); set => SetValue(LiveBrushProperty, value); }
    public Brush PulseBrush { get => (Brush)GetValue(PulseBrushProperty); set => SetValue(PulseBrushProperty, value); }
    public Brush PortBrush { get => (Brush)GetValue(PortBrushProperty); set => SetValue(PortBrushProperty, value); }
    public Color GlowColor { get => (Color)GetValue(GlowColorProperty); set => SetValue(GlowColorProperty, value); }

    public RouteLine()
    {
        IsVisibleChanged += (_, _) => UpdateAnimation();
        Loaded += (_, _) => { Motion.Changed += UpdateAnimation; UpdateAnimation(); };
        Unloaded += (_, _) => { Motion.Changed -= UpdateAnimation; BeginAnimation(PhaseProperty, null); };
    }

    private bool _running;

    private void UpdateAnimation()
    {
        bool run = Live && IsVisible && Motion.Enabled;
        if (run == _running) return;
        _running = run;
        if (run)
            BeginAnimation(PhaseProperty, new DoubleAnimation(0, 1, TimeSpan.FromSeconds(1.8)) { RepeatBehavior = RepeatBehavior.Forever });
        else
        {
            BeginAnimation(PhaseProperty, null);
            Phase = 0;
        }
    }

    protected override Size MeasureOverride(Size available) => new(0, 24);

    protected override void OnRender(DrawingContext dc)
    {
        double w = ActualWidth, y = Math.Round(ActualHeight / 2) + 0.5;
        if (w < 24) return;
        const double port = 4;
        double x0 = port, x1 = w - port;

        if (Live)
        {
            var glow = new SolidColorBrush(Color.FromArgb(70, GlowColor.R, GlowColor.G, GlowColor.B));
            dc.DrawLine(new Pen(glow, 10) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }, new Point(x0, y), new Point(x1, y));
            dc.DrawLine(new Pen(LiveBrush, 2.25), new Point(x0, y), new Point(x1, y));
            // Three pulses moving toward Output; at rest (reduced motion) they sit evenly spaced.
            double span = x1 - x0;
            for (int k = 0; k < 3; k++)
            {
                double t = (Phase + k / 3.0) % 1.0;
                double fade = Math.Min(1, Math.Min(t, 1 - t) * 6);      // fade in and out at the ends
                var pulse = PulseBrush.Clone();
                pulse.Opacity = fade;
                dc.DrawEllipse(pulse, null, new Point(x0 + t * span, y), 4.25, 4.25);
            }
        }
        else
        {
            var pen = new Pen(LineBrush, 1.5);
            if (!Enabled) pen.DashStyle = new DashStyle([3, 3], 0);
            dc.DrawLine(pen, new Point(x0, y), new Point(x1, y));
        }
        var ring = new Pen(Live ? LiveBrush : LineBrush, 1.5);
        dc.DrawEllipse(PortBrush, ring, new Point(x0, y), port, port);
        dc.DrawEllipse(Live ? LiveBrush : PortBrush, ring, new Point(x1, y), port, port);
    }
}
