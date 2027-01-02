using System.IO;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;
using Echoline.Core.Mixer;
using Microsoft.Win32;

namespace Echoline.Gui.Mixer;

public partial class MidiWindow : Window
{
    private const string Filter = "Echoline MIDI mapping|*.json";
    private readonly MidiMap _map;
    private readonly MixerModel _model;
    private readonly DispatcherTimer _feedback = new() { Interval = TimeSpan.FromMilliseconds(50) };
    private readonly IntPtr[] _inputs = new IntPtr[2];
    private IntPtr _output;
    private HwndSource? _source;
    private int _ticks;

    public MidiWindow(MixerModel model)
    {
        InitializeComponent();
        _model = model;
        _map = new MidiMap(model);
        _map.Send += value =>
        {
            if (_output != IntPtr.Zero) Check(Native.midiOutShortMsg(_output, value), "Send feedback");
        };
        Target.ItemsSource = _map.Targets.ToList();
        Mode.ItemsSource = Enum.GetValues<MidiMode>();
        Lights.ItemsSource = Enum.GetValues<Feedback>();
        Target.SelectedIndex = Mode.SelectedIndex = Lights.SelectedIndex = 0;
        Rows.ItemsSource = _map.Rows;
        SourceInitialized += (_, _) =>
        {
            _source = HwndSource.FromHwnd(new WindowInteropHelper(this).Handle);
            _source?.AddHook(Message);
            ScanDevices();
        };
        Closed += (_, _) => { _source?.RemoveHook(Message); Disconnect(); };
        _feedback.Tick += (_, _) =>
        {
            if (!_model.IsRunning) { Disconnect(); return; }
            try { _map.UpdateLights(++_ticks % 20 == 0); }
            catch (EngineException e) { Disconnect(); Info.Text = e.Message; }
        };
    }

    private void Scan_Click(object sender, RoutedEventArgs e) => ScanDevices();

    private void ScanDevices()
    {
        var names = new List<string> { "None" };
        for (uint i = 0; i < Native.midiInGetNumDevs(); i++)
            names.Add(Native.midiInGetDevCapsW(i, out var caps, (uint)Marshal.SizeOf<InputCaps>()) == 0 ? caps.Name : $"Input {i + 1}");
        First.ItemsSource = Second.ItemsSource = names;
        var outputs = new List<string> { "None" };
        for (uint i = 0; i < Native.midiOutGetNumDevs(); i++)
            outputs.Add(Native.midiOutGetDevCapsW(i, out var caps, (uint)Marshal.SizeOf<OutputCaps>()) == 0 ? caps.Name : $"Output {i + 1}");
        Output.ItemsSource = outputs;
        First.SelectedIndex = Second.SelectedIndex = Output.SelectedIndex = 0;
        Info.Text = $"{names.Count - 1} MIDI inputs · {outputs.Count - 1} outputs";
    }

    private static void Check(uint error, string operation)
    {
        if (error != 0) throw new EngineException($"{operation} · Windows MIDI error {error}.");
    }

    private void Connect_Click(object sender, RoutedEventArgs e)
    {
        if (_feedback.IsEnabled) { Disconnect(); return; }
        if (_source == null || (First.SelectedIndex <= 0 && Second.SelectedIndex <= 0))
        { Info.Text = "Choose a MIDI input."; return; }
        if (First.SelectedIndex == Second.SelectedIndex)
        { Info.Text = "Choose different inputs."; return; }
        try
        {
            if (Output.SelectedIndex > 0)
                Check(Native.midiOutOpen(out _output, (uint)(Output.SelectedIndex - 1), 0, 0, 0), "Open output");
            int[] ports = [First.SelectedIndex, Second.SelectedIndex];
            for (int i = 0; i < ports.Length; i++)
            {
                if (ports[i] <= 0) continue;
                Check(Native.midiInOpen(out _inputs[i], (uint)(ports[i] - 1), _source.Handle, 0, 0x10000), "Open input");
                Check(Native.midiInStart(_inputs[i]), "Start input");
            }
            _feedback.Start();
            Scan.IsEnabled = Devices.IsEnabled = false;
            Learn.IsEnabled = true;
            Connect.Content = "Disconnect";
            Info.Text = "Listening for notes and control changes.";
        }
        catch (EngineException ex) { Disconnect(); Info.Text = ex.Message; }
    }

