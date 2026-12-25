// RigWake Screen's build, install, uninstall and check in wake/tools/screen.ps1, read as text.
// Nothing here runs the script, any of its functions, or the program. install and uninstall are
// the owner's, from an administrator's window; check is the owner's too, from a normal one.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-step2-system.md, "Part T".
// Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "Install and
// removal", "Files", "The service".
// Stage 3, step 2, Part T (docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md):
// the port, its file, the second firewall rule, port and newport, and the router guide. Design:
// docs/superpowers/specs/2026-12-20-rigwake-screen-stage3-away-design.md, "The port, the router and
// the firewall". Nothing here runs install, uninstall, port or newport.
// Run alone: node --test tests/wake/screen-install-script.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { designWords } from './design-words.mjs';

const RAW = readFileSync(new URL('../../wake/tools/screen.ps1', import.meta.url));
const PS1 = RAW.toString('utf8').replace(/\r\n/g, '\n');
/** The script after its help block (<# ... #>), which is text, not code. */
const SCRIPT = PS1.slice(PS1.indexOf('\n#>') + 3);
const HELP = PS1.slice(0, PS1.indexOf('\n#>'));
/** The design's own words, from design-words.md. */
const DESIGN = designWords('Full access');

/**
 * The text between the brace that follows `head` and the brace that closes it. Braces inside
 * PowerShell strings ('...', "...") and # comments don't count. As in system-proof-script.test.mjs.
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
const action = (name) => block(`\n    '${name}' {`);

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

/** The double-quoted strings of a text's code, without their quotes. */
const quoted = (text) => [...code(text).matchAll(/"((?:[^"`]|`.)*)"/g)].map((m) => m[1]);

