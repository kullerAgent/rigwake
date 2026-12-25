<#
.SYNOPSIS
  Compiles the RigWake firmware, or compiles and uploads it to the box.
.DESCRIPTION
  The build goes to %TEMP%\rigwake-build, so the sketch folder stays clean.
  Upload writes only the bootloader, partition table, boot_app0 and the app (the
  offsets come from the build's flash_args file). The NVS partition, which holds the
  box's saved settings, is never touched, so settings survive firmware updates.
.EXAMPLE
  wake\tools\fw.ps1 compile
  wake\tools\fw.ps1 upload
  wake\tools\fw.ps1 upload -Port COM5
#>
param(
    [Parameter(Mandatory = $true)][ValidateSet('compile', 'upload')][string]$Action,
    [ValidatePattern('^COM\d+$')][string]$Port
)
$ErrorActionPreference = 'Stop'
$Cli = Join-Path $env:LOCALAPPDATA 'Programs\arduino-cli\arduino-cli.exe'
$Fqbn = 'esp32:esp32:esp32doit-devkit-v1'
$Sketch = Resolve-Path (Join-Path $PSScriptRoot '..\firmware\rigwake')
$Work = Join-Path $env:TEMP 'rigwake-build'
if (-not (Test-Path $Cli)) { throw 'arduino-cli not found. See wake\firmware\README.md.' }

# Compile only. Never use arduino-cli's upload: its board discovery starts an mDNS
# listener (UDP 5353), which causes a Windows Firewall prompt.
& $Cli compile --fqbn $Fqbn --warnings default --build-path $Work $Sketch
if ($LASTEXITCODE -ne 0) { throw 'compile failed' }
$FlashArgs = Join-Path $Work 'flash_args'
if (-not (Test-Path $FlashArgs)) { throw "compile did not produce $FlashArgs" }
if ($Action -eq 'compile') { return }

# flash_args: the first line holds the flash options, then one "offset file" pair per line.
$lines = @(Get-Content $FlashArgs | ForEach-Object { $_.Trim() } | Where-Object { $_ })
if ($lines.Count -lt 2) { throw "$FlashArgs has no image lines" }
$options = $lines[0] -split '\s+'
$images = foreach ($line in $lines[1..($lines.Count - 1)]) {
    $offset, $file = $line -split '\s+', 2
    $path = Join-Path $Work $file
    if (-not (Test-Path $path)) { throw "missing build file $path" }
    $offset
    $path
}

if (-not $Port) { $Port = & (Join-Path $PSScriptRoot 'find-port.ps1') }
# The pinned core installs one esptool version. If there are several, the newest-written one wins.
$Esptool = Get-ChildItem (Join-Path $env:LOCALAPPDATA 'Arduino15\packages\esp32\tools\esptool_py') -Recurse -Filter esptool.exe -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $Esptool) { throw 'esptool.exe not found. Run wake\tools\setup-toolchain.ps1 first.' }

# esptool resets the board into its bootloader through DTR/RTS (an external reset),
# so D4 has its pull-down and the relay stays off during the whole upload.
# The pinned core ships esptool 5.x, so the hyphenated option names are used.
& $Esptool.FullName --chip esp32 --port $Port --baud 921600 --before default-reset --after hard-reset write-flash @options @images
if ($LASTEXITCODE -ne 0) { throw 'upload failed' }
