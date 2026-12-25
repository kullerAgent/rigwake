using System.Text;
using RigWake.Setup;

namespace RigWakeSetup.Tests;

public class BoxProtocolTests
{
    private static readonly byte[] HomeNet = Encoding.ASCII.GetBytes("HomeNet");

    [Theory]
    [InlineData("info", true)]
    [InlineData("wifi set 486f6d654e6574 7365637265743132", true)]
    [InlineData("", false)]
    [InlineData("info\nclick", false)]
    [InlineData("info\r", false)]
    [InlineData("info\tx", false)]
    [InlineData("café", false)]
    public void IsSafeLine_AllowsOnlyOneLineOfPlainAscii(string line, bool safe) =>
        Assert.Equal(safe, BoxProtocol.IsSafeLine(line));

    [Fact]
    public void IsSafeLine_AllowsUpTo255Characters()
    {
        Assert.True(BoxProtocol.IsSafeLine(new string('a', 255)));
        Assert.False(BoxProtocol.IsSafeLine(new string('a', 256)));
    }

    [Fact]
    public void CheckSsid_Allows1To32BytesWithoutZero()
    {
        Assert.Null(BoxProtocol.CheckSsid(HomeNet));
        Assert.Null(BoxProtocol.CheckSsid(Enumerable.Repeat((byte)'a', 32).ToArray()));
        Assert.NotNull(BoxProtocol.CheckSsid([]));
        Assert.NotNull(BoxProtocol.CheckSsid(Enumerable.Repeat((byte)'a', 33).ToArray()));
        Assert.NotNull(BoxProtocol.CheckSsid([0x41, 0x00, 0x42]));
    }

    [Theory]
    [InlineData("", true)]
    [InlineData("secret12", true)]
    [InlineData("secret1", false)]
    [InlineData("pass word with spaces ~!", true)]
    [InlineData("pässword", false)]
    [InlineData("0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef", true)]
    [InlineData("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg", false)]
    public void CheckPassword_FollowsWpa2Rules(string password, bool allowed) =>
        Assert.Equal(allowed, BoxProtocol.CheckPassword(password) is null);

    [Fact]
    public void CheckPassword_Allows63CharactersButNot65()
    {
        Assert.Null(BoxProtocol.CheckPassword(new string('x', 63)));
        Assert.NotNull(BoxProtocol.CheckPassword(new string('x', 65)));
    }

    [Fact]
    public void WifiSetLine_SendsLowercaseHex() =>
        Assert.Equal("wifi set 486f6d654e6574 7365637265743132", BoxProtocol.WifiSetLine(HomeNet, "secret12"));

    [Fact]
    public void WifiSetLine_LeavesOutThePasswordForAnOpenNetwork() =>
        Assert.Equal("wifi set 486f6d654e6574", BoxProtocol.WifiSetLine(HomeNet, ""));

    [Fact]
    public void WifiSetLine_FitsTheLongestNameAndPassword()
    {
        var line = BoxProtocol.WifiSetLine(Enumerable.Repeat((byte)0xff, 32).ToArray(), new string('~', 63));
        Assert.True(BoxProtocol.IsSafeLine(line));
    }

    [Fact]
    public void SetPcMacLine_UsesLowercaseColons()
    {
        Assert.Equal("set pcmac 02:00:5e:10:20:30", BoxProtocol.SetPcMacLine([0x02, 0x00, 0x5E, 0x10, 0x20, 0x30]));
        Assert.Throws<ArgumentException>(() => BoxProtocol.SetPcMacLine([1, 2, 3]));
    }

    [Theory]
    [InlineData("log wifi up", true)]
    [InlineData("RigWake ready 0.2.0 reset=poweron", true)]
    [InlineData("ÿ\u0003RigWake ready 0.2.0 reset=poweron", true)]
    [InlineData("login", false)]
    [InlineData("wifi ok", false)]
    public void IsEvent_SpotsLogLinesAndTheBanner(string line, bool isEvent) =>
        Assert.Equal(isEvent, BoxProtocol.IsEvent(line));

    [Fact]
    public void ParseResult_ReadsOkAndErrorReplies()
    {
        Assert.Equal(new BoxResult(true, ""), BoxProtocol.ParseResult("wifi ok", "wifi"));
        Assert.Equal(new BoxResult(true, "rigwake:abc"), BoxProtocol.ParseResult("pair ok rigwake:abc", "pair"));
        Assert.Equal(new BoxResult(false, "not_found"), BoxProtocol.ParseResult("wifi error not_found", "wifi"));
        Assert.Equal(new BoxResult(false, "unknown_command"), BoxProtocol.ParseResult("unknown command", "set"));
    }

