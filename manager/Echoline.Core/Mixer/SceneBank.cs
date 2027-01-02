using System.Text.Json;
using System.Text.Json.Nodes;

namespace Echoline.Core.Mixer;

public sealed record Scene(string Name, string Comment, int Key, JsonObject Mix);

/// One file per slot so a failed write leaves the rest of the bank intact.
public sealed class SceneBank(string directory)
{
    public const int Count = 64;
    public static string DefaultDirectory => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Echoline", "Scenes");
    private readonly Scene?[] _slots = new Scene?[Count];
    public Scene? this[int slot] => _slots[slot];
    public bool Occupied(int slot) => File.Exists(FileFor(slot));
    public void Clear(int slot)
    {
        if (slot is < 0 or >= Count) throw new EngineException("Choose a slot from 1 to 64.");
        File.Delete(FileFor(slot));
        _slots[slot] = null;
    }
    public int FindKey(int key) => key is >= 1 and <= 24 ? Array.FindIndex(_slots, s => s?.Key == key) : -1;

    private string FileFor(int slot) => Path.Combine(directory, $"scene-{slot + 1:D2}.json");

    public static async Task<Scene> ReadAsync(string path)
    {
        await using var input = File.OpenRead(path);
        if (input.Length > 65536) throw new EngineException("Scene exceeds 64 KiB.");
        var scene = await JsonSerializer.DeserializeAsync<Scene>(input).ConfigureAwait(false) ?? throw new EngineException("Empty scene.");
        Validate(scene);
        return scene;
    }

    private static void Validate(Scene scene)
    {
        if (string.IsNullOrWhiteSpace(scene.Name) || scene.Name.Length > 60 || scene.Comment == null ||
            scene.Comment.Length > 500 || scene.Key is < 0 or > 24 || scene.Mix == null ||
            scene.Mix["params"] is not JsonObject || scene.Mix["other"] is not JsonObject ||
            scene.Mix["labels"] is not JsonObject)
            throw new EngineException("Invalid scene metadata or settings.");
    }

    public async Task<List<string>> ReadBankAsync()
    {
        var errors = new List<string>();
        for (int i = 0; i < Count; i++)
        {
            if (!File.Exists(FileFor(i))) continue;
            try
            {
                var scene = await ReadAsync(FileFor(i)).ConfigureAwait(false);
                CheckKey(i, scene.Key);
                _slots[i] = scene;
            }
            catch (Exception e) when (e is JsonException or EngineException or IOException or UnauthorizedAccessException)
            {
                errors.Add($"Slot {i + 1} · {e.Message}");
            }
        }
        return errors;
    }

    private void CheckKey(int slot, int key)
    {
        int other = FindKey(key);
        if (other >= 0 && other != slot) throw new EngineException($"F{key} belongs to slot {other + 1}.");
    }

    public async Task SaveAsync(int slot, Scene scene)
    {
        if (slot is < 0 or >= Count) throw new EngineException("Choose a slot from 1 to 64.");
        CheckKey(slot, scene.Key);
        Directory.CreateDirectory(directory);
        await ExportAsync(FileFor(slot), scene);
        _slots[slot] = scene;
    }

    public static async Task ExportAsync(string path, Scene scene)
    {
        Validate(scene);
        byte[] data = JsonSerializer.SerializeToUtf8Bytes(scene);
        if (data.Length > 65536 || JsonSerializer.SerializeToUtf8Bytes(new { verb = "scene", mix = scene.Mix }).Length > 65536)
            throw new EngineException("Scene exceeds 64 KiB.");
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            await File.WriteAllBytesAsync(temp, data);
            File.Move(temp, path, true);
        }
        finally { File.Delete(temp); }
    }
}
