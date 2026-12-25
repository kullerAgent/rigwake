<#
.SYNOPSIS
  Claude's desk-test tool for the RigWake box. It only makes outbound HTTPS calls
  to ntfy.sh and never listens on the network.

.DESCRIPTION
  selftest  Checks this script's signing against wake\test-vectors.json. Offline.
  pair      Makes a temporary bench key and two channel names, keeps them in
            %TEMP%\rigwake-bench.json, and sends `bench` to the box over USB
            through box.ps1. That opens the box's port: owner present only.
            -Again sends the saved ones instead, after a box restart (the
            bench key lives in the box's RAM only). It then shows the box's
            lines for -Seconds seconds.
  send      Publishes one signed command (-Command status|on|off) to the box.
            on and off can move the relay, so they need -OwnerPresent.
              -TimeOffset <s>  shifts t: negative for an old message, positive
                               for a phone whose clock runs ahead
              -BadSignature    changes one signature digit
              -Replay          sends the last message again, unchanged
  watch     Prints the box's statuses from the last minute, then keeps polling
            for -Seconds seconds. Checks every signature.

  The bench key is throwaway test data. It is replaced when the real phone is paired.

.EXAMPLE
  wake\tools\bench.ps1 selftest
  wake\tools\bench.ps1 pair
  wake\tools\bench.ps1 pair -Again -Seconds 15
  wake\tools\bench.ps1 send -Command status
  wake\tools\bench.ps1 send -Command on -OwnerPresent
  wake\tools\bench.ps1 watch -Seconds 30
#>
param(
    [Parameter(Mandatory = $true, Position = 0)][ValidateSet('selftest', 'pair', 'send', 'watch')][string]$Action,
    [ValidateSet('status', 'on', 'off')][string]$Command = 'status',
    [int]$TimeOffset = 0,
    [switch]$BadSignature,
    [switch]$Replay,
    [switch]$Again,
    [int]$Seconds = 20,
    # Required for on and off: the relay only moves with the owner present and agreeing.
    [switch]$OwnerPresent,
    [string]$Port
)
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$StateFile = Join-Path $env:TEMP 'rigwake-bench.json'
$Ntfy = 'https://ntfy.sh'

function ConvertTo-Hex([byte[]]$Bytes) { -join ($Bytes | ForEach-Object { $_.ToString('x2') }) }

function ConvertFrom-Hex([string]$Hex) {
    $bytes = New-Object byte[] ($Hex.Length / 2)
    for ($i = 0; $i -lt $bytes.Length; $i++) { $bytes[$i] = [Convert]::ToByte($Hex.Substring(2 * $i, 2), 16) }
    , $bytes
}

function Get-RandomBytes([int]$Count) {
    $bytes = New-Object byte[] $Count
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
    , $bytes
}

# Lowercase hex HMAC-SHA256, as the box and the app expect.
function Get-Hmac([byte[]]$Key, [string]$Text) {
    $hmac = [Security.Cryptography.HMACSHA256]::new($Key)
    try { ConvertTo-Hex $hmac.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text)) } finally { $hmac.Dispose() }
}

function New-ChannelName {
    'rw-' + [Convert]::ToBase64String((Get-RandomBytes 16)).TrimEnd('=').Replace('+', '-').Replace('/', '_')
}

function Get-CommandText([string]$Kind, [long]$T, [string]$Nonce) { "rw1|cmd|$Kind|$T|$Nonce" }

function Get-StatusText($S) { "rw1|st|$($S.pc)|$($S.ph)|$($S.r)|$($S.t)|$($S.n)" }

function New-CommandJson([byte[]]$Key, [string]$Kind, [long]$T, [string]$Nonce, [switch]$Bad) {
    $sig = Get-Hmac $Key (Get-CommandText $Kind $T $Nonce)
    if ($Bad) { $sig = $sig.Substring(0, 63) + $(if ($sig[63] -eq '0') { '1' } else { '0' }) }
    '{"v":1,"c":"' + $Kind + '","t":' + $T + ',"n":"' + $Nonce + '","s":"' + $sig + '"}'
}

function Read-State {
    if (-not (Test-Path $StateFile)) { throw 'No bench pairing yet. Run: bench.ps1 pair' }
    Get-Content -Raw $StateFile | ConvertFrom-Json
}

function Save-State($State) { $State | ConvertTo-Json | Set-Content -Encoding ASCII $StateFile }

