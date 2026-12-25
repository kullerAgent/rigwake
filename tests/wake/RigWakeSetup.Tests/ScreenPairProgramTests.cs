using System.ComponentModel;
using System.Reflection;
using RigWake.Setup;
using Does = RigWake.Setup.ScreenPairProgram.Does;

namespace RigWakeSetup.Tests;

/// <summary>
/// Pair screen… and Unpair screen (full access, build step 2, Part S): Setup starts the helper's
/// pairing program from Program Files as administrator, with one word, and says how it ended. No
/// test here starts a program or opens a window.
/// </summary>
public class ScreenPairProgramTests
{
    private static string ProgramFiles => Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);

    private static string System32 => Environment.GetFolderPath(Environment.SpecialFolder.System);

    [Fact]
    public void ThePairingProgramIsTheOneUnderProgramFilesAsWindowsNamesIt()
    {
        Assert.True(Path.IsPathFullyQualified(ProgramFiles));
        var expected = Path.Combine(ProgramFiles, "RigWake", "Screen", "rigwake-screen.exe");
        Assert.Equal(expected, ScreenPairProgram.ProgramPath);
        Assert.Equal(expected, ScreenPairProgram.Under(ProgramFiles));
        foreach (var does in new[] { Does.Pair, Does.Unpair })
        {
            Assert.Equal(expected, ScreenPairProgram.StartInfo(does, ScreenPairProgram.ProgramPath!, System32).FileName);
        }
    }

    [Fact]
    public void ItIsNeverLookedForInSetupsOwnFolder()
    {
        var path = ScreenPairProgram.ProgramPath!;
        Assert.True(Path.IsPathFullyQualified(path));
        foreach (var own in new[] { AppContext.BaseDirectory, Path.GetDirectoryName(typeof(MainForm).Assembly.Location)!, Environment.CurrentDirectory })
        {
            Assert.False(path.StartsWith(Path.TrimEndingDirectorySeparator(own) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase), own);
        }
        // A Program Files that Windows can't name, or a relative one, gives no path at all: never
        // one that Windows would look for in the current folder or along the search path.
        Assert.Null(ScreenPairProgram.Under(""));
        Assert.Null(ScreenPairProgram.Under("Program Files"));
        Assert.Null(ScreenPairProgram.Under(@"\Program Files"));
        Assert.Equal(ScreenPairProgram.InstallFirst, ScreenPairProgram.Missing(null));
        // The environment's names for the folder change nothing.
        var saved = new[] { "ProgramFiles", "ProgramW6432", "ProgramFiles(x86)" }
            .Select(name => (name, value: Environment.GetEnvironmentVariable(name))).ToList();
        var elsewhere = Path.Combine(Path.GetTempPath(), "rigwake-setup-test-" + Guid.NewGuid().ToString("N"));
        try
        {
            foreach (var (name, _) in saved) Environment.SetEnvironmentVariable(name, elsewhere);
            Assert.Equal(path, ScreenPairProgram.ProgramPath);
        }
        finally
        {
            foreach (var (name, value) in saved) Environment.SetEnvironmentVariable(name, value);
        }
    }

    [Fact]
    public void ItIsStartedAsAdministratorWithOneWord()
    {
        Assert.Equal("--pair", ScreenPairProgram.Word(Does.Pair));
        Assert.Equal("--unpair", ScreenPairProgram.Word(Does.Unpair));
        foreach (var does in new[] { Does.Pair, Does.Unpair })
        {
            var start = ScreenPairProgram.StartInfo(does, ScreenPairProgram.ProgramPath!, System32);
            // Windows' own prompt: the shell's "runas".
            Assert.True(start.UseShellExecute);
            Assert.Equal("runas", start.Verb);
            // Exactly one word, and nothing else on the command line.
            Assert.Equal(ScreenPairProgram.Word(does), start.Arguments);
            Assert.Empty(start.ArgumentList);
            Assert.DoesNotContain(' ', start.Arguments);
            // It starts in System32, as Windows names it, and Setup shows no dialog of its own.
            Assert.Equal(System32, start.WorkingDirectory);
            Assert.False(start.ErrorDialog);
        }
    }

    [Fact]
    public void EachExitCodeHasItsSentence()
    {
        foreach (var does in new[] { Does.Pair, Does.Unpair })
        {
            var sentences = Enumerable.Range(0, 6).Select(code => ScreenPairProgram.Sentence(does, code)).ToList();
            Assert.All(sentences, sentence => Assert.False(string.IsNullOrWhiteSpace(sentence)));
            Assert.Equal(6, sentences.Distinct().Count());
            // Any other code has one sentence of its own, which names the code.
            foreach (var other in new[] { 6, 7, 101, -1, 1223 })
            {
                var sentence = ScreenPairProgram.Sentence(does, other);
                Assert.DoesNotContain(sentence, sentences);
                Assert.Contains(other.ToString(System.Globalization.CultureInfo.InvariantCulture), sentence);
            }
            // 1 to 4 changed nothing, and say so.
            foreach (var code in new[] { 1, 2, 3, 4 })
            {
                Assert.Contains("nothing changed", ScreenPairProgram.Sentence(does, code));
            }
        }
        Assert.Equal(ScreenPairProgram.PairedText, ScreenPairProgram.Sentence(Does.Pair, 0));
        Assert.StartsWith("Unpaired.", ScreenPairProgram.Sentence(Does.Unpair, 0));
        Assert.Contains("administrator", ScreenPairProgram.Sentence(Does.Pair, 2));
        Assert.Contains("screenshots", ScreenPairProgram.Sentence(Does.Pair, 4));
    }

    [Fact]
    public void ANoAtWindowsPromptChangesNothingAndSaysSo()
    {
        // Windows' answer when the owner says No: ERROR_CANCELLED.
        Assert.Equal(ScreenPairProgram.NoAtPrompt, ScreenPairProgram.NotStarted(new Win32Exception(1223)));
        Assert.Contains("nothing changed", ScreenPairProgram.NoAtPrompt);
        Assert.Contains("No", ScreenPairProgram.NoAtPrompt);
        // Any other start that failed changes nothing either, and says that, not No.
        var other = ScreenPairProgram.NotStarted(new Win32Exception(5));
        Assert.NotEqual(ScreenPairProgram.NoAtPrompt, other);
        Assert.Contains("nothing changed", other);
    }

    [Fact]
    public void AMissingProgramSaysInstallFirst()
    {
        Assert.Contains(@"wake\tools\screen.ps1 install", ScreenPairProgram.InstallFirst);
        Assert.Contains("administrator", ScreenPairProgram.InstallFirst);
        var folder = Path.Combine(Path.GetTempPath(), "rigwake-setup-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(folder);
        try
        {
            var file = Path.Combine(folder, "rigwake-screen.exe");
            Assert.Equal(ScreenPairProgram.InstallFirst, ScreenPairProgram.Missing(file));
            File.WriteAllBytes(file, [0]);  // a made-up file, never run
            Assert.Null(ScreenPairProgram.Missing(file));
            // A folder in the program's place is no program.
            var asFolder = Path.Combine(folder, "folder.exe");
            Directory.CreateDirectory(asFolder);
            Assert.Equal(ScreenPairProgram.InstallFirst, ScreenPairProgram.Missing(asFolder));
        }
        finally
        {
            Directory.Delete(folder, recursive: true);
        }
        // Gone between the look and the start: Windows' "not found" says the same.
        Assert.Equal(ScreenPairProgram.InstallFirst, ScreenPairProgram.NotStarted(new Win32Exception(2)));
        Assert.Equal(ScreenPairProgram.InstallFirst, ScreenPairProgram.NotStarted(new Win32Exception(3)));
    }

    [Fact]
    public void SetupItselfWritesNoPairingAndNoBondFile()
    {
        var setup = typeof(MainForm).Assembly;
        var names = setup.GetTypes().Select(type => type.Name).ToList();
        Assert.DoesNotContain("ScreenPairing", names);
        Assert.DoesNotContain("ScreenBond", names);
        // Nothing in Setup protects a file with DPAPI any more: that was only the screen's pairing.
        Assert.DoesNotContain(setup.GetReferencedAssemblies(),
            reference => reference.Name == "System.Security.Cryptography.ProtectedData");
        // No text of Setup names the screen's files, and its QR window's screen text is gone.
        foreach (var type in setup.GetTypes())
        {
            foreach (var field in type.GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic))
            {
                if (field.IsLiteral && field.GetRawConstantValue() is string text)
                {
                    Assert.DoesNotContain("screen-pairing", text, StringComparison.Ordinal);
                    Assert.DoesNotContain("screen-bond", text, StringComparison.Ordinal);
                }
            }
        }
        Assert.Null(typeof(MainForm).GetField("ScreenPairingText", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic));
    }

    /// <summary>The design's words: after Pair screen…, and the two confirm texts, each saying that control ends too.</summary>
    [Fact]
    public void TheScreenTextsSayControlEndsToo()
    {
        Assert.Equal(
            "On the phone, tap Finish pairing within 10 minutes. The PC then shows 6 digits to compare. "
            + "After that the phone can control this PC. To switch that off, right-click the RigWake screen icon "
            + "and untick Allow control.",
            ScreenPairProgram.PairedText);
        Assert.Equal(
            "This replaces the current screen pairing. The phone's control of this PC ends too.\n\nPair a phone with this screen now?",
            ScreenPairProgram.PairQuestion);
        Assert.Equal(
            "The paired phone stops seeing this screen. The phone's control of this PC ends too.\n\nUnpair now?",
            ScreenPairProgram.UnpairQuestion);
    }
}
