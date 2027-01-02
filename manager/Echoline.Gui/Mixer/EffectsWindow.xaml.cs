using Echoline.Core.Mixer;
using System.Windows;

namespace Echoline.Gui.Mixer;

public partial class EffectsWindow : Window
{
    public EffectsWindow() => InitializeComponent();

    private void Tap_Click(object sender, RoutedEventArgs e) => (DataContext as StudioEffects)?.Tap();
}
