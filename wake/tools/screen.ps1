<#
.SYNOPSIS
  Builds, tests and runs the RigWake screen helper (wake\screen).
.DESCRIPTION
  cargo comes from %USERPROFILE%\.cargo\bin (see setup-rust.ps1). The GNU toolchain
  needs MinGW's dlltool and as: Microsoft's windows library has its import libraries
  made by dlltool, which needs as, and the copy of dlltool that comes with Rust can't
  run on its own. They come from $env:RIGWAKE_MINGW_BIN, else
  %LOCALAPPDATA%\Programs\mingw64\bin, and that folder is put at the front of PATH for
  the call only. MinGW's gcc is used only by the layout action. The programs are linked
  by the linker and the C runtime pieces that come with Rust, so they need no MinGW file
  to run.
  Only the "libraries" action lets cargo use the network, and only to fetch the
  libraries' source files; the owner OKs that first. Every other action runs cargo with
  --locked and --offline.
  The fence (stage 2 design, "Two fences"): before any build, wake\tools\screen-fence.mjs
  scans the source as text. Then, before any of the helper's programs, test programs or
  the layout probe is run or copied, it reads that program without running it, through
  MinGW's objdump -p and a search of its bytes. It needs node and objdump.exe. It fails
  closed: anything it can't read stops the action, and nothing is run or copied. A run
  passes only with its pass line, not on exit code 0 alone. Setup's .NET test, which
  test runs, is not read by the fence.
  Actions:
    libraries   fetch the libraries' source files, write docs\wake\screen-libraries.md
    build       from a normal window only: build the development build and the installed
                build, the installed one with its version details (res\version.rc, compiled
                by the MinGW folder's own windres), fence both, read the version back from
                the installed file without running it, then write its one hash line to
                wake\screen\out\hashes.txt. A build that fails leaves no hash line
    test       build the test programs without running them, fence each, then run
                exactly those; and the QR check across RigWake Setup and the helper,
                with Setup's tests of its two screen buttons (needs dotnet), and the
                fuzz's replay across the page and the helper (needs node) (-Ignored:
                only the tests that need the local server)
    fence       the fence alone, on the two programs as last built; builds nothing
    selfcheck   run the development build's self-check
    dev         run the helper in development mode until Ctrl+C or the test command
                quit: the fixed development pairing, 127.0.0.1 only, the local
                server's ntfy stand-in and the test pattern (-Noise: with the
                pattern's noise patch). The local server must be running.
    layout      remake src\video\nvenc_layout.rs from the NVIDIA header (the layout
                probe is fenced before it runs)
    record      encode the test pattern into wake\screen\out\<File>
    check       the owner's check, from a normal window: the fence on the installed program
                in Program Files (RigWake\Screen\rigwake-screen.exe), read and never run.
                It builds nothing, and needs node and objdump
    capturecheck  the capture check: numbers only, nothing of the screen is kept
    admincheck  proof 4, run by the owner: for 60 s the development build prints one line a
                second, whether the window in front runs as admin and whether Windows shows
                the normal desktop. It only reads, and prints no title or name. Each line
                shows as it comes; at the end the lines go on the clipboard. Run it from a
                window opened the normal way: started as administrator it says why, prints
                no line and copies nothing
    install     run by the owner only, from an administrator's window in Windows PowerShell
                5.1. Claude never runs it. Windows' own tools only, no build tool: it takes
                the program build made and its hash line, stops the old per-user helper,
                copies the program to RigWake\Screen in Program Files and checks its hash
                there, makes the three data folders closed, writes screen-account.txt, makes
                the firewall rule (private networks only), makes and starts the service
                RigWake Screen and waits 20 s at most for service.log to say the core
                started. Only then: the Start menu entry, the Installed apps entry, and last
                the old per-user helper's removal. If the core does not start, a first
                install takes its new service away and leaves the old helper as it was.
                Away from home (stage 3): it takes only the build of version 0.7.0, reads
                the PC's home address on the network with the way to the internet, keeps
                the port of screen-port.json or picks one (20000 to 49151), writes that
                file, makes the second firewall rule RigWakeScreenAway (UDP, that port,
                this program, Private networks) and says whether Windows' firewall is on
                for Private networks; it changes nothing there. Its last lines give the
                port and the address for the router (docs\wake\screen-away-router.md)
    uninstall   run by the owner only, from an administrator's window. Claude never runs it.
                It removes the service, both firewall rules, the Start menu entry, the
                Installed apps entry, the program folder and, after its check, the data
                folder. The wake app is left as it is. Run twice, it says there is nothing
                to remove. It reminds the owner to delete the port rule in the router
    port        run by the owner only, from an administrator's window (the data folder is
                closed). Claude never runs it. It prints the port and the home address of
                screen-port.json again, and says if the address or the away rule changed.
                It changes nothing
    newport     run by the owner only, from an administrator's window. Claude never runs it.
                It reads the home address anew, picks a new port, writes screen-port.json
                and makes the away rule again. Then change the router's rule to the new port
    ntfycheck   the one check of the ntfy client against the real ntfy.sh: two fresh
                throwaway channels, three messages; prints how long the first request
                and each message took. Run with the owner there.
    systemproof build   Proof S (full access plan): the source scan, then the system proof
                (wake\screen\proofs\system-proof) is built and fenced (proof), and its
                SHA-256 written to the proof's out\hashes.txt. Runs it not. From a normal
                window only: in an administrator's it says so and stops
    systemproof         Proof S, the owner's run: run by the owner only, from an administrator's
                window (in a normal one it says so and stops). Claude never runs it. Windows'
                own tools only, no build tool: it copies the program systemproof build made
                to RigWake\ScreenProof in Program Files, checks its hash there, makes the
                service "RigWake Screen proof" (start by hand) if it is not there, starts it
                and shows the proof's two logs as they grow. At GO the owner locks the PC
    systemproof remove  its removal: run by the owner only, from the same administrator's
                window. Claude never runs it. It stops and deletes the service, shows the two
                logs and deletes that folder. Run twice, it says there is nothing to remove
  The other actions only ever run the development build. The installed build is started
  by Windows, as the service install makes. Only ntfycheck sets RIGWAKE_REAL_NTFY,
  for the run of its one fenced test program; every cargo call and every other test run
  clears it, so test and test -Ignored never reach the real ntfy.sh.