    private void Disconnect()
    {
        _feedback.Stop();
        _map.Disconnect();
        for (int i = 0; i < 2; i++)
        {
            if (_inputs[i] == IntPtr.Zero) continue;
            Native.midiInStop(_inputs[i]);
            Native.midiInReset(_inputs[i]);
            Native.midiInClose(_inputs[i]);
            _inputs[i] = IntPtr.Zero;
        }
        if (_output != IntPtr.Zero) Native.midiOutClose(_output);
        _output = IntPtr.Zero;
        Learn.IsChecked = Learn.IsEnabled = false;
        Scan.IsEnabled = Devices.IsEnabled = true;
        Connect.Content = "Connect";
        Info.Text = "Disconnected.";
    }

    private IntPtr Message(IntPtr hwnd, int msg, IntPtr w, IntPtr l, ref bool handled)
    {
        if (!_feedback.IsEnabled || w == IntPtr.Zero || !_model.IsRunning) return IntPtr.Zero;
        int device = Array.IndexOf(_inputs, w);
        if (device < 0) return IntPtr.Zero;
        if (msg == 0x3c2)
        {
            _map.Disconnect();
            Info.Text = "MIDI input closed. Reconnect to continue.";
        }
        if (msg != 0x3c3) return IntPtr.Zero;
        int value = (int)l.ToInt64();
        if (Learn.IsChecked == true)
        {
            if ((value & 0xf0) == 0x80 || Target.SelectedItem is not string target ||
                Mode.SelectedItem is not MidiMode mode || Lights.SelectedItem is not Feedback feedback) return IntPtr.Zero;
            var row = MidiMap.Learn(device, value, target, mode, feedback);
            if (row == null) return IntPtr.Zero;
            try
            {
                _map.Assign(row);
                Rows.Items.Refresh();
                Info.Text = $"Learned {row.Source} → {row.Target}";
            }
            catch (EngineException ex) { Info.Text = ex.Message; }
            Learn.IsChecked = false;
        }
        else _map.Receive(device, value);
        return IntPtr.Zero;
    }

    private void Remove_Click(object sender, RoutedEventArgs e)
    {
        if (Rows.SelectedItem is not MidiBinding row) return;
        _map.Remove(row);
        Rows.Items.Refresh();
    }

    private void Open_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Filter = Filter };
        if (dialog.ShowDialog(this) != true) return;
        FileAction(() => { _map.Load(dialog.FileName); Rows.Items.Refresh(); }, "Map opened.");
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new SaveFileDialog { Filter = Filter, DefaultExt = ".json" };
        if (dialog.ShowDialog(this) == true) FileAction(() => _map.Save(dialog.FileName), "Map saved.");
    }

    private void FileAction(Action action, string success)
    {
        try { action(); Info.Text = success; }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or EngineException)
        { Info.Text = ex.Message; }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct InputCaps
    {
        public ushort Manufacturer, Product;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        public uint Support;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct OutputCaps
    {
        public ushort Manufacturer, Product;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        public ushort Technology, Voices, Notes, Mask;
        public uint Support;
    }

    private static class Native
    {
        [DllImport("winmm.dll")] internal static extern uint midiInGetNumDevs();
        [DllImport("winmm.dll")] internal static extern uint midiOutGetNumDevs();
        [DllImport("winmm.dll", ExactSpelling = true)] internal static extern uint midiInGetDevCapsW(nuint id, out InputCaps caps, uint size);
        [DllImport("winmm.dll", ExactSpelling = true)] internal static extern uint midiOutGetDevCapsW(nuint id, out OutputCaps caps, uint size);
        [DllImport("winmm.dll")] internal static extern uint midiInOpen(out IntPtr port, uint id, IntPtr window, nuint instance, uint flags);
        [DllImport("winmm.dll")] internal static extern uint midiInStart(IntPtr port);
        [DllImport("winmm.dll")] internal static extern uint midiInStop(IntPtr port);
        [DllImport("winmm.dll")] internal static extern uint midiInReset(IntPtr port);
        [DllImport("winmm.dll")] internal static extern uint midiInClose(IntPtr port);
        [DllImport("winmm.dll")] internal static extern uint midiOutOpen(out IntPtr port, uint id, nuint callback, nuint instance, uint flags);
        [DllImport("winmm.dll")] internal static extern uint midiOutShortMsg(IntPtr port, int message);
        [DllImport("winmm.dll")] internal static extern uint midiOutClose(IntPtr port);
    }
}
