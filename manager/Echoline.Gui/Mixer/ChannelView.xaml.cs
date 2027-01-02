using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

/// <summary>A click on a channel. <see cref="ByName"/>: on its name, so the user asks for the details.</summary>
public sealed class ChosenArgs(object source, bool byName) : RoutedEventArgs(ChannelView.ChosenEvent, source)
{
    public bool ByName => byName;
}

/// <summary>One strip or bus of the mixer page.</summary>
public partial class ChannelView : UserControl
{
    /// <summary>The user wants to see this channel's details.</summary>
    public static readonly RoutedEvent ChosenEvent =
        EventManager.RegisterRoutedEvent("Chosen", RoutingStrategy.Bubble, typeof(RoutedEventHandler), typeof(ChannelView));

    public ChannelView()
    {
        InitializeComponent();
        PreviewMouseLeftButtonDown += (_, _) => RaiseEvent(new ChosenArgs(this, byName: false));
    }

    private void Name_Click(object sender, RoutedEventArgs e) => RaiseEvent(new ChosenArgs(this, byName: true));

    private void Name_DoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (DataContext is not Channel c) return;
        NameBox.Text = c.Label;
        NameBox.Visibility = Visibility.Visible;
        NameButton.Visibility = Visibility.Hidden;
        NameBox.Focus();
        NameBox.SelectAll();
        e.Handled = true;
    }

    private void EndRename(bool take)
    {
        if (NameBox.Visibility != Visibility.Visible) return;
        NameBox.Visibility = Visibility.Collapsed;
        NameButton.Visibility = Visibility.Visible;
        if (take && DataContext is Channel c) c.Label = NameBox.Text;
    }

    private void NameBox_LostFocus(object sender, KeyboardFocusChangedEventArgs e) => EndRename(take: true);

    private void NameBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is not (Key.Enter or Key.Escape)) return;
        EndRename(take: e.Key == Key.Enter);
        NameButton.Focus();
        e.Handled = true;
    }
}
