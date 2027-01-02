namespace Echoline.Core.Mixer;

public sealed record MixerSetting(string Caption, Param Param, double Minimum, double Maximum,
    double DefaultValue = 0, double Step = 0.5);
