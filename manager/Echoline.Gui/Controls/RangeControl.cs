using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Automation.Provider;
using System.Windows.Input;
using System.Windows.Media;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Controls;

/// <summary>
/// Base of the fader, knob and slider: a number that is changed by dragging, with the mouse wheel,
/// or with the keyboard. A click alone does not change it, because a jump in level can hurt, unless
/// the user turned on <see cref="Jump"/>.
/// Shift = fine. Double-click or Delete = default value.
/// </summary>
public abstract class RangeControl : FrameworkElement
{
    private static FrameworkPropertyMetadata Look(object def) => new(def, FrameworkPropertyMetadataOptions.AffectsRender);

    public static readonly DependencyProperty ValueProperty = DependencyProperty.Register(nameof(Value), typeof(double), typeof(RangeControl),
        new FrameworkPropertyMetadata(0.0, FrameworkPropertyMetadataOptions.AffectsRender | FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, OnValue));
    public static readonly DependencyProperty MinimumProperty = DependencyProperty.Register(nameof(Minimum), typeof(double), typeof(RangeControl), Look(0.0));
    public static readonly DependencyProperty MaximumProperty = DependencyProperty.Register(nameof(Maximum), typeof(double), typeof(RangeControl), Look(1.0));
    public static readonly DependencyProperty DefaultValueProperty = DependencyProperty.Register(nameof(DefaultValue), typeof(double), typeof(RangeControl), Look(0.0));
    public static readonly DependencyProperty StepProperty = DependencyProperty.Register(nameof(Step), typeof(double), typeof(RangeControl), new PropertyMetadata(0.5));
    public static readonly DependencyProperty TrackBrushProperty = DependencyProperty.Register(nameof(TrackBrush), typeof(Brush), typeof(RangeControl), Look(Brushes.LightGray));
    public static readonly DependencyProperty FillBrushProperty = DependencyProperty.Register(nameof(FillBrush), typeof(Brush), typeof(RangeControl), Look(Brushes.Purple));
    public static readonly DependencyProperty ThumbBrushProperty = DependencyProperty.Register(nameof(ThumbBrush), typeof(Brush), typeof(RangeControl), Look(Brushes.Black));
    public static readonly DependencyProperty MarkBrushProperty = DependencyProperty.Register(nameof(MarkBrush), typeof(Brush), typeof(RangeControl), Look(Brushes.White));
    public static readonly DependencyProperty FocusBrushProperty = DependencyProperty.Register(nameof(FocusBrush), typeof(Brush), typeof(RangeControl), Look(Brushes.Purple));

    public double Value { get => (double)GetValue(ValueProperty); set => SetValue(ValueProperty, value); }
    public double Minimum { get => (double)GetValue(MinimumProperty); set => SetValue(MinimumProperty, value); }
    public double Maximum { get => (double)GetValue(MaximumProperty); set => SetValue(MaximumProperty, value); }
    public double DefaultValue { get => (double)GetValue(DefaultValueProperty); set => SetValue(DefaultValueProperty, value); }
    /// <summary>One wheel click or arrow key.</summary>
    public double Step { get => (double)GetValue(StepProperty); set => SetValue(StepProperty, value); }
    public Brush TrackBrush { get => (Brush)GetValue(TrackBrushProperty); set => SetValue(TrackBrushProperty, value); }
    public Brush FillBrush { get => (Brush)GetValue(FillBrushProperty); set => SetValue(FillBrushProperty, value); }
    public Brush ThumbBrush { get => (Brush)GetValue(ThumbBrushProperty); set => SetValue(ThumbBrushProperty, value); }
    public Brush MarkBrush { get => (Brush)GetValue(MarkBrushProperty); set => SetValue(MarkBrushProperty, value); }
    public Brush FocusBrush { get => (Brush)GetValue(FocusBrushProperty); set => SetValue(FocusBrushProperty, value); }

    protected RangeControl()
    {
        Focusable = true;
        FocusVisualStyle = null;        // each control draws its own ring
        Cursor = Cursors.Hand;
    }

    private static void OnValue(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (UIElementAutomationPeer.FromElement((UIElement)d) is { } peer)
            peer.RaisePropertyChangedEvent(RangeValuePatternIdentifiers.ValueProperty, e.OldValue, e.NewValue);
    }

