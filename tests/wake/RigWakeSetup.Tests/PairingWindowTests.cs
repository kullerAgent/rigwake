using RigWake.Setup;

namespace RigWakeSetup.Tests;

public class PairingWindowTests
{
    [Fact]
    public void TheWakePairingsTextIsUnchanged() => Assert.Equal(
        "Scan this with the RigWake app on your phone.\nDon't photograph or share it: it lets a phone switch this PC on.",
        MainForm.WakePairingText);

    [Fact]
    public void TheWindowShowsTheTextItIsGiven()
    {
        using var window = new PairingWindow(MainForm.WakePairingText);
        Assert.Equal(MainForm.WakePairingText, window.Instructions);
    }
}
