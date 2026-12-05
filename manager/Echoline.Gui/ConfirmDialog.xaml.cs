using System.Windows;

namespace Echoline.Gui;

/// <summary>Asks before a change that cannot be undone. Cancel is the default (Enter and Esc both cancel).</summary>
public partial class ConfirmDialog : Window
{
    public ConfirmDialog(string heading, string body, string action)
    {
        InitializeComponent();
        Heading.Text = heading;
        Body.Text = body;
        OkButton.Content = action;
        SourceInitialized += (_, _) => ThemeManager.ApplyTitleBar(this);
    }

    private void Ok_Click(object sender, RoutedEventArgs e) => DialogResult = true;
}
