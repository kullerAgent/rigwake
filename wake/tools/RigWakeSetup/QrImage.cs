using QRCoder;

namespace RigWake.Setup;

/// <summary>Draws a QR code straight into a bitmap, so it never exists as a file or an encoded image.</summary>
internal static class QrImage
{
    public static Bitmap Make(string text, int pixelsPerModule)
    {
        using var generator = new QRCodeGenerator();
        using var data = generator.CreateQrCode(text, QRCodeGenerator.ECCLevel.M);
        var modules = data.ModuleMatrix;  // includes the quiet zone
        var size = modules.Count * pixelsPerModule;
        var bitmap = new Bitmap(size, size);
        using var g = Graphics.FromImage(bitmap);
        g.Clear(Color.White);
        for (var y = 0; y < modules.Count; y++)
        {
            for (var x = 0; x < modules.Count; x++)
            {
                if (modules[y][x]) g.FillRectangle(Brushes.Black, x * pixelsPerModule, y * pixelsPerModule, pixelsPerModule, pixelsPerModule);
            }
        }
        return bitmap;
    }
}
