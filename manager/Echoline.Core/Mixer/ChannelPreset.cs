namespace Echoline.Core.Mixer;

public sealed record ChannelPreset(ChannelKind Kind, bool EqOnly, Dictionary<string, float> Settings);
