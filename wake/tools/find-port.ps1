<#
.SYNOPSIS
  Prints the COM port of the RigWake box (the ESP32 board's CP210x USB chip).
  Fails if there is none, or more than one.
#>
$ErrorActionPreference = 'Stop'
$ports = @(Get-CimInstance -ClassName Win32_PnPEntity -Filter "Name LIKE '%CP210x%'" |
    ForEach-Object { if ($_.Name -match '\((COM\d+)\)') { $Matches[1] } })
if ($ports.Count -eq 0) {
    throw 'No CP210x USB serial port found. Is the box plugged in, and is its USB driver installed?'
}
if ($ports.Count -gt 1) {
    throw "More than one CP210x port found: $($ports -join ', '). Pass -Port COMx."
}
$ports[0]
