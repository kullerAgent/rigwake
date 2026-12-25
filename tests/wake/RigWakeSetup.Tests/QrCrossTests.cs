using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using QRCoder;

namespace RigWakeSetup.Tests;

/// <summary>
/// The QR squares across the two programs (full access, build step 2, Part K). Only
/// `wake\tools\screen.ps1 test` sets RIGWAKE_SCREEN_CROSS_DIR, to a fresh folder under
/// wake\screen\out; then this writes throwaway texts, and the squares this project's QR library
/// makes for each at level M with its quiet border, to qr-cross.json there. The helper's cargo test
/// makes the same texts with its own maker (qr.rs) and compares every square. Without the variable
/// it does nothing.
/// </summary>
public class QrCrossFile
{
    public const string Variable = "RIGWAKE_SCREEN_CROSS_DIR";

    [Fact]
    public void WritesThrowawayTextsAndTheirSquares()
    {
        var folder = Environment.GetEnvironmentVariable(Variable);
        if (string.IsNullOrEmpty(folder)) return;
        Assert.True(Directory.Exists(folder), "the cross-check folder doesn't exist");
        // Two of a pairing code's form and length, then the longest and the shortest text of each
        // version from 1 to 12 at level M, then a few lengths at random.
        var lengths = new List<int> { 179, 179, 1, 14, 15, 26, 27, 42, 43, 62, 63, 84, 85, 106, 107, 122, 123, 152, 153, 180, 181, 213, 214, 251, 252, 287 };
        for (var i = 0; i < 30; i++) lengths.Add(RandomNumberGenerator.GetInt32(1, 288));
        var samples = new List<Sample>();
        foreach (var length in lengths)
        {
            var text = Throwaway(length);
            using var generator = new QRCodeGenerator();
            using var data = generator.CreateQrCode(text, QRCodeGenerator.ECCLevel.M);
            var rows = data.ModuleMatrix
                .Select(row => string.Concat(Enumerable.Range(0, row.Length).Select(x => row[x] ? '1' : '0')))
                .ToArray();
            samples.Add(new Sample(text, rows));
        }
        var options = new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase };
        File.WriteAllText(Path.Combine(folder, "qr-cross.json"), JsonSerializer.Serialize(samples, options), new UTF8Encoding(false));
    }

    private sealed record Sample(string Text, string[] Rows);

    /// <summary>The characters of a throwaway text: none of them is in the library's other modes.</summary>
    private const string Letters = "abcdefghijklmnopqrstuvwxyz_";

    /// <summary>
    /// A throwaway text of `length` characters, of small letters and "_" only; at 179, a pairing
    /// code's prefix first. The helper writes every text in byte mode. This library may write a run
    /// of digits or capitals in a mode of its own, which is a valid code too but other squares, so
    /// the texts hold none: then byte mode is the only one.
    /// </summary>
    private static string Throwaway(int length)
    {
        var head = length == 179 ? "rigwake-screen:" : "";
        var text = new StringBuilder(head);
        while (text.Length < length) text.Append(Letters[RandomNumberGenerator.GetInt32(Letters.Length)]);
        return text.ToString()[..length];
    }
}
