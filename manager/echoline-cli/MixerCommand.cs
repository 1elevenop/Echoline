using System.Globalization;
using System.Text.Json;
using Echoline.Core.Mixer;

namespace Echoline.Cli;

public static class MixerCommand
{
    public static int Run(EngineClient client, string[] args, TextWriter output, TextWriter error)
    {
        try
        {
            switch (args)
            {
                case ["get", var key]:
                    output.WriteLine(client.Get([key])[0].ToString("R", CultureInfo.InvariantCulture));
                    break;
                case ["set", var name, var number] when double.TryParse(number, NumberStyles.Float,
                         CultureInfo.InvariantCulture, out var value) && double.IsFinite(value):
                    client.Set(name, value);
                    break;
                case ["run", var script]:
                    MixerScript.Run(client, script);
                    break;
                case ["run", "--file", var path]:
                    using (var file = File.OpenRead(path))
                    {
                        if (file.Length > 65536) throw new EngineException("Script exceeds 64 KiB.");
                        using var reader = new StreamReader(file);
                        MixerScript.Run(client, reader.ReadToEnd());
                    }
                    break;
                default:
                    error.WriteLine("Usage: echoline mixer get NAME | set NAME VALUE | run SCRIPT | run --file PATH");
                    return 2;
            }
            return 0;
        }
        catch (Exception ex) when (ex is EngineException or IOException or UnauthorizedAccessException or JsonException or ArgumentException)
        {
            error.WriteLine($"echoline mixer: {ex.Message}");
            return 1;
        }
    }
}
