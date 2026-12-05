using System.Windows;
using System.Windows.Controls;
using Echoline.Core;

namespace Echoline.Gui;

/// <summary>Add a cable, or change one: name, format and safety gap, checked with the driver's rules.</summary>
public partial class CableDialog : Window
{
    private static readonly (int Value, string Text)[] ChannelChoices =
        [(1, "1 (mono)"), (2, "2 (stereo)"), (4, "4 (quad)"), (6, "6 (5.1)"), (8, "8 (7.1)")];

    public CableConfig? Result { get; private set; }

    public CableDialog(CableConfig current, bool isNew)
    {
        InitializeComponent();
        Title = isNew ? "Add cable" : $"Cable settings: {current.Name}";
        OkButton.Content = isNew ? "Add" : "Save";
        RestartNote.Visibility = isNew ? Visibility.Collapsed : Visibility.Visible;

        NameBox.Text = current.Name;
        Fill(RateBox, CableConfig.SampleRates.Select(r => (r, $"{r} Hz")), current.SampleRate);
        Fill(BitsBox, CableConfig.BitDepths.Select(b => (b, b == 24 ? "24 (in 32)" : b == 32 ? "32 (float)" : $"{b}")), current.BitsPerSample);
        Fill(ChannelsBox, ChannelChoices, current.Channels);
        SafetyBox.Text = current.SafetyFrames.ToString();

        RateBox.SelectionChanged += (_, _) => OnRateChanged(current);
        UpdateHint();
        Loaded += (_, _) => { NameBox.Focus(); NameBox.SelectAll(); };
    }

    private static void Fill(ComboBox box, IEnumerable<(int Value, string Text)> items, int selected)
    {
        foreach (var (v, t) in items) box.Items.Add(new ComboBoxItem { Content = t, Tag = v, IsSelected = v == selected });
        if (box.SelectedIndex < 0) box.SelectedIndex = 0;
    }

    private static int Value(ComboBox box) => (int)((ComboBoxItem)box.SelectedItem).Tag;

    // A new rate moves a minimum gap to the new rate's minimum, like `echoline set`.
    private void OnRateChanged(CableConfig current)
    {
        int rate = Value(RateBox);
        if (int.TryParse(SafetyBox.Text, out int s) && s <= CableConfig.MinSafetyFrames(current.SampleRate) || !int.TryParse(SafetyBox.Text, out _))
            SafetyBox.Text = CableConfig.MinSafetyFrames(rate).ToString();
        UpdateHint();
    }

    private void UpdateHint()
    {
        int rate = Value(RateBox);
        SafetyHint.Text = $"{CableConfig.MinSafetyFrames(rate)} (the lowest) to {CableConfig.MaxSafetyFrames(rate)} (500 ms) at {rate} Hz.";
    }

    private void Ok_Click(object sender, RoutedEventArgs e)
    {
        string name = NameBox.Text;
        int rate = Value(RateBox), bits = Value(BitsBox), ch = Value(ChannelsBox);
        string? err = CableConfig.ValidateName(name)
                      ?? CableConfig.ValidateFormat(rate, bits, ch)
                      ?? (int.TryParse(SafetyBox.Text, out int safety)
                          ? CableConfig.ValidateSafetyFrames(safety, rate)
                          : "The safety gap must be a whole number of frames.");
        if (err != null)
        {
            ErrorText.Text = err;
            return;
        }
        Result = new CableConfig(name, rate, bits, ch, int.Parse(SafetyBox.Text));
        DialogResult = true;
    }
}
