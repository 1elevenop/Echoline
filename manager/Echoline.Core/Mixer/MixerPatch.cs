namespace Echoline.Core.Mixer;

public sealed record PatchOutput(string Label, Param Source);

public sealed class MixerPatch
{
    public IReadOnlyList<string> Sources { get; }
    public IReadOnlyList<PatchOutput> Outputs { get; }
    public Param AfterFader { get; }
    public Param OutputLimiter { get; }
    public IEnumerable<Param> Parameters => [AfterFader, OutputLimiter, .. Outputs.Select(o => o.Source)];

    internal MixerPatch(Action<Param> send)
    {
        string[] speakers = ["L", "R", "C", "LFE", "Rear L", "Rear R", "Side L", "Side R"];
        var sources = new List<string> { "Original bus channel" };
        for (int i = 0; i < 5; i++)
            foreach (var speaker in speakers.Take(2)) sources.Add($"Input {i + 1} · {speaker}");
        for (int i = 0; i < 3; i++)
            foreach (var speaker in speakers) sources.Add($"Apps {i + 1} · {speaker}");
        Sources = sources;
        Outputs = speakers.Select((label, i) => new PatchOutput(label, new Param($"Patch.composite[{i}]", 0, send))).ToArray();
        AfterFader = new Param("Patch.PostFaderComposite", 0, send);
        OutputLimiter = new Param("Option.OutLimiter", 1, send);
    }
}
