#Requires -RunAsAdministrator
<#
.SYNOPSIS
  The owner runs this, as administrator, to take away the "RigWake ping" firewall rule.

.DESCRIPTION
  Removes the rule allow-ping.ps1 added. Without it the box can no longer tell sleep
  from on by ping, so this also sends `pingflag clear` to the box if it is plugged
  in. If it isn't, use RigWake Setup's "Reset ping check" once it is.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\scripts\remove-ping.ps1
#>
$ErrorActionPreference = 'Stop'
$name = 'RigWake ping'
if (Get-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue) {
    Remove-NetFirewallRule -DisplayName $name
    Write-Output "Removed the firewall rule '$name'."
} else {
    Write-Output "There is no firewall rule '$name'."
}

$tools = Join-Path $PSScriptRoot '..\tools'
try {
    $port = & (Join-Path $tools 'find-port.ps1')
} catch {
    Write-Output "The wake box isn't plugged in. Once it is, open RigWake Setup and use Reset ping check."
    return
}
& (Join-Path $tools 'box.ps1') -Port $port -Send 'pingflag clear' -Seconds 3