.EXAMPLE
  wake\tools\screen.ps1 build
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 install    (the owner, administrator's window)
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 uninstall  (the owner, administrator's window)
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 port       (the owner, administrator's window)
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 newport    (the owner, administrator's window)
  wake\tools\screen.ps1 check                (the owner, normal window)
  wake\tools\screen.ps1 dev -Noise
  wake\tools\screen.ps1 record -Seconds 3 -H264 baseline -File baseline.h264
  wake\tools\screen.ps1 systemproof build
  wake\tools\screen.ps1 systemproof          (the owner, administrator's window)
  wake\tools\screen.ps1 systemproof remove   (the owner, administrator's window)
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('libraries', 'build', 'test', 'selfcheck', 'dev', 'layout', 'record', 'check', 'capturecheck', 'admincheck', 'install', 'uninstall', 'port', 'newport', 'ntfycheck', 'fence', 'systemproof')][string]$Action,
    # The second word, for systemproof only.
    [Parameter(Position = 1)][ValidateSet('build', 'remove')][string]$Step,
    [ValidateRange(1, 3600)][int]$Seconds = 3,
    [ValidateSet('high', 'baseline')][string]$H264 = 'high',
    [ValidatePattern('^[-_.A-Za-z0-9]+$')][string]$File = 'pattern.h264',
    [switch]$Ignored,
    [switch]$Noise
)
$ErrorActionPreference = 'Stop'

$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Crate = Join-Path $Repo 'wake\screen'
$Out = Join-Path $Crate 'out'
$DevDir = Join-Path $Crate 'target\dev-build'
$InstalledDir = Join-Path $Crate 'target\installed-build'
$Target = 'x86_64-pc-windows-gnu'
$CargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
$Cargo = Join-Path $CargoBin 'cargo.exe'
$MinGw = $env:RIGWAKE_MINGW_BIN
if (-not $MinGw) { $MinGw = Join-Path $env:LOCALAPPDATA 'Programs\mingw64\bin' }
$Objdump = Join-Path $MinGw 'objdump.exe'
$Node = Get-Command node.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
$FenceTool = Join-Path $Repo 'wake\tools\screen-fence.mjs'
$DevProgram = Join-Path $DevDir 'release\rigwake-screen.exe'
$InstalledProgram = Join-Path $InstalledDir 'release\rigwake-screen.exe'
# The system proof (Proof S): its own crate, its build and the hashes of what systemproof build made.
$ProofDir = Join-Path $Crate 'proofs\system-proof'
$ProofProgram = Join-Path $ProofDir 'target\release\rigwake-system-proof.exe'
$ProofOut = Join-Path $ProofDir 'out'

# The second word belongs to systemproof alone.
if ($Step -and $Action -ne 'systemproof') { throw "'$Step' goes with systemproof only." }

# True when one of the licence's alternatives ("A OR B", or the older "A/B") is made only
# of licences the design accepts without asking. An expression with brackets is judged
# the strict way: every licence it names must be accepted.
function Test-Licence {
    param([string]$Expression)
    $accepted = 'MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'Zlib', 'ISC', 'Unicode-3.0', 'Unicode-DFS-2016'
    $allOf = {
        param([string]$Text)
        $parts = @($Text -split '\s+AND\s+|\s+OR\s+|/' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
        return ($parts.Count -gt 0) -and (@($parts | Where-Object { $accepted -notcontains $_ }).Count -eq 0)
    }
    if ($Expression -match '[()]') { return (& $allOf ($Expression -replace '[()]', ' ')) }
    foreach ($alternative in ($Expression -split '\s+OR\s+|/')) {
        $parts = @($alternative -split '\s+AND\s+' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
        if (($parts.Count -gt 0) -and (@($parts | Where-Object { $accepted -notcontains $_ }).Count -eq 0)) { return $true }
    }
    return $false
}

# Turns "cargo tree --prefix none --format '{p} | {l}'" lines into unique, sorted rows.
function ConvertTo-LibraryRows {
    param([string[]]$Lines)
    $seen = @{}
    foreach ($line in $Lines) {
        $text = $line -replace '\s*\(\*\)\s*$', ''
        if ($text -notmatch '^(\S+) v(\S+)(?: \([^|]*\))? \|\s*(.*)$') { continue }
        $name = $Matches[1]
        if ($name -eq 'rigwake-screen') { continue }
        $licence = $Matches[3].Trim()
        $seen["$name $($Matches[2])"] = [pscustomobject]@{
            Name = $name; Version = $Matches[2]; Licence = $licence; Accepted = (Test-Licence $licence)
        }
    }
    return @($seen.Values | Sort-Object Name, Version)
}

# Rust's own library is built for the older C runtime (msvcrt), and MinGW may be the UCRT
# kind. This flag makes Rust link with the linker and the startup pieces it ships itself,
# so a program never mixes the two, whichever MinGW is on the PC.
$LinkFlags = '-C link-self-contained=yes'

# Runs cargo in the crate folder. For this call only: MinGW and cargo's own folder come
# first on PATH, the link flags are ours, whatever the caller's environment holds, and
# RIGWAKE_REAL_NTFY is cleared. No cargo call sets it: ntfycheck sets it only for the run of
# its fenced test program (Invoke-TestPrograms -RealNtfy).
function Invoke-Cargo {
    param([string[]]$CargoArgs)
    $oldPath = $env:PATH
    $oldFlags = $env:RUSTFLAGS
    $oldEncodedFlags = $env:CARGO_ENCODED_RUSTFLAGS
    $oldRealNtfy = $env:RIGWAKE_REAL_NTFY
    $env:PATH = "$MinGw;$CargoBin;$oldPath"
    $env:RUSTFLAGS = $LinkFlags
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    $env:RIGWAKE_REAL_NTFY = $null
    Push-Location $Crate
    try {
        & $Cargo @CargoArgs
        if ($LASTEXITCODE -ne 0) { throw "cargo $($CargoArgs[0]) failed" }
    } finally {
        Pop-Location
        $env:PATH = $oldPath
        $env:RUSTFLAGS = $oldFlags
        $env:CARGO_ENCODED_RUSTFLAGS = $oldEncodedFlags
        $env:RIGWAKE_REAL_NTFY = $oldRealNtfy
    }
}

# The installed build's cargo features. From build step 5 'inject' (the real sink) is here,
# and with it the fence wants every "real only" name in the installed program.
$InstalledFeatures = @('inject')

# The installed build's version details (plan Stop 2): res\version.rc, compiled by the MinGW
# folder's own windres into one object file, which the installed build's last link takes as one
# more argument. windres reads the file through its usual preprocessor, the MinGW folder's gcc,
# which drops the file's two comment lines; the file holds no #include and no other # line.
$Windres = Join-Path $MinGw 'windres.exe'
$VersionFile = Join-Path $Crate 'res\version.rc'
$VersionObject = Join-Path $InstalledDir 'version.o'

# Builds the installed build: the helper alone, without the development code, with its version
# details. An old object file is deleted first, so a failed compile can't link a stale one.
function Invoke-InstalledBuild {
    if (Test-Path -LiteralPath $VersionObject) { Remove-Item -LiteralPath $VersionObject -Force }
    New-Item -ItemType Directory -Force $InstalledDir | Out-Null
    $oldPath = $env:PATH
    $env:PATH = "$MinGw;$oldPath"
    try {
        & $Windres --input-format=rc --output-format=coff --target=pe-x86-64 --input $VersionFile --output $VersionObject
        if ($LASTEXITCODE -ne 0) { throw "windres could not compile the version file (exit $LASTEXITCODE). The installed build was not made." }
    } finally {
        $env:PATH = $oldPath
    }
    if (-not (Test-Path -LiteralPath $VersionObject -PathType Leaf)) { throw 'windres made no object file. The installed build was not made.' }
    # cargo rustc gives the arguments after -- to the helper's own last compile and link alone.
    $cargoArgs = @('rustc', '--release', '--locked', '--offline', '--bin', 'rigwake-screen', '--target-dir', $InstalledDir)
    if ($InstalledFeatures.Count -gt 0) { $cargoArgs += @('--features', ($InstalledFeatures -join ',')) }
    $cargoArgs += @('--', '-C', "link-arg=$VersionObject")
    Invoke-Cargo $cargoArgs
}

# The installed program's version details, read back from the file as Windows reads them, never by
# running it: every field must be the version in Cargo.toml's [package] table. Gives that version.
function Test-BuiltVersion {
    param([string]$Program)
    $wanted = $null
    $inPackage = $false
    foreach ($line in [System.IO.File]::ReadAllLines((Join-Path $Crate 'Cargo.toml'))) {
        if ($line -match '^\s*\[([^\]]+)\]\s*$') { $inPackage = ($Matches[1].Trim() -eq 'package'); continue }
        if ($inPackage -and $line -match '^\s*version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$') { $wanted = $Matches[1]; break }
    }
    if (-not $wanted) { throw 'Cargo.toml has no version of three numbers in its [package] table. No hash line was written.' }
    $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($Program)
    $numbers = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart).$($info.FilePrivatePart)"
    $product = "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart).$($info.ProductPrivatePart)"
    if ($info.FileVersion -cne $wanted -or $info.ProductVersion -cne $wanted -or $info.ProductName -cne 'RigWake Screen' -or
        $info.FileDescription -cne 'RigWake Screen' -or $numbers -ne "$wanted.0" -or $product -ne "$wanted.0") {
        throw "The installed program's version details are not version $wanted of Cargo.toml (Windows reads '$($info.FileVersion)'). No hash line was written."
    }
    return $wanted
}

# The fence's source scan: wake\screen read as text (see screen-fence.mjs). Run before every
# build, so a failure builds nothing. It passes only with exit 0 and its pass line, so a run
# that ends silently fails.
function Invoke-SourceScan {
    param([switch]$Installed)
    if (-not $Node) { throw 'fence: node was not found, so the source scan cannot run. Nothing is built or run.' }
    # -Installed, before the installed build: the scan then wants the site's address, which that
    # build reads from wake\site-address.txt as it is compiled (wake\site-address.example.txt
    # shows its form). Without the file nothing is built.
    $fenceArgs = @($FenceTool, 'source', $Crate)
    if ($Installed) { $fenceArgs += '--installed' }
    $out = @(& $Node @fenceArgs)
    $out | Out-Host
    if ($LASTEXITCODE -ne 0 -or $out -notcontains 'fence: the source scan passed.') { throw 'fence: the source scan failed. Nothing is built or run.' }
}

# The fence on one built program, which it reads and never runs: MinGW's objdump -p lists its
# imports, and screen-fence.mjs searches its bytes and judges both. -Role is dev, installed,
# test, probe (the layout probe) or proof (the system proof). Every gap is a failure: no node,
# no objdump, no program, an error from either tool, or no pass line.
function Invoke-Fence {
    param([string]$Program, [ValidateSet('dev', 'installed', 'test', 'probe', 'proof')][string]$Role)
    if (-not $Node) { throw 'fence: node was not found. Failing closed: nothing is run or copied.' }
    if (-not (Test-Path -LiteralPath $Objdump)) { throw "fence: no objdump.exe in $MinGw. Failing closed: nothing is run or copied." }
    if (-not (Test-Path -LiteralPath $Program)) { throw "fence: $Program is not built. Failing closed: nothing is run or copied." }
    $listing = & $Objdump -p $Program
    if ($LASTEXITCODE -ne 0) { throw "fence: objdump failed on $Program (exit $LASTEXITCODE). Failing closed: nothing is run or copied." }
    # An installed program is judged with the site's address, read from wake\site-address.txt
    # beside the crate: it must hold the one address it asks, at that site. Without the file it
    # fails, after build and in fence and check alike.
    $fenceArgs = @($FenceTool, 'program', '--role', $Role)
    if ($Role -eq 'installed') { $fenceArgs += @('--crate', $Crate) }
    $fenceArgs += @('--file', $Program)
    if ($Role -eq 'installed' -and ($InstalledFeatures -contains 'inject')) { $fenceArgs += '--real-sink' }
    $out = @(($listing -join "`n") | & $Node @fenceArgs)
    $out | Out-Host
    if ($LASTEXITCODE -ne 0 -or -not ($out | Where-Object { $_ -like 'fence: *: passed. *both readers agree.' })) {
        throw "fence: $Program did not pass. Nothing is run or copied."
    }
}

# The fence on the two programs together (step 2's security review, finding 6): every name the
# installed program imports and the development program does not must be on one of the fence's
# lists. Both listings go to the fence in one input, parted by its line. Every gap is a failure.
function Invoke-FenceBoth {
    if (-not $Node) { throw 'fence: node was not found. Failing closed: nothing is run or copied.' }
    foreach ($program in @($DevProgram, $InstalledProgram)) {
        if (-not (Test-Path -LiteralPath $program)) { throw "fence: $program is not built. Failing closed: nothing is run or copied." }
    }
    $dev = & $Objdump -p $DevProgram
    if ($LASTEXITCODE -ne 0) { throw "fence: objdump failed on $DevProgram (exit $LASTEXITCODE). Failing closed: nothing is run or copied." }
    $installed = & $Objdump -p $InstalledProgram
    if ($LASTEXITCODE -ne 0) { throw "fence: objdump failed on $InstalledProgram (exit $LASTEXITCODE). Failing closed: nothing is run or copied." }
    $listings = (@($dev) + @('#### rigwake-fence: the installed program ####') + @($installed)) -join "`n"
    $out = @($listings | & $Node $FenceTool 'both')
    $out | Out-Host
    if ($LASTEXITCODE -ne 0 -or -not ($out | Where-Object { $_ -like 'fence: both programs: passed. *' })) {
        throw 'fence: the two programs together did not pass. Nothing is run or copied.'
    }
}

# Builds the test programs without running them (--no-run), fences each, and returns their
# paths, so exactly the files the fence read are the ones run. -Lib: the library's alone.
function Get-FencedTestPrograms {
    param([switch]$Lib)
    $cargoArgs = @('test', '--no-run', '--locked', '--offline', '--features', 'dev', '--target-dir', $DevDir, '--message-format', 'json-render-diagnostics')
    if ($Lib) { $cargoArgs += '--lib' }
    $messages = Invoke-Cargo $cargoArgs
    $programs = @($messages | Where-Object { $_ -like '{*' } | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.profile.test -and $_.executable } |
        ForEach-Object { $_.executable } | Select-Object -Unique)
    if ($programs.Count -eq 0) { throw 'cargo listed no test program. Failing closed: nothing is run.' }
    foreach ($program in $programs) { Invoke-Fence $program 'test' }
    return $programs
}

# Runs test programs the fence has read, as cargo test would: from the crate folder, with
# RIGWAKE_REAL_NTFY cleared, or set to 1 with -RealNtfy (ntfycheck only).
function Invoke-TestPrograms {
    param([string[]]$Programs, [string[]]$TestArgs = @(), [switch]$RealNtfy)
    $oldRealNtfy = $env:RIGWAKE_REAL_NTFY
    if ($RealNtfy) { $env:RIGWAKE_REAL_NTFY = '1' } else { $env:RIGWAKE_REAL_NTFY = $null }
    Push-Location $Crate
    try {
        foreach ($program in $Programs) {
            Write-Host "     Running $(Split-Path -Leaf $program)"
            & $program @TestArgs
            if ($LASTEXITCODE -ne 0) { throw "the tests in $(Split-Path -Leaf $program) failed" }
        }
    } finally {
        Pop-Location
        if ($RealNtfy) { $env:RIGWAKE_REAL_NTFY = $null } else { $env:RIGWAKE_REAL_NTFY = $oldRealNtfy }
    }
}

# Builds the development build if it is out of date, fences it, then runs one of its programs.
# A failure of the fence runs nothing. With -Keep (admincheck), each line the program prints is
# shown as it comes and added to that list too. -Keep is untyped so the caller's own list is the
# one filled, never a converted copy.
function Invoke-Helper {
    param([string]$Program, [string[]]$ProgramArgs, $Keep = $null)
    Invoke-SourceScan
    Invoke-Cargo @('build', '--release', '--locked', '--offline', '--features', 'dev', '--target-dir', $DevDir)
    $path = Join-Path $DevDir "release\$Program.exe"
    Invoke-Fence $path 'dev'
    if ($null -eq $Keep) {
        & $path @ProgramArgs
    } else {
        & $path @ProgramArgs | ForEach-Object { Write-Host $_; $Keep.Add($_) }
    }
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with code $LASTEXITCODE" }
}

# ---- Proof S: the owner's run and its removal ----------------------------------------------------
# The plan's Part C (docs\superpowers\plans\2026-12-19-rigwake-screen-full-access-proof-s.md). Both
# are run by the owner only, from an administrator's window, and use Windows' own tools only:
# PowerShell's own commands and sc.exe. No build tool runs here, and the built program is not
# started by this script: Windows starts the service. They read the build's hash and the built
# program from the repo and write nothing there. They write only into one folder in Program Files.
# No path is taken from the window's environment: Program Files is Windows' own answer, sc.exe is
# called by its full path in Windows' system folder, and every other path comes from this script's
# own place.

# The service's name, and every name the proof's folder may hold.
$SystemProofService = 'RigWakeScreenProof'
$SystemProofNames = @('rigwake-system-proof.exe', 'service.log', 'probe.log')
# The line the owner sees when a program of the proof still runs after the wait.
$SystemProofStillRunning = 'A program of the proof is still running. Wait two minutes and try again. If this shows again, restart the PC, then run: wake\tools\screen.ps1 systemproof remove'

# Says its lines to the owner and ends the script with exit code 1.
function Exit-SystemProof {
    param([string[]]$Text)
    foreach ($line in $Text) { Write-Host $line }
    exit 1
}

# The proof's places: RigWake in Program Files, its ScreenProof folder, the copy's fixed name, and
# the service's binary path: the program's full path in double quotes, then --service. Program
# Files is asked of Windows itself, not read from the window's environment.
function Get-SystemProofPlace {
    $root = [Environment]::GetFolderPath('ProgramFiles')
    if (-not $root -or -not [System.IO.Path]::IsPathRooted($root) -or -not (Test-Path -LiteralPath $root -PathType Container)) {
        Exit-SystemProof 'Windows did not say where Program Files is. Nothing was changed.'
    }
    $parent = Join-Path $root 'RigWake'
    $folder = Join-Path $parent 'ScreenProof'
    $proofExe = Join-Path $folder 'rigwake-system-proof.exe'
    return [pscustomobject]@{
        Parent   = $parent
        Folder   = $folder
        ProofExe = $proofExe
        Binary   = '"' + $proofExe + '" --service'
    }
}

# What is at a path, read from the link itself and never from what it points to: 'none', 'folder'
# for a real folder, 'file' for a plain file, or 'link' for a link of any kind (a reparse point).
function Get-SystemProofKind {
    param([string]$Path)
    try {
        $attributes = [System.IO.File]::GetAttributes($Path)
    } catch [System.IO.FileNotFoundException], [System.IO.DirectoryNotFoundException] {
        return 'none'
    }
    if ($attributes -band [System.IO.FileAttributes]::ReparsePoint) { return 'link' }
    if ($attributes -band [System.IO.FileAttributes]::Directory) { return 'folder' }
    return 'file'
}

# The proof's programs that still run: each process of the proof's name whose file is in the
# folder, or whose file Windows does not name (counted as running, to be safe).
function Get-SystemProofRunning {
    param([string]$Folder)
    $filter = 'Name = ''rigwake-system-proof.exe'''
    return @(Get-CimInstance -ClassName Win32_Process -Filter $filter | Where-Object {
            (-not $_.ExecutablePath) -or [string]::Equals([System.IO.Path]::GetDirectoryName($_.ExecutablePath), $Folder, [StringComparison]::OrdinalIgnoreCase)
        })
}

# Stops the service if it runs, and waits up to 160 s until it is stopped and no program of the
# folder runs. True when all are ended, false if one still runs then. A service still starting
# can't take a stop yet, so the stop is asked again while it runs; Windows' reason for a refused
# stop is shown once.
function Wait-SystemProofStopped {
    param($Place)
    $said = $false
    $refusalSaid = $false
    $until = (Get-Date).AddSeconds(160)
    while ($true) {
        $service = Get-Service -Name $SystemProofService -ErrorAction SilentlyContinue
        if ($service -and $service.Status -eq 'Running') {
            if (-not $said) { Write-Host 'Stopping the proof''s service.'; $said = $true }
            try {
                Stop-Service -Name $SystemProofService -NoWait -ErrorAction Stop
            } catch {
                if (-not $refusalSaid) { Write-Host "Windows did not stop it yet: $($_.Exception.Message) It is asked again."; $refusalSaid = $true }
            }
        }
        $stopped = (-not $service) -or ($service.Status -eq 'Stopped')
        if ($stopped -and @(Get-SystemProofRunning $Place.Folder).Count -eq 0) { return $true }
        if ((Get-Date) -ge $until) { return $false }
        Start-Sleep -Milliseconds 500
    }
}

# True when the service is the one Install-SystemProof makes: its binary path exactly the
# program in the folder, in double quotes, with --service, and its start by hand.
function Test-SystemProofService {
    param($Place)
    $found = @(Get-CimInstance -ClassName Win32_Service -Filter "Name = '$SystemProofService'")
    return ($found.Count -eq 1) -and ($found[0].PathName -eq $Place.Binary) -and ($found[0].StartMode -eq 'Manual')
}

# Reads what a log gained since the last read, without blocking its writer (shared for reading,
# writing and deleting), and gives its new whole lines. $Log keeps the place read up to and a
# line not yet ended. A log that is not there yet, or can't be opened just now, gives none; for
# the second, Windows' reason is shown once.
function Read-SystemProofLog {
    param($Log)
    if (-not (Test-Path -LiteralPath $Log.Path -PathType Leaf)) { return @() }
    $text = ''
    try {
        $share = [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete
        $stream = New-Object System.IO.FileStream($Log.Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
        try {
            if ($stream.Length -lt $Log.At) { $Log.At = [long]0; $Log.Rest = '' }
            $count = [int]($stream.Length - $Log.At)
            if ($count -gt 0) {
                $bytes = New-Object byte[] $count
                [void]$stream.Seek($Log.At, [System.IO.SeekOrigin]::Begin)
                $got = 0
                while ($got -lt $count) {
                    $n = $stream.Read($bytes, $got, $count - $got)
                    if ($n -le 0) { break }
                    $got += $n
                }
                $Log.At += $got
                $text = [System.Text.Encoding]::UTF8.GetString($bytes, 0, $got)
            }
        } finally {
            $stream.Dispose()
        }
    } catch {
        if (-not $Log.Said) { Write-Host "The $($Log.Label) log could not be read just now: $($_.Exception.Message)"; $Log.Said = $true }
        return @()
    }
    $parts = ($Log.Rest + $text) -split "`n"
    $Log.Rest = $parts[$parts.Count - 1]
    $lines = @()
    for ($i = 0; $i -lt $parts.Count - 1; $i++) { $lines += $parts[$i].TrimEnd("`r") }
    return $lines
}

# systemproof: the owner's run of Proof S.
function Install-SystemProof {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-SystemProof 'Open PowerShell as administrator, go to the project folder, and run this again.'
    }
    $place = Get-SystemProofPlace

    # The build's hash, as systemproof build wrote it: exactly one line, the SHA-256 in lower case,
    # two spaces and the program's name. And the built program.
    $build = 'Run wake\tools\screen.ps1 systemproof build in a normal window first.'
    $hashFile = Join-Path $ProofOut 'hashes.txt'
    if (-not (Test-Path -LiteralPath $hashFile -PathType Leaf)) { Exit-SystemProof $build }
    $lines = @([System.IO.File]::ReadAllLines($hashFile) | Where-Object { $_ -ne '' })
    if ($lines.Count -ne 1 -or $lines[0] -cnotmatch '^([0-9a-f]{64})  (rigwake-system-proof\.exe)$') { Exit-SystemProof $build }
    $expected = $Matches[1]
    if (-not (Test-Path -LiteralPath $ProofProgram -PathType Leaf)) { Exit-SystemProof $build }

    # The folder: RigWake and ScreenProof made if they are not there. A link of any kind, or a file
    # in a folder's place, stops all.
    foreach ($path in $place.Parent, $place.Folder) {
        $kind = Get-SystemProofKind $path
        if ($kind -eq 'link' -or $kind -eq 'file') { Exit-SystemProof "$path is a link or a file, not a folder. Nothing was changed. Tell Claude." }
        if ($kind -eq 'none') { New-Item -ItemType Directory -Path $path | Out-Null }
        if ((Get-SystemProofKind $path) -ne 'folder') { Exit-SystemProof "$path is not a folder. Tell Claude." }
    }

    # A service of an earlier run is stopped, and every program of the folder has ended. A service
    # that is there must be the one this script makes.
    if (-not (Wait-SystemProofStopped $place)) { Exit-SystemProof $SystemProofStillRunning }
    $service = Get-Service -Name $SystemProofService -ErrorAction SilentlyContinue
    if ($service -and -not (Test-SystemProofService $place)) {
        Exit-SystemProof 'The service RigWake Screen proof is there, but not as this script makes it. Nothing was copied.', 'Run wake\tools\screen.ps1 systemproof remove first, then this again.'
    }

    # The program copied to its fixed name. Then the copy, inside Program Files, is hashed and
    # compared with the build's hash. A difference, or a copy or hash that fails, deletes the copy
    # and stops. Nothing is started.
    if ((Get-SystemProofKind $place.ProofExe) -notin @('none', 'file')) { Exit-SystemProof "$($place.ProofExe) is not a plain file. Nothing was copied. Tell Claude." }
    try {
        Copy-Item -LiteralPath $ProofProgram -Destination $place.ProofExe -Force
        $differs = (Get-FileHash -LiteralPath $place.ProofExe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected
    } catch {
        $reason = $_.Exception.Message
        Remove-Item -LiteralPath $place.ProofExe -Force -ErrorAction SilentlyContinue
        Exit-SystemProof 'The program could not be copied and checked. Nothing was started.', "Windows said: $reason", 'If Windows Security showed an alert, tell Claude and do nothing else.'
    }
    if ($differs) {
        Remove-Item -LiteralPath $place.ProofExe -Force -ErrorAction SilentlyContinue
        Exit-SystemProof 'The copy of rigwake-system-proof.exe is not the file systemproof build made. The copy is deleted. Nothing was started.', 'Run wake\tools\screen.ps1 systemproof build in a normal window again, then this.'
    }
    Write-Host "Copied the program to $($place.Folder). Its hash matches the build's."

    # Old logs deleted, each only as a plain file.
    foreach ($item in @(Get-ChildItem -LiteralPath $place.Folder -Force)) {
        if ($item.Name -eq 'service.log' -or $item.Name -eq 'probe.log') {
            if ((Get-SystemProofKind $item.FullName) -ne 'file') { Exit-SystemProof "$($item.FullName) is not a plain file. Nothing was started. Tell Claude." }
            Remove-Item -LiteralPath $item.FullName -Force
        }
    }

    # The service, made if it is not there: start by hand, the system account (New-Service's own).
    if (-not $service) {
        $description = 'A one-minute test for RigWake Screen. It shows whether a Windows service can start a program at this PC''s screen. It sends no input and keeps no picture. Remove it with: wake\tools\screen.ps1 systemproof remove'
        New-Service -Name $SystemProofService -DisplayName 'RigWake Screen proof' -BinaryPathName $place.Binary -StartupType Manual -Description $description | Out-Null
        Write-Host 'Made the service RigWake Screen proof. It starts only by hand.'
    }
    if (-not (Test-SystemProofService $place)) {
        Exit-SystemProof 'The service RigWake Screen proof is not as this script makes it. Nothing was started.', 'Run wake\tools\screen.ps1 systemproof remove first, then this again.'
    }

    # The owner's lines, then the start, then each log line as it comes.
    Write-Host ''
    Write-Host 'When this window says GO:'
    Write-Host '  1. Press Win+L.'
    Write-Host '  2. Count to five. Press Ctrl+Alt+Backspace once.'
    Write-Host '  3. Sign in again and look at this window.'
    Write-Host 'Leave the phone alone until this is done.'
    Write-Host ''
    try {
        Start-Service -Name $SystemProofService -ErrorAction Stop
    } catch {
        Write-Host "Windows did not start the service: $($_.Exception.Message)"
        Write-Host 'Its log may say more.'
    }
    $logs = @(
        [pscustomobject]@{ Label = 'service'; Path = (Join-Path $place.Folder 'service.log'); At = [long]0; Rest = ''; Said = $false }
        [pscustomobject]@{ Label = 'probe'; Path = (Join-Path $place.Folder 'probe.log'); At = [long]0; Rest = ''; Said = $false }
    )
    # It ends when the probe's end and the service's end have come, or when the service has
    # stopped and no line came for 3 s, or after 180 s.
    $began = Get-Date
    $lastLine = $began
    $any = $false
    $go = $false
    $probeEnd = $false
    $serviceEnd = $false
    while ($true) {
        foreach ($log in $logs) {
            foreach ($line in @(Read-SystemProofLog $log)) {
                if ($line -eq '') { continue }
                $any = $true
                $lastLine = Get-Date
                Write-Host ('{0,-7}  {1}' -f $log.Label, $line)
                if ($log.Label -eq 'probe' -and $line -match '^\{"step":"ready"[,}]' -and -not $go) {
                    $go = $true
                    Write-Host ''
                    Write-Host '==========  GO  ==========' -ForegroundColor Green
                    Write-Host ''
                }
                if ($log.Label -eq 'probe' -and $line -match '^\{"step":"end"[,}]') { $probeEnd = $true }
                if ($log.Label -eq 'service' -and $line -match '^\{"step":"service_end"[,}]') { $serviceEnd = $true }
            }
        }
        if ($probeEnd -and $serviceEnd) { break }
        $service = Get-Service -Name $SystemProofService -ErrorAction SilentlyContinue
        $quiet = ((Get-Date) - $lastLine).TotalSeconds -ge 3
        if (((-not $service) -or $service.Status -eq 'Stopped') -and $quiet) { break }
        if (((Get-Date) - $began).TotalSeconds -ge 180) { break }
        Start-Sleep -Milliseconds 250
    }

    Write-Host ''
    Write-Host 'Done. Tell Claude: done.'
    Write-Host 'Do not run this again before Claude has read the result: a second run clears the logs.'
    Write-Host 'To remove the proof later, in this window: wake\tools\screen.ps1 systemproof remove'
    if (-not $any) {
        Write-Host 'No log line came from the proof.'
        Write-Host 'If Windows Security showed an alert, tell Claude and do nothing else.'
    }
}

# systemproof remove: the proof's removal. Run twice, it says there is nothing to remove.
function Remove-SystemProof {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-SystemProof 'Open PowerShell as administrator, go to the project folder, and run this again.'
    }
    $place = Get-SystemProofPlace
    $removed = $false

    # The service: stopped, its programs ended, then deleted with Windows' own sc.exe, called by its
    # full path in Windows' system folder. Windows may only mark it for deletion while something
    # still holds it open.
    $service = Get-Service -Name $SystemProofService -ErrorAction SilentlyContinue
    if ($service -or (Get-SystemProofKind $place.Folder) -ne 'none') {
        if (-not (Wait-SystemProofStopped $place)) { Exit-SystemProof $SystemProofStillRunning }
    }
    if ($service) {
        $sc = Join-Path ([Environment]::SystemDirectory) 'sc.exe'
        $null = & $sc delete RigWakeScreenProof
        $code = $LASTEXITCODE
        $gone = $false
        for ($i = 0; $i -lt 10 -and -not $gone; $i++) {
            $gone = -not (Get-Service -Name $SystemProofService -ErrorAction SilentlyContinue)
            if (-not $gone) { Start-Sleep -Milliseconds 500 }
        }
        if ($gone) {
            Write-Host 'Removed the service RigWake Screen proof.'
        } elseif ($code -eq 0 -or $code -eq 1072) {
            Write-Host 'The service RigWake Screen proof is marked for deletion. Windows takes it away once nothing holds it open, at the latest at the next restart.'
        } else {
            Exit-SystemProof ('Windows did not delete the service RigWake Screen proof (error ' + $code + '). The folder was left as it is. Tell Claude.')
        }
        $removed = $true
    }

    # The folders, each looked at as a link first: a link of any kind is never gone through.
    $parentKind = Get-SystemProofKind $place.Parent
    if ($parentKind -eq 'link' -or $parentKind -eq 'file') { Exit-SystemProof "$($place.Parent) is a link or a file, not a folder. It was left as it is. Tell Claude." }
    if ($parentKind -eq 'folder') {
        $folderKind = Get-SystemProofKind $place.Folder
        if ($folderKind -eq 'link' -or $folderKind -eq 'file') { Exit-SystemProof "$($place.Folder) is a link or a file, not a folder. It was left as it is. Tell Claude." }
        if ($folderKind -eq 'folder') {
            # Every entry must be a plain file of the proof's own names; anything else stops all.
            $entries = @(Get-ChildItem -LiteralPath $place.Folder -Force)
            $odd = @($entries | Where-Object { -not ((Get-SystemProofKind $_.FullName) -eq 'file' -and $SystemProofNames -contains $_.Name) })
            if ($odd.Count -gt 0) {
                Exit-SystemProof "$($place.Folder) holds what the proof never writes: $(($odd | ForEach-Object { $_.Name }) -join ', '). Nothing in it was deleted. Tell Claude."
            }
            # The two logs' lines, for the owner to see, then the files, then the empty folder.
            foreach ($name in 'service.log', 'probe.log') {
                $path = Join-Path $place.Folder $name
                if ((Get-SystemProofKind $path) -eq 'file') {
                    foreach ($line in [System.IO.File]::ReadAllLines($path)) {
                        if ($line -ne '') { Write-Host ('{0,-7}  {1}' -f $name.Replace('.log', ''), $line) }
                    }
                }
            }
            foreach ($entry in $entries) { Remove-Item -LiteralPath $entry.FullName -Force }
            [System.IO.Directory]::Delete($place.Folder, $false)
            Write-Host "Removed the folder $($place.Folder) and the $($entries.Count) files in it."
            $removed = $true
        }
        if (@(Get-ChildItem -LiteralPath $place.Parent -Force).Count -eq 0) {
            [System.IO.Directory]::Delete($place.Parent, $false)
            Write-Host "Removed the empty folder $($place.Parent)."
            $removed = $true
        }
    }
    if (-not $removed) { Write-Host 'Nothing to remove: there is no proof service and no proof folder.' }
}

# ---- RigWake Screen: install, uninstall and check ------------------------------------------------
# The plan's Part T (docs\superpowers\plans\2026-12-19-rigwake-screen-full-access-step2-system.md)
# and the design's "Install and removal". install and uninstall are run by the owner only, from an
# administrator's window in Windows PowerShell 5.1 (64-bit). They use Windows' own tools only:
# PowerShell's own commands, three of Windows' own modules taken from its system folder by their
# full paths, and sc.exe by its full path there. No build tool runs here, and nothing built is
# started by this script: Windows starts the service. From the repo they read only the build's
# hash line and the built program. Every folder is Windows' own answer, never the window's
# environment. They print no name of an account, a network or a device, and no id. port and newport
# (stage 3) are run the same way; the port and the PC's home address are printed only for the
# router, by Show-ScreenAwayPort.

# The service, its description (the design's words), the firewall rule's name and the Installed
# apps entry's key.
$ScreenService = 'RigWakeScreen'
$ScreenDescription = 'Lets the paired phone see and control this PC at home. Stop this service to switch RigWake Screen off.'
$ScreenRule = 'RigWakeScreen'
# Stage 3, away from home (plan docs\superpowers\plans\2026-12-21-rigwake-screen-stage3-step2-safety.md,
# Part T; design "The port, the router and the firewall"): the second rule's name, both names, and the
# one version this install is for. The port's number is in screen-port.json only, never here.
$ScreenAwayRule = 'RigWakeScreenAway'
$ScreenRules = @($ScreenRule, $ScreenAwayRule)
$ScreenVersion = '0.7.0'
$ScreenAppsKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RigWakeScreen'
# The data folders' lists (plan reading 3): owned by Administrators, protected, full control for the
# system and Administrators, each folder and file below them the same. The log folder adds read for
# Users.
$ScreenDataList = 'O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)'
$ScreenLogList = 'O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)'
# The files the service and the pairing program keep in the data folder (store.rs), and the logs.
# screen-port.json is written by install and newport; screen-away.json, screen-awaycode.bin and
# screen-timer.json by the core.
$ScreenFiles = @('screen-pairing.bin', 'screen-bond.bin', 'screen-control.json', 'screen-counts.json', 'screen-state.json', 'screen-account.txt', 'screen-port.json', 'screen-away.json', 'screen-awaycode.bin', 'screen-timer.json')
$ScreenLogs = @('service.log', 'screen.log')
# The old per-user install: the three data files the design names, its start-up entry and the
# name of both (the firewall rule's shown name too).
$ScreenOldFiles = @('screen-pairing.bin', 'screen-bond.bin', 'screen-control.json')
$ScreenOldRunKey = 'Software\Microsoft\Windows\CurrentVersion\Run'
$ScreenOldName = 'RigWake screen'
# How the owner starts the old helper again after a stopped install. This window never starts it:
# it is a per-user program, and nothing built runs as administrator.
$ScreenRestart = 'To start the old RigWake Screen again: press Win+R, type %LOCALAPPDATA%\RigWake\Screen\rigwake-screen.exe and press Enter.'
# What the owner does when Windows has only marked the service for deletion: something still holds it
# open, so it can be neither made nor started until Windows restarts.
$ScreenMarked = @('The service RigWake Screen is removed, but Windows still holds it until a restart.', 'Restart Windows, then install again.')

# Says its lines to the owner and ends the script with the code given.
function Exit-Screen {
    param([int]$Code, [string[]]$Text)
    foreach ($line in $Text) { Write-Host $line }
    exit $Code
}

# Windows PowerShell 5.1 at 64 bits, or nothing: another PowerShell finds other modules, and a
# 32-bit one gets the 32-bit Program Files, where the service would refuse to run.
function Assert-ScreenHost {
    $version = $PSVersionTable.PSVersion
    if ($PSVersionTable.PSEdition -ne 'Desktop' -or $version.Major -ne 5 -or $version.Minor -ne 1 -or -not [Environment]::Is64BitProcess) {
        Exit-Screen 2 'Run this in Windows PowerShell 5.1, the 64-bit one Windows comes with (powershell, not pwsh). Nothing was changed.'
    }
}

# Every place install and uninstall use. The roots are Windows' own answers; the rest is joined to
# them here and nowhere else.
function Get-ScreenPlace {
    $programFiles = [Environment]::GetFolderPath('ProgramFiles')
    $programData = [Environment]::GetFolderPath('CommonApplicationData')
    $programs = [Environment]::GetFolderPath('CommonPrograms')
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $system32 = [Environment]::GetFolderPath('System')
    foreach ($root in $programFiles, $programData, $programs, $local, $system32) {
        if (-not $root -or -not [System.IO.Path]::IsPathRooted($root)) {
            Exit-Screen 3 'Windows did not say where one of its own folders is. Nothing was changed. Tell Claude.'
        }
    }
    $parent = Join-Path $programFiles 'RigWake'
    $folder = Join-Path $parent 'Screen'
    $exe = Join-Path $folder 'rigwake-screen.exe'
    $dataParent = Join-Path $programData 'RigWake'
    $data = Join-Path $dataParent 'Screen'
    $log = Join-Path $data 'log'
    $accountFile = Join-Path $data 'screen-account.txt'
    $portFile = Join-Path $data 'screen-port.json'
    $serviceLog = Join-Path $log 'service.log'
    $startEntry = Join-Path $programs 'RigWake Screen.lnk'
    $oldData = Join-Path $local 'RigWake'
    $oldFolder = Join-Path $oldData 'Screen'
    $oldExe = Join-Path $oldFolder 'rigwake-screen.exe'
    $scExe = Join-Path $system32 'sc.exe'
    return [pscustomobject]@{
        ProgramFiles = $programFiles
        ProgramData  = $programData
        Programs     = $programs
        System32     = $system32
        Parent       = $parent
        Folder       = $folder
        Exe          = $exe
        Binary       = '"' + $exe + '" --service'
        DataParent   = $dataParent
        Data         = $data
        Log          = $log
        AccountFile  = $accountFile
        PortFile     = $portFile
        ServiceLog   = $serviceLog
        StartEntry   = $startEntry
        OldData      = $oldData
        OldFolder    = $oldFolder
        OldExe       = $oldExe
        ScExe        = $scExe
    }
}

# The four Windows modules install, uninstall, port and newport need beyond PowerShell's own, each
# by its full path in Windows' system folder, so no module of the same name in a folder normal
# programs can write is taken in their place. NetTCPIP reads the home address.
function Import-ScreenModules {
    param($Place)
    foreach ($name in 'CimCmdlets', 'NetSecurity', 'NetConnection', 'NetTCPIP') {
        $path = Join-Path $Place.System32 ('WindowsPowerShell\v1.0\Modules\' + $name + '\' + $name + '.psd1')
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { Exit-Screen 2 "Windows' own module $name is not in its system folder. Nothing was changed. Tell Claude." }
        Import-Module -Name $path -Force
    }
}

# What is at a path, read from the link itself and never from what it points to: 'none', 'folder'
# for a real folder, 'file' for a plain file, or 'link' for a link of any kind (a reparse point).
function Get-ScreenKind {
    param([string]$Path)
    try {
        $attributes = [System.IO.File]::GetAttributes($Path)
    } catch [System.IO.FileNotFoundException], [System.IO.DirectoryNotFoundException] {
        return 'none'
    }
    if ($attributes -band [System.IO.FileAttributes]::ReparsePoint) { return 'link' }
    if ($attributes -band [System.IO.FileAttributes]::Directory) { return 'folder' }
    return 'file'
}

# The build's hash, as build wrote it: exactly one line, the SHA-256 in lower case, two spaces and
# the program's name. And the built program. Anything else stops before any change.
function Read-ScreenHash {
    $build = 'Run wake\tools\screen.ps1 build in a normal window first. Nothing was changed.'
    $hashFile = Join-Path $Out 'hashes.txt'
    if (-not (Test-Path -LiteralPath $hashFile -PathType Leaf)) { Exit-Screen 3 $build }
    $lines = @([System.IO.File]::ReadAllLines($hashFile) | Where-Object { $_ -ne '' })
    if ($lines.Count -ne 1 -or $lines[0] -cnotmatch '^([0-9a-f]{64})  (rigwake-screen\.exe)$') { Exit-Screen 3 $build }
    $expected = $Matches[1]
    if (-not (Test-Path -LiteralPath $InstalledProgram -PathType Leaf)) { Exit-Screen 3 $build }
    # The one version this install is for, read from the file's details as Windows reads them.
    $version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($InstalledProgram).ProductVersion
    if ("$version" -cne $ScreenVersion) { Exit-Screen 3 "The program build made is not version $ScreenVersion, the one this install is for. $build" }
    return $expected
}

# Whether the account signed in at the PC's screen is this window's own: Windows' record of the
# console's user, made an id by .NET and compared with $Mine. Only a fixed word comes back:
# 'same', 'other', 'none' (no one signed in there) or 'unread'.
function Test-ScreenAccount {
    param($Mine)
    $atScreen = (Get-CimInstance -ClassName Win32_ComputerSystem).UserName
    if (-not $atScreen) { return 'none' }
    try {
        $id = (New-Object System.Security.Principal.NTAccount($atScreen)).Translate([System.Security.Principal.SecurityIdentifier])
    } catch {
        return 'unread'
    }
    if ($id.Equals($Mine)) { return 'same' }
    return 'other'
}

# The three data folders in their order, each with its list and whether Users may read it.
function Get-ScreenDataFolders {
    param($Place)
    return @(
        [pscustomobject]@{ Path = $Place.DataParent; List = $ScreenDataList; Users = $false }
        [pscustomobject]@{ Path = $Place.Data; List = $ScreenDataList; Users = $false }
        [pscustomobject]@{ Path = $Place.Log; List = $ScreenLogList; Users = $true }
    )
}

# The core's judgement of a data folder (folder.rs), read only: 'ok' when it is a real folder owned
# by Administrators or the system, its list protected, and exactly the entries of reading 3, none
# inherited. Else 'missing', 'link', 'file', 'unread', 'owner' or 'list'.
function Test-ScreenFolder {
    param([string]$Path, [bool]$Users)
    $kind = Get-ScreenKind $Path
    if ($kind -eq 'link' -or $kind -eq 'file') { return $kind }
    if ($kind -ne 'folder') { return 'missing' }
    try {
        $security = [System.IO.Directory]::GetAccessControl($Path, [System.Security.AccessControl.AccessControlSections]'Owner, Access')
        $owner = $security.GetOwner([System.Security.Principal.SecurityIdentifier])
        $rules = @($security.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))
        $protected = $security.AreAccessRulesProtected
    } catch {
        return 'unread'
    }
    if (-not $owner -or @('S-1-5-32-544', 'S-1-5-18') -notcontains $owner.Value) { return 'owner' }
    if (-not $protected) { return 'list' }
    $wanted = @{ 'S-1-5-18' = 0x1F01FF; 'S-1-5-32-544' = 0x1F01FF }
    if ($Users) { $wanted['S-1-5-32-545'] = 0x1200A9 }
    $both = [System.Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    if ($rules.Count -ne $wanted.Count) { return 'list' }
    $seen = @{}
    foreach ($rule in $rules) {
        $who = $rule.IdentityReference.Value
        if ("$($rule.AccessControlType)" -ne 'Allow' -or $rule.IsInherited -or $rule.InheritanceFlags -ne $both -or
            $rule.PropagationFlags -ne [System.Security.AccessControl.PropagationFlags]::None -or -not $wanted.ContainsKey($who) -or $seen.ContainsKey($who) -or
            [int]$rule.FileSystemRights -ne $wanted[$who]) {
            return 'list'
        }
        $seen[$who] = $true
    }
    return 'ok'
}

# Makes a folder closed from its first moment: its owner and list are given to Windows in the one
# call that makes it. Nothing is changed afterwards.
function New-ScreenFolder {
    param([string]$Path, [string]$List)
    $security = New-Object System.Security.AccessControl.DirectorySecurity
    $security.SetSecurityDescriptorSddlForm($List)
    [void][System.IO.Directory]::CreateDirectory($Path, $security)
}

# A first install's data folder: not there, or holding no more than an install that was stopped
# leaves (screen-account.txt and the two logs).
function Test-ScreenDataEmpty {
    param($Place)
    if ((Get-ScreenKind $Place.Data) -ne 'folder') { return $true }
    foreach ($entry in @(Get-ChildItem -LiteralPath $Place.Data -Force)) {
        $kind = Get-ScreenKind $entry.FullName
        if ($entry.Name -eq 'screen-account.txt' -and $kind -eq 'file') { continue }
        if ($entry.Name -eq 'screen-port.json' -and $kind -eq 'file') { continue }
        if ($entry.Name -eq 'log' -and $kind -eq 'folder') { continue }
        return $false
    }
    if ((Get-ScreenKind $Place.Log) -ne 'folder') { return $true }
    foreach ($entry in @(Get-ChildItem -LiteralPath $Place.Log -Force)) {
        if (-not ($ScreenLogs -contains $entry.Name -and (Get-ScreenKind $entry.FullName) -eq 'file')) { return $false }
    }
    return $true
}

# The processes whose file is exactly this path.
function Get-ScreenRunning {
    param([string]$Path)
    $filter = 'Name = ''rigwake-screen.exe'''
    return @(Get-CimInstance -ClassName Win32_Process -Filter $filter | Where-Object {
            [string]::Equals($_.ExecutablePath, $Path, [StringComparison]::OrdinalIgnoreCase)
        })
}

# Stop 4: the old per-user helper stopped first. True when none of it runs (any more). It is marked
# in $State before it is ended, so a stopped install can tell the owner how to start it again.
function Stop-ScreenOld {
    param($Place, $State)
    $old = @(Get-ScreenRunning $Place.OldExe)
    if ($old.Count -eq 0) { return $true }
    $State.OldStopped = $true
    foreach ($process in $old) { Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue }
    $until = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $until) {
        if (@(Get-ScreenRunning $Place.OldExe).Count -eq 0) {
            Write-Host 'Stopped the old RigWake Screen.'
            return $true
        }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

# Stops the service if it runs, and waits up to 30 s until it is stopped and no program of its file
# runs; a program of its file left once the service has stopped is ended. True when all are ended.
# A service still starting can't take a stop yet, so the stop is asked again while it runs.
function Wait-ScreenStopped {
    param($Place)
    $until = (Get-Date).AddSeconds(30)
    while ($true) {
        $service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue
        if ($service -and $service.Status -eq 'Running') {
            try {
                Stop-Service -Name $ScreenService -NoWait -ErrorAction Stop
            } catch {
                Start-Sleep -Milliseconds 250
            }
        }
        $stopped = (-not $service) -or ($service.Status -eq 'Stopped')
        $running = @(Get-ScreenRunning $Place.Exe)
        if ($stopped -and $running.Count -eq 0) { return $true }
        if ($stopped) { foreach ($process in $running) { Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue } }
        if ((Get-Date) -ge $until) { return $false }
        Start-Sleep -Milliseconds 500
    }
}

# True when the service is the one install makes: its binary path exactly the program in Program
# Files in double quotes with --service, its start automatic, its account the system's.
function Test-ScreenService {
    param($Place)
    $found = @(Get-CimInstance -ClassName Win32_Service -Filter "Name = '$ScreenService'")
    return ($found.Count -eq 1) -and ($found[0].PathName -eq $Place.Binary) -and ($found[0].StartMode -eq 'Auto') -and ($found[0].StartName -eq 'LocalSystem')
}

# Deletes the service with Windows' own sc.exe, called by its full path in Windows' system folder
# (design finding S5). 'gone', or 'marked' when Windows takes it away once nothing holds it open,
# or 'failed'.
function Remove-ScreenService {
    param($Place)
    $scProgram = $Place.ScExe
    $null = & $scProgram delete RigWakeScreen
    $code = $LASTEXITCODE
    for ($i = 0; $i -lt 10; $i++) {
        if (-not (Get-Service -Name $ScreenService -ErrorAction SilentlyContinue)) { return 'gone' }
        Start-Sleep -Milliseconds 500
    }
    if ($code -eq 0 -or $code -eq 1072) { return 'marked' }
    return 'failed'
}

# True when Windows has marked the service for deletion: its own mark in the service's key, only
# read here. The mark goes with the key, at the latest at the next restart.
function Test-ScreenMarked {
    $machine = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $machine.OpenSubKey('SYSTEM\CurrentControlSet\Services\' + $ScreenService)
        if (-not $key) { return $false }
        try {
            return "$($key.GetValue('DeleteFlag', 0))" -eq '1'
        } finally {
            $key.Close()
        }
    } finally {
        $machine.Close()
    }
}

# True when an error is Windows' 1072, marked for deletion. PowerShell's service commands wrap
# Windows' own error, so each error inside it is looked at too. The number is the same in every
# language of Windows; the words are not.
function Test-ScreenMarkedError {
    param($Thrown)
    $at = $Thrown.Exception
    while ($at) {
        if (($at -is [System.ComponentModel.Win32Exception]) -and ($at.NativeErrorCode -eq 1072)) { return $true }
        $at = $at.InnerException
    }
    return $false
}

# True when the firewall rule is exactly the one install makes: inbound, allowed, on, the private
# profile only, UDP, any port, from the local subnet only, for the program in Program Files.
function Test-ScreenRule {
    param($Place)
    $rule = @(Get-NetFirewallRule -Name $ScreenRule -ErrorAction SilentlyContinue)
    if ($rule.Count -ne 1) { return $false }
    $ports = $rule[0] | Get-NetFirewallPortFilter
    $addresses = $rule[0] | Get-NetFirewallAddressFilter
    $program = $rule[0] | Get-NetFirewallApplicationFilter
    return ("$($rule[0].Direction)" -eq 'Inbound') -and ("$($rule[0].Action)" -eq 'Allow') -and ("$($rule[0].Enabled)" -eq 'True') -and
        ("$($rule[0].Profile)" -eq 'Private') -and ("$($ports.Protocol)" -eq 'UDP') -and ((@($ports.LocalPort) -join ',') -eq 'Any') -and
        ((@($ports.RemotePort) -join ',') -eq 'Any') -and ((@($addresses.LocalAddress) -join ',') -eq 'Any') -and
        ((@($addresses.RemoteAddress) -join ',') -eq 'LocalSubnet') -and
        [string]::Equals("$($program.Program)", $Place.Exe, [StringComparison]::OrdinalIgnoreCase)
}

# The firewall rule for the program in Program Files (it had a script of its own before): kept if it
# is exactly right, else made again. False when Windows did not keep it as made.
function Set-ScreenRule {
    param($Place)
    if (Test-ScreenRule $Place) {
        Write-Host 'The firewall rule RigWake Screen is there: private networks only, for this program only.'
    } else {
        Remove-NetFirewallRule -Name $ScreenRule -ErrorAction SilentlyContinue
        New-NetFirewallRule -Name $ScreenRule -DisplayName 'RigWake Screen' -Description 'Lets the paired phone reach RigWake Screen on the home network. Private networks only.' -Direction Inbound -Action Allow -Protocol UDP -Program $Place.Exe -RemoteAddress LocalSubnet -Profile Private | Out-Null
        if (-not (Test-ScreenRule $Place)) { return $false }
        Write-Host 'Made the firewall rule RigWake Screen: private networks only, for this program only.'
    }
    # The filters are gathered first, so Get-NetFirewallRule is never started with no input.
    $filters = @(Get-NetFirewallApplicationFilter -All | Where-Object { [string]::Equals($_.Program, $Place.Exe, [StringComparison]::OrdinalIgnoreCase) })
    $others = @()
    if ($filters.Count -gt 0) { $others = @($filters | Get-NetFirewallRule | Where-Object { $ScreenRules -notcontains $_.Name }) }
    if ($others.Count -gt 0) {
        Write-Host "Windows has $($others.Count) other firewall rule(s) for this program, made by Windows or by hand. Tell Claude."
    }
    return $true
}

# Whether the network in use is marked Private: its kind only, never its name.
function Show-ScreenNetwork {
    try {
        $kinds = @(Get-NetConnectionProfile | ForEach-Object { "$($_.NetworkCategory)" } | Select-Object -Unique)
    } catch {
        $kinds = @()
    }
    if ($kinds.Count -eq 0) {
        Write-Host 'This PC is on no network just now. The phone links only on a network Windows marks as Private.'
    } elseif ($kinds.Count -eq 1 -and $kinds[0] -eq 'Private') {
        Write-Host 'The network in use is marked Private, so the phone can link at home.'
    } else {
        Write-Host "The network in use is marked: $($kinds -join ', '). The phone links only on one marked Private."
        Write-Host 'If it is your home network: Settings, Network and internet, open the network, choose Private network.'
    }
}

# ---- Away from home: the port, its file and the second rule (stage 3) ------------------------------
# The design's "The port, the router and the firewall". The port's number is no secret, but it is in
# no log and not in the repo: it is kept in screen-port.json in the closed data folder, and printed
# only by Show-ScreenAwayPort, for the owner to type into the router.

# Whether a text is a home address: four numbers of 0 to 255 with no leading zero, in one of the
# three private blocks (10, 172.16 to 172.31, 192.168).
function Test-ScreenHomeAddress {
    param([string]$Text)
    if ($Text -cnotmatch '^(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\z') { return $false }
    $parts = @([int]$Matches[1], [int]$Matches[2], [int]$Matches[3], [int]$Matches[4])
    foreach ($part in $parts) { if ($part -gt 255) { return $false } }
    return ($parts[0] -eq 10) -or ($parts[0] -eq 172 -and $parts[1] -ge 16 -and $parts[1] -le 31) -or ($parts[0] -eq 192 -and $parts[1] -eq 168)
}

# The PC's home address the router forwards to, only read: the IPv4 address of the adapter whose
# route to the internet goes through a router at a home address (so not a tunnel's route) and has the
# lowest metric, the route's and the adapter's added as Windows adds them. Gives the address and a
# word: 'ok'; 'none' (no such route); 'two' (two adapters tie); 'many' (not exactly one home address
# on that adapter).
function Get-ScreenHomeAddress {
    $routes = @(Get-NetRoute -DestinationPrefix '0.0.0.0/0' -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue)
    if ($routes.Count -eq 0) { return [pscustomobject]@{ Address = $null; Why = 'none' } }
    $best = $null
    $bestMetric = [long]0
    $tie = $false
    foreach ($route in $routes) {
        if (-not (Test-ScreenHomeAddress ([string]$route.NextHop))) { continue }
        $face = @(Get-NetIPInterface -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue)
        if ($face.Count -ne 1) { continue }
        $metric = [long]$route.RouteMetric + [long]$face[0].InterfaceMetric
        if (-not $best -or $metric -lt $bestMetric) {
            $best = $route
            $bestMetric = $metric
            $tie = $false
        } elseif ($metric -eq $bestMetric -and $route.InterfaceIndex -ne $best.InterfaceIndex) {
            $tie = $true
        }
    }
    if (-not $best) { return [pscustomobject]@{ Address = $null; Why = 'none' } }
    if ($tie) { return [pscustomobject]@{ Address = $null; Why = 'two' } }
    $addresses = @(Get-NetIPAddress -InterfaceIndex $best.InterfaceIndex -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue |
            Where-Object { "$($_.AddressState)" -eq 'Preferred' -and (Test-ScreenHomeAddress ([string]$_.IPAddress)) })
    if ($addresses.Count -ne 1) { return [pscustomobject]@{ Address = $null; Why = 'many' } }
    return [pscustomobject]@{ Address = [string]$addresses[0].IPAddress; Why = 'ok' }
}

# The owner's words for a home address that could not be read. Each is said before any change.
function Get-ScreenHomeText {
    param([string]$Why)
    switch ($Why) {
        'none' { return 'This PC has no way to the internet through a home router just now, so its home address for the router is not known. Connect it to the home network, then run this again. Nothing was changed.' }
        'two' { return 'This PC reaches the internet through two networks alike, so its home address for the router is not clear. Tell Claude. Nothing was changed.' }
        'many' { return 'The network this PC reaches the internet by gives it no single home address. Tell Claude. Nothing was changed.' }
    }
    return 'The home address of this PC could not be read. Tell Claude. Nothing was changed.'
}

# The port file as install wrote it, or $null: a plain file of exactly {"v":1,"port":N,"home":"a.b.c.d"},
# N from 20000 to 49151 and a home address. Anything else counts as no file, so a new port is picked.
function Read-ScreenPortFile {
    param($Place)
    if ((Get-ScreenKind $Place.PortFile) -ne 'file') { return $null }
    try {
        $text = [System.IO.File]::ReadAllText($Place.PortFile)
    } catch {
        return $null
    }
    if ($text -cnotmatch '^\{"v":1,"port":([0-9]{5}),"home":"([0-9.]{7,15})"\}\z') { return $null }
    $port = [int]$Matches[1]
    $address = $Matches[2]
    if ($port -lt 20000 -or $port -gt 49151) { return $null }
    if (-not (Test-ScreenHomeAddress $address)) { return $null }
    return [pscustomobject]@{ Port = $port; Address = $address }
}

# A port from 20000 to 49151 (above them are the ports Windows hands out by itself), drawn from the
# system's random generator: two bytes, and a draw outside the range is thrown away, so every port is
# as likely as any other. Never $Not, the port before (0 for none).
function New-ScreenPort {
    param([int]$Not)
    $random = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $bytes = New-Object byte[] 2
        for ($i = 0; $i -lt 1000; $i++) {
            $random.GetBytes($bytes)
            $draw = [int]$bytes[0] * 256 + [int]$bytes[1]
            if ($draw -ge 20000 -and $draw -le 49151 -and $draw -ne $Not) { return $draw }
        }
    } finally {
        $random.Dispose()
    }
    throw 'No port could be drawn. Nothing was changed.'
}

# Writes screen-port.json: exactly the three fields the core reads, in UTF-8 with no byte order mark
# and no line end. False when its place holds a link or a folder.
function Write-ScreenPortFile {
    param($Place, [int]$Port, [string]$Address)
    $kind = Get-ScreenKind $Place.PortFile
    if ($kind -ne 'none' -and $kind -ne 'file') { return $false }
    $text = '{"v":1,"port":' + $Port + ',"home":"' + $Address + '"}'
    [System.IO.File]::WriteAllText($Place.PortFile, $text, (New-Object System.Text.UTF8Encoding($false)))
    return $true
}

# True when the away rule is exactly the one install makes: inbound, allowed, on, the Private profile
# only, UDP, that one local port, from any sender, for the program in Program Files.
function Test-ScreenAwayRule {
    param($Place, [int]$Port)
    $rule = @(Get-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue)
    if ($rule.Count -ne 1) { return $false }
    $ports = $rule[0] | Get-NetFirewallPortFilter
    $addresses = $rule[0] | Get-NetFirewallAddressFilter
    $program = $rule[0] | Get-NetFirewallApplicationFilter
    return ("$($rule[0].Direction)" -eq 'Inbound') -and ("$($rule[0].Action)" -eq 'Allow') -and ("$($rule[0].Enabled)" -eq 'True') -and
        ("$($rule[0].Profile)" -eq 'Private') -and ("$($ports.Protocol)" -eq 'UDP') -and ((@($ports.LocalPort) -join ',') -eq [string]$Port) -and
        ((@($ports.RemotePort) -join ',') -eq 'Any') -and ((@($addresses.LocalAddress) -join ',') -eq 'Any') -and
        ((@($addresses.RemoteAddress) -join ',') -eq 'Any') -and
        [string]::Equals("$($program.Program)", $Place.Exe, [StringComparison]::OrdinalIgnoreCase)
}

# The away rule, beside the home rule: kept if it is exactly right for this port, else made again.
# False when Windows did not keep it as made.
function Set-ScreenAwayRule {
    param($Place, [int]$Port)
    if (Test-ScreenAwayRule $Place $Port) {
        Write-Host 'The firewall rule RigWake Screen away is there: one port, for this program only, private networks only.'
    } else {
        Remove-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue
        New-NetFirewallRule -Name $ScreenAwayRule -DisplayName 'RigWake Screen away' -Description 'Lets the paired phone reach RigWake Screen from outside the home, through the one port rule in the router. This program and this port only. Private networks only.' -Direction Inbound -Action Allow -Protocol UDP -LocalPort $Port -Program $Place.Exe -RemoteAddress Any -Profile Private | Out-Null
        if (-not (Test-ScreenAwayRule $Place $Port)) { return $false }
        Write-Host 'Made the firewall rule RigWake Screen away: one port, for this program only, private networks only.'
    }
    return $true
}

# Whether Windows' firewall is on for private networks, only read and said. Its stealth mode is what
# keeps an unused port silent. Nothing here changes it.
function Show-ScreenFirewall {
    try {
        $firewall = @(Get-NetFirewallProfile -Name Private -PolicyStore ActiveStore -ErrorAction Stop)
    } catch {
        $firewall = @()
    }
    if ($firewall.Count -eq 1 -and "$($firewall[0].Enabled)" -eq 'True') {
        Write-Host 'Windows'' firewall is on for private networks.'
    } else {
        Write-Host 'Windows'' firewall is not on for private networks, or Windows did not say. Away from home needs it on.'
        Write-Host 'To switch it on: Windows Security, Firewall and network protection, Private network, Microsoft Defender Firewall. This script changes nothing there.'
    }
}

# The port and the home address for the router, and what changed: the only lines that hold them.
# $Note: 'new', 'moved' (the address changed), 'same', or 'shown' (port, nothing more).
function Show-ScreenAwayPort {
    param([int]$Port, [string]$Address, [string]$Note)
    Write-Host 'Away from home, for your router (docs\wake\screen-away-router.md):'
    Write-Host "  One rule: UDP, port $Port, to this PC at $Address."
    if ($Note -eq 'new') {
        Write-Host '  This port is new: set the rule in the router to it.'
    } elseif ($Note -eq 'moved') {
        Write-Host '  The home address of this PC changed: fix the rule in the router, and its reservation, to it.'
    } elseif ($Note -eq 'same') {
        Write-Host '  The port and the address are as at the last install.'
    }
}

# Reads what a log gained since the last read, without blocking its writer (shared for reading,
# writing and deleting), and gives its new whole lines. $Log keeps the place read up to and a line
# not yet ended. A log that is shorter than that place was cut by its writer and is read again from
# its start. A log that is not there yet, or can't be opened just now, gives none.
function Read-ScreenLog {
    param($Log)
    if ((Get-ScreenKind $Log.Path) -ne 'file') { return @() }
    $text = ''
    try {
        $share = [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete
        $stream = New-Object System.IO.FileStream($Log.Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
        try {
            if ($stream.Length -lt $Log.At) { $Log.At = [long]0; $Log.Rest = '' }
            $count = [int]($stream.Length - $Log.At)
            if ($count -gt 0) {
                $bytes = New-Object byte[] $count
                [void]$stream.Seek($Log.At, [System.IO.SeekOrigin]::Begin)
                $got = 0
                while ($got -lt $count) {
                    $n = $stream.Read($bytes, $got, $count - $got)
                    if ($n -le 0) { break }
                    $got += $n
                }
                $Log.At += $got
                $text = [System.Text.Encoding]::UTF8.GetString($bytes, 0, $got)
            }
        } finally {
            $stream.Dispose()
        }
    } catch {
        return @()
    }
    $parts = ($Log.Rest + $text) -split "`n"
    $Log.Rest = $parts[$parts.Count - 1]
    $lines = @()
    for ($i = 0; $i -lt $parts.Count - 1; $i++) { $lines += $parts[$i].TrimEnd("`r") }
    return $lines
}

# Stop 4's wait: 20 s at most for a core_start line in service.log, written after $From, with ok
# true. That line says only that the core's process started: its own checks come after it, and a
# core that fails them ends, which the service writes as core_end (core_down after the fourth
# fall). So after the ok line the log is read 5 s more, and a core_end or core_down in that time is
# a start that fell. Once the service has stopped, or the time is up, the log is read once more.
# Gives Ok, the last core_start line that was not ok, the line of the fall, and how the service
# stands: stopped or not, Windows' exit code and the service's own.
function Wait-ScreenCore {
    param($Place, [long]$From)
    $log = [pscustomobject]@{ Path = $Place.ServiceLog; At = $From; Rest = '' }
    $until = (Get-Date).AddSeconds(20)
    $last = $null
    $started = $null
    $fell = $null
    $stoppedNow = $false
    $final = $false
    while ($true) {
        foreach ($line in @(Read-ScreenLog $log)) {
            try {
                $entry = $line | ConvertFrom-Json
            } catch {
                continue
            }
            if (-not $entry) { continue }
            # After the ok line: only a fall counts.
            if ($started) {
                if (($entry.event -eq 'core_end') -or ($entry.event -eq 'core_down')) { if (-not $fell) { $fell = $entry } }
                continue
            }
            if ($entry.event -ne 'core_start') { continue }
            if (($entry.ok -is [bool]) -and $entry.ok) {
                # The core's process started: 5 s more for its own checks.
                $started = $entry
                $until = (Get-Date).AddSeconds(5)
                continue
            }
            $last = $entry
        }
        if ($fell) { break }
        if ($final) { break }
        $service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue
        if ((-not $service) -or ($service.Status -eq 'Stopped') -or ((Get-Date) -ge $until)) {
            $stoppedNow = (-not $service) -or ($service.Status -eq 'Stopped')
            $final = $true
            continue
        }
        Start-Sleep -Milliseconds 250
    }
    if ($started -and -not $fell -and -not $stoppedNow) { return [pscustomobject]@{ Ok = $true; Last = $started; Fell = $null; Stopped = $false; Exit = 0; Own = 0 } }
    $found = @(Get-CimInstance -ClassName Win32_Service -Filter "Name = '$ScreenService'")
    $stopped = $false
    $exit = 0
    $own = 0
    if ($found.Count -eq 1) {
        $stopped = "$($found[0].State)" -eq 'Stopped'
        $exit = [int]$found[0].ExitCode
        $own = [int]$found[0].ServiceSpecificExitCode
    }
    return [pscustomobject]@{ Ok = $false; Last = $last; Fell = $fell; Stopped = $stopped; Exit = $exit; Own = $own }
}

# What the log showed, in plain words (design finding S6): a fall after the start, with the core's
# exit code (CoreEnd in app.rs) or core_down's falls; else the step and err of the last core_start
# line, or else the service's exit code.
function Get-ScreenCoreText {
    param($Core, [string]$Refused)
    if ($Core.Fell) {
        $lines = @('RigWake Screen started, then stopped within 5 s.')
    } else {
        $lines = @('RigWake Screen did not start within 20 s.')
    }
    if ($Refused) { $lines += "Windows said: $Refused" }
    if ($Core.Fell) {
        if ($Core.Fell.event -eq 'core_down') {
            $lines += "service.log says: core_down: the core fell $($Core.Fell.falls) times, and the service keeps it down."
        } else {
            $code = $Core.Fell.code
            $why = 'its exit code could not be read'
            if ($null -ne $code) {
                $why = switch ([int]$code) {
                    10 { 'it does not run as the system' }
                    11 { 'it is not the program in Program Files as Windows names it' }
                    13 { 'its check of the data folders failed' }
                    14 { 'it could not open screen.log' }
                    15 { 'Windows would not let it lock itself down: see the narrow line in screen.log' }
                    101 { 'it hit a fault: screen.log has a panic line' }
                    default { 'a reason this script does not know' }
                }
            }
            $lines += "service.log says: core_end, the core's exit code $($code): $why."
        }
    } elseif ($Core.Last) {
        $lines += "service.log says: core_start, step $($Core.Last.step), Windows error $($Core.Last.err)."
        if ("$($Core.Last.err)" -eq '1314') { $lines += 'Error 1314: the service does not hold a right Windows gives services. Tell Claude.' }
    } elseif ($Core.Stopped -and $Core.Exit -eq 1066) {
        $why = switch ($Core.Own) {
            3 { 'its check of the data folders failed' }
            4 { 'it could not open its log' }
            5 { 'it is not the program in Program Files as Windows names it' }
            6 { 'Windows would not let it lock itself down: see the narrow line in service.log' }
            default { 'a reason this script does not know' }
        }
        $lines += "The service stopped with its own code $($Core.Own): $why."
    } elseif ($Core.Stopped) {
        $lines += "The service stopped with Windows' code $($Core.Exit)."
    } else {
        $lines += 'service.log showed no core_start line.'
    }
    return $lines
}

# Ends a step of install: keeps the exit code and the owner's lines in $State and throws, so the
# one catch of install undoes what this run made before the script ends.
function Stop-ScreenStep {
    param($State, [int]$Code, [string[]]$Text)
    $State.Code = $Code
    $State.Text = $Text
    throw 'RigWake Screen install stopped.'
}

# The way back after a stopped install. A first install's new service is stopped and removed; the
# old install and its files were never touched. The program in Program Files, the data folder and
# the firewall rule stay for the next run or uninstall. The old helper is not started from here.
# A service Windows has marked for deletion is gone for this script: nothing is left to take away.
function Undo-ScreenInstall {
    param($Place, $State)
    if ($State.Marked) {
        Write-Host 'RigWake Screen is not running now.'
    } elseif ($State.First) {
        if (Get-Service -Name $ScreenService -ErrorAction SilentlyContinue) {
            $stopped = Wait-ScreenStopped $Place
            $word = Remove-ScreenService $Place
            if ($word -eq 'gone') {
                Write-Host 'The new service RigWake Screen was removed.'
            } elseif ($word -eq 'marked') {
                foreach ($line in $ScreenMarked) { Write-Host $line }
            } else {
                Write-Host 'The new service RigWake Screen could not be removed. Run wake\tools\screen.ps1 uninstall in this window.'
            }
            if (-not $stopped) { Write-Host 'A program of the new service still ran. Restart the PC before you run install again.' }
        }
        Write-Host 'The old RigWake Screen and its files are as they were.'
    } else {
        Write-Host 'RigWake Screen is not running now. Run this again; the service also starts with Windows.'
    }
    if ($State.OldStopped) { Write-Host $ScreenRestart }
}

# The Start menu entry "RigWake Screen" for all users (a place only administrators can write): it
# runs the installed program with --wake, which wakes it after Stop RigWake Screen.
function Set-ScreenStartEntry {
    param($Place)
    $kind = Get-ScreenKind $Place.StartEntry
    if ($kind -ne 'none' -and $kind -ne 'file') { throw 'The Start menu entry''s place holds a link or a folder.' }
    $shell = New-Object -ComObject WScript.Shell
    $entry = $shell.CreateShortcut($Place.StartEntry)
    $entry.TargetPath = $Place.Exe
    $entry.Arguments = '--wake'
    $entry.WorkingDirectory = $Place.System32
    $entry.Description = 'Wakes RigWake Screen after Stop RigWake Screen.'
    $entry.Save()
}

# The Installed apps entry (plan reading 18): its name, version, publisher and folder, and no
# button to change, repair or remove it there (uninstall does that).
function Set-ScreenAppsEntry {
    param($Place)
    $version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($Place.Exe).ProductVersion
    $machine = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $machine.CreateSubKey($ScreenAppsKey)
        try {
            $key.SetValue('DisplayName', 'RigWake Screen', [Microsoft.Win32.RegistryValueKind]::String)
            $key.SetValue('DisplayVersion', "$version", [Microsoft.Win32.RegistryValueKind]::String)
            $key.SetValue('Publisher', 'RigWake', [Microsoft.Win32.RegistryValueKind]::String)
            $key.SetValue('InstallLocation', $Place.Folder, [Microsoft.Win32.RegistryValueKind]::String)
            foreach ($name in 'NoModify', 'NoRepair', 'NoRemove') { $key.SetValue($name, 1, [Microsoft.Win32.RegistryValueKind]::DWord) }
        } finally {
            $key.Close()
        }
    } finally {
        $machine.Close()
    }
}

# Deletes the Installed apps entry. True when there was one.
function Remove-ScreenAppsEntry {
    $machine = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $machine.OpenSubKey($ScreenAppsKey)
        if (-not $key) { return $false }
        $key.Close()
        $machine.DeleteSubKey($ScreenAppsKey, $false)
        return $true
    } finally {
        $machine.Close()
    }
}

# Stop 4: the old per-user install removed last, and exactly what the design names: the old program
# and its folder (only when empty then), its three data files, its start-up entry and its firewall
# rule. The wake app's files beside them stay. Each is looked at first: only a plain file, the Run
# value that names the old program, and a rule for the old program by its old name are deleted.
# True when nothing of it was left. Its lines name no path: the old place is the account's own.
function Remove-ScreenOld {
    param($Place)
    $whole = $true
    $baseKind = Get-ScreenKind $Place.OldData
    if ($baseKind -eq 'folder') {
        $folderKind = Get-ScreenKind $Place.OldFolder
        if ($folderKind -eq 'folder') {
            $exeKind = Get-ScreenKind $Place.OldExe
            if ($exeKind -eq 'file') { Remove-Item -LiteralPath $Place.OldExe -Force } elseif ($exeKind -ne 'none') { $whole = $false }
            if (@(Get-ChildItem -LiteralPath $Place.OldFolder -Force).Count -eq 0) { [System.IO.Directory]::Delete($Place.OldFolder, $false) } else { $whole = $false }
        } elseif ($folderKind -ne 'none') {
            $whole = $false
        }
        foreach ($name in $ScreenOldFiles) {
            $path = Join-Path $Place.OldData $name
            $kind = Get-ScreenKind $path
            if ($kind -eq 'file') { Remove-Item -LiteralPath $path -Force } elseif ($kind -ne 'none') { $whole = $false }
        }
    } elseif ($baseKind -ne 'none') {
        $whole = $false
    }
    $run = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($ScreenOldRunKey, $true)
    if ($run) {
        try {
            $value = $run.GetValue($ScreenOldName, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            if ($null -ne $value) {
                if ([string]::Equals([string]$value, '"' + $Place.OldExe + '"', [StringComparison]::OrdinalIgnoreCase)) { $run.DeleteValue($ScreenOldName) } else { $whole = $false }
            }
        } finally {
            $run.Close()
        }
    }
    # The filters are gathered first, so Get-NetFirewallRule is never started with no input.
    $filters = @(Get-NetFirewallApplicationFilter -All | Where-Object { [string]::Equals($_.Program, $Place.OldExe, [StringComparison]::OrdinalIgnoreCase) })
    $oldRules = @()
    if ($filters.Count -gt 0) { $oldRules = @($filters | Get-NetFirewallRule | Where-Object { $_.DisplayName -ceq $ScreenOldName }) }
    foreach ($rule in $oldRules) { Remove-NetFirewallRule -Name $rule.Name }
    return $whole
}

# install: the owner's install of RigWake Screen as a service. Exit codes: 0 done; 2 not an
# administrator, not Windows PowerShell 5.1 at 64 bits, or a Windows module missing; 3 a check
# before any change failed; 4 the old helper or the service did not stop, or the copy failed its
# hash; 5 a data folder or the account file; 6 the firewall rule or the service could not be made
# as they should be; 7 the core did not start in 20 s, or the service waits for a restart to be
# deleted; 8 it runs, but a later step left something; 9 an error this script does not know. 1 is
# PowerShell's own, for an error before any change.
function Install-Screen {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-Screen 2 'Open Windows PowerShell as administrator, go to the project folder, and run this again. Nothing was changed.'
    }
    Assert-ScreenHost
    $place = Get-ScreenPlace
    Import-ScreenModules $place

    # The checks, before any change. Each failure stops with exit 3.
    $expected = Read-ScreenHash
    $mine = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $who = Test-ScreenAccount $mine
    if ($who -eq 'none') { Exit-Screen 3 'No one is signed in at this PC''s screen. Sign in there, then run this again from there. Nothing was changed.' }
    if ($who -eq 'unread') { Exit-Screen 3 'Windows did not say which account is signed in at this PC''s screen. Nothing was changed. Tell Claude.' }
    $other = @(
        'The account signed in at this PC''s screen is not the one this window runs as. Nothing was changed.'
        'Sign in at the PC''s screen with your own account, open Windows PowerShell there with Run as administrator, and run this again.'
        'To see the two: type whoami in this window, and whoami in a normal window at the PC''s screen. They must be the same.'
    )
    if ($who -ne 'same') { Exit-Screen 3 $other }
    foreach ($root in $place.ProgramFiles, $place.ProgramData, $place.Programs, $place.System32) {
        if ((Get-ScreenKind $root) -ne 'folder') { Exit-Screen 3 "$root is a link or is not there. Nothing was changed. Tell Claude." }
    }
    foreach ($path in $place.Parent, $place.Folder, $place.DataParent, $place.Data, $place.Log) {
        $kind = Get-ScreenKind $path
        if ($kind -eq 'link' -or $kind -eq 'file') { Exit-Screen 3 "$path is a link or a file, not a folder. Nothing was changed. Tell Claude." }
    }
    foreach ($folder in Get-ScreenDataFolders $place) {
        $word = Test-ScreenFolder $folder.Path $folder.Users
        if ($word -ne 'ok' -and $word -ne 'missing') { Exit-Screen 3 "$($folder.Path) is there, but not closed as RigWake Screen needs it ($word). Nothing was changed. Tell Claude." }
    }
    # A service marked for deletion: uninstall can't help it, only a restart.
    if (Test-ScreenMarked) { Exit-Screen 3 ($ScreenMarked + 'Nothing was changed.') }
    $service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue
    $first = -not $service
    $uninstallFirst = 'Run wake\tools\screen.ps1 uninstall first, then this again.'
    if ($service -and -not (Test-ScreenService $place)) { Exit-Screen 3 'The service RigWake Screen is there, but not as this script makes it. Nothing was changed.', $uninstallFirst }
    if ($first -and -not (Test-ScreenDataEmpty $place)) { Exit-Screen 3 "$($place.Data) holds files of an earlier install. Nothing was changed.", $uninstallFirst }
    # Away from home: the PC's home address the router forwards to, read now, and the port, kept
    # from a right port file or picked anew. Only read and picked here; step 4 writes the file.
    $found = Get-ScreenHomeAddress
    if ($found.Why -ne 'ok') { Exit-Screen 3 (Get-ScreenHomeText $found.Why) }
    $kept = Read-ScreenPortFile $place
    if ($kept) {
        $port = $kept.Port
        if ($kept.Address -ceq $found.Address) { $note = 'same' } else { $note = 'moved' }
    } else {
        $port = New-ScreenPort 0
        $note = 'new'
    }
    Write-Host 'Checks passed. Installing RigWake Screen.'

    # The steps. Each stop goes through Stop-ScreenStep to the one catch below, which undoes what
    # this run made; nothing in here ends the script.
    $state = [pscustomobject]@{ Code = 0; Text = @(); First = $first; OldStopped = $false; Marked = $false }
    try {
        # Stop 4: the old per-user helper stopped first.
        if (-not (Stop-ScreenOld $place $state)) { Stop-ScreenStep $state 4 'The old RigWake Screen did not stop. Quit it from its tray menu, then run this again.' }
        # 1. The service stopped, if it is there, and every program of its file ended.
        if ($service) {
            if (-not (Wait-ScreenStopped $place)) { Stop-ScreenStep $state 4 'RigWake Screen did not stop. Restart the PC, then run this again.' }
            Write-Host 'Stopped the service RigWake Screen.'
        }
        # 2. and 3. The program copied to RigWake\Screen in Program Files, then the copy, there,
        # hashed and compared with the build's line. A difference, or a copy or hash that fails,
        # deletes the copy and stops.
        foreach ($path in $place.Parent, $place.Folder) {
            if ((Get-ScreenKind $path) -eq 'none') { New-Item -ItemType Directory -Path $path | Out-Null }
            if ((Get-ScreenKind $path) -ne 'folder') { Stop-ScreenStep $state 4 "$path is not a folder. Tell Claude." }
        }
        $kind = Get-ScreenKind $place.Exe
        if ($kind -ne 'none' -and $kind -ne 'file') { Stop-ScreenStep $state 4 "$($place.Exe) is not a plain file. Nothing was copied. Tell Claude." }
        try {
            Copy-Item -LiteralPath $InstalledProgram -Destination $place.Exe -Force
            $differs = (Get-FileHash -LiteralPath $place.Exe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected
        } catch {
            $reason = $_.Exception.Message
            Remove-Item -LiteralPath $place.Exe -Force -ErrorAction SilentlyContinue
            Stop-ScreenStep $state 4 'The program could not be copied and checked. The copy is deleted.', "Windows said: $reason", 'If Windows Security showed an alert, tell Claude and do nothing else.'
        }
        if ($differs) {
            Remove-Item -LiteralPath $place.Exe -Force -ErrorAction SilentlyContinue
            Stop-ScreenStep $state 4 'The copy of rigwake-screen.exe is not the file build made. The copy is deleted.', 'Run wake\tools\screen.ps1 build in a normal window again, then this.'
        }
        Write-Host "Copied the program to $($place.Folder). Its hash matches the build's."
        # 4. The three data folders, each made closed in one call and read back, or taken as they
        # are when they pass the core's judgement. Then screen-account.txt: one line, the id of this
        # window's own account.
        foreach ($folder in Get-ScreenDataFolders $place) {
            $word = Test-ScreenFolder $folder.Path $folder.Users
            if ($word -eq 'missing') {
                New-ScreenFolder $folder.Path $folder.List
                $word = Test-ScreenFolder $folder.Path $folder.Users
                if ($word -ne 'ok') { Stop-ScreenStep $state 5 "$($folder.Path) was made, but Windows did not keep its list ($word). Tell Claude." }
            } elseif ($word -ne 'ok') {
                Stop-ScreenStep $state 5 "$($folder.Path) is not closed as RigWake Screen needs it ($word). Tell Claude."
            }
        }
        $kind = Get-ScreenKind $place.AccountFile
        if ($kind -ne 'none' -and $kind -ne 'file') { Stop-ScreenStep $state 5 "$($place.AccountFile) is not a plain file. Tell Claude." }
        [System.IO.File]::WriteAllText($place.AccountFile, $mine.Value + "`r`n", (New-Object System.Text.UTF8Encoding($false)))
        # Then screen-port.json: the port and the home address, for the core to read.
        if (-not (Write-ScreenPortFile $place $port $found.Address)) { Stop-ScreenStep $state 5 "$($place.PortFile) is not a plain file. Tell Claude." }
        Write-Host "The data folder $($place.Data) is ready."
        # 6. The firewall rule for the new path, private networks only, then the away rule for the
        # one port, the network's kind, and whether Windows' firewall is on.
        if (-not (Set-ScreenRule $place)) { Stop-ScreenStep $state 6 'The firewall rule RigWake Screen could not be made as it should be. Tell Claude.' }
        if (-not (Set-ScreenAwayRule $place $port)) { Stop-ScreenStep $state 6 'The firewall rule RigWake Screen away could not be made as it should be. Tell Claude.' }
        Show-ScreenNetwork
        Show-ScreenFirewall
        # 7. The service, made if it is not there, then started.
        if (-not $service) {
            New-Service -Name $ScreenService -DisplayName 'RigWake Screen' -BinaryPathName $place.Binary -StartupType Automatic -Description $ScreenDescription | Out-Null
            Write-Host 'Made the service RigWake Screen. It starts with Windows.'
        }
        if (-not (Test-ScreenService $place)) { Stop-ScreenStep $state 6 'The service RigWake Screen is not as this script makes it. Tell Claude.' }
        $from = [long]0
        if ((Get-ScreenKind $place.ServiceLog) -eq 'file') { $from = (New-Object System.IO.FileInfo($place.ServiceLog)).Length }
        Write-Host 'Starting the service RigWake Screen. This takes up to 20 s.'
        $refused = ''
        try {
            Start-Service -Name $ScreenService -ErrorAction Stop
        } catch {
            if (Test-ScreenMarkedError $_) { throw }
            $refused = $_.Exception.Message
        }
        # Stop 4: on only when service.log says the core started.
        $core = Wait-ScreenCore $place $from
        if (-not $core.Ok) { Stop-ScreenStep $state 7 (Get-ScreenCoreText $core $refused) }
    } catch {
        if ($state.Code -eq 0 -and (Test-ScreenMarkedError $_)) { $state.Code = 7; $state.Text = $ScreenMarked; $state.Marked = $true }
        if ($state.Code -eq 0) { $state.Code = 9; $state.Text = @('Install stopped on an error this script does not know.', "Windows said: $($_.Exception.Message)") }
    }
    if ($state.Code -ne 0) {
        foreach ($line in $state.Text) { Write-Host $line }
        try {
            Undo-ScreenInstall $place $state
        } catch {
            Write-Host "The way back did not finish. Windows said: $($_.Exception.Message)"
        }
        exit $state.Code
    }
    Write-Host 'RigWake Screen runs as a service.'

    # Only now: the Start menu entry, the Installed apps entry and, last, the old install (5). A
    # failure here leaves the service running and is said at the end, with exit 8.
    $left = @()
    try {
        Set-ScreenStartEntry $place
        Write-Host 'Made the Start menu entry RigWake Screen.'
    } catch {
        $left += "The Start menu entry RigWake Screen could not be made. Windows said: $($_.Exception.Message)"
    }
    try {
        Set-ScreenAppsEntry $place
        Write-Host 'Made the entry RigWake Screen in Installed apps.'
    } catch {
        $left += "The Installed apps entry could not be made. Windows said: $($_.Exception.Message)"
    }
    try {
        if (Remove-ScreenOld $place) {
            Write-Host 'Nothing of the old RigWake Screen is left. The wake app is as it was.'
        } else {
            $left += 'Part of the old RigWake Screen was not a plain file, or its folder held more, so it was left as it is. It does no harm. Tell Claude.'
        }
    } catch {
        $left += 'The old RigWake Screen could not be removed in full. Run install again to finish it.'
    }
    foreach ($line in $left) { Write-Host $line }
    if ($first) { Write-Host ('Now pair the phone once more: RigWake Setup, Pair screen' + [char]0x2026) }
    # The last lines: the port and the home address for the router.
    Show-ScreenAwayPort $port $found.Address $note
    if ($left.Count -gt 0) { exit 8 }
}

# The program folder in Program Files: deleted only when it holds the program alone, then RigWake
# if it is empty. 'removed', 'none' or 'left' (said why).
function Remove-ScreenProgram {
    param($Place)
    $parentKind = Get-ScreenKind $Place.Parent
    if ($parentKind -eq 'none') { return 'none' }
    if ($parentKind -ne 'folder') {
        Write-Host "$($Place.Parent) is a link or a file, not a folder. It was left as it is. Tell Claude."
        return 'left'
    }
    $did = 'none'
    $folderKind = Get-ScreenKind $Place.Folder
    if ($folderKind -eq 'link' -or $folderKind -eq 'file') {
        Write-Host "$($Place.Folder) is a link or a file, not a folder. It was left as it is. Tell Claude."
        return 'left'
    }
    if ($folderKind -eq 'folder') {
        $entries = @(Get-ChildItem -LiteralPath $Place.Folder -Force)
        $odd = @($entries | Where-Object { -not ($_.Name -eq 'rigwake-screen.exe' -and (Get-ScreenKind $_.FullName) -eq 'file') })
        if ($odd.Count -gt 0) {
            Write-Host "$($Place.Folder) holds more than the program. Nothing in it was deleted. Tell Claude."
            return 'left'
        }
        foreach ($entry in $entries) { Remove-Item -LiteralPath $entry.FullName -Force }
        [System.IO.Directory]::Delete($Place.Folder, $false)
        Write-Host "Removed the folder $($Place.Folder)."
        $did = 'removed'
    }
    if (@(Get-ChildItem -LiteralPath $Place.Parent -Force).Count -eq 0) {
        [System.IO.Directory]::Delete($Place.Parent, $false)
        Write-Host "Removed the empty folder $($Place.Parent)."
        $did = 'removed'
    }
    return $did
}

# The data folder: first all three folders pass the same judgement as install's; then only the
# files RigWake Screen writes (and their temporary copies) are deleted, then the folders, then
# RigWake if it is empty. Anything else leaves it all. 'removed', 'none' or 'left' (said why).
function Remove-ScreenData {
    param($Place)
    foreach ($folder in Get-ScreenDataFolders $Place) {
        $word = Test-ScreenFolder $folder.Path $folder.Users
        if ($word -ne 'ok' -and $word -ne 'missing') {
            Write-Host "$($folder.Path) is not closed as install makes it ($word). The data folder was left as it is. Tell Claude."
            return 'left'
        }
    }
    if ((Get-ScreenKind $Place.DataParent) -ne 'folder') { return 'none' }
    $known = @($ScreenFiles) + @($ScreenFiles | ForEach-Object { $_ + '.tmp' })
    $dataEntries = @()
    $logEntries = @()
    $odd = @()
    if ((Get-ScreenKind $Place.Data) -eq 'folder') {
        $dataEntries = @(Get-ChildItem -LiteralPath $Place.Data -Force | Where-Object { $_.Name -ne 'log' })
        $odd += @($dataEntries | Where-Object { -not ($known -contains $_.Name -and (Get-ScreenKind $_.FullName) -eq 'file') })
    }
    if ((Get-ScreenKind $Place.Log) -eq 'folder') {
        $logEntries = @(Get-ChildItem -LiteralPath $Place.Log -Force)
        $odd += @($logEntries | Where-Object { -not ($ScreenLogs -contains $_.Name -and (Get-ScreenKind $_.FullName) -eq 'file') })
    }
    if ($odd.Count -gt 0) {
        Write-Host "The data folder $($Place.Data) holds $($odd.Count) thing(s) RigWake Screen never writes. Nothing in it was deleted. Tell Claude."
        return 'left'
    }
    $did = 'none'
    foreach ($entry in $logEntries) { Remove-Item -LiteralPath $entry.FullName -Force }
    if ((Get-ScreenKind $Place.Log) -eq 'folder') { [System.IO.Directory]::Delete($Place.Log, $false); $did = 'removed' }
    foreach ($entry in $dataEntries) { Remove-Item -LiteralPath $entry.FullName -Force }
    if ((Get-ScreenKind $Place.Data) -eq 'folder') { [System.IO.Directory]::Delete($Place.Data, $false); $did = 'removed' }
    if (@(Get-ChildItem -LiteralPath $Place.DataParent -Force).Count -eq 0) { [System.IO.Directory]::Delete($Place.DataParent, $false); $did = 'removed' }
    if ($did -eq 'removed') { Write-Host "Removed the data folder $($Place.Data) and what was in it." }
    return $did
}

# uninstall: the owner's removal of RigWake Screen. The wake app is left as it is. Exit codes: 0
# done, or nothing to remove; 2 not an administrator, not Windows PowerShell 5.1 at 64 bits, or a
# Windows module missing; 3 something was left as it is (said why); 4 the service did not stop or
# Windows did not delete it, and nothing after it was removed.
function Uninstall-Screen {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-Screen 2 'Open Windows PowerShell as administrator, go to the project folder, and run this again. Nothing was changed.'
    }
    Assert-ScreenHost
    $place = Get-ScreenPlace
    Import-ScreenModules $place
    $removed = $false
    $left = $false
    # Whether away from home was set up: then the router holds a rule that only the owner can delete.
    $hadPort = (Get-ScreenKind $place.PortFile) -eq 'file'

    # The service: stopped, its programs ended, then deleted with Windows' own sc.exe.
    $service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue
    if ($service -or @(Get-ScreenRunning $place.Exe).Count -gt 0) {
        if (-not (Wait-ScreenStopped $place)) { Exit-Screen 4 'RigWake Screen did not stop. Restart the PC, then run this again. Nothing was removed.' }
    }
    if ($service) {
        $word = Remove-ScreenService $place
        if ($word -eq 'gone') {
            Write-Host 'Removed the service RigWake Screen.'
        } elseif ($word -eq 'marked') {
            Write-Host 'The service RigWake Screen is marked for deletion. Windows takes it away once nothing holds it open, at the latest at the next restart.'
        } else {
            Exit-Screen 4 'Windows did not delete the service RigWake Screen. Nothing else was removed. Tell Claude.'
        }
        $removed = $true
    }
    # The firewall rule, by its own name.
    if (@(Get-NetFirewallRule -Name $ScreenRule -ErrorAction SilentlyContinue).Count -gt 0) {
        Remove-NetFirewallRule -Name $ScreenRule
        Write-Host 'Removed the firewall rule RigWake Screen.'
        $removed = $true
    }
    if (@(Get-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue).Count -gt 0) {
        Remove-NetFirewallRule -Name $ScreenAwayRule
        Write-Host 'Removed the firewall rule RigWake Screen away.'
        $removed = $true
        $hadPort = $true
    }
    # The Start menu entry, only as a plain file.
    $kind = Get-ScreenKind $place.StartEntry
    if ($kind -eq 'file') {
        Remove-Item -LiteralPath $place.StartEntry -Force
        Write-Host 'Removed the Start menu entry RigWake Screen.'
        $removed = $true
    } elseif ($kind -ne 'none') {
        Write-Host "$($place.StartEntry) is not a plain file. It was left as it is. Tell Claude."
        $left = $true
    }
    # The Installed apps entry.
    if (Remove-ScreenAppsEntry) {
        Write-Host 'Removed the entry RigWake Screen from Installed apps.'
        $removed = $true
    }
    # The program folder, then the data folder after its check.
    $word = Remove-ScreenProgram $place
    if ($word -eq 'removed') { $removed = $true } elseif ($word -eq 'left') { $left = $true }
    $word = Remove-ScreenData $place
    if ($word -eq 'removed') { $removed = $true } elseif ($word -eq 'left') { $left = $true }
    if (-not $removed -and -not $left) { Write-Host 'Nothing to remove: RigWake Screen is not installed.' }
    # The rule in the router stays when RigWake is gone (design: "The rule lives in the router").
    if ($hadPort) { Write-Host 'Delete the port rule in your router.' }
    if ($left) { Exit-Screen 3 'Some of RigWake Screen was left as it is, as said above. The wake app is as it was.' }
    if ($removed) { Write-Host 'RigWake Screen is removed. The wake app is as it was.' }
}

# port: the owner's look at the port and the home address again, from an administrator's window,
# since the data folder is closed to others. It says if the home address or the away rule is not as
# install left them. It changes nothing. Exit codes: 0 shown; 2 as install's; 3 no port file.
function Show-ScreenPort {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-Screen 2 'Open Windows PowerShell as administrator, go to the project folder, and run this again. Nothing was changed.'
    }
    Assert-ScreenHost
    $place = Get-ScreenPlace
    Import-ScreenModules $place
    $kept = Read-ScreenPortFile $place
    if (-not $kept) { Exit-Screen 3 'No port is set for away from home. Run install. Nothing was changed.' }
    Show-ScreenAwayPort $kept.Port $kept.Address 'shown'
    $found = Get-ScreenHomeAddress
    if ($found.Why -ne 'ok' -or $found.Address -cne $kept.Address) {
        Write-Host 'The home address of this PC is not the one in the port file just now, or it could not be read.'
        Write-Host 'If it changed: run install again, then fix the rule in the router, and its reservation.'
    }
    if (-not (Test-ScreenAwayRule $place $kept.Port)) {
        Write-Host 'The firewall rule RigWake Screen away is not as install makes it. Run install again.'
    }
}

# newport: a new port for away from home, from an administrator's window: the home address read
# anew, a new port, screen-port.json written and the away rule made again. The service, the home
# rule and the program stay as they are. Then the owner changes the rule in the router. Exit codes:
# 0 done; 2 as install's; 3 a check failed and nothing was changed; 5 the port file; 6 the away rule.
function Set-ScreenNewPort {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Exit-Screen 2 'Open Windows PowerShell as administrator, go to the project folder, and run this again. Nothing was changed.'
    }
    Assert-ScreenHost
    $place = Get-ScreenPlace
    Import-ScreenModules $place
    if ((Get-ScreenKind $place.Exe) -ne 'file') { Exit-Screen 3 'RigWake Screen is not installed. Run install. Nothing was changed.' }
    foreach ($folder in Get-ScreenDataFolders $place) {
        $word = Test-ScreenFolder $folder.Path $folder.Users
        if ($word -ne 'ok') { Exit-Screen 3 "$($folder.Path) is not as install makes it ($word). Nothing was changed. Tell Claude." }
    }
    $found = Get-ScreenHomeAddress
    if ($found.Why -ne 'ok') { Exit-Screen 3 (Get-ScreenHomeText $found.Why) }
    $kept = Read-ScreenPortFile $place
    $old = 0
    if ($kept) { $old = $kept.Port }
    $port = New-ScreenPort $old
    if (-not (Write-ScreenPortFile $place $port $found.Address)) { Exit-Screen 5 "$($place.PortFile) is not a plain file. Nothing was changed. Tell Claude." }
    if (-not (Set-ScreenAwayRule $place $port)) { Exit-Screen 6 'The firewall rule RigWake Screen away could not be made as it should be. The port file holds the new port. Tell Claude.' }
    Show-ScreenAwayPort $port $found.Address 'new'
}

# check: the owner's check, from a normal window, of the program in Program Files: the fence reads
# it and never runs it. It builds nothing; install and uninstall never call it.
function Test-InstalledScreen {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'check runs from a normal window, not as administrator. Open PowerShell the normal way and run it again.'
    }
    Assert-ScreenHost
    $root = [Environment]::GetFolderPath('ProgramFiles')
    if (-not $root) { throw 'Windows did not say where Program Files is.' }
    $program = Join-Path $root 'RigWake\Screen\rigwake-screen.exe'
    Invoke-Fence $program 'installed'
    Write-Host 'check: the program in Program Files passed the fence.'
}

# The owner's two commands need no cargo and no MinGW, so they run here, before those checks, and
# the script ends with them. systemproof build goes on to the checks and the switch below.
if ($Action -eq 'systemproof' -and $Step -eq 'remove') { Remove-SystemProof; return }
if ($Action -eq 'systemproof' -and -not $Step) { Install-SystemProof; return }
# The same for install, uninstall, check, port and newport: no cargo, no build, and the script ends
# with them.
if ($Action -eq 'install') { Install-Screen; return }
if ($Action -eq 'uninstall') { Uninstall-Screen; return }
if ($Action -eq 'check') { Test-InstalledScreen; return }
if ($Action -eq 'port') { Show-ScreenPort; return }
if ($Action -eq 'newport') { Set-ScreenNewPort; return }

# The fence action builds nothing, so it alone needs no cargo.
if ($Action -ne 'fence' -and -not (Test-Path $Cargo)) { throw 'cargo not found. Run wake\tools\setup-rust.ps1 first (see wake\screen\README.md).' }
# Builds and tests need MinGW's dlltool and as; only the layout probe needs its gcc. Every
# action that builds a program to run or copy (the layout probe too) also needs objdump for the
# fence, so its absence stops the action before a long build. The fence action builds nothing:
# its own check finds objdump missing and fails there.
$MinGwTools = @('dlltool.exe', 'as.exe')
if ($Action -eq 'layout') { $MinGwTools += 'gcc.exe' }
if ($Action -eq 'build') { $MinGwTools += @('windres.exe', 'gcc.exe') }
if ($Action -notin @('libraries', 'fence')) { $MinGwTools += 'objdump.exe' }
if ($Action -eq 'fence') { $MinGwTools = @() }
foreach ($tool in $MinGwTools) {
    if (-not (Test-Path (Join-Path $MinGw $tool))) { throw "$tool not found in $MinGw. See wake\screen\README.md." }
}

switch ($Action) {
    'libraries' {
        # A fresh lock file the first time. Later, fetching without --locked adds a library
        # newly named in Cargo.toml and keeps every version already locked as it is.
        if (-not (Test-Path (Join-Path $Crate 'Cargo.lock'))) { Invoke-Cargo @('generate-lockfile') }
        Invoke-Cargo @('fetch', '--target', $Target)
        $lines = Invoke-Cargo @('tree', '--locked', '--offline', '--target', $Target, '-e', 'normal,build', '--prefix', 'none', '--format', '{p} | {l}')
        $rows = ConvertTo-LibraryRows $lines
        if ($rows.Count -eq 0) { throw 'cargo tree listed no libraries' }
        $ask = @($rows | Where-Object { -not $_.Accepted })
        $text = @(
            '# RigWake Screen: libraries'
            ''
            'Made by `wake\tools\screen.ps1 libraries` from `wake/screen/Cargo.lock`, for the target'
            "``$Target``. Don't edit it by hand. It lists every library the helper is built from,"
            'including the ones its direct libraries pull in.'
            ''
            "$($rows.Count) libraries. $($ask.Count) need the owner's decision (marked **ask**)."
            ''
            '| Library | Version | Licence | |'
            '|---|---|---|---|'
        )
        foreach ($row in $rows) {
            $licence = $row.Licence
            if (-not $licence) { $licence = '(none stated)' }
            $mark = 'ok'
            if (-not $row.Accepted) { $mark = '**ask**' }
            $text += "| ``$($row.Name)`` | $($row.Version) | $licence | $mark |"
        }
        $doc = Join-Path $Repo 'docs\wake\screen-libraries.md'
        [System.IO.File]::WriteAllLines($doc, [string[]]$text, (New-Object System.Text.UTF8Encoding($false)))
        Write-Host "$($rows.Count) libraries listed in $doc; $($ask.Count) to ask about."
        foreach ($row in $ask) { Write-Host "  ask: $($row.Name) $($row.Version): $($row.Licence)" }
    }
    'build' {
        # Nothing that is built may be built as administrator, so it stops in an administrator's
        # window. The hash line install reads goes first and is written last, so a build that
        # fails leaves none, and install refuses to run.
        $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
        if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw 'build runs from a normal window, not as administrator. Open PowerShell the normal way and run it again. Nothing was built.'
        }
        $hashFile = Join-Path $Out 'hashes.txt'
        if (Test-Path -LiteralPath $hashFile) { Remove-Item -LiteralPath $hashFile -Force }
        Invoke-SourceScan -Installed
        Invoke-Cargo @('build', '--release', '--locked', '--offline', '--features', 'dev', '--target-dir', $DevDir)
        Invoke-InstalledBuild
        Invoke-Fence $DevProgram 'dev'
        Invoke-Fence $InstalledProgram 'installed'
        Invoke-FenceBoth
        $version = Test-BuiltVersion $InstalledProgram
        # install copies the one file and compares the copy's hash with this line.
        $hash = "$((Get-FileHash -LiteralPath $InstalledProgram -Algorithm SHA256).Hash.ToLowerInvariant())  $(Split-Path -Leaf $InstalledProgram)"
        New-Item -ItemType Directory -Force $Out | Out-Null
        [System.IO.File]::WriteAllLines($hashFile, [string[]]@($hash), (New-Object System.Text.UTF8Encoding($false)))
        $hash | Out-Host
        Write-Host "Built and fenced both programs. The installed one is version $version; its hash is in $hashFile. Nothing was run."
        Write-Host 'Next, the owner, in an administrator''s Windows PowerShell window in this folder: powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 install'
    }
    'test' {
        # The test programs are built and fenced before anything of the test runs.
        Invoke-SourceScan
        $programs = @(Get-FencedTestPrograms)
        if ($Ignored) {
            Invoke-TestPrograms $programs @('--ignored')
        } else {
            # The QR squares across the two programs: RigWake Setup's tests write throwaway texts
            # and their QR library's squares into a fresh folder, then the helper's own QR maker
            # makes the same squares in the test run. The folder goes after. With it, Setup's
            # tests of Pair screen... and Unpair screen, which start the pairing program: its path,
            # its one word, its sentences. None of them starts a program or opens a window.
            $cross = Join-Path $Out ('pairing-cross-' + [guid]::NewGuid().ToString('N'))
            New-Item -ItemType Directory -Force $cross | Out-Null
            $env:RIGWAKE_SCREEN_CROSS_DIR = $cross
            # The fuzz across the two programs: the page's half plays every seed of every
            # recording with the page's real sender and writes each run into a fresh folder, then
            # the helper's real reader and gate replay them in the test run. The folder goes after.
            $replay = Join-Path $Out ('replay-cross-' + [guid]::NewGuid().ToString('N'))
            New-Item -ItemType Directory -Force $replay | Out-Null
            $env:RIGWAKE_SCREEN_REPLAY_DIR = $replay
            $setupTests = @(
                'FullyQualifiedName=RigWakeSetup.Tests.QrCrossFile.WritesThrowawayTextsAndTheirSquares',
                'FullyQualifiedName~RigWakeSetup.Tests.ScreenPairProgramTests.'
            ) -join '|'
            try {
                & dotnet test (Join-Path $Repo 'tests\wake\RigWakeSetup.Tests') --filter $setupTests
                if ($LASTEXITCODE -ne 0) { throw "Setup's tests, or its half of the QR check, failed" }
                if (-not (Test-Path -LiteralPath (Join-Path $cross 'qr-cross.json'))) { throw "Setup's half of the QR check wrote no qr-cross.json" }
                if (-not $Node) { throw "node was not found, so the page's half of the replay check cannot run" }
                & $Node --test --test-name-pattern 'the replay across the two programs' (Join-Path $Repo 'tests\wake\screen-input.test.mjs')
                if ($LASTEXITCODE -ne 0) { throw "the page's half of the replay check failed" }
                if (@(Get-ChildItem -LiteralPath $replay -Filter '*.json').Count -lt 5) { throw "the page's half of the replay check wrote too few files" }
                Invoke-TestPrograms $programs
            } finally {
                Remove-Item -LiteralPath $cross -Recurse -Force -ErrorAction SilentlyContinue
                Remove-Item Env:\RIGWAKE_SCREEN_CROSS_DIR -ErrorAction SilentlyContinue
                Remove-Item -LiteralPath $replay -Recurse -Force -ErrorAction SilentlyContinue
                Remove-Item Env:\RIGWAKE_SCREEN_REPLAY_DIR -ErrorAction SilentlyContinue
            }
        }
    }
    'selfcheck' { Invoke-Helper 'rigwake-screen' @('--self-check') }
    'dev' {
        # The development build only: --dev keeps the fixed pairing, loopback, the stand-in
        # and the pattern together. Its log lines come on standard output.
        $devArgs = @('--dev')
        if ($Noise) { $devArgs += '--noise' }
        Invoke-Helper 'rigwake-screen' $devArgs
    }
    'layout' {
        $folder = Join-Path $Out 'nvenc'
        if (-not (Test-Path (Join-Path $folder 'nvEncodeAPI.h'))) {
            throw "No nvEncodeAPI.h in $folder. See 'The NVIDIA header' in wake\screen\README.md."
        }
        # The header is someone else's file, so it sits alone in its folder; the probe is built beside it.
        # The source scan reads layout\ too, and the probe is fenced like every program run here.
        Invoke-SourceScan
        $probe = Join-Path $Out 'nvenc-layout.exe'
        $oldPath = $env:PATH
        $env:PATH = "$MinGw;$oldPath"
        try {
            & (Join-Path $MinGw 'gcc.exe') -std=c11 -Wall -isystem $folder -o $probe (Join-Path $Crate 'layout\nvenc_layout.c')
            if ($LASTEXITCODE -ne 0) { throw 'the layout probe did not compile' }
            Invoke-Fence $probe 'probe'
            $lines = & $probe
            if ($LASTEXITCODE -ne 0) { throw 'the layout probe failed' }
        } finally {
            $env:PATH = $oldPath
        }
        $layout = Join-Path $Crate 'src\video\nvenc_layout.rs'
        [System.IO.File]::WriteAllLines($layout, [string[]]$lines, (New-Object System.Text.UTF8Encoding($false)))
        Write-Host "$(@($lines).Count) lines written to $layout"
    }
    'record' {
        New-Item -ItemType Directory -Force $Out | Out-Null
        Invoke-Helper 'rigwake-screen' @('--record', (Join-Path $Out $File), '--seconds', "$Seconds", '--profile', $H264)
        Write-Host "Check it at http://127.0.0.1:5178/h264-check/?file=$File (the local server must be running)."
    }
    'capturecheck' { Invoke-Helper 'rigwake-screen' @('--capture-check', '--seconds', "$Seconds") }
    'admincheck' {
        # Proof 4, which only the owner runs: 60 s, one line a second, each shown as it comes and
        # kept. Then the lines go on the clipboard, since this window has no dependable key for
        # "copy what was printed". A fence failure runs nothing and copies nothing. A program
        # started as administrator (from an administrator's window) can't tell admin windows: it
        # says so, prints no line and exits 1, so nothing is copied either.
        $lines = New-Object 'System.Collections.Generic.List[string]'
        Invoke-Helper 'rigwake-screen' @('--admin-check', '--seconds', '60') -Keep $lines
        if ($lines.Count -eq 0) { throw 'The admin check printed nothing, so nothing was copied.' }
        Set-Clipboard -Value $lines.ToArray()
        Write-Host 'Copied. Paste into the chat.'
    }
    'ntfycheck' {
        # The only call that reaches the real ntfy.sh: this one test, by its exact name.
        # The test is ignored and also returns at once unless RIGWAKE_REAL_NTFY is 1. Its test
        # program is fenced first, like every program run here.
        Invoke-SourceScan
        $programs = @(Get-FencedTestPrograms -Lib)
        Invoke-TestPrograms $programs @('--ignored', '--exact', 'signal::ntfy::tests::the_client_works_against_the_real_ntfy', '--nocapture') -RealNtfy
    }
    'fence' {
        # Reads the two programs as last built, and runs and builds nothing. Build first
        # (build runs the fence itself) to judge the source as it is now. objdump is looked
        # for first, so its absence is the one failure shown.
        if (-not (Test-Path -LiteralPath $Objdump)) { throw "fence: no objdump.exe in $MinGw. Failing closed: nothing is run or copied." }
        Invoke-SourceScan
        Invoke-Fence $DevProgram 'dev'
        Invoke-Fence $InstalledProgram 'installed'
        Invoke-FenceBoth
        Write-Host 'fence: both programs passed.'
    }
    'systemproof' {
        # systemproof build (the second word is checked above). Nothing that is built may be built
        # as administrator, so it stops in an administrator's window. It builds, fences and hashes
        # the proof alone; it is not run.
        $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
        if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw 'systemproof build runs from a normal window, not as administrator. Open PowerShell the normal way and run it again. Nothing was built.'
        }
        Invoke-SourceScan
        # The proof is built with link-time optimisation, and only the proof: without it the linker
        # keeps the import of every Windows call the helper's library uses, used by the proof or
        # not (its window, its network, its keys), and the fence then refuses the program. Given
        # here, as the proof's Cargo.toml may hold no [profile] table.
        Invoke-Cargo @('build', '--release', '--locked', '--offline', '--config', 'profile.release.lto=true', '--manifest-path', 'proofs\system-proof\Cargo.toml', '--target-dir', 'proofs\system-proof\target')
        Invoke-Fence $ProofProgram 'proof'
        # Part C copies the one file and compares the copy's hash with this.
        $hash = "$((Get-FileHash -LiteralPath $ProofProgram -Algorithm SHA256).Hash.ToLowerInvariant())  $(Split-Path -Leaf $ProofProgram)"
        New-Item -ItemType Directory -Force $ProofOut | Out-Null
        $hashFile = Join-Path $ProofOut 'hashes.txt'
        [System.IO.File]::WriteAllLines($hashFile, [string[]]@($hash), (New-Object System.Text.UTF8Encoding($false)))
        $hash | Out-Host
        Write-Host "Built and fenced, its hash in $hashFile. Nothing was run."
        Write-Host 'Next: an administrator''s PowerShell window in this folder: wake\tools\screen.ps1 systemproof'
    }
}