    // ---------------------------------------------------------------- position (0..1) on the control
    protected virtual double ToPosition(double value) => Maximum > Minimum ? Math.Clamp((value - Minimum) / (Maximum - Minimum), 0, 1) : 0;
    protected virtual double ToValue(double position) => Minimum + Math.Clamp(position, 0, 1) * (Maximum - Minimum);
    /// <summary>How far the position moves for a mouse move from <paramref name="from"/> to <paramref name="to"/>.</summary>
    protected abstract double Moved(Point from, Point to);

    /// <summary>Setting "Faders jump to the mouse", for the whole app.</summary>
    public static bool Jump { get; set; }
    /// <summary>The position under the mouse; null for a control without a line (the knob).</summary>
    protected virtual double? At(Point p) => null;

    private static bool Fine => (Keyboard.Modifiers & ModifierKeys.Shift) != 0;

    /// <summary>Changes the value; the user did it. Rounded, so that typed and dragged values look alike.</summary>
    internal void Put(double value) => SetCurrentValue(ValueProperty, Math.Clamp(Math.Round(value, 2), Minimum, Maximum));

    // ---------------------------------------------------------------- mouse
    private Point _last;
    private double _position;

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        Focus();
        if (e.ClickCount == 2) { Put(DefaultValue); e.Handled = true; return; }
        _last = e.GetPosition(this);
        double now = ToPosition(Value);
        _position = FaderScale.DragStart(now, At(_last) ?? now, Jump);
        if (_position != now) Put(Math.Round(ToValue(_position), 1));
        CaptureMouse();
        e.Handled = true;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        if (!IsMouseCaptured) return;
        var p = e.GetPosition(this);
        _position = Math.Clamp(_position + Moved(_last, p) * (Fine ? 0.2 : 1), 0, 1);
        _last = p;
        double v = ToValue(_position);
        Put(Fine ? v : Math.Round(v, 1));
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        if (IsMouseCaptured) ReleaseMouseCapture();
    }

    protected override void OnMouseWheel(MouseWheelEventArgs e)
    {
        Put(Value + Math.Sign(e.Delta) * Step * (Fine ? 0.2 : 1));
        e.Handled = true;
    }

    protected override void OnMouseEnter(MouseEventArgs e) => InvalidateVisual();
    protected override void OnMouseLeave(MouseEventArgs e) => InvalidateVisual();
    protected override void OnGotKeyboardFocus(KeyboardFocusChangedEventArgs e) => InvalidateVisual();
    protected override void OnLostKeyboardFocus(KeyboardFocusChangedEventArgs e) => InvalidateVisual();

    // ---------------------------------------------------------------- keyboard
    protected override void OnKeyDown(KeyEventArgs e)
    {
        double step = Step * (Fine ? 0.2 : 1);
        double? to = e.Key switch
        {
            Key.Up or Key.Right => Value + step,
            Key.Down or Key.Left => Value - step,
            Key.PageUp => Value + step * 6,
            Key.PageDown => Value - step * 6,
            Key.Home => Maximum,
            Key.End => Minimum,
            Key.Delete => DefaultValue,
            _ => null,
        };
        if (to is not double v) return;
        Put(v);
        e.Handled = true;
    }

    // ---------------------------------------------------------------- screen readers
    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed class Peer(RangeControl owner) : FrameworkElementAutomationPeer(owner), IRangeValueProvider
    {
        private RangeControl C => (RangeControl)Owner;
        protected override string GetClassNameCore() => C.GetType().Name;
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Slider;
        public override object? GetPattern(PatternInterface p) => p == PatternInterface.RangeValue ? this : base.GetPattern(p);
        public void SetValue(double value) => C.Put(value);
        public double Value => C.Value;
        public bool IsReadOnly => !C.IsEnabled;
        public double Maximum => C.Maximum;
        public double Minimum => C.Minimum;
        public double LargeChange => C.Step * 6;
        public double SmallChange => C.Step;
    }
}

/// <summary>A vertical volume fader. The scale is wide around 0 dB, where levels are set, and narrow at the bottom.</summary>
public sealed class Fader : RangeControl
{
    private const double ThumbHeight = 14, Edge = ThumbHeight / 2 + 2;

    protected override double ToPosition(double value) => FaderScale.ToPosition(value);
    protected override double ToValue(double position) => FaderScale.ToDb(position);
    protected override double? At(Point p) => (ActualHeight - Edge - p.Y) / Math.Max(1, ActualHeight - 2 * Edge);