    [Theory]
    [InlineData("wifi net 486f6d654e6574 -60 secured 6", "wifi")]
    [InlineData("settings ok", "set")]
    [InlineData("wifi ok", "pair")]
    [InlineData("log wifi ok", "wifi")]
    public void ParseResult_IgnoresOtherLines(string line, string word) =>
        Assert.Null(BoxProtocol.ParseResult(line, word));

    [Fact]
    public void ParseInfo_ReadsTheSummary()
    {
        string[] lines =
        [
            "version 0.2.0",
            "uptime_ms 81234",
            "reset_reason poweron",
            "relay off",
            "wifi up rssi=-64",
            "clock synced",
            "ntfy up publish_failures=0",
            "pairing paired commands=rw-QEF status=rw-UFF",
            "pc_mac set",
            "pc_ip auto",
            "ping_flag not_set",
            "verdict off phase idle",
            "budget status=0 total=0",
            "heap free=150000 min=140000",
            "end",
        ];
        Assert.Equal(new BoxInfo("0.2.0", "up", -64, true, "up", "paired", true, false), BoxProtocol.ParseInfo(lines));
    }

    [Fact]
    public void ParseInfo_MarksMissingLines() =>
        Assert.Equal(new BoxInfo("?", "?", 0, false, "?", "?", false, false), BoxProtocol.ParseInfo(["end"]));

    [Fact]
    public void Describe_SaysWhatTheOwnerNeeds()
    {
        var info = new BoxInfo("0.2.0", "up", -64, true, "up", "bench", false, true);
        Assert.Equal(
            "Wake box 0.2.0\nWi-Fi: connected (signal -64 dBm)\nPhone: not paired (test key only)\nThis PC: not set",
            BoxProtocol.Describe(info));
    }

    [Fact]
    public void ParseScan_ListsEachNetworkOnceStrongestFirst()
    {
        string[] lines =
        [
            "wifi net 486f6d654e6574 -71 secured 1",
            "wifi net  -40 secured 6",
            "wifi net 436166c3a9 -55 open 11",
            "wifi net 486f6d654e6574 -48 secured 6",
            "log wifi scan",
            "wifi scan end 4",
        ];
        var networks = BoxProtocol.ParseScan(lines);
        Assert.Equal(new[] { "HomeNet", "Café" }, networks.Select(n => n.Name));
        Assert.Equal(HomeNet, networks[0].SsidBytes);
        Assert.Equal(-48, networks[0].Rssi);
        Assert.Equal(6, networks[0].Channel);
        Assert.True(networks[0].Secured);
        Assert.False(networks[1].Secured);
    }

    [Fact]
    public void ParseScan_HandlesNoNetworks() => Assert.Empty(BoxProtocol.ParseScan(["wifi scan end 0"]));

    [Fact]
    public void ParseScan_ExplainsAnError()
    {
        var error = Assert.Throws<BoxException>(() => BoxProtocol.ParseScan(["wifi error busy"]));
        Assert.Contains("pressing the PC's power button", error.Message);
    }

    [Theory]
    [InlineData("wifi scan end 3", true)]
    [InlineData("wifi error scan_failed", true)]
    [InlineData("unknown command", true)]
    [InlineData("wifi net 486f6d654e6574 -60 secured 6", false)]
    public void IsScanEnd_StopsAtTheLastLine(string line, bool last) => Assert.Equal(last, BoxProtocol.IsScanEnd(line));

    [Fact]
    public void Explain_HasPlainWordsAndAFallback()
    {
        Assert.Equal("The password is wrong.", BoxProtocol.Explain("wifi", "wrong_password"));
        Assert.Contains("2.4 GHz", BoxProtocol.Explain("wifi", "not_found"));
        Assert.Contains("Wi-Fi first", BoxProtocol.Explain("pair", "no_wifi"));
        Assert.Equal("The box said: something_new", BoxProtocol.Explain("wifi", "something_new"));
    }

    [Fact]
    public void PickBoxPort_FindsTheCp210x()
    {
        KeyValuePair<string, string>[] serialComm =
        [
            new(@"\Device\BthModem0", "COM5"),
            new(@"\Device\Silabser0", "COM3"),
            new(@"\Device\BthModem1", "COM4"),
        ];
        Assert.Equal("COM3", BoxPortFinder.PickBoxPort(serialComm));
        Assert.Null(BoxPortFinder.PickBoxPort(serialComm.Where(e => e.Value != "COM3")));
    }

    [Fact]
    public void PickBoxPort_PicksTheLowestOfTwo() =>
        Assert.Equal("COM7", BoxPortFinder.PickBoxPort([new(@"\Device\Silabser1", "COM12"), new(@"\Device\Silabser0", "COM7")]));
}
