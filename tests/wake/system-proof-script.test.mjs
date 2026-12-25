// Proof S's two owner commands in wake/tools/screen.ps1, read as text: `systemproof` (the owner's
// run) and `systemproof remove`, both for an administrator's window. Nothing here runs either of
// them, or the script. The tests of `systemproof build` sit with the other script tests in
// tests/wake/screen-fence.test.mjs.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "Part C".
// Run alone: node --test tests/wake/system-proof-script.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const PS1 = readFileSync(new URL('../../wake/tools/screen.ps1', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
/** The script after its help block (<# ... #>), which is text, not code. */
const SCRIPT = PS1.slice(PS1.indexOf('\n#>') + 3);

/**
 * The text between the brace that follows `head` and the brace that closes it. Braces inside
 * PowerShell strings ('...', "...") and # comments don't count. As in screen-fence.test.mjs.
 */
function block(head) {
  const start = PS1.indexOf(head);
  assert.ok(start >= 0, `screen.ps1 has ${head}`);
  const open = PS1.indexOf('{', start + head.length - 1);
  let depth = 0;
  for (let k = open; k < PS1.length; k++) {
    const c = PS1[k];
    if (c === '#') {
      while (k < PS1.length && PS1[k] !== '\n') k++;
    } else if (c === "'") {
      k++;
      while (k < PS1.length && !(PS1[k] === "'" && PS1[k + 1] !== "'")) k += PS1[k] === "'" ? 2 : 1;
    } else if (c === '"') {
      k++;
      while (k < PS1.length && PS1[k] !== '"') k += PS1[k] === '`' ? 2 : 1;
    } else if (c === '{') {
      depth++;
    } else if (c === '}' && --depth === 0) {
      return PS1.slice(open + 1, k);
    }
  }
  assert.fail(`${head} never closes`);
}
const fn = (name) => block(`function ${name} {`);

/** Each needle is found in `text`, each after the one before. */
function inOrder(text, ...needles) {
  let at = -1;
  for (const needle of needles) {
    const found = text.indexOf(needle, at + 1);
    assert.ok(found > at, `"${needle}" comes after what came before it`);
    at = found;
  }
}

/**
 * The code alone: # comments dropped, and each single-quoted string blanked to ''. Double-quoted
 * strings are kept, as they can hold code in $( ). So a word in an owner's text can't pass for a
 * command, and a command can't hide in a text.
 */
function code(text) {
  let out = '';
  for (let k = 0; k < text.length; k++) {
    const c = text[k];
    if (c === '#') {
      while (k < text.length && text[k] !== '\n') k++;
      out += '\n';
    } else if (c === "'") {
      k++;
      while (k < text.length && !(text[k] === "'" && text[k + 1] !== "'")) k += text[k] === "'" ? 2 : 1;
      out += "''";
    } else if (c === '"') {
      let end = k + 1;
      while (end < text.length && text[end] !== '"') end += text[end] === '`' ? 2 : 1;
      out += text.slice(k, end + 1);
      k = end;
    } else {
      out += c;
    }
  }
  return out;
}

