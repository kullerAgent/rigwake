using System.Buffers.Text;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace RigWake.Setup;

/// <summary>
/// Checks a pairing code from `pair new` before it's shown as a QR code. The
/// format (the spec's "Pairing data") is "rigwake:" + base64url of
/// {"v":1,"k":"&lt;base64url of 32 bytes&gt;","c":"&lt;channel&gt;","s":"&lt;channel&gt;"}.
/// Nothing here keeps or logs the code.
/// </summary>
internal static partial class PairingCode
{
    public const string Prefix = "rigwake:";

    [GeneratedRegex("^rw-[A-Za-z0-9_-]{22}$")]
    private static partial Regex ChannelName();

    /// <summary>Null if the code is well formed, else what's wrong with it (never the code itself).</summary>
    public static string? Check(string code)
    {
        if (!code.StartsWith(Prefix, StringComparison.Ordinal)) return "no rigwake: prefix";
        byte[] json;
        try
        {
            json = Base64Url.DecodeFromChars(code.AsSpan(Prefix.Length));
        }
        catch (FormatException)
        {
            return "not base64url";
        }
        try
        {
            using var doc = JsonDocument.Parse(json);
            return CheckFields(doc.RootElement);
        }
        catch (JsonException)
        {
            return "not JSON";
        }
        finally
        {
            Array.Clear(json);
        }
    }

    private static string? CheckFields(JsonElement root)
    {
        if (root.ValueKind != JsonValueKind.Object || root.EnumerateObject().Count() != 4) return "wrong fields";
        if (!root.TryGetProperty("v", out var v) || v.ValueKind != JsonValueKind.Number || !v.TryGetInt32(out var version)
            || version != 1)
        {
            return "wrong version";
        }
        if (!root.TryGetProperty("k", out var k) || k.ValueKind != JsonValueKind.String) return "no key";
        byte[] key;
        try
        {
            key = Base64Url.DecodeFromChars(k.GetString().AsSpan());
        }
        catch (FormatException)
        {
            return "bad key";
        }
        var keyLength = key.Length;
        Array.Clear(key);
        if (keyLength != 32) return "bad key";
        if (!root.TryGetProperty("c", out var c) || c.ValueKind != JsonValueKind.String) return "bad channel";
        if (!root.TryGetProperty("s", out var s) || s.ValueKind != JsonValueKind.String) return "bad channel";
        var commands = c.GetString()!;
        var status = s.GetString()!;
        if (!ChannelName().IsMatch(commands) || !ChannelName().IsMatch(status)) return "bad channel";
        return commands == status ? "same channel twice" : null;
    }
}