/** Every function of the script, and the functions a function reaches, itself included. */
const FUNCS = [...PS1.matchAll(/\nfunction ([\w-]+) \{/g)].map((m) => m[1]);
const BODY = Object.fromEntries(FUNCS.map((name) => [name, fn(name)]));
function reach(start) {
  const seen = new Set([start]);
  const todo = [start];
  while (todo.length > 0) {
    const c = code(BODY[todo.pop()]);
    for (const other of FUNCS) {
      if (seen.has(other)) continue;
      if (new RegExp(`(^|[^\\w-])${other.replace(/-/g, '\\-')}(?![\\w-])`).test(c)) {
        seen.add(other);
        todo.push(other);
      }
    }
  }
  return [...seen].sort();
}
const INSTALL = () => BODY['Install-Screen'];
const UNINSTALL = () => BODY['Uninstall-Screen'];
const PORT = () => BODY['Show-ScreenPort'];
const NEWPORT = () => BODY['Set-ScreenNewPort'];
/** The owner's commands for an administrator's window. */
const ADMIN_COMMANDS = ['Install-Screen', 'Uninstall-Screen', 'Show-ScreenPort', 'Set-ScreenNewPort'];
/** The functions they reach: every line the administrator's window runs. */
const ADMIN = () => [...new Set(ADMIN_COMMANDS.flatMap((name) => reach(name)))].sort();
const BUILD_FUNCTIONS = ['Invoke-Cargo', 'Invoke-InstalledBuild', 'Invoke-SourceScan', 'Invoke-Fence', 'Invoke-FenceBoth', 'Invoke-Helper', 'Get-FencedTestPrograms',
  'Invoke-TestPrograms', 'Test-BuiltVersion', 'Test-InstalledScreen'];

// ---- The commands and their windows ---------------------------------------------------------------

test('install, uninstall, check, port and newport are functions of their own, each reached by its word alone, before the checks for cargo and MinGW', () => {
  const own = ['Install-Screen', 'Uninstall-Screen', 'Test-InstalledScreen', 'Show-ScreenPort', 'Set-ScreenNewPort'];
  for (const name of own) assert.ok(FUNCS.includes(name), `screen.ps1 has function ${name}`);
  inOrder(PS1, "if ($Action -eq 'systemproof' -and -not $Step) { Install-SystemProof; return }",
    "if ($Action -eq 'install') { Install-Screen; return }", "if ($Action -eq 'uninstall') { Uninstall-Screen; return }",
    "if ($Action -eq 'check') { Test-InstalledScreen; return }", "if ($Action -eq 'port') { Show-ScreenPort; return }",
    "if ($Action -eq 'newport') { Set-ScreenNewPort; return }", "if ($Action -ne 'fence' -and -not (Test-Path $Cargo))", 'switch ($Action) {');
  for (const name of own) {
    assert.equal([...code(SCRIPT).matchAll(new RegExp(`(?<![\\w-])${name}(?![\\w-])`, 'g'))].length, 2, `${name}: defined once, called once`);
  }
  // The switch has no install, uninstall, check, port or newport of its own: today's check is capturecheck.
  const sw = block('\nswitch ($Action) {');
  assert.doesNotMatch(sw, /\n {4}'(install|uninstall|check|port|newport)' \{/);
  assert.match(sw, /\n {4}'capturecheck' \{ Invoke-Helper 'rigwake-screen' @\('--capture-check', '--seconds', "\$Seconds"\) \}/);
});

test('install, uninstall, port and newport check for an administrator before anything else, then for Windows PowerShell 5.1 at 64 bits', () => {
  for (const body of [INSTALL(), UNINSTALL(), PORT(), NEWPORT()]) {
    const lines = code(body).split('\n').map((l) => l.trim()).filter((l) => l !== '');
    assert.equal(lines[0], '$me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())');
    assert.equal(lines[1], 'if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {');
    assert.equal(lines[2], "Exit-Screen 2 ''");
    assert.equal(lines[3], '}');
    assert.equal(lines[4], 'Assert-ScreenHost');
    assert.match(body, /Exit-Screen 2 'Open Windows PowerShell as administrator, go to the project folder, and run this again\. Nothing was changed\.'/);
  }
  const host = fn('Assert-ScreenHost');
  assert.match(host, /\$PSVersionTable\.PSEdition -ne 'Desktop'/);
  assert.match(host, /\$version\.Major -ne 5 -or \$version\.Minor -ne 1/);
  assert.match(host, /-not \[Environment\]::Is64BitProcess/);
  inOrder(host, 'if (', 'Exit-Screen 2');
  inOrder(fn('Exit-Screen'), 'foreach ($line in $Text) { Write-Host $line }', 'exit $Code');
});

test('check is for a normal window in Windows PowerShell 5.1: the fence on the installed file, and no build', () => {
  const body = fn('Test-InstalledScreen');
  inOrder(body, 'if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {', 'throw', 'Assert-ScreenHost',
    "$root = [Environment]::GetFolderPath('ProgramFiles')", "$program = Join-Path $root 'RigWake\\Screen\\rigwake-screen.exe'",
    "Invoke-Fence $program 'installed'");
  const c = code(body);
  assert.doesNotMatch(c, /\bcargo\b|\$Cargo\b|\bnode\b|\$Node\b|objdump|\$Objdump\b|windres|\$Windres\b|Invoke-Cargo|Invoke-InstalledBuild|Invoke-SourceScan|Invoke-Helper|Get-FencedTestPrograms|Invoke-TestPrograms|\$env:|&/);
  assert.equal([...c.matchAll(/Invoke-Fence/g)].length, 1);
  // Install and uninstall never call it, nor the fence it calls.
  for (const name of ADMIN()) assert.ok(!['Test-InstalledScreen', 'Invoke-Fence'].includes(name), name);
});

// ---- build ----------------------------------------------------------------------------------------

test('build refuses an administrator\'s window, compiles the version file with the MinGW folder\'s own windres, reads the version back without running the program and writes one hash line', () => {
  const body = action('build');
  inOrder(body, 'if ($me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {', 'throw',
    "$hashFile = Join-Path $Out 'hashes.txt'", 'if (Test-Path -LiteralPath $hashFile) { Remove-Item -LiteralPath $hashFile -Force }',
    'Invoke-SourceScan', 'Invoke-Cargo', 'Invoke-InstalledBuild', "Invoke-Fence $DevProgram 'dev'", "Invoke-Fence $InstalledProgram 'installed'",
    '$version = Test-BuiltVersion $InstalledProgram',
    '$hash = "$((Get-FileHash -LiteralPath $InstalledProgram -Algorithm SHA256).Hash.ToLowerInvariant())  $(Split-Path -Leaf $InstalledProgram)"',
    "[System.IO.File]::WriteAllLines($hashFile, [string[]]@($hash), (New-Object System.Text.UTF8Encoding($false)))");
  // One hash line, written once, only at the end; nothing built is run.
  assert.equal([...code(body).matchAll(/WriteAll/g)].length, 1);
  assert.doesNotMatch(code(body), /& \$|Start-Process|Invoke-Helper/);
  // windres: the MinGW folder's own, on res\version.rc, its object given to the installed build's
  // last link and to nothing else.
  assert.match(PS1, /\n\$Windres = Join-Path \$MinGw 'windres\.exe'\n/);
  assert.match(PS1, /\n\$VersionFile = Join-Path \$Crate 'res\\version\.rc'\n/);
  assert.match(PS1, /\n\$VersionObject = Join-Path \$InstalledDir 'version\.o'\n/);
  const built = fn('Invoke-InstalledBuild');
  inOrder(built, 'Remove-Item -LiteralPath $VersionObject -Force', '$env:PATH = "$MinGw;$oldPath"',
    '& $Windres --input-format=rc --output-format=coff --target=pe-x86-64 --input $VersionFile --output $VersionObject',
    'if ($LASTEXITCODE -ne 0) { throw', 'finally', '$env:PATH = $oldPath', 'Test-Path -LiteralPath $VersionObject -PathType Leaf',
    "$cargoArgs = @('rustc', '--release', '--locked', '--offline', '--bin', 'rigwake-screen', '--target-dir', $InstalledDir)",
    '$InstalledFeatures', "$cargoArgs += @('--', '-C', \"link-arg=$VersionObject\")", 'Invoke-Cargo $cargoArgs');
  assert.equal([...code(PS1).matchAll(/\$Windres\b/g)].length, 2, '$Windres made once and called once');
  assert.equal([...code(PS1).matchAll(/\$VersionObject\b/g)].length, 6);
  assert.doesNotMatch(built, /--preprocessor|#include|Invoke-WebRequest/);
  // build needs windres and gcc (windres's own preprocessor) in the MinGW folder.
  assert.match(PS1, /\nif \(\$Action -eq 'build'\) \{ \$MinGwTools \+= @\('windres\.exe', 'gcc\.exe'\) \}\n/);
  // The version is read from the file's details, as Windows reads them, and compared with every
  // field of Cargo.toml's; nothing is run.
  const version = fn('Test-BuiltVersion');
  inOrder(version, "Join-Path $Crate 'Cargo.toml'", "$inPackage = ($Matches[1].Trim() -eq 'package')",
    '[System.Diagnostics.FileVersionInfo]::GetVersionInfo($Program)', '$info.FileVersion -cne $wanted', '$info.ProductVersion -cne $wanted',
    "$info.ProductName -cne 'RigWake Screen'", "$info.FileDescription -cne 'RigWake Screen'", '$numbers -ne "$wanted.0"', '$product -ne "$wanted.0"', 'throw', 'return $wanted');
  assert.doesNotMatch(code(version), /&|Start-Process|Invoke-/);
});

// ---- Windows' own tools only ---------------------------------------------------------------------

test('install and uninstall name no cargo, node, windres or objdump, and reach no function that does', () => {
  const never = /\bcargo\b|\$Cargo\b|\bnode\b|\$Node\b|objdump|\$Objdump\b|windres|\$Windres\b|\$FenceTool\b|screen-fence|dlltool|\bgcc\b|dotnet|rustc|\$MinGw\b|\$CargoBin\b/i;
  for (const name of ADMIN()) {
    assert.ok(!BUILD_FUNCTIONS.includes(name), `install or uninstall reaches ${name}`);
    assert.ok(!/SystemProof/.test(name), `install or uninstall reaches the proof's ${name}`);
    assert.doesNotMatch(code(BODY[name]), never, name);
  }
  assert.ok(ADMIN().includes('Get-ScreenPlace'));
});

test('the only program install and uninstall start is sc.exe, by its full path in the system folder as Windows names it', () => {
  for (const name of ADMIN()) {
    const c = code(BODY[name]);
    const calls = [...c.matchAll(/(^|[\s;(=|])&\s/g)];
    if (name === 'Remove-ScreenService') {
      assert.equal(calls.length, 1, `${name}: one call by &`);
      inOrder(BODY[name], '$scProgram = $Place.ScExe', '$null = & $scProgram delete RigWakeScreen\n', '$code = $LASTEXITCODE');
      assert.equal([...c.matchAll(/\$scProgram\b/g)].length, 2, '$scProgram made once and called once');
    } else {
      assert.equal(calls.length, 0, `${name}: no call by &`);
      assert.doesNotMatch(c, /\$scProgram\b/, name);
    }
    assert.doesNotMatch(c, /Start-Process|Invoke-Item|Invoke-Expression|\biex\b|Invoke-CimMethod|Invoke-WmiMethod|Invoke-Command|Start-Job|Diagnostics\.Process|::Start\(|\bcmd\b|powershell|ShellExecute|\.Run\(|\.Exec\(/i, name);
    // No program is named outside a text ($place.Exe is a place, not a name).
    assert.deepEqual([...c.matchAll(/(?<![$\w.-])[\w-]+\.exe\b/gi)].map((m) => m[0]), [], name);
  }
  const place = fn('Get-ScreenPlace');
  inOrder(place, "$system32 = [Environment]::GetFolderPath('System')", "$scExe = Join-Path $system32 'sc.exe'", 'ScExe        = $scExe');
  // sc.exe only ever deletes RigWake's two services, the proof's and this one.
  const deletes = [...code(SCRIPT).matchAll(/& \$sc\w* (\w+) (\w+)/g)].map((m) => `${m[1]} ${m[2]}`);
  assert.deepEqual(deletes.sort(), ['delete RigWakeScreen', 'delete RigWakeScreenProof']);
  assert.equal([...SCRIPT.matchAll(/'sc\.exe'/g)].length, 2, "'sc.exe' twice, each joined to the system folder");
  assert.doesNotMatch(code(SCRIPT), /sc\.exe|\$sc\w* (create|config|failure|failureflag|sdset|privs)/i);
});

test('install and uninstall use only PowerShell commands of their own list, and their own functions', () => {
  const allowed = new Set(['Write-Host', 'New-Object', 'Join-Path', 'Test-Path', 'Where-Object', 'ForEach-Object', 'Select-Object', 'New-Item', 'Get-ChildItem',
    'Copy-Item', 'Remove-Item', 'Get-FileHash', 'Get-Service', 'Stop-Service', 'Start-Service', 'New-Service', 'Get-CimInstance', 'Get-Date',
    'Start-Sleep', 'Out-Null', 'Stop-Process', 'Import-Module', 'ConvertFrom-Json', 'Get-NetFirewallRule', 'New-NetFirewallRule', 'Remove-NetFirewallRule',
    'Get-NetFirewallPortFilter', 'Get-NetFirewallAddressFilter', 'Get-NetFirewallApplicationFilter', 'Get-NetConnectionProfile',
    'Get-NetFirewallProfile', 'Get-NetRoute', 'Get-NetIPInterface', 'Get-NetIPAddress', ...FUNCS]);
  for (const name of ADMIN()) {
    for (const m of code(BODY[name]).matchAll(/\b[A-Z][a-z]+-[A-Z][A-Za-z]+\b/g)) assert.ok(allowed.has(m[0]), `${name} uses ${m[0]}`);
  }
  // The four Windows modules they need beyond PowerShell's own are taken by their full path in
  // Windows' system folder, never found by name in a folder normal programs can write. NetTCPIP
  // reads the home address (stage 3).
  const modules = fn('Import-ScreenModules');
  inOrder(modules, "foreach ($name in 'CimCmdlets', 'NetSecurity', 'NetConnection', 'NetTCPIP') {", "$path = Join-Path $Place.System32 ('WindowsPowerShell\\v1.0\\Modules\\' + $name + '\\' + $name + '.psd1')",
    'Test-Path -LiteralPath $path -PathType Leaf', 'Exit-Screen 2', 'Import-Module -Name $path -Force');
  for (const body of [INSTALL(), UNINSTALL(), PORT(), NEWPORT()]) inOrder(body, 'Assert-ScreenHost', '$place = Get-ScreenPlace', 'Import-ScreenModules $place');
});

test('no Invoke-Expression, no download and no encoded command anywhere in the script', () => {
  const c = code(SCRIPT);
  assert.doesNotMatch(c, /Invoke-Expression|\biex\b|Invoke-WebRequest|Invoke-RestMethod|\biwr\b|\birm\b|WebClient|DownloadFile|DownloadString|Start-BitsTransfer|bitsadmin|certutil|EncodedCommand|FromBase64String|\[ScriptBlock\]::Create|Add-Type|-ComObject (?!WScript\.Shell\b)/i);
  assert.doesNotMatch(PS1, /\s-(enc|en|e|ec)\s/i);
  // The file is ASCII: Windows PowerShell 5.1 reads a file with no byte order mark in the PC's own
  // code page, so any other byte would change its meaning.
  assert.ok([...RAW].every((byte) => byte < 128), 'screen.ps1 is ASCII only');
});

// ---- Places ----------------------------------------------------------------------------------------

test('every folder is asked of Windows, none of the environment', () => {
  const place = fn('Get-ScreenPlace');
  inOrder(place, "$programFiles = [Environment]::GetFolderPath('ProgramFiles')", "$programData = [Environment]::GetFolderPath('CommonApplicationData')",
    "$programs = [Environment]::GetFolderPath('CommonPrograms')", "$local = [Environment]::GetFolderPath('LocalApplicationData')",
    "$system32 = [Environment]::GetFolderPath('System')", 'foreach ($root in $programFiles, $programData, $programs, $local, $system32) {',
    '[System.IO.Path]::IsPathRooted($root)', 'Exit-Screen 3',
    "$parent = Join-Path $programFiles 'RigWake'", "$folder = Join-Path $parent 'Screen'", "$exe = Join-Path $folder 'rigwake-screen.exe'",
    "$dataParent = Join-Path $programData 'RigWake'", "$data = Join-Path $dataParent 'Screen'", "$log = Join-Path $data 'log'",
    "$oldData = Join-Path $local 'RigWake'", "$oldFolder = Join-Path $oldData 'Screen'", 'return [pscustomobject]@{');
  for (const name of ADMIN()) {
    const c = code(BODY[name]);
    assert.doesNotMatch(c, /\$env:|\benv:|GetEnvironmentVariable|ExpandEnvironmentVariables|\$HOME\b|\$PSHOME\b|\$PSScriptRoot\b|SystemDirectory|GetTempPath/i, name);
    assert.doesNotMatch(c, /\$(Repo|Crate|DevDir|DevProgram|InstalledDir|InstallDir|InstallExe|ProofDir|ProofOut|ProofProgram|LinkFlags|VersionFile|VersionObject)\b/, `${name} names no folder of the repo`);
  }
  // The repo is read in two places only: the build's hash line and the built program.
  const all = ADMIN().map((name) => code(BODY[name])).join('\n');
  assert.equal([...all.matchAll(/\$Out\b/g)].length, 1);
  assert.match(fn('Read-ScreenHash'), /\$hashFile = Join-Path \$Out 'hashes\.txt'\n/);
  assert.equal([...all.matchAll(/\$InstalledProgram\b/g)].length, 3, 'tested, its version read, and copied');
  assert.match(fn('Read-ScreenHash'), /if \(-not \(Test-Path -LiteralPath \$InstalledProgram -PathType Leaf\)\) \{ Exit-Screen 3 \$build \}/);
  assert.match(fn('Read-ScreenHash'), /if \(\$lines\.Count -ne 1 -or \$lines\[0\] -cnotmatch '\^\(\[0-9a-f\]\{64\}\)  \(rigwake-screen\\\.exe\)\$'\) \{ Exit-Screen 3 \$build \}/);
});

test('a link or a file in a folder\'s place stops all, and no link is ever gone through', () => {
  const kind = fn('Get-ScreenKind');
  inOrder(kind, '[System.IO.File]::GetAttributes($Path)', 'catch [System.IO.FileNotFoundException], [System.IO.DirectoryNotFoundException]',
    "return 'none'", '[System.IO.FileAttributes]::ReparsePoint', "return 'link'", '[System.IO.FileAttributes]::Directory', "return 'folder'", "return 'file'");
  const body = INSTALL();
  inOrder(body, 'foreach ($root in $place.ProgramFiles, $place.ProgramData, $place.Programs, $place.System32) {',
    "if ((Get-ScreenKind $root) -ne 'folder') { Exit-Screen 3",
    'foreach ($path in $place.Parent, $place.Folder, $place.DataParent, $place.Data, $place.Log) {',
    "if ($kind -eq 'link' -or $kind -eq 'file') { Exit-Screen 3", 'Stop-ScreenOld');
  // The copy's target, the account file and the Start menu entry are nothing yet or a plain file.
  inOrder(body, '$kind = Get-ScreenKind $place.Exe', "if ($kind -ne 'none' -and $kind -ne 'file') { Stop-ScreenStep $state 4", 'Copy-Item');
  inOrder(body, '$kind = Get-ScreenKind $place.AccountFile', "if ($kind -ne 'none' -and $kind -ne 'file') { Stop-ScreenStep $state 5", 'WriteAllText');
  inOrder(fn('Set-ScreenStartEntry'), '$kind = Get-ScreenKind $Place.StartEntry', "if ($kind -ne 'none' -and $kind -ne 'file') { throw", 'CreateShortcut');
  // No removal goes through a folder's contents, and every deletion is of a plain file or an
  // empty folder that was looked at first.
  for (const name of ADMIN()) {
    const c = code(BODY[name]);
    assert.doesNotMatch(c, /-Recurse|Delete\([^)]*\$true\)|DeleteSubKeyTree|RemoveDirectory|rmdir|\brd\b/, name);
    for (const m of c.matchAll(/Remove-Item -LiteralPath (\S+)/g)) {
      assert.ok(['$place.Exe', '$entry.FullName', '$place.StartEntry', '$Place.OldExe', '$path'].includes(m[1]), `${name}: Remove-Item ${m[1]}`);
    }
  }
  for (const m of code(fn('Remove-ScreenOld')).matchAll(/Remove-Item -LiteralPath \$path/g)) assert.ok(m);
  inOrder(fn('Remove-ScreenProgram'), '$parentKind = Get-ScreenKind $Place.Parent', "if ($parentKind -ne 'folder')", "return 'left'",
    '$folderKind = Get-ScreenKind $Place.Folder', "if ($folderKind -eq 'link' -or $folderKind -eq 'file')", "return 'left'",
    "$_.Name -eq 'rigwake-screen.exe' -and (Get-ScreenKind $_.FullName) -eq 'file'", 'if ($odd.Count -gt 0)', "return 'left'",
    'foreach ($entry in $entries) { Remove-Item -LiteralPath $entry.FullName -Force }', '[System.IO.Directory]::Delete($Place.Folder, $false)',
    '@(Get-ChildItem -LiteralPath $Place.Parent -Force).Count -eq 0', '[System.IO.Directory]::Delete($Place.Parent, $false)');
});

// ---- The data folders -------------------------------------------------------------------------------

test('each data folder is made closed in one call with its owner and list, and read back; no folder\'s owner or list is ever changed', () => {
  assert.match(PS1, /\n\$ScreenDataList = 'O:BAG:SYD:PAI\(A;OICI;FA;;;SY\)\(A;OICI;FA;;;BA\)'\n/);
  assert.match(PS1, /\n\$ScreenLogList = 'O:BAG:SYD:PAI\(A;OICI;FA;;;SY\)\(A;OICI;FA;;;BA\)\(A;OICI;0x1200a9;;;BU\)'\n/);
  const folders = fn('Get-ScreenDataFolders');
  inOrder(folders, 'Path = $Place.DataParent; List = $ScreenDataList; Users = $false', 'Path = $Place.Data; List = $ScreenDataList; Users = $false',
    'Path = $Place.Log; List = $ScreenLogList; Users = $true');
  const make = fn('New-ScreenFolder');
  inOrder(make, '$security = New-Object System.Security.AccessControl.DirectorySecurity', '$security.SetSecurityDescriptorSddlForm($List)',
    '[void][System.IO.Directory]::CreateDirectory($Path, $security)');
  assert.equal(code(make).split('\n').filter((l) => l.trim() !== '').length, 4, 'param, the list, the call: nothing else');
  inOrder(INSTALL(), 'foreach ($folder in Get-ScreenDataFolders $place) {', '$word = Test-ScreenFolder $folder.Path $folder.Users', "if ($word -eq 'missing') {",
    'New-ScreenFolder $folder.Path $folder.List', '$word = Test-ScreenFolder $folder.Path $folder.Users', "if ($word -ne 'ok') { Stop-ScreenStep $state 5",
    "} elseif ($word -ne 'ok') {", 'Stop-ScreenStep $state 5');
  assert.equal([...code(INSTALL()).matchAll(/New-ScreenFolder/g)].length, 1);
  // Nothing anywhere in the script sets an owner or a list on a file or folder that is there.
  assert.doesNotMatch(code(SCRIPT), /SetAccessControl|Set-Acl|icacls|takeown|cacls|SetOwner|AddAccessRule|SetAccessRule|RemoveAccessRule|SetAccessRuleProtection|PurgeAccessRules|ResetAccessRule|SetSecurityInfo/i);
  assert.equal([...code(SCRIPT).matchAll(/SetSecurityDescriptorSddlForm/g)].length, 1, 'only on the new folder\'s own security, before it is made');
});

test('a folder that is there is taken only if it passes the core\'s judgement: owner, protected list, exactly its entries, no link', () => {
  const judge = fn('Test-ScreenFolder');
  inOrder(judge, '$kind = Get-ScreenKind $Path', "if ($kind -eq 'link' -or $kind -eq 'file') { return $kind }", "if ($kind -ne 'folder') { return 'missing' }",
    "[System.IO.Directory]::GetAccessControl($Path, [System.Security.AccessControl.AccessControlSections]'Owner, Access')",
    '$security.GetOwner([System.Security.Principal.SecurityIdentifier])', '$security.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])',
    '$security.AreAccessRulesProtected', "return 'unread'",
    "@('S-1-5-32-544', 'S-1-5-18') -notcontains $owner.Value) { return 'owner' }", "if (-not $protected) { return 'list' }",
    "$wanted = @{ 'S-1-5-18' = 0x1F01FF; 'S-1-5-32-544' = 0x1F01FF }", "if ($Users) { $wanted['S-1-5-32-545'] = 0x1200A9 }",
    "if ($rules.Count -ne $wanted.Count) { return 'list' }", 'foreach ($rule in $rules) {',
    "\"$($rule.AccessControlType)\" -ne 'Allow'", '$rule.IsInherited', '$rule.InheritanceFlags -ne $both',
    '$rule.PropagationFlags -ne [System.Security.AccessControl.PropagationFlags]::None', '-not $wanted.ContainsKey($who)', '$seen.ContainsKey($who)',
    '[int]$rule.FileSystemRights -ne $wanted[$who]', "return 'list'", "return 'ok'");
  assert.match(judge, /\$both = \[System\.Security\.AccessControl\.InheritanceFlags\]'ContainerInherit, ObjectInherit'/);
  // It only reads.
  assert.doesNotMatch(code(judge), /Set|New-|Remove|Create|Delete|Write/);
  // install judges every data folder before it changes anything, and stops on a failure.
  inOrder(INSTALL(), 'foreach ($folder in Get-ScreenDataFolders $place) {', '$word = Test-ScreenFolder $folder.Path $folder.Users',
    "if ($word -ne 'ok' -and $word -ne 'missing') { Exit-Screen 3", 'Stop-ScreenOld');
});

test('the first install wants the data folder empty, but for what a stopped install of its own left', () => {
  inOrder(INSTALL(), '$service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue', '$first = -not $service',
    'if ($first -and -not (Test-ScreenDataEmpty $place)) { Exit-Screen 3', 'Stop-ScreenOld');
  const empty = fn('Test-ScreenDataEmpty');
  inOrder(empty, "if ((Get-ScreenKind $Place.Data) -ne 'folder') { return $true }", 'foreach ($entry in @(Get-ChildItem -LiteralPath $Place.Data -Force)) {',
    "if ($entry.Name -eq 'screen-account.txt' -and $kind -eq 'file') { continue }", "if ($entry.Name -eq 'screen-port.json' -and $kind -eq 'file') { continue }",
    "if ($entry.Name -eq 'log' -and $kind -eq 'folder') { continue }",
    'return $false', 'foreach ($entry in @(Get-ChildItem -LiteralPath $Place.Log -Force)) {',
    "if (-not ($ScreenLogs -contains $entry.Name -and (Get-ScreenKind $entry.FullName) -eq 'file')) { return $false }", 'return $true');
  assert.match(PS1, /\n\$ScreenLogs = @\('service\.log', 'screen\.log'\)\n/);
});

test('screen-account.txt: one line, the id of the administrator\'s own token, in the data folder, printed nowhere', () => {
  const body = INSTALL();
  inOrder(body, '$mine = [Security.Principal.WindowsIdentity]::GetCurrent().User', '$who = Test-ScreenAccount $mine',
    "if ($who -eq 'none') { Exit-Screen 3", "if ($who -ne 'same') { Exit-Screen 3", 'Stop-ScreenOld',
    "[System.IO.File]::WriteAllText($place.AccountFile, $mine.Value + \"`r`n\", (New-Object System.Text.UTF8Encoding($false)))");
  assert.equal([...code(body).matchAll(/\$mine\b/g)].length, 3, 'made, compared, written: nothing else');
  assert.match(fn('Get-ScreenPlace'), /AccountFile\s+= \$accountFile\n/);
  assert.match(fn('Get-ScreenPlace'), /\$accountFile = Join-Path \$data 'screen-account\.txt'\n/);
  // The account at the PC's screen: Windows' record of the console's user, turned into an id by
  // .NET and compared with this window's own. Only a fixed word comes back.
  const account = fn('Test-ScreenAccount');
  inOrder(account, '$atScreen = (Get-CimInstance -ClassName Win32_ComputerSystem).UserName', "if (-not $atScreen) { return 'none' }",
    '$id = (New-Object System.Security.Principal.NTAccount($atScreen)).Translate([System.Security.Principal.SecurityIdentifier])',
    "return 'unread'", "if ($id.Equals($Mine)) { return 'same' }", "return 'other'");
  for (const m of code(account).matchAll(/return (\S+)/g)) assert.match(m[1], /^''$/, 'a fixed word');
  assert.doesNotMatch(account, /Write-|Exit-Screen/);
  for (const name of FUNCS) if (name !== 'Test-ScreenAccount') assert.doesNotMatch(code(BODY[name]), /UserName|Win32_ComputerSystem|\$atScreen/, name);
});

test('no name of an account, a network or a device, and no id, is printed', () => {
  for (const name of ADMIN()) {
    const c = code(BODY[name]);
    assert.doesNotMatch(c, /Write-Output|Out-Host|Out-String|Format-\w+|Write-Information|Write-Verbose/, name);
    for (const text of quoted(BODY[name])) {
      assert.doesNotMatch(text, /\$mine\b|\$who\b|\$id\b|\$atScreen\b|UserName|\$value\b|Old(Exe|Folder|Data)\b|\$local\b|InterfaceAlias|InterfaceIndex|\.Name\b(?! -replace)|Sid\b|\.User\b|ComputerName|MachineName|IPAddress|\$env/, `${name}: "${text}"`);
    }
  }
  // The network: its kind only, never its name.
  const net = fn('Show-ScreenNetwork');
  assert.match(net, /\$kinds = @\(Get-NetConnectionProfile \| ForEach-Object \{ "\$\(\$_\.NetworkCategory\)" \} \| Select-Object -Unique\)/);
  assert.doesNotMatch(net, /\.Name\b|InterfaceAlias|InterfaceIndex|IPv4|IPv6/);
  // The old install's place holds the account's folder: no line names it, and no Windows reason
  // about it is shown.
  for (const text of quoted(fn('Remove-ScreenOld'))) assert.doesNotMatch(text, /\$(?!name\b)/, text);
  assert.doesNotMatch(fn('Remove-ScreenOld'), /Exception/);
  inOrder(INSTALL(), 'Remove-ScreenOld $place', '} catch {', "$left += 'The old RigWake Screen could not be removed in full. Run install again to finish it.'");
});

// ---- The program in Program Files --------------------------------------------------------------------

test('the hash is of the copy inside Program Files, and a difference removes the copy', () => {
  const body = INSTALL();
  inOrder(body, '$expected = Read-ScreenHash', 'Copy-Item -LiteralPath $InstalledProgram -Destination $place.Exe -Force',
    '$differs = (Get-FileHash -LiteralPath $place.Exe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected');
  const hashes = [...code(body).matchAll(/Get-FileHash -LiteralPath (\S+)/g)].map((m) => m[1]);
  assert.deepEqual(hashes, ['$place.Exe']);
  assert.equal([...code(body).matchAll(/Copy-Item/g)].length, 1);
  inOrder(body, 'if ($differs) {', 'Remove-Item -LiteralPath $place.Exe -Force', 'Stop-ScreenStep $state 4', 'New-ScreenFolder');
  inOrder(body, '} catch {', '$reason = $_.Exception.Message', 'Remove-Item -LiteralPath $place.Exe -Force', 'Stop-ScreenStep $state 4', '"Windows said: $reason"',
    "'If Windows Security showed an alert, tell Claude and do nothing else.'");
  // The program goes to RigWake\Screen in Program Files and nowhere else.
  for (const name of ADMIN()) {
    for (const m of code(BODY[name]).matchAll(/Copy-Item -LiteralPath (\S+) -Destination (\S+)/g)) assert.deepEqual([m[1], m[2]], ['$InstalledProgram', '$place.Exe'], name);
    for (const m of code(BODY[name]).matchAll(/New-Item -ItemType Directory -Path (\S+)/g)) assert.equal(m[1], '$path', name);
  }
  inOrder(body, 'foreach ($path in $place.Parent, $place.Folder) {', "if ((Get-ScreenKind $path) -eq 'none') { New-Item -ItemType Directory -Path $path | Out-Null }",
    "if ((Get-ScreenKind $path) -ne 'folder') { Stop-ScreenStep $state 4");
});

// ---- The firewall rule, the service, the Start menu and the installed apps entry ----------------------

test('the firewall rule is for the private profile and the new path, and the two old scripts are gone', () => {
  const set = fn('Set-ScreenRule');
  assert.match(set, /New-NetFirewallRule -Name \$ScreenRule -DisplayName 'RigWake Screen' -Description '[^']+' -Direction Inbound -Action Allow -Protocol UDP -Program \$Place\.Exe -RemoteAddress LocalSubnet -Profile Private \| Out-Null/);
  inOrder(set, 'if (Test-ScreenRule $Place) {', '} else {', 'Remove-NetFirewallRule -Name $ScreenRule', 'New-NetFirewallRule', 'if (-not (Test-ScreenRule $Place)) { return $false }');
  const check = fn('Test-ScreenRule');
  for (const needle of ["\"$($rule[0].Direction)\" -eq 'Inbound'", "\"$($rule[0].Action)\" -eq 'Allow'", "\"$($rule[0].Enabled)\" -eq 'True'",
    "\"$($rule[0].Profile)\" -eq 'Private'", "\"$($ports.Protocol)\" -eq 'UDP'", "(@($ports.LocalPort) -join ',') -eq 'Any'",
    "(@($ports.RemotePort) -join ',') -eq 'Any'", "(@($addresses.RemoteAddress) -join ',') -eq 'LocalSubnet'",
    '[string]::Equals("$($program.Program)", $Place.Exe, [StringComparison]::OrdinalIgnoreCase)']) assert.ok(check.includes(needle), needle);
  assert.match(PS1, /\n\$ScreenRule = 'RigWakeScreen'\n/);
  assert.doesNotMatch(code(SCRIPT), /-Profile (Any|Public|Domain)/);
  // The check for other rules of the program takes both of RigWake's names (stage 3).
  assert.match(PS1, /\n\$ScreenRules = @\(\$ScreenRule, \$ScreenAwayRule\)\n/);
  assert.match(set, /\$others = @\(\$filters \| Get-NetFirewallRule \| Where-Object \{ \$ScreenRules -notcontains \$_\.Name \}\)/);
  assert.doesNotMatch(set, /\$_\.Name -ne \$ScreenRule/);
  inOrder(INSTALL(), 'if (-not (Set-ScreenRule $place)) { Stop-ScreenStep $state 6', 'Show-ScreenNetwork', 'New-Service');
  assert.ok(!existsSync(new URL('../../wake/scripts/allow-screen.ps1', import.meta.url)), 'allow-screen.ps1 is folded into install');
  assert.ok(!existsSync(new URL('../../wake/scripts/remove-screen.ps1', import.meta.url)), 'remove-screen.ps1 is folded into uninstall');
  assert.doesNotMatch(PS1, /allow-screen|remove-screen/);
});

test('the service: its name, its shown name, automatic start, the quoted path with --service and the design\'s description word for word', () => {
  const said = DESIGN.match(/Its description says what it is: "([^"]+)"/);
  assert.ok(said, 'the design gives the description');
  assert.ok(PS1.includes(`\n$ScreenDescription = '${said[1].replace(/'/g, "''")}'\n`), 'the description is the design\'s');
  assert.match(DESIGN, /\*\*Name\*\* `RigWakeScreen`, shown as "RigWake Screen"/);
  assert.match(PS1, /\n\$ScreenService = 'RigWakeScreen'\n/);
  assert.match(INSTALL(), /New-Service -Name \$ScreenService -DisplayName 'RigWake Screen' -BinaryPathName \$place\.Binary -StartupType Automatic -Description \$ScreenDescription \| Out-Null/);
  assert.match(fn('Get-ScreenPlace'), /\n\s+Binary\s+= '"' \+ \$exe \+ '" --service'\n/);
  const check = fn('Test-ScreenService');
  assert.match(check, /Get-CimInstance -ClassName Win32_Service -Filter "Name = '\$ScreenService'"/);
  for (const needle of ['$found[0].PathName -eq $Place.Binary', "$found[0].StartMode -eq 'Auto'", "$found[0].StartName -eq 'LocalSystem'"]) assert.ok(check.includes(needle), needle);
  // A service that is there must be this one; it is made once and started once; no recovery actions.
  inOrder(INSTALL(), 'if ($service -and -not (Test-ScreenService $place)) { Exit-Screen 3', 'Stop-ScreenOld', 'if (-not $service) {', 'New-Service',
    'if (-not (Test-ScreenService $place)) { Stop-ScreenStep $state 6', 'Start-Service -Name $ScreenService -ErrorAction Stop');
  const all = ADMIN().map((name) => code(BODY[name])).join('\n');
  assert.equal([...all.matchAll(/New-Service/g)].length, 1);
  assert.equal([...all.matchAll(/Start-Service/g)].length, 1);
  assert.doesNotMatch(code(SCRIPT), /Set-Service|failure|RecoveryOptions|-Credential/i);
});

test('the Start menu entry runs the installed file with --wake, from the Start menu for all users', () => {
  assert.match(fn('Get-ScreenPlace'), /\$startEntry = Join-Path \$programs 'RigWake Screen\.lnk'\n/);
  const entry = fn('Set-ScreenStartEntry');
  inOrder(entry, '$shell = New-Object -ComObject WScript.Shell', '$entry = $shell.CreateShortcut($Place.StartEntry)', '$entry.TargetPath = $Place.Exe',
    "$entry.Arguments = '--wake'", '$entry.WorkingDirectory = $Place.System32', '$entry.Description = ', '$entry.Save()');
  inOrder(UNINSTALL(), '$kind = Get-ScreenKind $place.StartEntry', "if ($kind -eq 'file') {", 'Remove-Item -LiteralPath $place.StartEntry -Force');
});

test('the installed apps entry: the name, the version, the publisher RigWake, the folder, NoModify, NoRepair and NoRemove', () => {
  assert.match(PS1, /\n\$ScreenAppsKey = 'SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RigWakeScreen'\n/);
  const set = fn('Set-ScreenAppsEntry');
  inOrder(set, '$version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($Place.Exe).ProductVersion',
    '[Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)',
    '$key = $machine.CreateSubKey($ScreenAppsKey)', "$key.SetValue('DisplayName', 'RigWake Screen', [Microsoft.Win32.RegistryValueKind]::String)",
    "$key.SetValue('DisplayVersion', \"$version\", [Microsoft.Win32.RegistryValueKind]::String)",
    "$key.SetValue('Publisher', 'RigWake', [Microsoft.Win32.RegistryValueKind]::String)",
    "$key.SetValue('InstallLocation', $Place.Folder, [Microsoft.Win32.RegistryValueKind]::String)",
    "foreach ($name in 'NoModify', 'NoRepair', 'NoRemove') { $key.SetValue($name, 1, [Microsoft.Win32.RegistryValueKind]::DWord) }");
  assert.doesNotMatch(code(set), /UninstallString|ModifyPath|QuietUninstall/);
  inOrder(fn('Remove-ScreenAppsEntry'), '$key = $machine.OpenSubKey($ScreenAppsKey)', '$machine.DeleteSubKey($ScreenAppsKey, $false)');
});

// ---- Stop 4: the order, and the way back --------------------------------------------------------------

test("install's steps in the design's order, but for Stop 4: the old helper stopped first and removed last, only after core_start says ok", () => {
  inOrder(INSTALL(),
    'Read-ScreenHash', 'Test-ScreenAccount', 'Get-ScreenKind', 'Test-ScreenFolder', 'Test-ScreenService', 'Test-ScreenDataEmpty',
    '$state = [pscustomobject]@{', 'try {',
    // Stop 4: the old helper stopped first.
    'if (-not (Stop-ScreenOld $place $state)) { Stop-ScreenStep $state 4',
    // 1. The service stopped if it is there.
    'if ($service) {', 'Wait-ScreenStopped $place',
    // 2. and 3. The copy, and its hash inside Program Files.
    'Copy-Item', 'Get-FileHash',
    // 4. The data folders and the account file.
    'New-ScreenFolder', 'WriteAllText($place.AccountFile',
    // 6. The firewall rule. 7. The service, made and started.
    'Set-ScreenRule $place', 'New-Service', 'Start-Service',
    // Stop 4: the wait for core_start.
    '$core = Wait-ScreenCore $place $from', 'if (-not $core.Ok) { Stop-ScreenStep $state 7 (Get-ScreenCoreText $core $refused) }',
    '} catch {', 'if ($state.Code -ne 0) {', 'Undo-ScreenInstall $place $state', 'exit $state.Code',
    // Only then: the Start menu, the installed apps entry, and last the old install (5).
    'Set-ScreenStartEntry $place', 'Set-ScreenAppsEntry $place', 'Remove-ScreenOld $place',
    // 8. The last line the first time.
    "if ($first) { Write-Host ('Now pair the phone once more: RigWake Setup, Pair screen' + [char]0x2026) }",
    // Stage 3: then the port and the address for the router.
    'Show-ScreenAwayPort $port $found.Address $note');
  // The pairing line is the design's, and the router's lines come last of all.
  const lines = code(INSTALL()).split('\n').map((l) => l.trim()).filter((l) => l !== '');
  assert.equal(lines[lines.length - 3], "if ($first) { Write-Host ('' + [char]0x2026) }");
  assert.equal(lines[lines.length - 2], 'Show-ScreenAwayPort $port $found.Address $note');
  assert.equal(lines[lines.length - 1], 'if ($left.Count -gt 0) { exit 8 }');
  assert.ok(DESIGN.includes('"Now pair the phone once more: RigWake Setup, Pair screen…"'));
  // Nothing inside the steps' try ends the script: each stop goes through the one catch, so what
  // this run made is undone first.
  const steps = INSTALL().slice(INSTALL().indexOf('    try {\n'), INSTALL().indexOf('\n    } catch {\n'));
  assert.doesNotMatch(code(steps), /Exit-Screen|\bexit\b|\breturn\b/);
  inOrder(fn('Stop-ScreenStep'), '$State.Code = $Code', '$State.Text = $Text', 'throw');
  inOrder(INSTALL(), '} catch {', 'if ($state.Code -eq 0) { $state.Code = 9;', '"Windows said: $($_.Exception.Message)"');
});

test('the wait: 20 s at most for service.log\'s core_start with ok yes, read without blocking the service', () => {
  const wait = fn('Wait-ScreenCore');
  inOrder(wait, '$log = [pscustomobject]@{ Path = $Place.ServiceLog; At = $From; Rest = \'\' }', '$until = (Get-Date).AddSeconds(20)', 'Read-ScreenLog $log',
    '$entry = $line | ConvertFrom-Json', "$entry.event -ne 'core_start'", 'if (($entry.ok -is [bool]) -and $entry.ok) {',
    '$last = $entry', "$service.Status -eq 'Stopped'", '(Get-Date) -ge $until', 'Start-Sleep -Milliseconds 250', 'Ok = $true;',
    "Get-CimInstance -ClassName Win32_Service -Filter \"Name = '$ScreenService'\"", '$exit = [int]$found[0].ExitCode', '$own = [int]$found[0].ServiceSpecificExitCode',
    'return [pscustomobject]@{ Ok = $false;');
  assert.match(fn('Read-ScreenLog'), /\[System\.IO\.FileShare\]::ReadWrite -bor \[System\.IO\.FileShare\]::Delete/);
  // Only the lines the service writes after this start count: the log is read from its length before.
  inOrder(INSTALL(), '$from = [long]0', "if ((Get-ScreenKind $place.ServiceLog) -eq 'file') { $from = (New-Object System.IO.FileInfo($place.ServiceLog)).Length }",
    'Start-Service', 'Wait-ScreenCore $place $from');
  assert.match(fn('Get-ScreenPlace'), /\$serviceLog = Join-Path \$log 'service\.log'\n/);
  // What the log showed is said in plain words: the step and err of core_start, or the service's exit code.
  const text = fn('Get-ScreenCoreText');
  inOrder(text, 'if ($Core.Last) {', '"service.log says: core_start, step $($Core.Last.step), Windows error $($Core.Last.err)."', "'1314'",
    '} elseif ($Core.Stopped -and $Core.Exit -eq 1066) {', "3 { 'its check of the data folders failed' }", "4 { 'it could not open its log' }",
    "5 { 'it is not the program in Program Files as Windows names it' }",
    "6 { 'Windows would not let it lock itself down: see the narrow line in service.log' }", '"The service stopped with its own code $($Core.Own): $why."',
    '} elseif ($Core.Stopped) {', '"The service stopped with Windows\' code $($Core.Exit)."', "'service.log showed no core_start line.'");
});

test('after core_start with ok yes the log is read 5 s more: a core_end or core_down then is a start that never came, with the core\'s exit code said', () => {
  // Step 2's security review, finding 2: core_start says only that the core's process started. Its
  // own checks come after, and a core that fails them ends, which the service logs as core_end.
  const wait = fn('Wait-ScreenCore');
  inOrder(wait, '$started = $null', '$fell = $null',
    'if ($started) {', "if (($entry.event -eq 'core_end') -or ($entry.event -eq 'core_down')) { if (-not $fell) { $fell = $entry } }", 'continue',
    "$entry.event -ne 'core_start'", 'if (($entry.ok -is [bool]) -and $entry.ok) {', '$started = $entry', '$until = (Get-Date).AddSeconds(5)',
    'if ($fell) { break }', 'if ($final) { break }');
  // The ok line alone no longer returns at once: only the end of the 5 s with no fall and the
  // service still running is a start.
  assert.ok(!wait.includes('return [pscustomobject]@{ Ok = $true; Last = $entry'), 'the ok line returns no more at once');
  inOrder(wait, "if ($started -and -not $fell -and -not $stoppedNow) { return [pscustomobject]@{ Ok = $true; Last = $started; Fell = $null;",
    'return [pscustomobject]@{ Ok = $false; Last = $last; Fell = $fell;');
  // A start that fell takes Stop 4's branch, as a start that never came: exit 7, and a first install removes its service.
  inOrder(INSTALL(), '$core = Wait-ScreenCore $place $from', 'if (-not $core.Ok) { Stop-ScreenStep $state 7 (Get-ScreenCoreText $core $refused) }');
  // What it prints: the core's exit code and its word, from CoreEnd in app.rs, or the falls of core_down.
  const text = fn('Get-ScreenCoreText');
  inOrder(text, 'if ($Core.Fell) {', "if ($Core.Fell.event -eq 'core_down') {", '"service.log says: core_down: the core fell $($Core.Fell.falls) times, and the service keeps it down."',
    '$code = $Core.Fell.code', "10 { 'it does not run as the system' }", "11 { 'it is not the program in Program Files as Windows names it' }",
    "13 { 'its check of the data folders failed' }", "14 { 'it could not open screen.log' }",
    "15 { 'Windows would not let it lock itself down: see the narrow line in screen.log' }", "101 { 'it hit a fault: screen.log has a panic line' }",
    '"service.log says: core_end, the core\'s exit code $($code): $why."', '} elseif ($Core.Last) {');
  assert.ok(!/\b12 \{/.test(text), 'the installed core takes no lock, so no code 12');
  assert.match(text, /'RigWake Screen started, then stopped within 5 s\.'/);
});

test('the way back: the new service removed, the old install and its files as they were, and the old helper started by the owner, never from this window', () => {
  const undo = fn('Undo-ScreenInstall');
  inOrder(undo, 'if ($State.First) {', 'if (Get-Service -Name $ScreenService -ErrorAction SilentlyContinue) {', '$stopped = Wait-ScreenStopped $Place',
    '$word = Remove-ScreenService $Place', "'The new service RigWake Screen was removed.'", "'The old RigWake Screen and its files are as they were.'",
    'if ($State.OldStopped) { Write-Host $ScreenRestart }');
  assert.doesNotMatch(code(undo), /Remove-Item|Delete|Remove-NetFirewallRule|Remove-ScreenOld|Remove-ScreenData|Remove-ScreenProgram/);
  assert.match(PS1, /\n\$ScreenRestart = 'To start the old RigWake Screen again: press Win\+R, type %LOCALAPPDATA%\\RigWake\\Screen\\rigwake-screen\.exe and press Enter\.'\n/);
  inOrder(INSTALL(), 'if ($state.Code -ne 0) {', 'foreach ($line in $state.Text) { Write-Host $line }', 'try {', 'Undo-ScreenInstall $place $state', '} catch {', 'exit $state.Code');
  // The old helper: stopped by its own file's path, marked before it is ended, never started.
  const old = fn('Stop-ScreenOld');
  inOrder(old, '$old = @(Get-ScreenRunning $Place.OldExe)', 'if ($old.Count -eq 0) { return $true }', '$State.OldStopped = $true',
    'foreach ($process in $old) { Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue }', 'return $true', 'return $false');
  assert.doesNotMatch(code(SCRIPT), /Start-Process/);
  const running = fn('Get-ScreenRunning');
  assert.match(running, /\$filter = 'Name = ''rigwake-screen\.exe'''\n/);
  assert.match(running, /\[string\]::Equals\(\$_\.ExecutablePath, \$Path, \[StringComparison\]::OrdinalIgnoreCase\)/);
});

test('a service marked for deletion is told in plain words: before any change, at its making or its start, and after the way back', () => {
  // Full access, build step 3, Part H (the review's note 11): Windows takes such a service away
  // only at a restart, so "run this again" alone would never help.
  assert.match(PS1, /\n\$ScreenMarked = @\('The service RigWake Screen is removed, but Windows still holds it until a restart\.', 'Restart Windows, then install again\.'\)\n/);
  // The two ways to see it: Windows' own mark in the service's key, only read, and error 1072 in
  // the error Windows gave or in one inside it.
  const marked = fn('Test-ScreenMarked');
  inOrder(marked, '[Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)',
    "$key = $machine.OpenSubKey('SYSTEM\\CurrentControlSet\\Services\\' + $ScreenService)", 'if (-not $key) { return $false }', "$key.GetValue('DeleteFlag', 0)", '$key.Close()', '$machine.Close()');
  assert.doesNotMatch(code(marked), /SetValue|CreateSubKey|Delete\w*\(/);
  inOrder(fn('Test-ScreenMarkedError'), '$at = $Thrown.Exception', 'while ($at) {',
    'if (($at -is [System.ComponentModel.Win32Exception]) -and ($at.NativeErrorCode -eq 1072)) { return $true }', '$at = $at.InnerException', 'return $false');
  // Before any change: ahead of the checks that would send the owner to uninstall, which can't help.
  inOrder(INSTALL(), "if (Test-ScreenMarked) { Exit-Screen 3 ($ScreenMarked + 'Nothing was changed.') }", 'if ($service -and -not (Test-ScreenService $place)) { Exit-Screen 3',
    'if ($first -and -not (Test-ScreenDataEmpty $place))', '$state = [pscustomobject]@{', 'Stop-ScreenOld $place $state');
  // At New-Service the error goes to the one catch; at Start-Service it is passed on to it.
  inOrder(INSTALL(), 'New-Service', 'Start-Service -Name $ScreenService -ErrorAction Stop', '} catch {', 'if (Test-ScreenMarkedError $_) { throw }', '$refused = $_.Exception.Message',
    '$core = Wait-ScreenCore $place $from', '} catch {',
    'if ($state.Code -eq 0 -and (Test-ScreenMarkedError $_)) { $state.Code = 7; $state.Text = $ScreenMarked; $state.Marked = $true }',
    'if ($state.Code -eq 0) { $state.Code = 9;');
  assert.match(INSTALL(), /\$state = \[pscustomobject\]@\{[^}]*Marked = \$false[^}]*\}/);
  // The way back: nothing to take away then, and no "run this again". A new service that Windows
  // only marks is said to need the restart.
  inOrder(fn('Undo-ScreenInstall'), "if ($State.Marked) {", "Write-Host 'RigWake Screen is not running now.'", '} elseif ($State.First) {', "if ($word -eq 'gone') {",
    "'The new service RigWake Screen was removed.'", "} elseif ($word -eq 'marked') {", 'foreach ($line in $ScreenMarked) { Write-Host $line }');
});

test("the old install's removal names exactly the design's files, leaves the wake app's and comes last", () => {
  assert.match(PS1, /\n\$ScreenOldFiles = @\('screen-pairing\.bin', 'screen-bond\.bin', 'screen-control\.json'\)\n/);
  assert.match(PS1, /\n\$ScreenOldRunKey = 'Software\\Microsoft\\Windows\\CurrentVersion\\Run'\n/);
  assert.match(PS1, /\n\$ScreenOldName = 'RigWake screen'\n/);
  const old = fn('Remove-ScreenOld');
  inOrder(old, '$baseKind = Get-ScreenKind $Place.OldData', "if ($baseKind -eq 'folder') {", '$folderKind = Get-ScreenKind $Place.OldFolder',
    "if ($folderKind -eq 'folder') {", '$exeKind = Get-ScreenKind $Place.OldExe', "if ($exeKind -eq 'file') { Remove-Item -LiteralPath $Place.OldExe -Force",
    'if (@(Get-ChildItem -LiteralPath $Place.OldFolder -Force).Count -eq 0) { [System.IO.Directory]::Delete($Place.OldFolder, $false)',
    'foreach ($name in $ScreenOldFiles) {', '$path = Join-Path $Place.OldData $name', "if ($kind -eq 'file') { Remove-Item -LiteralPath $path -Force",
    '$run = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($ScreenOldRunKey, $true)',
    '$value = $run.GetValue($ScreenOldName, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)',
    "[string]::Equals([string]$value, '\"' + $Place.OldExe + '\"', [StringComparison]::OrdinalIgnoreCase)", '$run.DeleteValue($ScreenOldName)',
    'Get-NetFirewallApplicationFilter -All', '[string]::Equals($_.Program, $Place.OldExe, [StringComparison]::OrdinalIgnoreCase)',
    '$_.DisplayName -ceq $ScreenOldName', 'Remove-NetFirewallRule -Name $rule.Name', 'return $whole');
  // Every deletion of it is one of those: the old program, its folder, the three files, the Run
  // value, the old rule. Nothing is listed and deleted in the wake app's folder.
  const c = code(old);
  assert.deepEqual([...c.matchAll(/Remove-Item -LiteralPath (\S+)/g)].map((m) => m[1]), ['$Place.OldExe', '$path']);
  assert.deepEqual([...c.matchAll(/\[System\.IO\.Directory\]::Delete\((\S+), \$false\)/g)].map((m) => m[1]), ['$Place.OldFolder']);
  assert.doesNotMatch(c, /Get-ChildItem -LiteralPath \$Place\.OldData|DeleteSubKey|\$ScreenFiles\b/);
  // It is used by install alone, and after the core started.
  for (const name of FUNCS) if (name !== 'Install-Screen' && name !== 'Remove-ScreenOld') assert.doesNotMatch(code(BODY[name]), /Remove-ScreenOld/, name);
  for (const name of reach('Uninstall-Screen')) assert.doesNotMatch(code(BODY[name]), /\$Place\.Old|\$place\.Old|\$ScreenOld/, name);
});

// ---- uninstall ------------------------------------------------------------------------------------------

test('uninstall: the service, the rule, the Start menu entry, the apps entry, the program, then the data folder after its check; twice it says there is nothing to remove', () => {
  inOrder(UNINSTALL(), 'Assert-ScreenHost', '$service = Get-Service -Name $ScreenService -ErrorAction SilentlyContinue',
    'if (-not (Wait-ScreenStopped $place)) { Exit-Screen 4', 'if ($service) {', '$word = Remove-ScreenService $place', "if ($word -eq 'gone') {",
    "} elseif ($word -eq 'marked') {", 'Exit-Screen 4', 'Remove-NetFirewallRule -Name $ScreenRule', 'Remove-Item -LiteralPath $place.StartEntry -Force',
    'if (Remove-ScreenAppsEntry) {', '$word = Remove-ScreenProgram $place', '$word = Remove-ScreenData $place',
    "if (-not $removed -and -not $left) { Write-Host 'Nothing to remove: RigWake Screen is not installed.' }", 'if ($left) { Exit-Screen 3');
  // The data folder: all three folders judged first, then only RigWake's own files, then the folders.
  const data = fn('Remove-ScreenData');
  inOrder(data, 'foreach ($folder in Get-ScreenDataFolders $Place) {', '$word = Test-ScreenFolder $folder.Path $folder.Users',
    "if ($word -ne 'ok' -and $word -ne 'missing') {", "return 'left'", '$known = @($ScreenFiles) + @($ScreenFiles | ForEach-Object { $_ + \'.tmp\' })',
    "$known -contains $_.Name -and (Get-ScreenKind $_.FullName) -eq 'file'", "$ScreenLogs -contains $_.Name -and (Get-ScreenKind $_.FullName) -eq 'file'",
    'if ($odd.Count -gt 0) {', "return 'left'",
    'foreach ($entry in $logEntries) { Remove-Item -LiteralPath $entry.FullName -Force }', '[System.IO.Directory]::Delete($Place.Log, $false)',
    'foreach ($entry in $dataEntries) { Remove-Item -LiteralPath $entry.FullName -Force }', '[System.IO.Directory]::Delete($Place.Data, $false)',
    '@(Get-ChildItem -LiteralPath $Place.DataParent -Force).Count -eq 0', '[System.IO.Directory]::Delete($Place.DataParent, $false)');
  const first = data.indexOf('Test-ScreenFolder');
  for (const needle of ['Remove-Item', 'Delete(']) assert.ok(data.indexOf(needle) > first, `${needle} only after the check`);
  // Stage 3's three files join them: the port's, written by install and newport, and away's two,
  // written by the core. The Timer's file, the core's too, is the last.
  assert.match(PS1, /\n\$ScreenFiles = @\('screen-pairing\.bin', 'screen-bond\.bin', 'screen-control\.json', 'screen-counts\.json', 'screen-state\.json', 'screen-account\.txt', 'screen-port\.json', 'screen-away\.json', 'screen-awaycode\.bin', 'screen-timer\.json'\)\n/);
  // The service: stopped, its programs ended, deleted, then checked gone or marked for deletion.
  inOrder(fn('Remove-ScreenService'), '$null = & $scProgram delete RigWakeScreen', '$code = $LASTEXITCODE', 'Get-Service -Name $ScreenService',
    "return 'gone'", 'if ($code -eq 0 -or $code -eq 1072) { return \'marked\' }');
  const wait = fn('Wait-ScreenStopped');
  inOrder(wait, '$until = (Get-Date).AddSeconds(30)', 'Stop-Service -Name $ScreenService -NoWait -ErrorAction Stop',
    '$running = @(Get-ScreenRunning $Place.Exe)', 'if ($stopped -and $running.Count -eq 0) { return $true }',
    'foreach ($process in $running) { Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue }', 'return $false');
});

// ---- The help ---------------------------------------------------------------------------------------------

test("the script's help, its ValidateSet and its examples name build, install, uninstall, check, capturecheck, port and newport", () => {
  assert.match(PS1, /\[ValidateSet\('libraries', 'build', 'test', 'selfcheck', 'dev', 'layout', 'record', 'check', 'capturecheck', 'admincheck', 'install', 'uninstall', 'port', 'newport', 'ntfycheck', 'fence', 'systemproof'\)\]\[string\]\$Action/);
  const section = (name) => {
    const at = HELP.indexOf(`\n    ${name} `);
    assert.ok(at >= 0, `the help names ${name}`);
    const next = HELP.slice(at + 1).search(/\n {4}\S/);
    return HELP.slice(at, next < 0 ? undefined : at + 1 + next).replace(/\s+/g, ' ');
  };
  assert.match(section('build'), /normal window/);
  assert.match(section('build'), /windres/);
  assert.match(section('build'), /hashes\.txt/);
  assert.match(section('install'), /owner/);
  assert.match(section('install'), /administrator's window/);
  assert.match(section('install'), /Windows PowerShell 5\.1/);
  assert.match(section('install'), /Claude never runs it/);
  assert.match(section('install'), /20 s/);
  assert.match(section('uninstall'), /owner/);
  assert.match(section('uninstall'), /administrator's window/);
  assert.match(section('uninstall'), /nothing to remove/);
  assert.match(section('check'), /normal window/);
  assert.match(section('check'), /Program Files/);
  assert.match(section('capturecheck'), /capture check/);
  assert.match(HELP, /\n {2}wake\\tools\\screen\.ps1 build\n/);
  assert.match(HELP, /\n {2}powershell -NoProfile -ExecutionPolicy Bypass -File wake\\tools\\screen\.ps1 install +\(the owner, administrator's window\)\n/);
  assert.match(HELP, /\n {2}powershell -NoProfile -ExecutionPolicy Bypass -File wake\\tools\\screen\.ps1 uninstall +\(the owner, administrator's window\)\n/);
  assert.match(HELP, /\n {2}wake\\tools\\screen\.ps1 check +\(the owner, normal window\)\n/);
  assert.doesNotMatch(HELP, /%LOCALAPPDATA%\\RigWake\\Screen and/);
  // Stage 3: the port in install and uninstall, and the two commands of their own.
  assert.match(section('install'), /port/);
  assert.match(section('install'), /RigWakeScreenAway/);
  assert.match(section('install'), /screen-port\.json/);
  assert.match(section('uninstall'), /router/);
  assert.match(section('port'), /administrator's window/);
  assert.match(section('port'), /changes nothing/);
  assert.match(section('newport'), /administrator's window/);
  assert.match(section('newport'), /router/);
  assert.match(section('newport'), /Claude never runs it/);
  assert.match(HELP, /\n {2}powershell -NoProfile -ExecutionPolicy Bypass -File wake\\tools\\screen\.ps1 port +\(the owner, administrator's window\)\n/);
  assert.match(HELP, /\n {2}powershell -NoProfile -ExecutionPolicy Bypass -File wake\\tools\\screen\.ps1 newport +\(the owner, administrator's window\)\n/);
});

// ---- Stage 3: the port, its file, the second rule, port and newport -----------------------------------

test('install takes only version 0.7.0: read from the built file\'s details, never run, before any change', () => {
  assert.match(PS1, /\n\$ScreenVersion = '0\.7\.0'\n/);
  const hash = fn('Read-ScreenHash');
  inOrder(hash, 'if (-not (Test-Path -LiteralPath $InstalledProgram -PathType Leaf)) { Exit-Screen 3 $build }',
    '$version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($InstalledProgram).ProductVersion',
    'if ("$version" -cne $ScreenVersion) { Exit-Screen 3', 'return $expected');
  assert.doesNotMatch(code(hash), /&|Start-Process|Invoke-/);
});

test("the install's version is the helper's own: $ScreenVersion equals wake/screen/Cargo.toml's package version", () => {
  // Review note: the script holds its version as a fixed text, so a new helper version must change both.
  const cargo = readFileSync(new URL('../../wake/screen/Cargo.toml', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  const pkg = cargo.slice(cargo.indexOf('[package]\n'), cargo.indexOf('\n[', cargo.indexOf('[package]\n') + 1));
  const crate = pkg.match(/\nversion = "([0-9]+\.[0-9]+\.[0-9]+)"\n/);
  assert.ok(crate, 'Cargo.toml has a package version');
  const script = [...PS1.matchAll(/\n\$ScreenVersion = '([^']*)'\n/g)];
  assert.equal(script.length, 1, 'one $ScreenVersion');
  assert.equal(script[0][1], crate[1]);
});

test('the port: kept from a right port file, else picked from 20000 to 49151 by the system\'s random generator with no bias', () => {
  // Kept: only a plain file of exactly the design's shape and a number in the range.
  const read = fn('Read-ScreenPortFile');
  inOrder(read, "if ((Get-ScreenKind $Place.PortFile) -ne 'file') { return $null }", '[System.IO.File]::ReadAllText($Place.PortFile)', 'return $null',
    "if ($text -cnotmatch '^\\{\"v\":1,\"port\":([0-9]{5}),\"home\":\"([0-9.]{7,15})\"\\}\\z') { return $null }",
    '$port = [int]$Matches[1]', '$address = $Matches[2]', 'if ($port -lt 20000 -or $port -gt 49151) { return $null }',
    'if (-not (Test-ScreenHomeAddress $address)) { return $null }', 'return [pscustomobject]@{ Port = $port; Address = $address }');
  assert.doesNotMatch(code(read), /Write|Remove|Delete|New-|Set-/);
  // Picked: two random bytes, a draw outside the range thrown away, never the old port.
  const pick = fn('New-ScreenPort');
  inOrder(pick, '$random = [System.Security.Cryptography.RandomNumberGenerator]::Create()', '$bytes = New-Object byte[] 2',
    '$random.GetBytes($bytes)', '$draw = [int]$bytes[0] * 256 + [int]$bytes[1]', 'if ($draw -ge 20000 -and $draw -le 49151 -and $draw -ne $Not) { return $draw }',
    '$random.Dispose()', 'throw');
  assert.doesNotMatch(code(SCRIPT), /Get-Random|System\.Random\b/);
  assert.match(fn('Get-ScreenPlace'), /\$portFile = Join-Path \$data 'screen-port\.json'\n/);
  assert.match(fn('Get-ScreenPlace'), /PortFile\s+= \$portFile\n/);
  // install: kept when right, else picked, before any change; the note says which.
  inOrder(INSTALL(), 'Test-ScreenDataEmpty', '$kept = Read-ScreenPortFile $place', 'if ($kept) {', '$port = $kept.Port',
    "if ($kept.Address -ceq $found.Address) { $note = 'same' } else { $note = 'moved' }", '} else {', '$port = New-ScreenPort 0', "$note = 'new'",
    "Write-Host 'Checks passed. Installing RigWake Screen.'", '$state = [pscustomobject]@{');
});

test('the home address: of the adapter with the default route of the lowest metric, one private IPv4 address, read before any change', () => {
  const found = fn('Get-ScreenHomeAddress');
  inOrder(found, "$routes = @(Get-NetRoute -DestinationPrefix '0.0.0.0/0' -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue)",
    "if ($routes.Count -eq 0) { return [pscustomobject]@{ Address = $null; Why = 'none' } }", 'foreach ($route in $routes) {',
    // Only a route through a router at a home address: a tunnel's route out (next hop 0.0.0.0) is not one.
    'if (-not (Test-ScreenHomeAddress ([string]$route.NextHop))) { continue }',
    '$face = @(Get-NetIPInterface -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue)',
    '$metric = [long]$route.RouteMetric + [long]$face[0].InterfaceMetric', 'if (-not $best -or $metric -lt $bestMetric) {',
    '} elseif ($metric -eq $bestMetric -and $route.InterfaceIndex -ne $best.InterfaceIndex) {', '$tie = $true',
    "if (-not $best) { return [pscustomobject]@{ Address = $null; Why = 'none' } }", "if ($tie) { return [pscustomobject]@{ Address = $null; Why = 'two' } }",
    '$addresses = @(Get-NetIPAddress -InterfaceIndex $best.InterfaceIndex -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue',
    "\"$($_.AddressState)\" -eq 'Preferred'", 'Test-ScreenHomeAddress ([string]$_.IPAddress)',
    "if ($addresses.Count -ne 1) { return [pscustomobject]@{ Address = $null; Why = 'many' } }",
    "return [pscustomobject]@{ Address = [string]$addresses[0].IPAddress; Why = 'ok' }");
  assert.doesNotMatch(code(found), /Set-|New-Net|Remove-|Write-Host/);
  // A home address is a private IPv4 address of the three blocks, four numbers of 0 to 255, no leading zero.
  const home = fn('Test-ScreenHomeAddress');
  const part = '(0|[1-9][0-9]{0,2})';
  inOrder(home, `if ($Text -cnotmatch '^${part}\\.${part}\\.${part}\\.${part}\\z') { return $false }`,
    'foreach ($part in $parts) { if ($part -gt 255) { return $false } }',
    'return ($parts[0] -eq 10) -or ($parts[0] -eq 172 -and $parts[1] -ge 16 -and $parts[1] -le 31) -or ($parts[0] -eq 192 -and $parts[1] -eq 168)');
  // install reads it among the checks: a failure stops before any change, with words for each why.
  inOrder(INSTALL(), 'Test-ScreenDataEmpty', '$found = Get-ScreenHomeAddress', "if ($found.Why -ne 'ok') { Exit-Screen 3 (Get-ScreenHomeText $found.Why) }",
    '$kept = Read-ScreenPortFile $place', '$state = [pscustomobject]@{');
  const text = fn('Get-ScreenHomeText');
  for (const why of ['none', 'two', 'many']) assert.match(text, new RegExp(`'${why}' \\{`), why);
  for (const m of text.matchAll(/'([^']{20,})'/g)) assert.match(m[1], /Nothing was changed\./, m[1]);
});

test('screen-port.json: exactly the design\'s three fields, no byte order mark and no line end, written in step 4 after the account file', () => {
  const write = fn('Write-ScreenPortFile');
  inOrder(write, '$kind = Get-ScreenKind $Place.PortFile', "if ($kind -ne 'none' -and $kind -ne 'file') { return $false }",
    '$text = \'{"v":1,"port":\' + $Port + \',"home":"\' + $Address + \'"}\'',
    '[System.IO.File]::WriteAllText($Place.PortFile, $text, (New-Object System.Text.UTF8Encoding($false)))', 'return $true');
  assert.doesNotMatch(write, /`r|`n|Write-Host/);
  inOrder(INSTALL(), "WriteAllText($place.AccountFile", 'if (-not (Write-ScreenPortFile $place $port $found.Address)) { Stop-ScreenStep $state 5', 'Set-ScreenRule $place');
  // Only install and newport write it.
  const writers = FUNCS.filter((name) => name !== 'Write-ScreenPortFile' && /Write-ScreenPortFile/.test(code(BODY[name])));
  assert.deepEqual(writers.sort(), ['Install-Screen', 'Set-ScreenNewPort']);
});

test('the away rule: inbound, allowed, UDP, that local port, the helper\'s program only, any sender, the Private profile; its exact shape is tested', () => {
  assert.match(PS1, /\n\$ScreenAwayRule = 'RigWakeScreenAway'\n/);
  const set = fn('Set-ScreenAwayRule');
  assert.match(set, /New-NetFirewallRule -Name \$ScreenAwayRule -DisplayName 'RigWake Screen away' -Description '[^']+' -Direction Inbound -Action Allow -Protocol UDP -LocalPort \$Port -Program \$Place\.Exe -RemoteAddress Any -Profile Private \| Out-Null/);
  inOrder(set, 'if (Test-ScreenAwayRule $Place $Port) {', '} else {', 'Remove-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue', 'New-NetFirewallRule',
    'if (-not (Test-ScreenAwayRule $Place $Port)) { return $false }', 'return $true');
  const check = fn('Test-ScreenAwayRule');
  inOrder(check, '$rule = @(Get-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue)', 'if ($rule.Count -ne 1) { return $false }');
  for (const needle of ["\"$($rule[0].Direction)\" -eq 'Inbound'", "\"$($rule[0].Action)\" -eq 'Allow'", "\"$($rule[0].Enabled)\" -eq 'True'",
    "\"$($rule[0].Profile)\" -eq 'Private'", "\"$($ports.Protocol)\" -eq 'UDP'", "(@($ports.LocalPort) -join ',') -eq [string]$Port",
    "(@($ports.RemotePort) -join ',') -eq 'Any'", "(@($addresses.LocalAddress) -join ',') -eq 'Any'", "(@($addresses.RemoteAddress) -join ',') -eq 'Any'",
    '[string]::Equals("$($program.Program)", $Place.Exe, [StringComparison]::OrdinalIgnoreCase)']) assert.ok(check.includes(needle), needle);
  // install makes it after the home rule, and stops with exit 6 if Windows did not keep it as made.
  inOrder(INSTALL(), 'if (-not (Set-ScreenRule $place)) { Stop-ScreenStep $state 6', 'if (-not (Set-ScreenAwayRule $place $port)) { Stop-ScreenStep $state 6',
    'Show-ScreenNetwork', 'New-Service');
  // No rule anywhere is for a range of ports, TCP, or edge traversal.
  assert.doesNotMatch(code(SCRIPT), /-Protocol (TCP|Any)|-LocalPort [^$]|-EdgeTraversalPolicy|-RemotePort/);
});

test('Windows\' firewall is read for the Private profile and said; nothing in the script changes it', () => {
  const show = fn('Show-ScreenFirewall');
  inOrder(show, '$firewall = @(Get-NetFirewallProfile -Name Private -PolicyStore ActiveStore -ErrorAction Stop)', '} catch {',
    "if ($firewall.Count -eq 1 -and \"$($firewall[0].Enabled)\" -eq 'True') {", 'Write-Host', '} else {', 'Write-Host');
  assert.doesNotMatch(code(SCRIPT), /Set-NetFirewallProfile|Set-NetFirewallSetting|Set-NetFirewallRule|Enable-NetFirewallRule|Disable-NetFirewallRule|netsh/i);
  inOrder(INSTALL(), 'Show-ScreenNetwork', 'Show-ScreenFirewall', 'New-Service');
});

test('the port and the address are printed for the router at the end of install, by port and by newport, and by nothing else', () => {
  const show = fn('Show-ScreenAwayPort');
  inOrder(show, "Write-Host 'Away from home, for your router (docs\\wake\\screen-away-router.md):'", 'Write-Host "  One rule: UDP, port $Port, to this PC at $Address."',
    "if ($Note -eq 'new') {", "} elseif ($Note -eq 'moved') {", "} elseif ($Note -eq 'same') {");
  assert.ok(existsSync(new URL('../../docs/wake/screen-away-router.md', import.meta.url)), 'the guide it names is there');
  // Only this function puts the port or the address in a line.
  for (const name of FUNCS) {
    if (name === 'Show-ScreenAwayPort') continue;
    for (const text of quoted(BODY[name])) assert.doesNotMatch(text, /\$(Port|port|Address|address|draw|text)\b|\.Address\b|\.Port\b|\.NextHop\b|\.IPAddress\b/, `${name}: "${text}"`);
  }
  const callers = FUNCS.filter((name) => name !== 'Show-ScreenAwayPort' && /Show-ScreenAwayPort/.test(code(BODY[name])));
  assert.deepEqual(callers.sort(), ['Install-Screen', 'Set-ScreenNewPort', 'Show-ScreenPort']);
});

test('uninstall removes the away rule by its name and says to delete the router\'s rule', () => {
  inOrder(UNINSTALL(), "$hadPort = (Get-ScreenKind $place.PortFile) -eq 'file'", 'Remove-NetFirewallRule -Name $ScreenRule',
    'if (@(Get-NetFirewallRule -Name $ScreenAwayRule -ErrorAction SilentlyContinue).Count -gt 0) {', 'Remove-NetFirewallRule -Name $ScreenAwayRule',
    "Write-Host 'Removed the firewall rule RigWake Screen away.'", '$hadPort = $true', 'Remove-ScreenData $place',
    "if ($hadPort) { Write-Host 'Delete the port rule in your router.' }", 'if ($left) { Exit-Screen 3');
  // The way back of a stopped install leaves both rules and the port file for the next run.
  assert.doesNotMatch(code(fn('Undo-ScreenInstall')), /PortFile|ScreenAwayRule/);
});

test('port prints the port and the address again and changes nothing', () => {
  const body = PORT();
  inOrder(body, 'Import-ScreenModules $place', '$kept = Read-ScreenPortFile $place',
    "if (-not $kept) { Exit-Screen 3 'No port is set for away from home. Run install. Nothing was changed.' }",
    "Show-ScreenAwayPort $kept.Port $kept.Address 'shown'", '$found = Get-ScreenHomeAddress',
    "if ($found.Why -ne 'ok' -or $found.Address -cne $kept.Address) {", 'if (-not (Test-ScreenAwayRule $place $kept.Port)) {');
  const reached = reach('Show-ScreenPort');
  for (const name of reached) {
    assert.doesNotMatch(code(BODY[name]), /New-Net|Remove-|Set-Net|WriteAll|New-Item|Copy-Item|Delete|CreateDirectory|SetValue|Stop-|Start-Service|New-Service/, name);
  }
  for (const name of ['Write-ScreenPortFile', 'Set-ScreenAwayRule', 'New-ScreenPort']) assert.ok(!reached.includes(name), name);
});

test('newport: an installed RigWake Screen, the home address read anew, a new port, the file written, the away rule made again', () => {
  const body = NEWPORT();
  inOrder(body, 'Import-ScreenModules $place', "if ((Get-ScreenKind $place.Exe) -ne 'file') { Exit-Screen 3",
    'foreach ($folder in Get-ScreenDataFolders $place) {', '$word = Test-ScreenFolder $folder.Path $folder.Users', "if ($word -ne 'ok') { Exit-Screen 3",
    '$found = Get-ScreenHomeAddress', "if ($found.Why -ne 'ok') { Exit-Screen 3 (Get-ScreenHomeText $found.Why) }",
    '$kept = Read-ScreenPortFile $place', '$old = 0', 'if ($kept) { $old = $kept.Port }', '$port = New-ScreenPort $old',
    'if (-not (Write-ScreenPortFile $place $port $found.Address)) { Exit-Screen 5', 'if (-not (Set-ScreenAwayRule $place $port)) { Exit-Screen 6',
    "Show-ScreenAwayPort $port $found.Address 'new'");
  // It touches the away rule and the port file only: not the service, the home rule or the program.
  assert.doesNotMatch(code(body), /New-Service|Start-Service|Stop-Service|Remove-ScreenService|Set-ScreenRule\b|\$ScreenRule\b|Copy-Item|Remove-Item/);
});

// ---- The router guide ---------------------------------------------------------------------------------------

test('the router guide: one picture, one table, one-line steps, every "never" of the design, and no number or address', () => {
  const guide = readFileSync(new URL('../../docs/wake/screen-away-router.md', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  const fences = [...guide.matchAll(/^```/gm)];
  assert.equal(fences.length, 2, 'one picture, in one fenced block');
  assert.equal([...guide.matchAll(/^\|[-| ]+\|$/gm)].length, 1, 'one table');
  assert.doesNotMatch(guide, /<svg|!\[/, 'no image beside the picture');
  // Steps: numbered, one line each.
  const steps = guide.split('\n').filter((l) => /^\d+\. /.test(l));
  assert.ok(steps.length >= 5 && steps.length <= 9, `${steps.length} steps`);
  for (const step of steps) assert.ok(step.length <= 110, `one short line: ${step}`);
  // What the design's guide says.
  for (const word of [/UDP/, /DMZ/, /exposed host/i, /range of ports/i, /all protocols/i, /TCP/, /automatic port opening/i, /reserv/i,
    /exactly one rule/i, /factory/i, /remote administration/i, /lives in the router/i, /uninstall/i, /both/i, /screen\.ps1 install/, /screen\.ps1 port/,
    /screen\.ps1 newport/, /Allow away from home/]) assert.match(guide, word);
  // No port number, no address, no name, and the owner's style.
  assert.doesNotMatch(guide, /\b\d{1,3}(\.\d{1,3}){3}\b/, 'no address');
  assert.doesNotMatch(guide, /\b\d{3,}\b/, 'no number of three digits or more');
  assert.doesNotMatch(guide, /\u2014/, 'no em dash');
  assert.ok(guide.split('\n').length <= 60, 'short');
});
