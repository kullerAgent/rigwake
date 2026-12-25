using System.IO.Ports;
using Microsoft.Win32;

namespace RigWake.Setup;

/// <summary>Lists COM ports and spots the wake box's: its CP210x USB chip registers as \Device\Silabser&lt;n&gt;.</summary>
internal static class BoxPortFinder
{
    public static IReadOnlyList<string> PortNames() =>
        SerialPort.GetPortNames().Distinct(StringComparer.OrdinalIgnoreCase).OrderBy(PortNumber).ToList();

    /// <summary>The box's port, or null if no CP210x is plugged in. Only reads the registry.</summary>
    public static string? FindBoxPort()
    {
        using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DEVICEMAP\SERIALCOMM");
        if (key is null) return null;
        return PickBoxPort(key.GetValueNames().Select(name => KeyValuePair.Create(name, key.GetValue(name) as string ?? "")));
    }

    /// <summary>From SERIALCOMM's entries (device → port), the lowest-numbered CP210x port.</summary>
    public static string? PickBoxPort(IEnumerable<KeyValuePair<string, string>> serialComm) =>
        serialComm
            .Where(e => e.Key.Contains("Silabser", StringComparison.OrdinalIgnoreCase)
                && e.Value.StartsWith("COM", StringComparison.OrdinalIgnoreCase))
            .Select(e => e.Value)
            .OrderBy(PortNumber)
            .FirstOrDefault();

    private static int PortNumber(string name) =>
        name.Length > 3 && int.TryParse(name.AsSpan(3), out var n) ? n : int.MaxValue;
}