    protected override double Moved(Point from, Point to) => (from.Y - to.Y) / Math.Max(1, ActualHeight - 2 * Edge);

    protected override Size MeasureOverride(Size available) => new(28, 60);

    protected override void OnRender(DrawingContext dc)
    {
        double w = ActualWidth, h = ActualHeight, x = Math.Round(w / 2);
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, w, h));      // the whole area takes the mouse
        double Y(double db) => Math.Round(Edge + (1 - ToPosition(db)) * (h - 2 * Edge));
        double y = Y(Value), zero = Y(0);
        dc.DrawRoundedRectangle(TrackBrush, null, new Rect(x - 2, Edge, 4, h - 2 * Edge), 2, 2);
        dc.DrawRoundedRectangle(FillBrush, null, new Rect(x - 2, y, 4, Math.Max(0, h - Edge - y)), 2, 2);
        dc.DrawRectangle(FillBrush, null, new Rect(x - 9, zero - 0.5, 5, 1));    // 0 dB
        dc.DrawRectangle(FillBrush, null, new Rect(x + 4, zero - 0.5, 5, 1));
        double tw = Math.Min(24, w - 4);
        var thumb = new Rect(x - tw / 2, y - ThumbHeight / 2, tw, ThumbHeight);
        if (IsKeyboardFocused) dc.DrawRoundedRectangle(null, new Pen(FocusBrush, 2), Rect.Inflate(thumb, 2.5, 2.5), 6, 6);
        dc.DrawRoundedRectangle(ThumbBrush, null, thumb, 4, 4);
        dc.DrawRectangle(MarkBrush, null, new Rect(thumb.X + 5, y - 0.75, tw - 10, 1.5));
    }
}

/// <summary>A knob. Drag up or down.</summary>
public sealed class Knob : RangeControl
{
    protected override double Moved(Point from, Point to) => (from.Y - to.Y + (to.X - from.X)) / 140;

    protected override Size MeasureOverride(Size available) => new(40, 40);

    protected override void OnRender(DrawingContext dc)
    {
        double r = Math.Min(ActualWidth, ActualHeight) / 2 - 4;
        if (r <= 2) return;
        var c = new Point(ActualWidth / 2, ActualHeight / 2);
        dc.DrawEllipse(Brushes.Transparent, null, c, r + 4, r + 4);
        double at = ToPosition(Value);
        dc.DrawGeometry(null, new Pen(TrackBrush, 4) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }, Arc(c, r, 0, 1));
        if (at > 0.001)
            dc.DrawGeometry(null, new Pen(FillBrush, 4) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }, Arc(c, r, 0, at));
        var tip = On(c, r - 6, at);
        dc.DrawLine(new Pen(ThumbBrush, 2) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }, On(c, r * 0.25, at), tip);
        if (IsKeyboardFocused) dc.DrawEllipse(null, new Pen(FocusBrush, 1.5), c, r + 3.5, r + 3.5);
    }

    /// <summary>A point on the circle; 0 = 7 o'clock, 1 = 5 o'clock.</summary>
    private static Point On(Point c, double r, double at)
    {
        double a = (135 + 270 * at) * Math.PI / 180;
        return new Point(c.X + r * Math.Cos(a), c.Y + r * Math.Sin(a));
    }

    private static StreamGeometry Arc(Point c, double r, double from, double to)
    {
        var g = new StreamGeometry();
        using (var s = g.Open())
        {
            s.BeginFigure(On(c, r, from), false, false);
            s.ArcTo(On(c, r, to), new Size(r, r), 0, (to - from) * 270 > 180, SweepDirection.Clockwise, true, false);
        }
        g.Freeze();
        return g;
    }
}

/// <summary>A horizontal slider; the colour starts at the default value (pan, tone, submix).</summary>
public sealed class LineSlider : RangeControl
{
    private const double Edge = 8;

    /// <summary>Colors the line from the left end instead of from the default value.</summary>
    public bool FillFromStart { get; set; }

    protected override double Moved(Point from, Point to) => (to.X - from.X) / Math.Max(1, ActualWidth - 2 * Edge);
    protected override double? At(Point p) => (p.X - Edge) / Math.Max(1, ActualWidth - 2 * Edge);

