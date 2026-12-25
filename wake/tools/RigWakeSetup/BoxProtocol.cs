using System.Globalization;
using System.Text;

namespace RigWake.Setup;

/// <summary>A finished reply to a console command: "word ok [detail]" or "word error reason".</summary>
internal sealed record BoxResult(bool Ok, string Detail);

/// <summary>A network from `wifi scan`. <see cref="SsidBytes"/> are exactly what the box saw.</summary>
internal sealed record WifiNetwork(byte[] SsidBytes, string Name, int Rssi, bool Secured, int Channel);

/// <summary>The parts of `info` that Setup shows.</summary>
internal sealed record BoxInfo(
    string Version,
    string Wifi,
    int Rssi,
    bool ClockSynced,
    string Ntfy,
    string Pairing,
    bool PcMacSet,
    bool PingFlag);

/// <summary>An error the box reported, as a sentence for the owner.</summary>
internal sealed class BoxException(string message) : Exception(message);

/// <summary>
/// The box's USB console protocol (wake/firmware/README.md), without any I/O:
/// the lines Setup sends, and the parsing of the box's replies.
/// </summary>
internal static class BoxProtocol
{
    public const string Info = "info";
    public const string WifiScan = "wifi scan";
    public const string PairNew = "pair new";
    public const string PingFlagClear = "pingflag clear";

    /// <summary>The box drops console lines longer than 256 characters (`kConsoleMaxLine`); Setup stays below.</summary>
    public const int MaxLineLength = 255;

    /// <summary>
    /// One line of plain ASCII only. The box ends a command at every newline, so
    /// a control character could slip in a second command.
    /// </summary>
    public static bool IsSafeLine(string line) =>
        line.Length is > 0 and <= MaxLineLength && line.All(c => c is >= ' ' and <= '~');

    /// <summary>Null if the box accepts this network name, else why not.</summary>
    public static string? CheckSsid(byte[] ssid)
    {
        if (ssid.Length is < 1 or > 32) return "A Wi-Fi name is 1 to 32 bytes long.";
        return Array.IndexOf(ssid, (byte)0) >= 0 ? "A Wi-Fi name can't contain a zero byte." : null;
    }

    /// <summary>
    /// Null if WPA2 allows this password: empty (an open network), 8 to 63
    /// printable ASCII characters, or 64 hex digits. Else why not.
    /// </summary>
    public static string? CheckPassword(string password)
    {
        if (password.Length == 0) return null;
        if (password.Length == 64)
        {
            return password.All(Uri.IsHexDigit) ? null : "A 64-character password must be all hex digits.";
        }
        if (password.Length is < 8 or > 63) return "A Wi-Fi password is 8 to 63 characters long.";
        return password.All(c => c is >= ' ' and <= '~')
            ? null
            : "The box only takes passwords made of plain keyboard characters (no accents or emoji).";
    }

    /// <summary>`wifi set &lt;hex ssid&gt; [&lt;hex password&gt;]`, lowercase hex; no password word for an open network.</summary>
    public static string WifiSetLine(byte[] ssid, string password)
    {
        var line = "wifi set " + Convert.ToHexStringLower(ssid);
        if (password.Length == 0) return line;
        var bytes = Encoding.ASCII.GetBytes(password);
        try
        {
            return line + " " + Convert.ToHexStringLower(bytes);
        }
        finally
        {
            Array.Clear(bytes);
        }
    }

    /// <summary>`set pcmac aa:bb:cc:dd:ee:ff`.</summary>
    public static string SetPcMacLine(byte[] mac)
    {
        if (mac.Length != 6) throw new ArgumentException("A MAC address is 6 bytes.", nameof(mac));
        return "set pcmac " + string.Join(':', mac.Select(b => b.ToString("x2", CultureInfo.InvariantCulture)));
    }

    /// <summary>
    /// Lines the box prints on its own: `log …` events and the boot banner
    /// (unanchored, because a reset can put a few garbage bytes in front of it).
    /// </summary>
    public static bool IsEvent(string line) =>
        line.StartsWith("log ", StringComparison.Ordinal) || line.Contains("RigWake ready", StringComparison.Ordinal);

    /// <summary>The reply to a `word …` command ("wifi", "pair", "set", "pingflag"), or null if the line isn't one.</summary>
    public static BoxResult? ParseResult(string line, string word)
    {
        if (line == "unknown command") return new BoxResult(false, "unknown_command");
        if (line == word + " ok") return new BoxResult(true, "");
        if (line.StartsWith(word + " ok ", StringComparison.Ordinal)) return new BoxResult(true, line[(word.Length + 4)..]);
        if (line.StartsWith(word + " error ", StringComparison.Ordinal)) return new BoxResult(false, line[(word.Length + 7)..]);
        return null;
    }

    public static Func<string, bool> IsResultFor(string word) => line => ParseResult(line, word) is not null;

    public static bool IsInfoEnd(string line) => line is "end" or "unknown command";

