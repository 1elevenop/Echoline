using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Media;

namespace Echoline.Gui.Mixer;

public partial class EqPanel : UserControl
{
    public EqPanel() => InitializeComponent();
}

/// <summary>One point per hundredth of a decade, from 20 Hz to 20 kHz.</summary>
public sealed class CurvePoints : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, CultureInfo culture)
    {
        var points = new PointCollection();
        if (value is double[] db)
            for (int i = 0; i < db.Length; i++) points.Add(new Point(i, 24 - db[i]));
        points.Freeze();
        return points;
    }

    public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) =>
        throw new NotSupportedException();
}
