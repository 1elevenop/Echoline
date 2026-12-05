using System.Windows;

namespace Echoline.Gui.Controls;

/// <summary>Whether ambient animation runs: off when Windows' "Animation effects" is off or the user picked reduced motion.</summary>
public static class Motion
{
    public static bool Reduced { get; set; }
    public static bool Enabled => !Reduced && SystemParameters.ClientAreaAnimation;
    /// <summary>Raised when <see cref="Reduced"/> changes, so running animations can stop or start.</summary>
    public static event Action? Changed;
    public static void Set(bool reduced)
    {
        Reduced = reduced;
        Changed?.Invoke();
    }
}
