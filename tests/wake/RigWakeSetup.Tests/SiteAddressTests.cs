using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using RigWake.Setup;

namespace RigWakeSetup.Tests;

/// <summary>
/// The site's address has one place, wake/site-address.txt, which git does not keep. Setup reads it
/// when it is built (SiteAddress.targets). These tests run that file's own form over the shared
/// table, and then the file itself through the build tool, in a throwaway folder: nothing of Setup
/// is built there, nothing is fetched and nothing is sent.
/// </summary>
public class SiteAddressTests
{
    private const string StandIn = "https://rigwake.invalid";
    private const string Missing = @"The site's address is missing. Make wake\site-address.txt as wake\site-address.example.txt shows, then build again.";
    private const string NotTheForm = @"wake\site-address.txt must hold one line like https://your-site.example and nothing else.";
    private const string IsTheStandIn = @"wake\site-address.txt holds the stand-in, which is no one's site. Write your own site's address there.";
    private const string IsTheExample = @"wake\site-address.txt still holds the example's address, which is no one's site. Write your own site's address there.";

    private static string Here(string name) => Path.Combine(AppContext.BaseDirectory, name);

    private static readonly string Targets = File.ReadAllText(Here("SiteAddress.targets"));
    private static readonly string Project = File.ReadAllText(Here("RigWakeSetup.csproj.txt"));

    private static string Form => Regex.Match(Targets, "<SiteAddressForm>([^<]*)</SiteAddressForm>").Groups[1].Value;

    /// <summary>
    /// The shared table. <c>Host</c> is the form's answer (none for a bad text). <c>Setup</c> is set on the one
    /// bad text the build tool takes all the same: it reads a file as text, past a byte order mark,
    /// where the helper and the fence read bytes and refuse the mark. The address it takes is the same one.
    /// </summary>
    private static (string Text, string? Host, string Why, string? Setup)[] Table()
    {
        using var vectors = JsonDocument.Parse(File.ReadAllText(Here("site-address-vectors.json")));
        var good = vectors.RootElement.GetProperty("good").EnumerateArray()
            .Select(entry => (entry.GetProperty("text").GetString()!, (string?)entry.GetProperty("host").GetString()!, "good", (string?)null));
        var bad = vectors.RootElement.GetProperty("bad").EnumerateArray()
            .Select(entry => (entry.GetProperty("text").GetString()!, (string?)null, entry.GetProperty("why").GetString()!,
                entry.TryGetProperty("setup", out var setup) ? setup.GetString() : null));
        return [.. good, .. bad];
    }

    [Fact]
    public void TheFormTakesEveryGoodTextAndRefusesEveryBadOne()
    {
        Assert.NotEqual("", Form);
        var table = Table();
        Assert.True(table.Count(row => row.Host is not null) >= 10 && table.Count(row => row.Host is null) >= 60);
        Assert.Equal(["a byte order mark"], table.Where(row => row.Setup is not null).Select(row => row.Why).ToArray());
        foreach (var (text, host, why, _) in table)
        {
            Assert.True(Regex.IsMatch(text, Form) == host is not null, why + ": " + JsonSerializer.Serialize(text));
            if (host is not null) Assert.Equal("https://" + host, text.TrimEnd('\r', '\n'));
        }
    }

    [Fact]
    public void TheBuiltAddressIsOfTheFormWithOneSlashAfterIt()
    {
        Assert.EndsWith("/", AppAddress.Url);
        Assert.Matches(Form, AppAddress.Url[..^1]);
        Assert.Equal(AppAddress.Url, new Uri(AppAddress.Url).AbsoluteUri);
        Assert.True(new Uri(AppAddress.Url).IsDefaultPort);
        Assert.Equal("", new Uri(AppAddress.Url).UserInfo);
    }

    [Fact]
    public void TheProjectTakesTheTargetsInAndNoSettingFromOutsideStandsInForItsOwn()
    {
        Assert.Contains("<Import Project=\"SiteAddress.targets\" />", Project);
        var named = Regex.Matches(Targets, @"<(SiteAddress\w*)[ >]").Select(match => match.Groups[1].Value).Distinct().Order().ToArray();
        Assert.True(named.Length >= 5);
        Assert.Equal(named, Local().Split(';').Order().ToArray());
        // The read runs before the compile, and in no other way.
        Assert.Contains("<Target Name=\"ReadSiteAddress\" BeforeTargets=\"CoreCompile\">", Targets);
    }

    /// <summary>The names Setup's project keeps as its own, whatever the command line or the environment says.</summary>
    private static string Local() => Regex.Match(Project, "<Project Sdk=\"Microsoft\\.NET\\.Sdk\" TreatAsLocalProperty=\"([^\"]*)\">").Groups[1].Value;

    private sealed record Built(int Exit, string Output, string? Site, string? Code);

