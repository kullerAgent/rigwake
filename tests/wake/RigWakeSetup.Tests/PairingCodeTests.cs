using System.Buffers.Text;
using System.Text;
using System.Text.Json;
using RigWake.Setup;

namespace RigWakeSetup.Tests;

public class PairingCodeTests
{
    private const string Key = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";  // bytes 00..1f
    private const string Commands = "rw-QEFCQ0RFRkdISUpLTE1OTw";
    private const string Status = "rw-UFFSU1RVVldYWVpbXF1eXw";

    private static string Code(string json) => PairingCode.Prefix + Base64Url.EncodeToString(Encoding.UTF8.GetBytes(json));

    private static string Fields(string v = "1", string k = Key, string c = Commands, string s = Status) =>
        $$"""{"v":{{v}},"k":"{{k}}","c":"{{c}}","s":"{{s}}"}""";

    [Fact]
    public void AcceptsTheSharedTestVector()
    {
        using var vectors = JsonDocument.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "test-vectors.json")));
        var pairing = vectors.RootElement.GetProperty("pairing")[0];
        Assert.Equal(Code(Fields()), pairing.GetProperty("code").GetString());
        Assert.Null(PairingCode.Check(pairing.GetProperty("code").GetString()!));
    }

    [Theory]
    [InlineData("eyJ2IjoxfQ", "no rigwake: prefix")]
    [InlineData("rigwake:***", "not base64url")]
    [InlineData("rigwake:bm90IGpzb24", "not JSON")]
    public void RejectsWhatIsNotACode(string code, string problem) => Assert.Equal(problem, PairingCode.Check(code));

    [Fact]
    public void RejectsWrongFields()
    {
        Assert.Equal("wrong version", PairingCode.Check(Code(Fields(v: "2"))));
        Assert.Equal("wrong version", PairingCode.Check(Code(Fields(v: "\"1\""))));
        Assert.Equal("bad key", PairingCode.Check(Code(Fields(k: Key[..^2]))));
        Assert.Equal("bad key", PairingCode.Check(Code(Fields(k: "!!"))));
        Assert.Equal("bad channel", PairingCode.Check(Code(Fields(c: "rw-short"))));
        Assert.Equal("bad channel", PairingCode.Check(Code(Fields(s: "xx-UFFSU1RVVldYWVpbXF1eXw"))));
        Assert.Equal("same channel twice", PairingCode.Check(Code(Fields(s: Commands))));
        Assert.Equal("wrong fields", PairingCode.Check(Code("""{"v":1}""")));
        Assert.Equal("wrong fields", PairingCode.Check(Code("[1,2,3,4]")));
    }
}
