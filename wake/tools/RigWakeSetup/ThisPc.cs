using System.Net;
using System.Net.NetworkInformation;
using System.Runtime.InteropServices;

namespace RigWake.Setup;

/// <summary>This PC's network adapter, as the box needs it for `set pcmac`.</summary>
internal static class ThisPc
{
    /// <summary>An adapter's name as Windows shows it ("Wi-Fi", "Ethernet"), and its MAC.</summary>
    public sealed record Adapter(string Name, byte[] Mac);

    [DllImport("iphlpapi.dll")]
    private static extern int GetBestInterface(uint destAddr, out uint bestIfIndex);

    /// <summary>
    /// The adapter that carries the default route, or null if there's none, or if
    /// it's a tunnel (a VPN's MAC would never be seen by the box). Asks Windows'
    /// routing table about a documentation address (192.0.2.1); nothing is sent.
    /// </summary>
    public static Adapter? DefaultRouteAdapter()
    {
        var dest = BitConverter.ToUInt32(IPAddress.Parse("192.0.2.1").GetAddressBytes());
        if (GetBestInterface(dest, out var index) != 0) return null;
        try
        {
            foreach (var nic in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (!nic.Supports(NetworkInterfaceComponent.IPv4)) continue;
                if (nic.GetIPProperties().GetIPv4Properties()?.Index != index) continue;
                if (nic.NetworkInterfaceType is NetworkInterfaceType.Tunnel or NetworkInterfaceType.Ppp) return null;
                var mac = nic.GetPhysicalAddress().GetAddressBytes();
                return mac.Length == 6 && mac.Any(b => b != 0) ? new Adapter(nic.Name, mac) : null;
            }
        }
        catch (NetworkInformationException)
        {
        }
        return null;
    }
}