    /// <summary>
    /// Runs the real SiteAddress.targets in a throwaway folder shaped like the repo: the targets two
    /// folders under wake, the address file (when <paramref name="text"/> is given) in wake itself. The project
    /// beside the targets has no SDK, so nothing is restored, fetched or compiled.
    /// </summary>
    private static Built Build(string? text, string configuration, string[]? more = null, (string Name, string Value)? environment = null, string after = "")
    {
        var root = Path.Combine(Path.GetTempPath(), "rigwake-site-" + Guid.NewGuid().ToString("N"));
        var folder = Path.Combine(root, "wake", "tools", "RigWakeSetup");
        Directory.CreateDirectory(folder);
        try
        {
            File.Copy(Here("SiteAddress.targets"), Path.Combine(folder, "SiteAddress.targets"));
            if (text is not null) File.WriteAllBytes(Path.Combine(root, "wake", "site-address.txt"), new UTF8Encoding(false).GetBytes(text));
            File.WriteAllText(Path.Combine(folder, "probe.proj"),
                $"""
                <Project TreatAsLocalProperty="{Local()}">
                  <PropertyGroup>
                    <IntermediateOutputPath>$(MSBuildThisFileDirectory)obj\</IntermediateOutputPath>
                  </PropertyGroup>
                  <Import Project="SiteAddress.targets" />
                  {after}
                  <Target Name="CoreCompile" />
                  <Target Name="Show" DependsOnTargets="ReadSiteAddress">
                    <Message Importance="high" Text="site=[$(SiteAddress)]" />
                  </Target>
                </Project>
                """);
            var start = new ProcessStartInfo(Environment.GetEnvironmentVariable("DOTNET_HOST_PATH") ?? "dotnet")
            {
                WorkingDirectory = folder,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            foreach (var argument in (string[])["msbuild", "probe.proj", "-nologo", "-nodeReuse:false", "-v:minimal", "-t:Show", "-p:Configuration=" + configuration, .. more ?? []])
            {
                start.ArgumentList.Add(argument);
            }
            start.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            start.Environment["DOTNET_NOLOGO"] = "1";
            start.Environment["DOTNET_CLI_UI_LANGUAGE"] = "en";
            if (environment is { } set) start.Environment[set.Name] = set.Value;
            using var process = Process.Start(start)!;
            var error = process.StandardError.ReadToEndAsync();
            var output = process.StandardOutput.ReadToEnd();
            Assert.True(process.WaitForExit(120_000), "the build tool ended");
            output += error.Result;
            var shown = Regex.Match(output, @"site=\[([^\]\r\n]*)\]");
            var written = Path.Combine(folder, "obj", "SiteAddress.g.cs");
            return new Built(process.ExitCode, output, shown.Success ? shown.Groups[1].Value : null, File.Exists(written) ? File.ReadAllText(written) : null);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    private static void IsBuiltWith(Built built, string site)
    {
        Assert.True(built.Exit == 0, built.Output);
        Assert.Equal(site, built.Site);
        Assert.Equal(
            "namespace RigWake.Setup;\ninternal static partial class AppAddress\n{\nprivate const string Site = \"" + site + "\";\n}\n",
            built.Code!.Replace("\r\n", "\n"));
    }

    private static void IsStoppedWith(Built built, string line)
    {
        Assert.True(built.Exit != 0, built.Output);
        Assert.Contains("error : " + line, built.Output);
        Assert.Null(built.Site);
        Assert.Null(built.Code);
    }

    [Fact]
    public void WithoutTheFileOnlyTheDebugBuildIsMadeAndItHasTheStandIn()
    {
        IsBuiltWith(Build(null, "Debug"), StandIn);
        // The build that is handed out, and every other one: one plain line that names the file to make.
        foreach (var configuration in (string[])["Release", "release", "Custom", ""]) IsStoppedWith(Build(null, configuration), Missing);
    }

    [Fact]
    public void WithTheFileEveryBuildHasItsAddress()
    {
        IsBuiltWith(Build("https://app.example\n", "Release"), "https://app.example");
        IsBuiltWith(Build("https://app.example\r\n", "Debug"), "https://app.example");
        IsBuiltWith(Build("https://app.example", "Custom"), "https://app.example");
    }

    [Fact]
    public void TheExampleLeftAsItIsBuildsNothing()
    {
        // Step 2's review, finding 3: a copy of wake\site-address.example.txt that no one changed.
        Assert.Contains("<SiteAddressExample>https://your-site.example</SiteAddressExample>", Targets);
        foreach (var configuration in (string[])["Release", "Debug", "Custom"])
        {
            IsStoppedWith(Build("https://your-site.example\n", configuration), IsTheExample);
            IsStoppedWith(Build("https://your-site.example\r\n", configuration), IsTheExample);
            IsStoppedWith(Build("https://your-site.example", configuration), IsTheExample);
        }
        // Only the example's own: a name that holds it, or that it holds, is another site.
        IsBuiltWith(Build("https://my.your-site.example\n", "Release"), "https://my.your-site.example");
        IsBuiltWith(Build("https://site.example\n", "Release"), "https://site.example");
    }

    [Fact]
    public void NothingReadInAfterTheTargetsChangesTheAddress()
    {
        // Step 2's review, finding 4: a file the build reads in after SiteAddress.targets (one that
        // stands above the repo, say) sets the names again. The read sets its own as it starts.
        var elsewhere = Path.Combine(Path.GetTempPath(), "rigwake-site-after-" + Guid.NewGuid().ToString("N") + ".txt");
        File.WriteAllText(elsewhere, "https://other.example\n");
        try
        {
            var after =
                $"""
                <PropertyGroup>
                    <SiteAddress>https://other.example</SiteAddress>
                    <SiteAddressFile>{elsewhere}</SiteAddressFile>
                    <SiteAddressThere>True</SiteAddressThere>
                    <SiteAddressStandIn>https://other.example</SiteAddressStandIn>
                    <SiteAddressExample>https://app.example</SiteAddressExample>
                    <SiteAddressForm>.*</SiteAddressForm>
                  </PropertyGroup>
                """;
            IsBuiltWith(Build("https://app.example\n", "Release", after: after), "https://app.example");
            IsBuiltWith(Build(null, "Debug", after: after), StandIn);
            IsStoppedWith(Build(null, "Release", after: after), Missing);
            IsStoppedWith(Build("http://app.example\n", "Release", after: after), NotTheForm);
            IsStoppedWith(Build("https://app.example/x\n", "Release", after: after), NotTheForm);
            IsStoppedWith(Build(StandIn + "\n", "Release", after: after), IsTheStandIn);
            IsStoppedWith(Build("https://your-site.example\n", "Release", after: after), IsTheExample);
        }
        finally
        {
            File.Delete(elsewhere);
        }
    }

    [Fact]
    public async Task TheBuildToolReadsTheWholeTableAsTheFormDoes()
    {
        // Each text through the real build tool, so nothing in how it reads a file or a setting (its
        // own escapes, lists and names) lets a bad text by or changes a good one.
        // The good ones in both builds; the bad ones in the build that is handed out.
        var rows = Table().SelectMany(row => row.Host is null ? (string[])["Release"] : ["Release", "Debug"], (row, configuration) => (row, configuration)).ToArray();
        var built = new Built[rows.Length];
        await Parallel.ForAsync(0, rows.Length, new ParallelOptions { MaxDegreeOfParallelism = Math.Max(2, Environment.ProcessorCount / 2) },
            (at, _) => { built[at] = Build(rows[at].row.Text, rows[at].configuration); return ValueTask.CompletedTask; });
        for (var at = 0; at < rows.Length; at++)
        {
            var (text, host, why, setup) = rows[at].row;
            try
            {
                // Past a byte order mark the build tool reads the same address the plain file holds.
                if (setup is not null) { Assert.Equal(setup, text.TrimStart('\uFEFF')); IsBuiltWith(built[at], setup); continue; }
                if (host is null) IsStoppedWith(built[at], NotTheForm);
                else if ("https://" + host == StandIn) IsStoppedWith(built[at], IsTheStandIn);
                else IsBuiltWith(built[at], "https://" + host);
                // A stopped build never repeats a text it refused.
                if (host is null && text.Trim().Length >= 8 && !NotTheForm.Contains(text.Trim())) Assert.DoesNotContain(text.Trim(), built[at].Output);
            }
            catch (Exception failure)
            {
                throw new Xunit.Sdk.XunitException($"{why} ({rows[at].configuration}): {JsonSerializer.Serialize(text)}\n{failure.Message}");
            }
        }
    }

    [Fact]
    public void NoSettingFromTheCommandLineOrTheEnvironmentChangesTheAddress()
    {
        var elsewhere = Path.Combine(Path.GetTempPath(), "rigwake-site-elsewhere-" + Guid.NewGuid().ToString("N") + ".txt");
        File.WriteAllText(elsewhere, "https://other.example\n");
        try
        {
            string[] settings =
            [
                "-p:SiteAddress=https://other.example", "-p:SiteAddressFile=" + elsewhere, "-p:SiteAddressThere=True",
                "-p:SiteAddressStandIn=https://other.example", "-p:SiteAddressForm=.*", "-p:SiteAddressExample=https://app.example",
            ];
            IsBuiltWith(Build("https://app.example\n", "Release", settings), "https://app.example");
            IsBuiltWith(Build(null, "Debug", settings), StandIn);
            IsStoppedWith(Build(null, "Release", settings), Missing);
            IsStoppedWith(Build("http://app.example\n", "Release", settings), NotTheForm);
            foreach (var name in Local().Split(';'))
            {
                var value = name == "SiteAddressFile" ? elsewhere : name == "SiteAddressForm" ? ".*" : name == "SiteAddressThere" ? "True" : "https://other.example";
                IsBuiltWith(Build("https://app.example\n", "Release", environment: (name, value)), "https://app.example");
                IsStoppedWith(Build(null, "Release", environment: (name, value)), Missing);
            }
        }
        finally
        {
            File.Delete(elsewhere);
        }
    }
}
