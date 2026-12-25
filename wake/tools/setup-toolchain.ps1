<#
.SYNOPSIS
  Installs the ESP32 Arduino core for this Windows user, using an arduino-cli that is
  already in place. No admin needed. Safe to run again: it skips what is installed.

.DESCRIPTION
  This script downloads nothing itself. arduino-cli must already be at
  %LOCALAPPDATA%\Programs\arduino-cli\arduino-cli.exe: take the Windows 64-bit zip from
  https://github.com/arduino/arduino-cli/releases, check its SHA-256 against the
  release's checksums file, and unzip it there.
  arduino-cli then downloads the ESP32 core (version from wake\firmware\core-version.txt)
  into its data folder, %LOCALAPPDATA%\Arduino15.
  If core-version.txt is missing, the script lists the available core versions and stops.
#>
$ErrorActionPreference = 'Stop'

$IndexUrl = 'https://espressif.github.io/arduino-esp32/package_esp32_index.json'
$Cli = Join-Path $env:LOCALAPPDATA 'Programs\arduino-cli\arduino-cli.exe'
$VersionFile = Join-Path $PSScriptRoot '..\firmware\core-version.txt'

if (-not (Test-Path $Cli)) {
    throw "arduino-cli not found at $Cli. See this script's description for how to get it."
}
& $Cli version
if ($LASTEXITCODE -ne 0) { throw 'arduino-cli does not run' }

& $Cli core update-index --additional-urls $IndexUrl
if ($LASTEXITCODE -ne 0) { throw 'core update-index failed' }

if (-not (Test-Path $VersionFile)) {
    & $Cli core search esp32:esp32 --all --additional-urls $IndexUrl
    throw "Write the newest 3.x version shown above into $VersionFile, then run this script again."
}
$CoreVersion = (Get-Content $VersionFile -Raw).Trim()

& $Cli core install "esp32:esp32@$CoreVersion" --additional-urls $IndexUrl
if ($LASTEXITCODE -ne 0) { throw "core install esp32:esp32@$CoreVersion failed" }
& $Cli core list
