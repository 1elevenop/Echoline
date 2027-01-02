using System.Text.Json;

namespace Echoline.Core.Mixer;

public sealed record MacroButton(string Label, int Color, bool Toggle, int Shortcut, string Press, string Release,
    string Image = "");

public sealed class MacroBank(string path)
{
    public const int Count = 80;
    public static readonly string[] Colors = ["Default", "Blue", "Green", "Red", "Orange", "Purple"];
    private readonly MacroButton?[] _buttons = new MacroButton?[Count];
    public MacroButton? this[int i] => _buttons[i];
    public int KeySlot(int key) => key is >= 1 and <= 24 ? Array.FindIndex(_buttons, b => b?.Shortcut == key) : -1;

    private static void Validate(MacroButton b)
    {
        if (string.IsNullOrWhiteSpace(b.Label) || b.Label.Length > 40 || b.Color < 0 || b.Color >= Colors.Length ||
            b.Shortcut is < 0 or > 24 || b.Press == null || b.Release == null || b.Image == null ||
            b.Image.Length > 1024 || b.Press.Length > 4096 || b.Release.Length > 4096)
            throw new EngineException("Invalid macro. Use a label and up to 4096 characters per script.");
        MixerScript.Validate(b.Press);
        if (!string.IsNullOrWhiteSpace(b.Release)) MixerScript.Validate(b.Release);
    }

    public async Task LoadAsync()
    {
        if (!File.Exists(path)) return;
        await using var file = File.OpenRead(path);
        if (file.Length > 4 * 1024 * 1024) throw new EngineException("Macro file exceeds 4 MiB.");
        var saved = await JsonSerializer.DeserializeAsync<MacroButton?[]>(file);
        if (saved?.Length != Count) throw new EngineException("Expected 80 macro slots.");
        var keys = new HashSet<int>();
        foreach (var b in saved.OfType<MacroButton>())
        {
            Validate(b);
            if (b.Shortcut != 0 && !keys.Add(b.Shortcut)) throw new EngineException($"Duplicate Ctrl+F{b.Shortcut}.");
        }
        saved.CopyTo(_buttons, 0);
    }

    public async Task SaveAsync(int index, MacroButton? button)
    {
        if (index is < 0 or >= Count) throw new EngineException("Choose a macro from 1 to 80.");
        if (button != null)
        {
            Validate(button);
            int other = KeySlot(button.Shortcut);
            if (other >= 0 && other != index) throw new EngineException($"Ctrl+F{button.Shortcut} belongs to button {other + 1}.");
        }
        var next = (MacroButton?[])_buttons.Clone();
        next[index] = button;
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            byte[] data = JsonSerializer.SerializeToUtf8Bytes(next);
            if (data.Length > 4 * 1024 * 1024) throw new EngineException("Macro file exceeds 4 MiB.");
            await File.WriteAllBytesAsync(temp, data);
            File.Move(temp, path, true);
            _buttons[index] = button;
        }
        finally { File.Delete(temp); }
    }
}

/// Press and release share one state machine for pointer, keyboard and MIDI.
public sealed class MacroPad(MacroBank bank, Func<string, CancellationToken, Task> run)
{
    private readonly CancellationTokenSource?[] _active = new CancellationTokenSource?[MacroBank.Count];
    public bool IsOn(int index) => _active[index] != null;
    public event Action<int>? Changed;
    public event Action<string>? Error;

    public void Press(int i)
    {
        if (bank[i] is not { } button) return;
        if (IsOn(i))
        {
            if (button.Toggle) Release(i, true);
            return;
        }
        var cts = new CancellationTokenSource();
        _active[i] = cts;
        Changed?.Invoke(i);
        _ = Execute(i, button.Press, cts);
    }

    public void Release(int i, bool force = false)
    {
        if (_active[i] is not { } active || bank[i] is not { } button || (button.Toggle && !force)) return;
        _active[i] = null;
        active.Cancel();
        active.Dispose();
        Changed?.Invoke(i);
        if (!string.IsNullOrWhiteSpace(button.Release)) _ = Execute(i, button.Release, null);
    }

    public void ReleaseAll()
    {
        for (int i = 0; i < MacroBank.Count; i++) Release(i, true);
    }

    private async Task Execute(int i, string script, CancellationTokenSource? source)
    {
        try { await run(script, source?.Token ?? default); }
        catch (OperationCanceledException) when (source?.IsCancellationRequested == true) { }
        catch (Exception ex) when (ex is EngineException or IOException or UnauthorizedAccessException or JsonException or ObjectDisposedException)
        {
            if (source != null && source == _active[i]) Release(i, true);
            Error?.Invoke($"Macro {i + 1} · {ex.Message}");
        }
    }
}
