using RigWake.Setup;

namespace RigWakeSetup.Tests;

public class AppAddressTests
{
    [Fact]
    public void IsAnHttpsSiteRoot()
    {
        var uri = new Uri(AppAddress.Url);
        Assert.Equal(Uri.UriSchemeHttps, uri.Scheme);
        Assert.Equal("/", uri.AbsolutePath);
        Assert.Empty(uri.Query);
        Assert.Empty(uri.Fragment);
    }

    [Fact]
    public void FitsInAQrCode()
    {
        using var image = QrImage.Make(AppAddress.Url, 4);
        Assert.True(image.Width > 0);
    }
}
