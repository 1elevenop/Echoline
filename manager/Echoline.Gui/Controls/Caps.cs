using System.Globalization;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Media;

namespace Echoline.Gui.Controls;

/// <summary>
/// A small upper-case label with letter spacing (WPF's TextBlock has no tracking).
/// Text is drawn upper case; screen readers get <see cref="Text"/> as the element's name.
/// </summary>
public sealed class Caps : FrameworkElement
{
    public static readonly DependencyProperty TextProperty = DependencyProperty.Register(nameof(Text), typeof(string), typeof(Caps),
        new FrameworkPropertyMetadata("", FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender,
            (d, e) => System.Windows.Automation.AutomationProperties.SetName(d, e.NewValue as string ?? "")));
    /// <summary>Extra space between letters, in em.</summary>
    public static readonly DependencyProperty TrackingProperty = DependencyProperty.Register(nameof(Tracking), typeof(double), typeof(Caps),
        new FrameworkPropertyMetadata(0.09, FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty FontSizeProperty = TextElement.FontSizeProperty.AddOwner(typeof(Caps),
        new FrameworkPropertyMetadata(10.5, FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty FontFamilyProperty = TextElement.FontFamilyProperty.AddOwner(typeof(Caps),
        new FrameworkPropertyMetadata(SystemFonts.MessageFontFamily, FrameworkPropertyMetadataOptions.Inherits | FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty FontWeightProperty = TextElement.FontWeightProperty.AddOwner(typeof(Caps),
        new FrameworkPropertyMetadata(FontWeights.SemiBold, FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty ForegroundProperty = TextElement.ForegroundProperty.AddOwner(typeof(Caps),
        new FrameworkPropertyMetadata(Brushes.Black, FrameworkPropertyMetadataOptions.Inherits | FrameworkPropertyMetadataOptions.AffectsRender));

    public string Text { get => (string)GetValue(TextProperty); set => SetValue(TextProperty, value); }
    public double Tracking { get => (double)GetValue(TrackingProperty); set => SetValue(TrackingProperty, value); }
    public double FontSize { get => (double)GetValue(FontSizeProperty); set => SetValue(FontSizeProperty, value); }
    public FontFamily FontFamily { get => (FontFamily)GetValue(FontFamilyProperty); set => SetValue(FontFamilyProperty, value); }
    public FontWeight FontWeight { get => (FontWeight)GetValue(FontWeightProperty); set => SetValue(FontWeightProperty, value); }
    public Brush Foreground { get => (Brush)GetValue(ForegroundProperty); set => SetValue(ForegroundProperty, value); }

    private FormattedText[] Glyphs()
    {
        double dip = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        var face = new Typeface(FontFamily, FontStyles.Normal, FontWeight, FontStretches.Normal);
        return (Text ?? "").ToUpperInvariant().Select(c => new FormattedText(c.ToString(), CultureInfo.CurrentUICulture,
            FlowDirection.LeftToRight, face, FontSize, Foreground, dip)).ToArray();
    }

    protected override Size MeasureOverride(Size available)
    {
        var g = Glyphs();
        if (g.Length == 0) return new Size(0, FontSize * 1.3);
        double w = g.Sum(t => t.WidthIncludingTrailingWhitespace) + Tracking * FontSize * (g.Length - 1);
        return new Size(Math.Ceiling(w), Math.Ceiling(g.Max(t => t.Height)));
    }

    protected override void OnRender(DrawingContext dc)
    {
        double x = 0;
        foreach (var t in Glyphs())
        {
            dc.DrawText(t, new Point(x, 0));
            x += t.WidthIncludingTrailingWhitespace + Tracking * FontSize;
        }
    }
}
