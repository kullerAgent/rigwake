namespace RigWake.Setup;

/// <summary>
/// Where the RigWake app is hosted. Not a secret: the pairing key is the lock. The site's address is
/// not written here. The build reads it from wake/site-address.txt, which git does not keep, and
/// writes it as <c>Site</c> into the other half of this class (SiteAddress.targets).
/// </summary>
internal static partial class AppAddress
{
    public const string Url = Site + "/";
}
