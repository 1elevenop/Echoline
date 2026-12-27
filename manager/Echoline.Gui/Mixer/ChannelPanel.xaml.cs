using System.Windows;
using System.Windows.Controls;

namespace Echoline.Gui.Mixer;

/// <summary>The details of the selected channel.</summary>
public partial class ChannelPanel : UserControl
{
    public event Action? CloseAsked;

    public ChannelPanel() => InitializeComponent();

    private void Close_Click(object sender, RoutedEventArgs e) => CloseAsked?.Invoke();
}
