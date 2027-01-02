using System.ComponentModel;
using System.Net;
using System.Net.NetworkInformation;
using System.Windows;
using System.Windows.Controls;
using Echoline.Core.Mixer;

namespace Echoline.Gui.Mixer;

public partial class NetworkWindow : Window
{
    private readonly MixerModel _model;
    private StreamControls? _editing;

    public NetworkWindow(MixerModel model)
    {
        _model = model;
        InitializeComponent();
        DataContext = model;
        model.PropertyChanged += Changed;
        Closed += (_, _) => model.PropertyChanged -= Changed;
        UpdateStatus();
    }

    private void Changed(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MixerModel.Network)) UpdateStatus();
    }

    private void StreamChanged(object sender, SelectionChangedEventArgs e)
    {
        _editing = null;
        UpdateStatus();
    }

    private void UpdateStatus()
    {
        if (Streams.SelectedItem is not StreamControls stream || _model.Network is not { } network) return;
        var status = (stream.Output ? network.Outstreams : network.Instreams).ElementAtOrDefault(stream.Index);
        if (status == null) return;
        Health.Text = $"{status.State} · {status.Packets} packets · {status.Errors} errors  {status.LastError}";
        if (_editing == stream) return;
        _editing = stream;
        StreamName.Text = status.Name;
        Address.Text = status.Ip;
        Result.Text = "";
    }

    private void Use_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { DataContext: HeardStream heard } || _editing == null) return;
        StreamName.Text = heard.Name;
        Address.Text = heard.Ip;
        Result.Text = $"Stream on port {heard.Port}. Apply to use this name and address.";
    }

    private async void Apply_Click(object sender, RoutedEventArgs e)
    {
        if (_editing is not { } stream) return;
        try
        {
            await _model.ConfigureEndpoint(stream.Output, stream.Index, StreamName.Text.Trim(), Address.Text.Trim());
            Result.Text = $"Applied to {stream.Label}.";
        }
        catch (EngineException ex) { Result.Text = ex.Message; }
    }

    private async void Ping_Click(object sender, RoutedEventArgs e)
    {
        if (!IPAddress.TryParse(Address.Text.Trim(), out var ip) || ip.AddressFamily != System.Net.Sockets.AddressFamily.InterNetwork
            || ip.Equals(IPAddress.Any) || ip.GetAddressBytes()[0] >= 224 || ip.GetAddressBytes()[3] == 255)
        {
            Result.Text = "Enter a single IPv4 host address.";
            return;
        }
        try
        {
            using var ping = new Ping();
            var response = await ping.SendPingAsync(ip, 1200);
            Result.Text = response.Status == IPStatus.Success ? $"{ip} · {response.RoundtripTime} ms" : $"{ip} · {response.Status}";
        }
        catch (PingException ex) { Result.Text = ex.Message; }
    }
}