    public static bool IsScanEnd(string line) =>
        line.StartsWith("wifi scan end", StringComparison.Ordinal)
        || line.StartsWith("wifi error ", StringComparison.Ordinal)
        || line == "unknown command";

    /// <summary>Reads `info`'s lines ("version 0.2.0", "wifi up rssi=-64", …). Unknown lines are skipped.</summary>
    public static BoxInfo ParseInfo(IEnumerable<string> lines)
    {
        string version = "?", wifi = "?", ntfy = "?", pairing = "?";
        int rssi = 0;
        bool clock = false, pcMac = false, pingFlag = false;
        foreach (var line in lines)
        {
            var w = line.Split(' ');
            if (w.Length < 2) continue;
            switch (w[0])
            {
                case "version": version = w[1]; break;
                case "wifi":
                    wifi = w[1];
                    if (w.Length > 2 && w[2].StartsWith("rssi=", StringComparison.Ordinal))
                    {
                        int.TryParse(w[2][5..], NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out rssi);
                    }
                    break;
                case "clock": clock = w[1] == "synced"; break;
                case "ntfy": ntfy = w[1]; break;
                case "pairing": pairing = w[1]; break;
                case "pc_mac": pcMac = w[1] == "set"; break;
                case "ping_flag": pingFlag = w[1] == "set"; break;
            }
        }
        return new BoxInfo(version, wifi, rssi, clock, ntfy, pairing, pcMac, pingFlag);
    }

    /// <summary>
    /// The networks in `wifi scan`'s lines ("wifi net &lt;hex ssid&gt; &lt;rssi&gt; open|secured &lt;channel&gt;"):
    /// hidden ones left out, one entry per name (the strongest), strongest first.
    /// Throws <see cref="BoxException"/> if the box answered `wifi error …`.
    /// </summary>
    public static IReadOnlyList<WifiNetwork> ParseScan(IEnumerable<string> lines)
    {
        var best = new Dictionary<string, WifiNetwork>(StringComparer.Ordinal);
        foreach (var line in lines)
        {
            if (ParseResult(line, "wifi") is { Ok: false } error) throw new BoxException(Explain("wifi", error.Detail));
            var w = line.Split(' ');  // a hidden network's name is empty: "wifi net  -70 secured 6"
            if (w.Length != 6 || w[0] != "wifi" || w[1] != "net" || w[2].Length == 0) continue;
            byte[] ssid;
            try
            {
                ssid = Convert.FromHexString(w[2]);
            }
            catch (FormatException)
            {
                continue;
            }
            if (!int.TryParse(w[3], NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var rssi)) continue;
            int.TryParse(w[5], NumberStyles.None, CultureInfo.InvariantCulture, out var channel);
            var key = Convert.ToHexStringLower(ssid);
            if (best.TryGetValue(key, out var seen) && seen.Rssi >= rssi) continue;
            best[key] = new WifiNetwork(ssid, Encoding.UTF8.GetString(ssid), rssi, w[4] == "secured", channel);
        }
        return best.Values
            .OrderByDescending(n => n.Rssi)
            .ThenBy(n => n.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();
    }

    /// <summary>`info` as four short lines for the window.</summary>
    public static string Describe(BoxInfo info)
    {
        var wifi = info.Wifi switch
        {
            "up" => $"connected (signal {info.Rssi} dBm)",
            "down" => "set up, not connected",
            "not_set" => "not set up",
            _ => info.Wifi,
        };
        var phone = info.Pairing switch
        {
            "paired" => "paired",
            "bench" => "not paired (test key only)",
            "none" => "not paired",
            _ => info.Pairing,
        };
        return $"Wake box {info.Version}\nWi-Fi: {wifi}\nPhone: {phone}\nThis PC: {(info.PcMacSet ? "known" : "not set")}";
    }

    /// <summary>A plain sentence for an error reason from the box.</summary>
    public static string Explain(string word, string reason) => (word, reason) switch
    {
        (_, "busy") => "The box is pressing the PC's power button right now. Try again in a few seconds.",
        (_, "unknown_command") => "The box didn't understand. Its firmware may be older than this tool.",
        (_, "save_failed") => "The box couldn't save the setting. Try again.",
        ("wifi", "not_found") =>
            "The box can't find that network. It only uses 2.4 GHz Wi-Fi: check the name, and that the router's 2.4 GHz band is on.",
        ("wifi", "wrong_password") => "The password is wrong.",
        ("wifi", "bad_fields") => "That network name or password isn't valid.",
        ("wifi", "scan_failed") => "The box couldn't scan for networks. Try again.",
        ("wifi", "failed") => "The box couldn't connect to that network. Try again.",
        ("pair", "no_wifi") => "The box needs Wi-Fi first (step 2).",
        ("pair", "failed") => "The box couldn't make a pairing. Try again.",
        ("set", "bad_mac") => "The box didn't accept this PC's network address.",
        _ => $"The box said: {reason}",
    };
}