    protected override Size MeasureOverride(Size available) => new(60, 22);

    protected override void OnRender(DrawingContext dc)
    {
        double w = ActualWidth, y = Math.Round(ActualHeight / 2);
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, w, ActualHeight));
        double X(double v) => Edge + ToPosition(v) * (w - 2 * Edge);
        double x = X(Value), from = FillFromStart ? Edge : X(DefaultValue);
        dc.DrawRoundedRectangle(TrackBrush, null, new Rect(Edge, y - 2, Math.Max(0, w - 2 * Edge), 4), 2, 2);
        dc.DrawRectangle(FillBrush, null, new Rect(Math.Min(x, from), y - 2, Math.Abs(x - from), 4));
        if (IsKeyboardFocused) dc.DrawEllipse(null, new Pen(FocusBrush, 2), new Point(x, y), 8.5, 8.5);
        dc.DrawEllipse(ThumbBrush, null, new Point(x, y), 6, 6);
    }
}

/// <summary>A value that can be typed: Enter takes it, Esc keeps the old one.</summary>
public sealed class NumberBox : System.Windows.Controls.TextBox
{
    public static readonly DependencyProperty ValueProperty = DependencyProperty.Register(nameof(Value), typeof(double), typeof(NumberBox),
        new FrameworkPropertyMetadata(0.0, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, (d, _) => ((NumberBox)d).Show()));
    public static readonly DependencyProperty MinimumProperty = DependencyProperty.Register(nameof(Minimum), typeof(double), typeof(NumberBox), new PropertyMetadata(-60.0, (d, _) => ((NumberBox)d).Show()));
    public static readonly DependencyProperty MaximumProperty = DependencyProperty.Register(nameof(Maximum), typeof(double), typeof(NumberBox), new PropertyMetadata(12.0));
    /// <summary>The lowest value means silence and shows as minus infinity.</summary>
    public static readonly DependencyProperty SilentAtMinimumProperty = DependencyProperty.Register(nameof(SilentAtMinimum), typeof(bool), typeof(NumberBox), new PropertyMetadata(false, (d, _) => ((NumberBox)d).Show()));

    public double Value { get => (double)GetValue(ValueProperty); set => SetValue(ValueProperty, value); }
    public double Minimum { get => (double)GetValue(MinimumProperty); set => SetValue(MinimumProperty, value); }
    public double Maximum { get => (double)GetValue(MaximumProperty); set => SetValue(MaximumProperty, value); }
    public bool SilentAtMinimum { get => (bool)GetValue(SilentAtMinimumProperty); set => SetValue(SilentAtMinimumProperty, value); }

    public NumberBox() => Show();

    private void Show()
    {
        if (IsKeyboardFocused && IsModified) return;        // somebody is typing
        Text = SilentAtMinimum && Value <= Minimum ? "-∞" : Value.ToString("0.0#", CultureInfo.CurrentCulture);
        IsModified = false;
    }

    private bool IsModified { get; set; }
    protected override void OnTextChanged(System.Windows.Controls.TextChangedEventArgs e)
    {
        base.OnTextChanged(e);
        IsModified = IsKeyboardFocused;
    }

    private void Take()
    {
        // People type both "-3.5" and "-3,5", whatever the Windows language is.
        if (IsModified && double.TryParse(Text.Trim().Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out double v) && double.IsFinite(v))
            SetCurrentValue(ValueProperty, Math.Clamp(Math.Round(v, 2), Minimum, Maximum));
        IsModified = false;
        Show();
    }

    protected override void OnGotKeyboardFocus(KeyboardFocusChangedEventArgs e)
    {
        base.OnGotKeyboardFocus(e);
        IsModified = false;
        SelectAll();
    }

    protected override void OnPreviewMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        if (!IsKeyboardFocusWithin) { Focus(); e.Handled = true; }       // the first click selects everything
        base.OnPreviewMouseLeftButtonDown(e);
    }

    protected override void OnLostKeyboardFocus(KeyboardFocusChangedEventArgs e)
    {
        Take();
        base.OnLostKeyboardFocus(e);
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { Take(); SelectAll(); e.Handled = true; }
        if (e.Key == Key.Escape) { IsModified = false; Show(); SelectAll(); e.Handled = true; }
        base.OnPreviewKeyDown(e);
    }
}
