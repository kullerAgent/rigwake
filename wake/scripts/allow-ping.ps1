#Requires -RunAsAdministrator
<#
.SYNOPSIS
  The owner runs this once, as administrator, so the RigWake box can tell an awake
  PC from a sleeping one.

.DESCRIPTION
  Adds the inbound Windows Firewall rule "RigWake ping": ICMPv4 echo request (ping)
  from the local subnet only, on all network profiles. An awake PC then answers the
  box's ping; a sleeping one doesn't. remove-ping.ps1 undoes it.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File wake\scripts\allow-ping.ps1
#>
$ErrorActionPreference = 'Stop'
$name = 'RigWake ping'
if (Get-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue) {
    Write-Output "The firewall rule '$name' is already there. Nothing changed."
    return
}
New-NetFirewallRule -DisplayName $name -Direction Inbound -Protocol ICMPv4 -IcmpType 8 `
    -RemoteAddress LocalSubnet -Profile Any -Action Allow | Out-Null
Write-Output "Added the firewall rule '$name' (ping from the local network only)."
