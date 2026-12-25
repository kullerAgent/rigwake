<#
.SYNOPSIS
  Talks to the RigWake box over USB serial (115200 baud). It never listens on the network.

.DESCRIPTION
  Opens the box's port with DTR and RTS both off. Opening may still reset the board,
  because the Windows CP210x driver can pulse RTS; that is safe. The tool waits up to
  3 s for the boot banner, sends -Send (if given), then prints every line it receives
  for -Seconds seconds, and finally prints how many boot banners it saw.

  This is Claude's tool, so it refuses the owner's commands:
  - `wifi` and `pair` never go through it (RigWake Setup sends them);
  - `click` and `paniccheck` move the relay, so they need -OwnerPresent.
  -SetPcMac sends `set pcmac` with a test MAC (Fake) or this PC's own (ThisPc),
  without printing it.

.EXAMPLE
  wake\tools\box.ps1 -Send info
  wake\tools\box.ps1 -Send click -OwnerPresent   # only with the owner at the desk
  wake\tools\box.ps1 -SetPcMac Fake
  wake\tools\box.ps1 -Seconds 120     # listen while the owner presses EN (reset tests)
#>
param(
    [string]$Port,
    [string]$Send,
    [ValidateSet('ThisPc', 'Fake')][string]$SetPcMac,
    [int]$Seconds = 5,
    # Required for any command that moves the relay: the owner must be present and agree.
    [switch]$OwnerPresent
)
$ErrorActionPreference = 'Stop'
$shown = $Send
if ($SetPcMac) {
    if ($Send) { throw 'Use -Send or -SetPcMac, not both.' }
    if ($SetPcMac -eq 'Fake') {
        $mac = '02:00:5e:10:20:30'  # a documentation MAC: no real device has it
    } else {
        # The adapter that carries this PC's default route.
        $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object RouteMetric | Select-Object -First 1
        if (-not $route) { throw 'This PC has no default route, so its network adapter is unknown.' }
        $mac = (Get-NetAdapter -InterfaceIndex $route.InterfaceIndex).MacAddress
    }
    $Send = "set pcmac $mac"
    $shown = "set pcmac ($SetPcMac MAC, not shown)"
}
# One line of plain ASCII only: the box ends a command at every newline, so a
# newline could slip a second command past the checks below.
if ($Send -cmatch '[^\x20-\x7E]') { throw 'Refusing: -Send must be one line of plain ASCII text.' }
# The first word, split on spaces as the box does.
$word = if ($Send) { @($Send -split ' ' | Where-Object { $_ })[0] } else { '' }
if ($word -eq 'wifi' -or $word -eq 'pair') {
    throw "Refusing to send '$word'. Wi-Fi and pairing are the owner's: use RigWake Setup."
}
if (($word -eq 'click' -or $word -eq 'paniccheck') -and -not $OwnerPresent) {
    throw "Refusing to send '$word' without -OwnerPresent. The relay only moves with the owner present."
}
if ($word -eq 'bench') { $shown = 'bench (bench key not shown)' }
if (-not $Port) { $Port = & (Join-Path $PSScriptRoot 'find-port.ps1') }

$sp = New-Object System.IO.Ports.SerialPort $Port, 115200, ([System.IO.Ports.Parity]::None), 8, ([System.IO.Ports.StopBits]::One)
# Never DTR on with RTS off: that holds GPIO0 low, and the next reset enters download mode.
$sp.DtrEnable = $false
$sp.RtsEnable = $false
$sp.NewLine = "`n"
$sp.ReadTimeout = 200
$sp.WriteTimeout = 1000
$script:banners = 0

function Read-BoxLines([double]$ForSeconds, [switch]$UntilBanner) {
    $deadline = (Get-Date).AddSeconds($ForSeconds)
    while ((Get-Date) -lt $deadline) {
        try {
            $line = $sp.ReadLine().TrimEnd("`r")
        } catch {
            $inner = $_.Exception.InnerException
            if ($_.Exception -is [System.TimeoutException] -or $inner -is [System.TimeoutException]) { continue }
            throw
        }
        Write-Output ('{0}  {1}' -f (Get-Date).ToString('HH:mm:ss.fff'), $line)
        # Unanchored: a reset can put a few garbage bytes in front of the banner.
        if ($line -like '*RigWake ready*') {
            $script:banners++
            if ($UntilBanner) { return }
        }
    }
}

$sp.Open()
try {
    Write-Output "Opened $Port (DTR off, RTS off)"
    Read-BoxLines -ForSeconds 3 -UntilBanner
    if ($Send) {
        $sp.WriteLine($Send)
        Write-Output ">> $shown"
    }
    Read-BoxLines -ForSeconds $Seconds
} finally {
    $sp.Close()
}
Write-Output "Boot banners seen: $script:banners"
