using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;

namespace RigWake.Setup;

/// <summary>
/// Pair screen… and Unpair screen (full access, build step 2, Part S). Setup writes and deletes no
/// screen file itself: the screen's files sit in a data folder normal programs can't open. Each
/// button starts the helper's own program, as administrator through Windows' prompt, with one
/// word: <c>--pair</c> or <c>--unpair</c>. That program makes the pairing and shows its code. It is
/// always the one Program Files holds, as Windows names that folder: never one in Setup's own
/// folder, which normal programs can write, and never a path from the environment, a setting or a
/// file. Here is everything about it that can be tested: the path, the word, the start's settings
/// and the sentence for each end. The start itself is MainForm's.
/// </summary>
internal static class ScreenPairProgram
{
    internal enum Does
    {
        Pair,
        Unpair,
    }

    /// <summary>The screen's status after Pair screen….</summary>
    public const string PairedText = "On the phone, tap Finish pairing within 10 minutes. "
        + "The PC then shows 6 digits to compare. After that the phone can control this PC. "
        + "To switch that off, right-click the RigWake screen icon and untick Allow control.";

    /// <summary>Pair screen…'s question.</summary>
    public const string PairQuestion = "This replaces the current screen pairing. "
        + "The phone's control of this PC ends too.\n\nPair a phone with this screen now?";

    /// <summary>Unpair screen's question.</summary>
    public const string UnpairQuestion = "The paired phone stops seeing this screen. "
        + "The phone's control of this PC ends too.\n\nUnpair now?";

    /// <summary>The owner said No at Windows' prompt.</summary>
    public const string NoAtPrompt = "You said No at Windows' prompt, so nothing changed.";

    /// <summary>No pairing program in Program Files.</summary>
    public const string InstallFirst = "RigWake Screen isn't installed on this PC, so nothing changed. "
        + "Install it first: in an administrator's window, in the repo's folder, run wake\\tools\\screen.ps1 install.";

    /// <summary>Windows' answer when the owner says No at its prompt (ERROR_CANCELLED).</summary>
    private const int Cancelled = 1223;

    /// <summary>Windows' answers for a file or a folder that isn't there.</summary>
    private const int FileNotFound = 2;
    private const int PathNotFound = 3;

    /// <summary>
    /// <c>RigWake\Screen\rigwake-screen.exe</c> under Program Files as Windows names it (its known
    /// folder, which the environment's variables don't change). Null if Windows names none.
    /// </summary>
    public static string? ProgramPath => Under(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles));

    /// <summary>The program under this Program Files; null unless that is a full path.</summary>
    internal static string? Under(string programFiles) =>
        Path.IsPathFullyQualified(programFiles) ? Path.Combine(programFiles, "RigWake", "Screen", "rigwake-screen.exe") : null;

    /// <summary>The program's one word.</summary>
    public static string Word(Does does) => does == Does.Pair ? "--pair" : "--unpair";

    /// <summary>
    /// The start: the shell's <c>runas</c>, so Windows asks for an administrator; exactly one word;
    /// System32 as the program's folder, as the helper's other starts; no dialog of Setup's own.
    /// </summary>
    internal static ProcessStartInfo StartInfo(Does does, string program, string folder) => new(program)
    {
        Arguments = Word(does),
        UseShellExecute = true,
        Verb = "runas",
        WorkingDirectory = folder,
        ErrorDialog = false,
    };

    /// <summary>Null when the program is there, else the sentence that says to install first.</summary>
    public static string? Missing(string? program) => program is not null && File.Exists(program) ? null : InstallFirst;

    /// <summary>The sentence for a start that Windows refused or the owner said No to.</summary>
    public static string NotStarted(Win32Exception e) => e.NativeErrorCode switch
    {
        Cancelled => NoAtPrompt,
        FileNotFound or PathNotFound => InstallFirst,
        _ => "Windows couldn't start RigWake Screen's pairing program, so nothing changed.",
    };

    /// <summary>The sentence for the program's exit code, as pairmode.rs gives them.</summary>
    public static string Sentence(Does does, int code) => code switch
    {
        0 => does == Does.Pair
            ? PairedText
            : "Unpaired. Within 2 seconds RigWake Screen ends any session; its tray icon then says Not paired.",
        1 => "Windows wouldn't let the pairing program lock itself down, so nothing changed.",
        2 => "The pairing program didn't run as an administrator, so nothing changed.",
        3 => "RigWake Screen's data folder isn't as the install made it, so nothing changed. "
            + "Remove and install RigWake Screen again (wake\\tools\\screen.ps1 uninstall, then install, in an administrator's window).",
        4 => "Windows wouldn't hide the code from screenshots, so nothing changed.",
        5 => does == Does.Pair
            ? "The pairing program couldn't save a new screen pairing. The old phone may have lost control. Press Pair screen… to try again."
            : "The pairing program couldn't remove the screen pairing. Press Unpair screen to try again.",
        _ => "The pairing program ended in a way Setup doesn't know (code "
            + code.ToString(CultureInfo.InvariantCulture) + "). Press the button again to try again.",
    };
}