function Get-UnixNow { [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }

switch ($Action) {
    'selftest' {
        $v = Get-Content -Raw (Join-Path $PSScriptRoot '..\test-vectors.json') | ConvertFrom-Json
        $total = 0
        $failed = 0
        foreach ($x in $v.hmac) {
            $total++
            if ((Get-Hmac (ConvertFrom-Hex $x.key) $x.text) -cne $x.mac) { $failed++; "FAIL hmac: $($x.name)" }
        }
        foreach ($x in $v.commands) {
            $total++
            $j = $x.json | ConvertFrom-Json
            $text = Get-CommandText $j.c $j.t $j.n
            $ok = ($text -ceq $x.text) -and (((Get-Hmac (ConvertFrom-Hex $x.key) $text) -ceq $j.s) -eq $x.valid)
            if ($x.valid) { $ok = $ok -and ((New-CommandJson (ConvertFrom-Hex $x.key) $j.c $j.t $j.n) -ceq $x.json) }
            if (-not $ok) { $failed++; "FAIL command: $($x.name)" }
        }
        foreach ($x in $v.statuses) {
            $total++
            $text = Get-StatusText $x
            if ($text -cne $x.text -or (Get-Hmac (ConvertFrom-Hex $x.key) $text) -cne $x.sig) { $failed++; "FAIL status: $($x.name)" }
        }
        if ($failed -gt 0) { throw "selftest: $failed of $total failed" }
        "selftest pass $total/$total"
    }
    'pair' {
        if ($Again) {
            $state = Read-State
        } else {
            $commands = New-ChannelName
            do { $status = New-ChannelName } while ($status -eq $commands)
            $state = [pscustomobject][ordered]@{ key = (ConvertTo-Hex (Get-RandomBytes 32)); commands = $commands; status = $status; last = '' }
            Save-State $state
        }
        $line = "bench $($state.key) $($state.commands) $($state.status)"
        $box = Join-Path $PSScriptRoot 'box.ps1'
        if ($Port) { & $box -Port $Port -Send $line -Seconds $Seconds } else { & $box -Send $line -Seconds $Seconds }
    }
    'send' {
        $state = Read-State
        if ($Replay) {
            if (-not $state.last) { throw 'Nothing sent yet, so nothing to replay.' }
            $json = $state.last
        } else {
            $t = (Get-UnixNow) + $TimeOffset
            $json = New-CommandJson (ConvertFrom-Hex $state.key) $Command $t (ConvertTo-Hex (Get-RandomBytes 8)) -Bad:$BadSignature
        }
        $sent = $json | ConvertFrom-Json
        if ($sent.c -ne 'status' -and -not $OwnerPresent) {
            throw "Refusing to send '$($sent.c)' without -OwnerPresent. The relay only moves with the owner present."
        }
        Invoke-RestMethod -Method Post -Uri "$Ntfy/$($state.commands)" -Body $json -ContentType 'text/plain' | Out-Null
        $state.last = $json
        Save-State $state
        $how = @()
        if ($Replay) { $how += 'replay' }
        if ($BadSignature) { $how += 'bad signature' }
        if ($TimeOffset -ne 0) { $how += "t offset $TimeOffset s" }
        "sent $($sent.c) t=$($sent.t) $($how -join ', ')".TrimEnd()
    }
    'watch' {
        $state = Read-State
        $key = ConvertFrom-Hex $state.key
        $seen = @{}
        $deadline = (Get-Date).AddSeconds($Seconds)
        do {
            $r = Invoke-WebRequest -UseBasicParsing -Uri "$Ntfy/$($state.status)/json?poll=1&since=60s"
            $body = if ($r.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content }
            foreach ($line in ($body -split "`n")) {
                if (-not $line.Trim()) { continue }
                $e = $line | ConvertFrom-Json
                if ($e.event -ne 'message' -or $seen.ContainsKey($e.id)) { continue }
                $seen[$e.id] = $true
                try { $m = $e.message | ConvertFrom-Json } catch { "not a status: $($e.message.Length) bytes"; continue }
                $ok = (Get-Hmac $key (Get-StatusText $m)) -ceq $m.s
                $age = (Get-UnixNow) - [long]$m.t
                'status pc={0} ph={1} r={2} t={3} age={4}s sig={5}' -f $m.pc, $m.ph, $m.r, $m.t, $age, $(if ($ok) { 'ok' } else { 'BAD' })
            }
            if ((Get-Date) -lt $deadline) { Start-Sleep -Seconds 3 }
        } while ((Get-Date) -lt $deadline)
    }
}
