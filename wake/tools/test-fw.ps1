<#
.SYNOPSIS
  Builds and runs the RigWake firmware's PC tests. Never touches the box or the network.
.DESCRIPTION
  Checks wake\test-vectors.json against the firmware's generated copy (node), then
  compiles the pure units listed in wake\firmware\test\pure-units.txt (from
  wake\firmware\rigwake\src) with every .cpp in wake\firmware\test into
  %TEMP%\rigwake-test-<process id>\tests.exe, runs it, and removes that folder
  afterwards, so runs at the same time can't clash.
  g++ comes from $env:RIGWAKE_GXX, else %LOCALAPPDATA%\Programs\mingw64\bin\g++.exe, else PATH.
.EXAMPLE
  wake\tools\test-fw.ps1
  wake\tools\test-fw.ps1 -Filter signer     # only tests whose name contains "signer"
#>
param([string]$Filter = '')
$ErrorActionPreference = 'Stop'

$Gxx = $env:RIGWAKE_GXX
if (-not $Gxx) {
    $local = Join-Path $env:LOCALAPPDATA 'Programs\mingw64\bin\g++.exe'
    if (Test-Path $local) { $Gxx = $local }
}
if (-not $Gxx) {
    $onPath = Get-Command g++ -ErrorAction SilentlyContinue
    if ($onPath) { $Gxx = $onPath.Source }
}
if (-not $Gxx) { throw 'g++ not found. See "PC tests" in wake\firmware\README.md.' }

& node (Join-Path $PSScriptRoot 'vectors.mjs') --check
if ($LASTEXITCODE -ne 0) { throw 'test vectors check failed' }

$Firmware = Resolve-Path (Join-Path $PSScriptRoot '..\firmware')
$Src = Join-Path $Firmware 'rigwake\src'
$TestDir = Join-Path $Firmware 'test'

$units = @(Get-Content (Join-Path $TestDir 'pure-units.txt') |
    ForEach-Object { $_.Trim() } |
    Where-Object { $_ -and -not $_.StartsWith('#') } |
    ForEach-Object { Join-Path $Src $_ })
foreach ($unit in $units) {
    if (-not (Test-Path $unit)) { throw "pure unit not found: $unit" }
}
# The Windows wildcard '*.cpp' also matches names like x.cppx and x.cpp~, so
# the extension is checked again.
$tests = @(Get-ChildItem -Path $TestDir -Filter '*.cpp' |
    Where-Object { $_.Extension -eq '.cpp' } |
    ForEach-Object { $_.FullName })

# -D_GLIBCXX_ASSERTIONS checks container indexes, which UBSan doesn't cover.
$flags = @('-std=c++17', '-Wall', '-Wextra', '-Wpedantic', '-Werror', '-O1', '-g',
    '-fsanitize=undefined', '-fsanitize-undefined-trap-on-error', '-D_GLIBCXX_ASSERTIONS', '-static')

# A folder per run, removed afterwards, so runs at the same time can't clash.
$Out = Join-Path $env:TEMP ('rigwake-test-' + $PID)
New-Item -ItemType Directory -Force -Path $Out | Out-Null
try {
    $Exe = Join-Path $Out 'tests.exe'
    # -iquote, not -I: our folders are searched for #include "..." lines only, never
    # for <...> ones, so a header of ours is less likely to stand in for a system
    # header of the same name (Windows file names ignore case).
    # g++'s own tools and DLLs sit beside it, so its folder goes at the front of
    # PATH for the g++ call only, and PATH is put back after.
    $savedPath = $env:PATH
    $env:PATH = (Split-Path $Gxx) + ';' + $env:PATH
    try {
        & $Gxx @flags -iquote $Src -iquote $TestDir -o $Exe @units @tests
    } finally {
        $env:PATH = $savedPath
    }
    if ($LASTEXITCODE -ne 0) { throw 'test build failed' }
    & $Exe $Filter
    if ($LASTEXITCODE -ne 0) { throw "tests failed (exit $LASTEXITCODE)" }
} finally {
    Remove-Item -LiteralPath $Out -Recurse -Force -ErrorAction SilentlyContinue
}
