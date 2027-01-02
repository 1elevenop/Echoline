using System.ComponentModel;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

public sealed class PositionPad : FrameworkElement
{
    public static readonly DependencyProperty HorizontalProperty = RegisterAxis(nameof(Horizontal));
    public static readonly DependencyProperty VerticalProperty = RegisterAxis(nameof(Vertical));
    public Param? Horizontal { get => (Param?)GetValue(HorizontalProperty); set => SetValue(HorizontalProperty, value); }
    public Param? Vertical { get => (Param?)GetValue(VerticalProperty); set => SetValue(VerticalProperty, value); }
    public string LeftText { get; set; } = "";
    public string RightText { get; set; } = "";
    public string TopText { get; set; } = "";
    public string BottomText { get; set; } = "";
    public double StartY { get; set; }

    public PositionPad()
    {
        Height = 134;
        Focusable = true;
        Cursor = Cursors.Cross;
        ToolTip = "Drag or use the arrow keys. Double-click to reset.";
    }

    private static DependencyProperty RegisterAxis(string name) => DependencyProperty.Register(name, typeof(Param),
        typeof(PositionPad), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender, (d, e) =>
        {
            var pad = (PositionPad)d;
            if (e.OldValue is Param old) PropertyChangedEventManager.RemoveHandler(old, pad.Changed, nameof(Param.Value));
            if (e.NewValue is Param selected) PropertyChangedEventManager.AddHandler(selected, pad.Changed, nameof(Param.Value));
        }));

    private void Changed(object? sender, PropertyChangedEventArgs e) => InvalidateVisual();
    private Rect Field => new(9, 14, Math.Max(1, ActualWidth - 18), Math.Max(1, ActualHeight - 28));

    protected override void OnRender(DrawingContext context)
    {
        var field = Field;
        Brush BrushFor(string key) => TryFindResource(key) as Brush ?? Brushes.Gray;
        var line = new Pen(BrushFor("Line.Strong"), 1);
        var accent = BrushFor("Accent.Edge");
        context.DrawRoundedRectangle(BrushFor("Bg.Sunken"), IsFocused ? new Pen(accent, 1) : line, field, 7, 7);
        double cx = ActualWidth * 0.5, cy = ActualHeight * 0.5;
        context.DrawLine(line, new Point(cx, field.Top), new Point(cx, field.Bottom));
        context.DrawLine(line, new Point(field.Left, cy), new Point(field.Right, cy));
        void Caption(string text, double x, double y, double anchor)
        {
            var formatted = new FormattedText(text, System.Globalization.CultureInfo.CurrentUICulture,
                FlowDirection.LeftToRight, new Typeface("Segoe UI"), 11, BrushFor("Text.Muted"), VisualTreeHelper.GetDpi(this).PixelsPerDip);
            context.DrawText(formatted, new Point(x - anchor * formatted.Width, y - formatted.Height / 2));
        }
        Caption(LeftText, field.Left + 6, cy - 10, 0);
        Caption(RightText, field.Right - 6, cy - 10, 1);
        Caption(TopText, cx, field.Top + 11, 0.5);
        Caption(BottomText, cx, field.Bottom - 11, 0.5);
        var point = new Point(cx + (Horizontal?.Value ?? 0) * field.Width, field.Bottom - (Vertical?.Value ?? StartY) * field.Height);
        context.DrawEllipse(accent, new Pen(BrushFor("Text.Primary"), 1), point, 6, 6);
    }

    private void MoveTo(Point p)
    {
        var r = Field;
        if (Horizontal != null) Horizontal.Value = Math.Clamp((p.X - r.X) / r.Width - 0.5, -0.5, 0.5);
        if (Vertical != null) Vertical.Value = Math.Clamp((r.Bottom - p.Y) / r.Height, 0, 1);
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        Focus();
        if (e.ClickCount == 2) MoveTo(new Point(ActualWidth * 0.5, Field.Bottom - Field.Height * StartY));
        else if (CaptureMouse()) MoveTo(e.GetPosition(this));
        e.Handled = true;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        if (IsMouseCaptured && e.LeftButton == MouseButtonState.Pressed) MoveTo(e.GetPosition(this));
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e) => ReleaseMouseCapture();

    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (Horizontal == null || Vertical == null) return;
        switch (e.Key)
        {
            case Key.Left: Horizontal.Value = Math.Max(-0.5, Horizontal.Value - 0.01); break;
            case Key.Right: Horizontal.Value = Math.Min(0.5, Horizontal.Value + 0.01); break;
            case Key.Up: Vertical.Value = Math.Min(1, Vertical.Value + 0.01); break;
            case Key.Down: Vertical.Value = Math.Max(0, Vertical.Value - 0.01); break;
            case Key.Home: Horizontal.Value = 0; Vertical.Value = StartY; break;
            default: return;
        }
        e.Handled = true;
    }

    protected override void OnGotKeyboardFocus(KeyboardFocusChangedEventArgs e) => InvalidateVisual();
    protected override void OnLostKeyboardFocus(KeyboardFocusChangedEventArgs e) => InvalidateVisual();
}
