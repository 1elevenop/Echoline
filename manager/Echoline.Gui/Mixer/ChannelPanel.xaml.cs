using System.Windows;
using System.Windows.Controls;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

/// <summary>The details of the selected channel.</summary>
public partial class ChannelPanel : UserControl
{
    public event Action? CloseAsked;

    public ChannelPanel() => InitializeComponent();

    /// <summary>The apps of the selected app input.</summary>
    public AppList? Apps { set => AppsPart.DataContext = value; }

    private void Close_Click(object sender, RoutedEventArgs e) => CloseAsked?.Invoke();

    private void AsioPanel_Click(object sender, RoutedEventArgs e) => (DataContext as Channel)?.OpenAsioPanel();
}
