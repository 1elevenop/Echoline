using System.Windows;
using System.Windows.Controls;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

/// <summary>What <see cref="ParamRow"/> and <see cref="ParamKnob"/> share: which value they show, and its range.</summary>
public class ParamView : UserControl
{
    private static DependencyProperty Add<T>(string name, T start) =>
        DependencyProperty.Register(name, typeof(T), typeof(ParamView), new PropertyMetadata(start));

    public static readonly DependencyProperty CaptionProperty = Add(nameof(Caption), "");
    public static readonly DependencyProperty ParamProperty = Add<Param?>(nameof(Param), null);
    public static readonly DependencyProperty MinimumProperty = Add(nameof(Minimum), 0.0);
    public static readonly DependencyProperty MaximumProperty = Add(nameof(Maximum), 10.0);
    public static readonly DependencyProperty DefaultValueProperty = Add(nameof(DefaultValue), 0.0);
    public static readonly DependencyProperty StepProperty = Add(nameof(Step), 0.5);
    public static readonly DependencyProperty SilentAtMinimumProperty = Add(nameof(SilentAtMinimum), false);

    public string Caption { get => (string)GetValue(CaptionProperty); set => SetValue(CaptionProperty, value); }
    public Param? Param { get => (Param?)GetValue(ParamProperty); set => SetValue(ParamProperty, value); }
    public double Minimum { get => (double)GetValue(MinimumProperty); set => SetValue(MinimumProperty, value); }
    public double Maximum { get => (double)GetValue(MaximumProperty); set => SetValue(MaximumProperty, value); }
    public double DefaultValue { get => (double)GetValue(DefaultValueProperty); set => SetValue(DefaultValueProperty, value); }
    public double Step { get => (double)GetValue(StepProperty); set => SetValue(StepProperty, value); }
    public bool SilentAtMinimum { get => (bool)GetValue(SilentAtMinimumProperty); set => SetValue(SilentAtMinimumProperty, value); }
}

public partial class ParamRow : ParamView
{
    public ParamRow() => InitializeComponent();
}

public partial class ParamKnob : ParamView
{
    public ParamKnob() => InitializeComponent();
}
