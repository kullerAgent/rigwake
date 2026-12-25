<#
.SYNOPSIS
  Installs Rust for this Windows user from a rustup installer the owner downloaded.
  No admin needed. Safe to run again: it stops if Rust is already there.

.DESCRIPTION
  This script downloads nothing itself. The owner takes two things from Rust's own site:
    the installer   https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe
    its SHA-256     https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe.sha256
  (https://rustup.rs links to the same installer.) The script checks the file against
  that SHA-256 and only then runs it. rustup then downloads the Rust toolchain itself
  and verifies it.
  Rust goes into %USERPROFILE%\.rustup and %USERPROFILE%\.cargo. PATH is not changed:
  wake\tools\screen.ps1 finds cargo by its full path.
  The GNU toolchain is chosen (x86_64-pc-windows-gnu), so Microsoft's Build Tools are
  not needed. Rust brings its own linker for it. Its own dlltool can't run without `as`,
  which Rust doesn't ship, so the MinGW already on this PC from the firmware tests
  supplies a dlltool that works and the `as` it needs (see screen.ps1).
  To remove Rust again, in a PowerShell window:
    & "$env:USERPROFILE\.cargo\bin\rustup.exe" self uninstall
.EXAMPLE
  wake\tools\setup-rust.ps1 -Installer "$env:USERPROFILE\Downloads\rustup-init.exe" -Sha256 0123...cdef
#>
param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$Sha256
)
$ErrorActionPreference = 'Stop'
$Bin = Join-Path $env:USERPROFILE '.cargo\bin'

if (Test-Path (Join-Path $Bin 'rustup.exe')) {
    & (Join-Path $Bin 'rustup.exe') show
    Write-Host 'Rust is already installed; nothing was changed.'
    return
}
if (-not (Test-Path -LiteralPath $Installer -PathType Leaf)) { throw "No file at $Installer" }
# A full path, so the file that is run below is the file that was checked: a bare
# name would be hashed from this folder but looked up on PATH when it is run.
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $Installer).Hash
if ($actual -ne $Sha256.ToUpperInvariant()) {
    throw "The SHA-256 does not match. Expected $Sha256, but the file has $actual. Do not run this installer."
}
Write-Host 'The SHA-256 matches. Installing Rust (stable, GNU toolchain, minimal profile)...'
& $Installer -y --no-modify-path --profile minimal --default-host x86_64-pc-windows-gnu --default-toolchain stable
if ($LASTEXITCODE -ne 0) { throw 'rustup-init failed' }
& (Join-Path $Bin 'rustc.exe') -vV
if ($LASTEXITCODE -ne 0) { throw 'rustc does not run' }
