using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using Echoline.Core.Mixer;
using Microsoft.Win32;

namespace Echoline.Gui.Mixer;

public partial class RecorderPanel : UserControl
{
    public event Action? CloseAsked;

    public RecorderPanel() => InitializeComponent();

    private RecorderModel? Model => DataContext as RecorderModel;

    private void Close_Click(object sender, RoutedEventArgs e) => CloseAsked?.Invoke();
    private void Record_Click(object sender, RoutedEventArgs e) => Model?.RecordOrPause();
    private void StopRecord_Click(object sender, RoutedEventArgs e) => Model?.StopRecording();

    private void FolderBox_Commit(object sender, RoutedEventArgs e) => Model?.SetFolder(FolderBox.Text);
    private void FolderBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { Model?.SetFolder(FolderBox.Text); Keyboard.ClearFocus(); }
    }

    private void PrefixBox_Commit(object sender, RoutedEventArgs e) => Model?.SetPrefix(PrefixBox.Text);
    private void PrefixBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { Model?.SetPrefix(PrefixBox.Text); Keyboard.ClearFocus(); }
    }

    private void BrowseFolder_Click(object sender, RoutedEventArgs e)
    {
        if (Model == null) return;
        var dlg = new OpenFolderDialog
        {
            Title = "Choose folder for recordings",
            InitialDirectory = string.IsNullOrEmpty(Model.Folder) ? null : Model.Folder,
        };
        if (dlg.ShowDialog() == true) Model.SetFolder(dlg.FolderName);
    }

    private void OpenFile_Click(object sender, RoutedEventArgs e)
    {
        if (Model == null) return;
        var dlg = new OpenFileDialog
        {
            Title = "Open audio file",
            Filter = "Audio & video|*.wav;*.bwf;*.aiff;*.aif;*.aifc;*.mp3;*.m4a;*.mp4;*.mov;*.avi;*.wma;*.wmv|All files|*.*",
        };
        if (dlg.ShowDialog() == true) Model.LoadFile(dlg.FileName);
    }

    private void ClearFile_Click(object sender, RoutedEventArgs e) => Model?.LoadFile(null);
    private void Play_Click(object sender, RoutedEventArgs e) => Model?.PlayOrPause();
    private void StopPlay_Click(object sender, RoutedEventArgs e) => Model?.StopPlayer();
    private void Replay_Click(object sender, RoutedEventArgs e) => Model?.Replay();
    private void Rew_Click(object sender, RoutedEventArgs e) => Model?.Rewind();
    private void Ff_Click(object sender, RoutedEventArgs e) => Model?.FastForward();

    private void SeekBar_Down(object sender, MouseButtonEventArgs e) => SeekBar.Focus();
    private void SeekBar_Up(object sender, MouseButtonEventArgs e) => Model?.Seek(SeekBar.Value);
    private void SeekBar_KeyUp(object sender, KeyEventArgs e)
    {
        if (e.Key is Key.Left or Key.Right or Key.Up or Key.Down or Key.Home or Key.End or Key.PageUp or Key.PageDown)
            Model?.Seek(SeekBar.Value);
    }
}
