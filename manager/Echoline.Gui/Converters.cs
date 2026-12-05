using System.Globalization;
using System.Windows;
using System.Windows.Data;

namespace Echoline.Gui;

/// <summary>true → Visible, false → Collapsed (Invert swaps them).</summary>
public sealed class VisibleWhen : IValueConverter
{
    public bool Invert { get; set; }
    public object Convert(object value, Type targetType, object parameter, CultureInfo culture) =>
        (value is true) ^ Invert ? Visibility.Visible : Visibility.Collapsed;
    public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) => throw new NotSupportedException();
}