/** Every function of the two commands: the two and their helpers, by their names. */
const NAMES = [...PS1.matchAll(/\nfunction (\w+-SystemProof\w*) \{/g)].map((m) => m[1]);
const BODIES = Object.fromEntries(NAMES.map((name) => [name, fn(name)]));
const INSTALL = () => BODIES['Install-SystemProof'];
const REMOVE = () => BODIES['Remove-SystemProof'];

test('the two commands and their helpers are functions of their own', () => {
  for (const name of ['Install-SystemProof', 'Remove-SystemProof', 'Exit-SystemProof', 'Get-SystemProofPlace', 'Get-SystemProofKind',
    'Get-SystemProofRunning', 'Wait-SystemProofStopped', 'Test-SystemProofService', 'Read-SystemProofLog']) {
    assert.ok(NAMES.includes(name), `screen.ps1 has function ${name}`);
  }
});

// ---- Windows' own tools only ---------------------------------------------------------------

test('no function of the two commands names a build tool or a build function', () => {
  const never = /\bcargo\b|\$Cargo\b|\bnode\b|\$Node\b|objdump|\$Objdump\b|\$FenceTool\b|screen-fence|dlltool|\bgcc\b|dotnet|rustc|Invoke-Cargo|Invoke-Fence|Invoke-SourceScan|Invoke-Helper|Invoke-InstalledBuild|Get-FencedTestPrograms|Invoke-TestPrograms/i;
  for (const [name, body] of Object.entries(BODIES)) assert.doesNotMatch(code(body), never, name);
});

test('no function of the two commands starts a program itself, but the removal its one sc.exe', () => {
  for (const [name, body] of Object.entries(BODIES)) {
    // The removal's one call by &, of sc.exe by its full path, is taken out first.
    const c = name === 'Remove-SystemProof' ? code(body).replace('$null = & $sc delete RigWakeScreenProof\n', '\n') : code(body);
    assert.doesNotMatch(c, /(^|[\s;(=|])&\s/, `${name}: no call by &`);
    assert.doesNotMatch(c, /Start-Process|Invoke-Item|Invoke-Expression|\biex\b|Invoke-CimMethod|Invoke-WmiMethod|Invoke-Command|Start-Job|Diagnostics|::Start\(/i, name);
    // No program is named outside a text.
    assert.deepEqual([...c.matchAll(/[\w-]+\.exe\b/gi)].map((m) => m[0]), [], name);
    if (name !== 'Remove-SystemProof') assert.doesNotMatch(c, /\$sc\b/, `${name}: $sc only in the removal's two lines`);
  }
  // In the removal: sc.exe by its full path in Windows' system folder, called once.
  const c = code(REMOVE());
  assert.equal([...c.matchAll(/&/g)].length, 1, 'one & in the removal');
  inOrder(REMOVE(), "$sc = Join-Path ([Environment]::SystemDirectory) 'sc.exe'", '$null = & $sc delete RigWakeScreenProof\n');
  assert.equal([...c.matchAll(/\$sc\b/g)].length, 2, '$sc made once and called once');
});

test('the two commands use only PowerShell commands of their own list, and their helpers', () => {
  const allowed = new Set(['Write-Host', 'New-Object', 'Join-Path', 'Test-Path', 'Where-Object', 'ForEach-Object', 'New-Item', 'Get-ChildItem',
    'Copy-Item', 'Remove-Item', 'Get-FileHash', 'Get-Service', 'Stop-Service', 'Start-Service', 'New-Service', 'Get-CimInstance', 'Get-Date',
    'Start-Sleep', 'Out-Null', ...NAMES]);
  for (const [name, body] of Object.entries(BODIES)) {
    for (const m of code(body).matchAll(/\b[A-Z][a-z]+-[A-Z][A-Za-z]+\b/g)) assert.ok(allowed.has(m[0]), `${name} uses ${m[0]}`);
  }
});

test('nothing in the two commands writes under the repo, or takes anything from the environment', () => {
  for (const [name, body] of Object.entries(BODIES)) {
    const c = code(body);
    assert.doesNotMatch(c, /\$(Repo|Crate|Out|DevDir|DevProgram|InstalledDir|InstallDir|InstallExe|ProofDir|CargoBin|MinGw|InstalledProgram|LinkFlags)\b/, `${name} names no folder of the repo but the proof's two`);
    assert.doesNotMatch(c, /\$env:|\benv:|GetEnvironmentVariable|ExpandEnvironmentVariables/i, `${name} reads nothing from the environment`);
    assert.doesNotMatch(c, /WriteAll|AppendAll|Set-Content|Add-Content|Out-File|Move-Item|Rename-Item|Set-Item|Export-|Tee-Object|>/, `${name} writes no file but by its named steps`);
  }
  // The repo is read in two places only: the build's hash and the built program.
  const c = code(INSTALL());
  assert.equal([...c.matchAll(/\$ProofOut\b/g)].length, 1);
  assert.match(c, /\$hashFile = Join-Path \$ProofOut ''/);
  assert.match(PS1, /\n {4}\$hashFile = Join-Path \$ProofOut 'hashes\.txt'\n/);
  assert.equal([...c.matchAll(/\$ProofProgram\b/g)].length, 2, 'tested and copied');
  // Each write goes to the folder in Program Files: the copy, an entry found in the folder, or
  // the folder itself.
  for (const [name, body] of Object.entries(BODIES)) {
    const c2 = code(body);
    for (const m of c2.matchAll(/Copy-Item -LiteralPath (\S+) -Destination (\S+)/g)) {
      assert.equal(m[1], '$ProofProgram', name);
      assert.equal(m[2], '$place.ProofExe', name);
    }
    for (const m of c2.matchAll(/Remove-Item -LiteralPath (\S+)/g)) assert.ok(['$place.ProofExe', '$item.FullName', '$entry.FullName'].includes(m[1]), `${name}: Remove-Item ${m[1]}`);
    for (const m of c2.matchAll(/New-Item -ItemType Directory -Path (\S+)/g)) assert.equal(m[1], '$path', name);
    for (const m of c2.matchAll(/\[System\.IO\.Directory\]::Delete\((\S+), \$false\)/g)) assert.ok(['$place.Folder', '$place.Parent'].includes(m[1]), name);
  }
  assert.equal([...code(INSTALL()).matchAll(/Copy-Item/g)].length, 1);
  assert.match(INSTALL(), /foreach \(\$path in \$place\.Parent, \$place\.Folder\) \{/);
});

test("the folder is in Program Files, as Windows itself names it, and holds one program", () => {
  const body = fn('Get-SystemProofPlace');
  inOrder(body, "$root = [Environment]::GetFolderPath('ProgramFiles')", "$parent = Join-Path $root 'RigWake'", "$folder = Join-Path $parent 'ScreenProof'",
    "$proofExe = Join-Path $folder 'rigwake-system-proof.exe'", 'return [pscustomobject]@{');
  assert.match(body, /\n\s+Binary\s+= '"' \+ \$proofExe \+ '" --service'\n/);
  assert.match(body, /\n\s+ProofExe\s+= \$proofExe\n/);
  assert.doesNotMatch(body, /ScreenExe|rigwake-screen\.exe/);
  assert.match(body, /IsPathRooted\(\$root\)/);
});

test('the proof has one program: no development build, no rigwake-screen.exe, no recording', () => {
  for (const [name, body] of Object.entries(BODIES)) assert.doesNotMatch(body, /rigwake-screen\.exe|ScreenExe|\$DevProgram|record/i, name);
  const proofPart = PS1.slice(PS1.indexOf('# ---- Proof S:'), PS1.indexOf('function Install-SystemProof {'));
  assert.doesNotMatch(proofPart, /rigwake-screen\.exe|record/i);
});

// ---- The administrator's check ---------------------------------------------------------------

test('both commands check for an administrator before anything else, and systemproof build still refuses one', () => {
  for (const body of [INSTALL(), REMOVE()]) {
    const lines = code(body).split('\n').map((l) => l.trim()).filter((l) => l !== '');
    assert.equal(lines[0], '$me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())');
    assert.equal(lines[1], 'if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {');
    assert.equal(lines[2], "Exit-SystemProof ''");
    assert.match(body, /Exit-SystemProof 'Open PowerShell as administrator, go to the project folder, and run this again\.'/);
  }
  const build = block("\n    'systemproof' {");
  inOrder(build, 'if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {', 'throw', 'Invoke-SourceScan');
  inOrder(fn('Exit-SystemProof'), 'Write-Host', 'exit 1');
});

test('the two commands are let past the checks for cargo and MinGW, and the script ends with them', () => {
  inOrder(PS1, 'function Install-SystemProof {', 'function Remove-SystemProof {',
    "if ($Action -eq 'systemproof' -and $Step -eq 'remove') { Remove-SystemProof; return }",
    "if ($Action -eq 'systemproof' -and -not $Step) { Install-SystemProof; return }",
    "if ($Action -ne 'fence' -and -not (Test-Path $Cargo))", 'foreach ($tool in $MinGwTools)', 'switch ($Action) {');
  assert.doesNotMatch(PS1, /not built yet/);
  assert.equal([...code(SCRIPT).matchAll(/\bInstall-SystemProof\b/g)].length, 2, 'defined once, called once');
  assert.equal([...code(SCRIPT).matchAll(/\bRemove-SystemProof\b/g)].length, 2, 'defined once, called once');
});

// ---- The service -------------------------------------------------------------------------------

test('the service: its name, display name, start by hand, the quoted path with --service, its description', () => {
  assert.match(PS1, /\n\$SystemProofService = 'RigWakeScreenProof'\n/);
  assert.match(INSTALL(), /New-Service -Name \$SystemProofService -DisplayName 'RigWake Screen proof' -BinaryPathName \$place\.Binary -StartupType Manual -Description \$description \| Out-Null/);
  assert.match(INSTALL(), /\$description = 'A one-minute test for RigWake Screen\. It shows whether a Windows service can start a program at this PC''s screen\. It sends no input and keeps no picture\. Remove it with: wake\\tools\\screen\.ps1 systemproof remove'/);
  // An existing service is checked against the same path and start, and a different one stops all.
  const check = fn('Test-SystemProofService');
  assert.match(check, /Get-CimInstance -ClassName Win32_Service -Filter "Name = '\$SystemProofService'"/);
  assert.match(check, /\$found\[0\]\.PathName -eq \$Place\.Binary/);
  assert.match(check, /\$found\[0\]\.StartMode -eq 'Manual'/);
  inOrder(INSTALL(), 'if ($service -and -not (Test-SystemProofService $place)) {', 'systemproof remove first', 'Copy-Item');
});

test('sc.exe delete is in the removal only; no service is made by sc.exe, none starts automatically', () => {
  const c = code(SCRIPT);
  assert.equal([...c.matchAll(/sc\.exe/g)].length, 0, 'sc.exe never named bare in the code');
  // The proof's own part: from its heading to RigWake Screen's install (Part T, whose service
  // starts automatically; its tests are in tests/wake/screen-install-script.test.mjs).
  const proof = PS1.slice(PS1.indexOf('# ---- Proof S:'), PS1.indexOf('# ---- RigWake Screen: install'));
  assert.ok(proof.includes('function Remove-SystemProof {'));
  assert.equal([...proof.matchAll(/'sc\.exe'/g)].length, 1, "'sc.exe' once, as the name joined to the system folder");
  assert.match(code(REMOVE()), /\$null = & \$sc delete RigWakeScreenProof\n/);
  assert.doesNotMatch(proof, /sc\.exe create|sc\.exe config|\$sc create|\$sc config|-StartupType Automatic|Set-Service|\bsc create\b/i);
  assert.doesNotMatch(PS1, /sc\.exe create|sc\.exe config|\$sc\w* create|\$sc\w* config|Set-Service|\bsc create\b/i);
  assert.equal([...code(proof).matchAll(/New-Service/g)].length, 1);
  assert.match(code(INSTALL()), /New-Service/);
  assert.equal([...code(proof).matchAll(/Start-Service/g)].length, 1);
  assert.match(code(INSTALL()), /Start-Service/);
  // A bare sc is PowerShell's Set-Content: never.
  assert.doesNotMatch(c, /(^|[\s;(])sc\s/m);
});

test('the removal checks the service is gone, or marked for deletion', () => {
  inOrder(REMOVE(), 'Wait-SystemProofStopped $place', '$null = & $sc delete RigWakeScreenProof', '$code = $LASTEXITCODE',
    'Get-Service -Name $SystemProofService', 'Removed the service', '$code -eq 0 -or $code -eq 1072', 'marked', 'Exit-SystemProof');
});

// ---- The owner's run ----------------------------------------------------------------------------

test("the run, in order: hash, folder, stop, copy, hash of the copy, logs, service, the owner's lines, start", () => {
  inOrder(INSTALL(), 'IsInRole', 'Get-SystemProofPlace', "Join-Path $ProofOut 'hashes.txt'", 'Get-SystemProofKind $path', 'New-Item -ItemType Directory',
    'Wait-SystemProofStopped $place', 'Copy-Item', 'Get-FileHash', 'if ($differs) {', "'service.log'", 'New-Service',
    "'When this window says GO:'", 'Start-Service', 'Read-SystemProofLog', "'Done. Tell Claude: done.'");
});

test("the build's hash: exactly one well-formed line for the proof, else the owner is sent to build", () => {
  const body = INSTALL();
  assert.match(body, /if \(\$lines\.Count -ne 1 -or \$lines\[0\] -cnotmatch '\^\(\[0-9a-f\]\{64\}\)  \(rigwake-system-proof\\\.exe\)\$'\) \{ Exit-SystemProof \$build \}/);
  assert.match(body, /\$expected = \$Matches\[1\]/);
  assert.match(body, /if \(-not \(Test-Path -LiteralPath \$ProofProgram -PathType Leaf\)\) \{ Exit-SystemProof \$build \}/);
  assert.match(body, /\$build = 'Run wake\\tools\\screen\.ps1 systemproof build in a normal window first\.'/);
  // The format systemproof build writes: the hash in lower case, two spaces, the file's name.
  assert.match(block("\n    'systemproof' {"), /\$hash = "\$\(\(Get-FileHash -LiteralPath \$ProofProgram -Algorithm SHA256\)\.Hash\.ToLowerInvariant\(\)\)  \$\(Split-Path -Leaf \$ProofProgram\)"/);
});

test("the hash comparison comes after the copy and reads the copy's path, not the repo's", () => {
  const body = INSTALL();
  inOrder(body, 'Copy-Item -LiteralPath $ProofProgram -Destination $place.ProofExe -Force', 'Get-FileHash -LiteralPath $place.ProofExe -Algorithm SHA256');
  const hashes = [...code(body).matchAll(/Get-FileHash -LiteralPath (\S+)/g)].map((m) => m[1]);
  assert.deepEqual(hashes, ['$place.ProofExe']);
  assert.match(body, /\.Hash\.ToLowerInvariant\(\) -cne \$expected/);
  // A difference deletes the copy and stops, before anything is made or started.
  inOrder(body, 'if ($differs) {', 'Remove-Item -LiteralPath $place.ProofExe', 'Exit-SystemProof', 'New-Service');
  // So does a copy or a hash that fails (a vanished file is read as an antivirus sign), and
  // Windows' reason is shown.
  inOrder(body, '} catch {', '$reason = $_.Exception.Message', 'Remove-Item -LiteralPath $place.ProofExe', '"Windows said: $reason"',
    'If Windows Security showed an alert, tell Claude and do nothing else.');
});

test("each catch that stops or goes on shows Windows' reason, but a missing file's", () => {
  // The start of the service.
  inOrder(INSTALL(), 'Start-Service -Name $SystemProofService -ErrorAction Stop', '} catch {', 'Write-Host "Windows did not start the service: $($_.Exception.Message)"');
  // A stop Windows refused, once.
  inOrder(fn('Wait-SystemProofStopped'), 'Stop-Service -Name $SystemProofService -NoWait -ErrorAction Stop', '} catch {',
    'if (-not $refusalSaid) { Write-Host "Windows did not stop it yet: $($_.Exception.Message) It is asked again."; $refusalSaid = $true }');
  // A log that could not be read just then, once for each log.
  inOrder(fn('Read-SystemProofLog'), '} catch {', 'if (-not $Log.Said) { Write-Host "The $($Log.Label) log could not be read just now: $($_.Exception.Message)"; $Log.Said = $true }', 'return @()');
  assert.equal([...INSTALL().matchAll(/; Said = \$false \}/g)].length, 2);
  // Every catch of the two commands' functions: its reason is said, or it is the missing-file one.
  for (const [name, body] of Object.entries(BODIES)) {
    for (const m of code(body).matchAll(/\} catch( \[[^\n{]*)? \{([^}]*)\}/g)) {
      const said = /\$_\.Exception\.Message/.test(m[2]);
      const missing = (m[1] ?? '').includes('FileNotFoundException');
      assert.ok(said || missing, `${name}: a catch that drops the reason: ${m[0]}`);
    }
  }
});

test('a link of any kind is never gone through, and a folder that is a link stops all', () => {
  const kind = fn('Get-SystemProofKind');
  inOrder(kind, '[System.IO.File]::GetAttributes($Path)', 'catch [System.IO.FileNotFoundException], [System.IO.DirectoryNotFoundException]',
    "return 'none'", '[System.IO.FileAttributes]::ReparsePoint', "return 'link'", '[System.IO.FileAttributes]::Directory', "return 'folder'", "return 'file'");
  inOrder(INSTALL(), 'foreach ($path in $place.Parent, $place.Folder) {', "if ($kind -eq 'link' -or $kind -eq 'file') { Exit-SystemProof",
    "if ($kind -eq 'none') { New-Item -ItemType Directory -Path $path | Out-Null }", "if ((Get-SystemProofKind $path) -ne 'folder') { Exit-SystemProof");
  // The copy's target is nothing yet or a plain file, and an old log is deleted only as a plain file.
  inOrder(INSTALL(), "if ((Get-SystemProofKind $place.ProofExe) -notin @('none', 'file'))", 'Copy-Item');
  inOrder(INSTALL(), "if ($item.Name -eq 'service.log' -or $item.Name -eq 'probe.log') {", "if ((Get-SystemProofKind $item.FullName) -ne 'file')", 'Remove-Item -LiteralPath $item.FullName');
  // No removal anywhere goes through a folder's contents: no -Recurse in any of the functions.
  for (const [name, body] of Object.entries(BODIES)) assert.doesNotMatch(code(body), /-Recurse/, name);
});

test("the owner's three lines, GO, and the end's lines", () => {
  const body = INSTALL();
  inOrder(body, "Write-Host 'When this window says GO:'", "Write-Host '  1. Press Win+L.'", "Write-Host '  2. Count to five. Press Ctrl+Alt+Backspace once.'",
    "Write-Host '  3. Sign in again and look at this window.'", "Write-Host 'Leave the phone alone until this is done.'", 'Start-Service', 'GO');
  inOrder(body, `$line -match '^\\{"step":"ready"[,}]'`, 'GO');
  inOrder(body, "Write-Host 'Done. Tell Claude: done.'", "Write-Host 'Do not run this again before Claude has read the result: a second run clears the logs.'",
    "Write-Host 'To remove the proof later, in this window: wake\\tools\\screen.ps1 systemproof remove'");
  inOrder(body, 'if (-not $any) {', 'No log line came', "'If Windows Security showed an alert, tell Claude and do nothing else.'");
});

test('the logs are read as they grow, without blocking their writer, and the run ends as the plan says', () => {
  const read = fn('Read-SystemProofLog');
  assert.match(read, /\[System\.IO\.FileShare\]::ReadWrite -bor \[System\.IO\.FileShare\]::Delete/);
  assert.match(read, /New-Object System\.IO\.FileStream\(\$Log\.Path, \[System\.IO\.FileMode\]::Open, \[System\.IO\.FileAccess\]::Read, \$share\)/);
  const body = INSTALL();
  assert.match(body, /Start-Sleep -Milliseconds 250/);
  assert.match(body, /Label = 'service'; Path = \(Join-Path \$place\.Folder 'service\.log'\)/);
  assert.match(body, /Label = 'probe'; Path = \(Join-Path \$place\.Folder 'probe\.log'\)/);
  inOrder(body, `$line -match '^\\{"step":"end"[,}]'`, '$probeEnd = $true');
  inOrder(body, `$line -match '^\\{"step":"service_end"[,}]'`, '$serviceEnd = $true');
  inOrder(body, 'if ($probeEnd -and $serviceEnd) { break }', '.TotalSeconds -ge 3', '.TotalSeconds -ge 180');
});

test('the wait: at most 160 s for the service and the proof program, then the line on what to do', () => {
  const wait = fn('Wait-SystemProofStopped');
  inOrder(wait, '(Get-Date).AddSeconds(160)', "$service.Status -eq 'Stopped'", 'Get-SystemProofRunning $Place.Folder', 'return $true', 'return $false');
  assert.match(wait, /Stop-Service -Name \$SystemProofService -NoWait/);
  const running = fn('Get-SystemProofRunning');
  assert.match(running, /Get-CimInstance -ClassName Win32_Process -Filter \$filter/);
  assert.match(running, /\$filter = 'Name = ''rigwake-system-proof\.exe'''\n/);
  assert.ok(PS1.includes("\n$SystemProofStillRunning = 'A program of the proof is still running. Wait two minutes and try again. If this shows again, restart the PC, then run: wake\\tools\\screen.ps1 systemproof remove'\n"));
  for (const body of [INSTALL(), REMOVE()]) assert.match(body, /if \(-not \(Wait-SystemProofStopped \$place\)\) \{ Exit-SystemProof \$SystemProofStillRunning \}/);
  assert.doesNotMatch(PS1, /Try again in two minutes/);
});

// ---- The removal ------------------------------------------------------------------------------

test('the removal: every entry checked first, the logs shown, then the files, the folder, and RigWake if empty', () => {
  const body = REMOVE();
  inOrder(body, '$entries = @(Get-ChildItem -LiteralPath $place.Folder -Force)', "(Get-SystemProofKind $_.FullName) -eq 'file'",
    '$SystemProofNames -contains $_.Name', 'if ($odd.Count -gt 0) {', 'Exit-SystemProof',
    "foreach ($name in 'service.log', 'probe.log')", 'ReadAllLines', 'Write-Host',
    'foreach ($entry in $entries) { Remove-Item -LiteralPath $entry.FullName -Force }', '[System.IO.Directory]::Delete($place.Folder, $false)',
    'Removed the folder', '@(Get-ChildItem -LiteralPath $place.Parent -Force).Count -eq 0', '[System.IO.Directory]::Delete($place.Parent, $false)', 'Removed the empty folder');
  assert.match(PS1, /\n\$SystemProofNames = @\('rigwake-system-proof\.exe', 'service\.log', 'probe\.log'\)\n/);
  assert.match(body, /\$odd = @\(\$entries \| Where-Object \{ -not \(\(Get-SystemProofKind \$_\.FullName\) -eq 'file' -and \$SystemProofNames -contains \$_\.Name\) \}\)/);
  // The service goes before the folder, and the folders are looked at as links first.
  inOrder(body, '& $sc delete', '$parentKind = Get-SystemProofKind $place.Parent', "$parentKind -eq 'link' -or $parentKind -eq 'file'",
    '$folderKind = Get-SystemProofKind $place.Folder', "$folderKind -eq 'link' -or $folderKind -eq 'file'", '$entries');
  assert.match(body, /Write-Host 'Nothing to remove: there is no proof service and no proof folder\.'/);
});

// ---- The help -----------------------------------------------------------------------------------

test("the script's help names the two commands, who runs them and from which window", () => {
  const head = PS1.slice(0, PS1.indexOf('#>'));
  assert.match(head, /\n {4}systemproof {9}[^\n]*\n(?: {16}[^\n]*\n)*/);
  const install = head.slice(head.indexOf('\n    systemproof         '));
  assert.match(install.slice(0, 600), /owner/);
  assert.match(install.slice(0, 600), /administrator's\s+window/);
  assert.match(head, /\n {4}systemproof remove {2}[^\n]*/);
  const remove = head.slice(head.indexOf('\n    systemproof remove  '));
  assert.match(remove.slice(0, 400), /owner/);
  assert.match(remove.slice(0, 400), /Claude never\s+runs it/);
});
